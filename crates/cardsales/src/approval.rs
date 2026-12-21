use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Display {
    General,
    Zeroes(usize),
    Other,
}

pub(super) struct ApprovalFormats(BTreeMap<u16, Display>);

fn word(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn record<'a>(stream: &mut &'a [u8]) -> Option<(u16, &'a [u8])> {
    let id = word(stream, 0)?;
    let len = usize::from(word(stream, 2)?);
    let (data, rest) = stream.get(4..)?.split_at_checked(len)?;
    *stream = rest;
    Some((id, data))
}

// BIFF8 FORMAT stores a compressed or UTF-16 format string. Only General and an
// explicit run of zeroes are unambiguous for a numeric approval identifier.
fn custom(data: &[u8]) -> Option<Display> {
    let count = usize::from(word(data, 2)?);
    let flags = *data.get(4)?;
    if flags > 1 || !(1..=255).contains(&count) {
        return None;
    }
    let body = data.get(5..)?;
    let value: String = if flags == 0 {
        body.get(..count)?.iter().map(|b| char::from(*b)).collect()
    } else {
        let words: Vec<u16> =
            body.get(..count * 2)?.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
        String::from_utf16(&words).ok()?
    };
    Some(if value.eq_ignore_ascii_case("general") {
        Display::General
    } else if value.bytes().all(|b| b == b'0') {
        Display::Zeroes(value.len())
    } else {
        Display::Other
    })
}

impl ApprovalFormats {
    // Calamine reads BIFF cell values, but exposes number-format strings only for XLSX.
    // XF indexes from the selected worksheet relate its numeric cells to the global FORMAT records.
    pub(super) fn read(bytes: &[u8], sheet: usize, col: u32) -> Option<Self> {
        let col = u16::try_from(col).ok()?;
        let mut ole = cfb::CompoundFile::open(Cursor::new(bytes)).ok()?;
        let name = if ole.is_stream("/Workbook") { "/Workbook" } else { "/Book" };
        let mut stream = ole.open_stream(name).ok()?;
        if stream.len() > bytes.len() as u64 {
            return None;
        }
        let mut workbook = Vec::new();
        stream.read_to_end(&mut workbook).ok()?;
        let mut records = workbook.as_slice();
        let (bof, header) = record(&mut records)?;
        if bof != 0x0809 || word(header, 0)? != 0x0600 || word(header, 2)? != 0x0005 {
            return None;
        }
        let mut formats = HashMap::new();
        let mut xfs = Vec::new();
        let mut sheets = Vec::new();
        loop {
            let (kind, data) = record(&mut records)?;
            match kind {
                0x041e => {
                    formats.insert(word(data, 0)?, custom(data).unwrap_or(Display::Other));
                }
                0x00e0 => xfs.push(word(data, 2)?),
                0x0085 => sheets.push(u32::from_le_bytes(data.get(..4)?.try_into().ok()?)),
                0x000a => break,
                _ => {}
            }
        }
        let offset = usize::try_from(*sheets.get(sheet)?).ok()?;
        let mut records = workbook.get(offset..)?;
        let (bof, header) = record(&mut records)?;
        if bof != 0x0809 || word(header, 2)? != 0x0010 {
            return None;
        }
        let mut rows = BTreeMap::new();
        let mut depth = 0usize;
        loop {
            let (kind, data) = record(&mut records)?;
            match kind {
                0x0809 => depth += 1,
                0x000a if depth == 0 => break,
                0x000a => depth -= 1,
                _ if depth != 0 => {}
                0x0203 | 0x027e | 0x0006 | 0x00bd => {
                    let row = word(data, 0)?;
                    let first = word(data, 2)?;
                    let xf = if kind == 0x00bd {
                        let last = word(data, data.len().checked_sub(2)?)?;
                        if !(first..=last).contains(&col) {
                            continue;
                        }
                        if data.len() != 6 + 6 * (usize::from(last - first) + 1) {
                            return None;
                        }
                        word(data, 4 + 6 * usize::from(col - first))?
                    } else if first == col {
                        word(data, 4)?
                    } else {
                        continue;
                    };
                    let display = xfs.get(usize::from(xf)).map_or(Display::Other, |id| {
                        formats.get(id).copied().unwrap_or(match id {
                            0 => Display::General,
                            1 => Display::Zeroes(1),
                            _ => Display::Other,
                        })
                    });
                    rows.entry(row).and_modify(|existing| *existing = Display::Other).or_insert(display);
                }
                _ => {}
            }
        }
        Some(Self(rows))
    }

    pub(super) fn display(&self, row: u32, digits: &str) -> Option<String> {
        if digits.is_empty() || digits.len() > 15 || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        match self.0.get(&u16::try_from(row).ok()?)? {
            Display::General => Some(digits.to_owned()),
            Display::Zeroes(width) => Some(format!("{digits:0>width$}")),
            Display::Other => None,
        }
    }
}
