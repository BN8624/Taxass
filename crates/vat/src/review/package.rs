//! Check the three sheets the reviewer opens, *before* a dense Calamine Range is allocated.
//! Keep OOXML formula presence independently of Calamine's expanded formula text.
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::{
    collections::{HashMap, HashSet},
    io::{BufReader, Cursor},
};
use zip::ZipArchive;

type Cell = (u32, u32);
type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;
const BAD: &str = "집계표 XML의 시트·셀 정보를 확인할 수 없습니다.";
pub(super) struct Preflight {
    pub unsuitable: HashSet<Cell>,
    pub present: HashSet<Cell>,
}

fn attr(e: &BytesStart<'_>, name: &[u8]) -> Result<Option<String>, String> {
    for a in e.attributes() {
        let a = a.map_err(|_| BAD)?;
        if a.key.local_name().as_ref() == name {
            return a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map(|v| Some(v.into_owned()))
                .map_err(|_| BAD.into());
        }
    }
    Ok(None)
}
fn visit(
    archive: &mut Archive<'_>,
    path: &str,
    mut visit: impl FnMut(&BytesStart<'_>, bool) -> Result<(), String>,
) -> Result<(), String> {
    let file = archive.by_name(path).map_err(|_| BAD)?;
    let mut r = Reader::from_reader(BufReader::new(file));
    let mut b = Vec::new();
    loop {
        match r.read_event_into(&mut b).map_err(|_| BAD)? {
            Event::Start(ref e) => visit(e, false)?,
            Event::Empty(ref e) => visit(e, true)?,
            Event::Eof => break,
            _ => {}
        }
        b.clear();
    }
    Ok(())
}
fn coordinate(a: &str) -> Result<Cell, String> {
    let split = a.bytes().position(|b| b.is_ascii_digit()).ok_or(BAD)?;
    let col = a.as_bytes()[..split]
        .iter()
        .try_fold(0u32, |n, &c| {
            if c.is_ascii_uppercase() { n.checked_mul(26)?.checked_add(u32::from(c - b'A' + 1)) } else { None }
        })
        .and_then(|v| v.checked_sub(1))
        .ok_or(BAD)?;
    let row = a[split..].parse::<u32>().ok().and_then(|v| v.checked_sub(1)).ok_or(BAD)?;
    Ok((row, col))
}
pub(super) fn inspect(archive: &mut Archive<'_>) -> Result<Preflight, String> {
    let mut names = HashMap::new();
    visit(archive, "xl/workbook.xml", |e, _| {
        if e.local_name().as_ref() == b"sheet" {
            let name = attr(e, b"name")?.ok_or(BAD)?;
            if matches!(name.as_str(), "집계표" | "거래상세" | "검산") {
                let id = attr(e, b"id")?.ok_or(BAD)?;
                if names.insert(id, name).is_some() {
                    return Err(BAD.into());
                }
            }
        }
        Ok(())
    })?;
    let mut paths = HashMap::new();
    visit(archive, "xl/_rels/workbook.xml.rels", |e, _| {
        if e.local_name().as_ref() == b"Relationship"
            && let Some(name) = attr(e, b"Id")?.and_then(|id| names.remove(&id))
        {
            let t = attr(e, b"Target")?.ok_or(BAD)?;
            let p = if let Some(rel) = t.strip_prefix('/') { rel.to_owned() } else { format!("xl/{t}") };
            if !p.starts_with("xl/worksheets/") || p.contains("..") || paths.insert(name, p).is_some() {
                return Err(BAD.into());
            }
        }
        Ok(())
    })?;
    let mut unsuitable = HashSet::new();
    let mut present = HashSet::new();
    for (name, maxrow, maxcol, area) in
        [("집계표", 257u32, 513u32, 257 * 513u64), ("거래상세", 60_000, 48, 1_300_000), ("검산", 4096, 64, 131_072)]
    {
        let Some(path) = paths.get(name) else {
            if name == "검산" {
                continue;
            }
            return Err("저장된 Taxass 결과 집계표·거래상세 시트가 필요합니다.".into());
        };
        let mut last = None;
        let mut high = (0, 0);
        let mut check = |c: Cell| -> Result<(), String> {
            high.0 = high.0.max(c.0);
            high.1 = high.1.max(c.1);
            if high.0 >= maxrow || high.1 >= maxcol || (u64::from(high.0) + 1) * (u64::from(high.1) + 1) > area {
                return Err(format!("{name}: 지원하지 않는 시트 크기입니다."));
            }
            Ok(())
        };
        let mut records = HashSet::new();
        visit(archive, path, |e, empty| {
            match e.local_name().as_ref() {
                b"dimension" => {
                    for a in attr(e, b"ref")?.ok_or(BAD)?.split(':') {
                        check(coordinate(a)?)?;
                    }
                }
                b"row" => {
                    last = None;
                    let r = attr(e, b"r")?.ok_or(BAD)?.parse::<u32>().map_err(|_| BAD)?;
                    check((r.checked_sub(1).ok_or(BAD)?, 0))?;
                }
                b"c" => {
                    let c = coordinate(&attr(e, b"r")?.ok_or(BAD)?)?;
                    check(c)?;
                    last = Some(c);
                    if name == "집계표" && !records.insert(c) {
                        return Err("집계표에 중복 셀이 있습니다.".into());
                    }
                }
                b"f" if name == "집계표" => {
                    let cell = last.ok_or(BAD)?;
                    if !present.insert(cell) {
                        return Err(BAD.into());
                    }
                    let t = attr(e, b"t")?;
                    let range = attr(e, b"ref")?;
                    // Shared formulas are allowed only when Calamine resolves the expression
                    // and Values compares that expression to the original computed template.
                    // An unresolved/empty <f> can never become a literal because it is in present.
                    let shared = t.as_deref() == Some("shared");
                    if !shared && (empty || !matches!(t.as_deref(), None | Some("normal")) || range.is_some()) {
                        unsuitable.insert(cell);
                    }
                    if let Some(range) = range {
                        if !shared {
                            return Err("다중 셀 수식의 저장된 계산값은 사용할 수 없습니다.".into());
                        }
                        for a in range.split(':') {
                            check(coordinate(a)?)?;
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
    }
    Ok(Preflight { unsuitable, present })
}
