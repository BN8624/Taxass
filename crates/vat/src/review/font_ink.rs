//! Conservative ink bounds used only when extracted text alone cannot establish visibility.
//! Coordinates are font-em units, not PDF page or character-advance coordinates.
use super::paint::Rect;
use pdf_extract::{Dictionary, Document, Object, content::Content};
use std::collections::{BTreeMap, VecDeque};
use ttf_parser::{Face, GlyphId, Tag};

#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Ink {
    #[default]
    Unknown,
    Blank,
    Bounds(Rect),
}
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct GlyphPaint {
    pub ink: Ink,
    pub title: Option<char>,
    // Original byte for a supported, unembedded Latin font with standard encoding.
    pub standard_code: Option<u8>,
}
pub(super) enum Font {
    Simple { space: Ink, other: Ink },
    Cid { bytes: Vec<u8>, map: Option<Vec<u8>>, cache: BTreeMap<u16, Ink>, cff_gids: Option<BTreeMap<u16, u16>> },
    SingleByte { glyphs: Box<[GlyphPaint; 256]> },
    Unknown,
}

fn obj<'a>(d: &'a Document, dict: &'a Dictionary, k: &[u8]) -> Option<&'a Object> {
    dict.get_deref(k, d).ok()
}
fn floats<const N: usize>(arr: &Object) -> Option<[f64; N]> {
    let arr = arr.as_array().ok()?;
    if arr.len() != N {
        return None;
    }
    let mut out = [0f64; N];
    for (i, n) in arr.iter().enumerate() {
        out[i] = n.as_float().ok()?.into();
        if !out[i].is_finite() {
            return None;
        }
    }
    Some(out)
}
// RawFace::table binary-searches the directory, but some PDF producers (DevExpress) embed
// subsets whose records are not sorted by tag. A missed table also hides unsupported ones.
fn table<'a>(face: &Face<'a>, tag: &[u8; 4]) -> Option<&'a [u8]> {
    let raw = face.raw_face();
    let mut records = raw.table_records.into_iter().filter(|r| r.tag == Tag::from_bytes(tag));
    let record = records.next()?;
    let start = record.offset as usize;
    if records.next().is_some() { None } else { raw.data.get(start..start.checked_add(record.length as usize)?) }
}
fn has_table(face: &Face<'_>, tags: &[&[u8; 4]]) -> bool {
    face.raw_face().table_records.into_iter().any(|r| tags.iter().any(|tag| r.tag == Tag::from_bytes(tag)))
}
impl Font {
    pub fn from_resource(d: &Document, f: &Dictionary) -> Self {
        (|| {
            let subtype = obj(d, f, b"Subtype")?.as_name().ok()?;
            match subtype {
                b"Type1" | b"TrueType" => simple_font(d, f, subtype),
                b"Type0" if obj(d, f, b"Encoding")?.as_name().ok()? == b"Identity-H" => {
                    let [child] = obj(d, f, b"DescendantFonts")?.as_array().ok()?.as_slice() else { return None };
                    let child = d.dereference(child).ok()?.1.as_dict().ok()?;
                    let desc = obj(d, child, b"FontDescriptor")?.as_dict().ok()?;
                    if obj(d, child, b"Subtype")?.as_name().ok()? == b"CIDFontType0" {
                        let st = obj(d, desc, b"FontFile3")?.as_stream().ok()?;
                        if st.dict.get(b"Subtype").ok()?.as_name().ok()? != b"OpenType" {
                            return None;
                        }
                        let bytes = st.get_plain_content().ok()?;
                        let face = Face::parse(&bytes, 0).ok()?;
                        if has_table(&face, &[b"COLR", b"SVG ", b"sbix", b"CBDT", b"EBDT", b"fvar"]) {
                            return None;
                        }
                        // ttf-parser gives raw charstring outlines. Only use the top matrix when
                        // no CID subfont adds its own transform.
                        let subfonts = read_fonts::ps::cff::CffFontRef::new_cff(
                            table(&face, b"CFF ")?,
                            0,
                            Some(face.units_per_em().into()),
                        )
                        .ok()?;
                        if subfonts.num_subfonts() == 0
                            || !(0..subfonts.num_subfonts())
                                .all(|i| subfonts.subfont(i, &[]).is_ok_and(|s| s.matrix().is_none()))
                        {
                            return None;
                        }
                        let cff = face.tables().cff?;
                        let mut ids = BTreeMap::new();
                        for gid in 0..face.number_of_glyphs() {
                            if ids.insert(cff.glyph_cid(GlyphId(gid))?, gid).is_some() {
                                return None;
                            }
                        }
                        return Some(Self::Cid { bytes, map: None, cache: Default::default(), cff_gids: Some(ids) });
                    }
                    if obj(d, child, b"Subtype")?.as_name().ok()? != b"CIDFontType2" {
                        return None;
                    }
                    let map = match obj(d, child, b"CIDToGIDMap") {
                        None if !child.has(b"CIDToGIDMap") => None,
                        Some(Object::Name(n)) if n == b"Identity" => None,
                        Some(Object::Stream(s)) => Some(s.get_plain_content().ok()?),
                        _ => return None,
                    };
                    let desc = obj(d, child, b"FontDescriptor")?.as_dict().ok()?;
                    let bytes = obj(d, desc, b"FontFile2")?.as_stream().ok()?.get_plain_content().ok()?;
                    Some(Self::Cid { bytes, map, cache: Default::default(), cff_gids: None })
                }
                b"Type3" => type3(d, f).map(|glyphs| Self::SingleByte { glyphs }),
                _ => None,
            }
        })()
        .unwrap_or(Self::Unknown)
    }
    pub fn glyphs(&mut self, bytes: &[u8]) -> Option<VecDeque<GlyphPaint>> {
        match self {
            Self::Simple { space, other } => Some(
                bytes
                    .iter()
                    .map(|&b| GlyphPaint {
                        ink: if b == 32 {
                            *space
                        } else if b.is_ascii_graphic() {
                            *other
                        } else {
                            Ink::Unknown
                        },
                        standard_code: Some(b),
                        ..Default::default()
                    })
                    .collect(),
            ),
            Self::SingleByte { glyphs } => Some(bytes.iter().map(|&b| glyphs[b as usize]).collect()),
            Self::Cid { bytes: font, map, cache, cff_gids } if bytes.len().is_multiple_of(2) => {
                let face = Face::parse(font, 0).ok()?;
                Some(
                    bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| {
                            let cid = u16::from_be_bytes([c[0], c[1]]);
                            let ink = *cache.entry(cid).or_insert_with(|| {
                                if let Some(ids) = cff_gids {
                                    let glyph = GlyphId(ids.get(&cid).copied().unwrap_or(0));
                                    let Some(cff) = face.tables().cff else { return Ink::Unknown };
                                    let matrix = cff.matrix();
                                    if matrix.kx != 0.
                                        || matrix.ky != 0.
                                        || matrix.tx != 0.
                                        || matrix.ty != 0.
                                        || matrix.sx <= 0.
                                        || matrix.sy <= 0.
                                    {
                                        return Ink::Unknown;
                                    }
                                    // PostScript outlines, including .notdef for an absent CID.
                                    // A successful empty-outline result is distinct from a malformed program.
                                    return match cff.outline(glyph, &mut NoDraw) {
                                        Ok(r) => Ink::Bounds(Rect::new(
                                            f64::from(r.x_min) * f64::from(matrix.sx),
                                            f64::from(r.y_min) * f64::from(matrix.sy),
                                            f64::from(r.x_max) * f64::from(matrix.sx),
                                            f64::from(r.y_max) * f64::from(matrix.sy),
                                        )),
                                        Err(ttf_parser::CFFError::ZeroBBox) => Ink::Blank,
                                        _ => Ink::Unknown,
                                    };
                                }
                                let gid = match map {
                                    Some(m) => match m.get(2 * cid as usize..2 * cid as usize + 2) {
                                        Some(x) => u16::from_be_bytes([x[0], x[1]]),
                                        None => return Ink::Unknown,
                                    },
                                    None => cid,
                                };
                                glyf_ink(&face, gid)
                            });
                            GlyphPaint { ink, ..Default::default() }
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    }
}

// Use the actual code, PDF encoding and embedded outlines, not the extracted Unicode.
// A different encoding or unresolvable font returns Unknown and keeps the existing rejection.
fn simple_font(d: &Document, f: &Dictionary, subtype: &[u8]) -> Option<Font> {
    let base = obj(d, f, b"BaseFont")?.as_name().ok()?;
    let enc = obj(d, f, b"Encoding");
    let latin = (!f.has(b"Encoding") && subtype == b"Type1")
        || enc.and_then(|e| e.as_name().ok()).is_some_and(|n| matches!(n, b"WinAnsiEncoding" | b"StandardEncoding"));
    let desc = if f.has(b"FontDescriptor") { Some(obj(d, f, b"FontDescriptor")?.as_dict().ok()?) } else { None };
    if let Some(desc) = desc {
        let flags = obj(d, desc, b"Flags")?.as_i64().ok()?;
        if desc.has(b"FontFile") || desc.has(b"FontFile3") {
            return None;
        }
        if desc.has(b"FontFile2") {
            if subtype != b"TrueType" {
                return None;
            }
            let bytes = obj(d, desc, b"FontFile2")?.as_stream().ok()?.get_plain_content().ok()?;
            let face = Face::parse(&bytes, 0).ok()?;
            if face.tables().glyf.is_none() || has_table(&face, &[b"CFF ", b"CFF2"]) {
                return None;
            }
            if flags & 36 == 4 && !f.has(b"Encoding") {
                // Writer embeds subsets with byte codes in one Mac Roman cmap. There is no
                // ambiguity about the rendered glyph; ToUnicode is not evidence of its ink.
                let tables = face.tables().cmap?.subtables;
                let t = tables.get(0)?;
                if tables.len() != 1 || t.platform_id != ttf_parser::PlatformId::Macintosh || t.encoding_id != 0 {
                    return None;
                }
                return Some(Font::SingleByte {
                    glyphs: Box::new(std::array::from_fn(|code| {
                        let ink = t.glyph_index(code as u32).map_or(Ink::Unknown, |id| glyf_ink(&face, id.0));
                        GlyphPaint { ink, ..Default::default() }
                    })),
                });
            }
            if flags & 36 != 32 || !latin {
                return None;
            }
            // StandardEncoding and WinAnsi agree on the monetary ASCII codes.
            // Only record ink when glyph-name, Unicode and Mac Roman selectors agree.
            let selected = |code: u8, name: &str| -> Option<Ink> {
                let mut gid = face.glyph_index_by_name(name);
                for table in face.tables().cmap?.subtables {
                    let mac_roman = table.platform_id == ttf_parser::PlatformId::Macintosh && table.encoding_id == 0;
                    if !(table.is_unicode() || mac_roman) {
                        return None;
                    }
                    let next = table.glyph_index(u32::from(code))?;
                    if gid.is_some_and(|prev| prev != next) {
                        return None;
                    }
                    gid = Some(next);
                }
                Some(glyf_ink(&face, gid?.0))
            };
            let mut glyphs = Box::new([GlyphPaint::default(); 256]);
            glyphs[32].ink = selected(b' ', "space")?;
            for (&code, name) in b"0123456789,()-".iter().zip([
                "zero",
                "one",
                "two",
                "three",
                "four",
                "five",
                "six",
                "seven",
                "eight",
                "nine",
                "comma",
                "parenleft",
                "parenright",
                "hyphen",
            ]) {
                glyphs[usize::from(code)].ink = selected(code, name).unwrap_or(Ink::Unknown);
            }
            return Some(Font::SingleByte { glyphs });
        }
        if flags & 36 != 32 || obj(d, desc, b"FontName")?.as_name().ok()? != base {
            return None;
        }
    }
    // Unembedded, nonsymbolic, standard Latin faces use the ordinary space at
    // code 32. Do not assign Helvetica's appearance or metrics to another face.
    if !latin {
        return None;
    }
    let other = match (subtype, base) {
        (b"Type1", b"Helvetica") if desc.is_none() => Ink::Bounds(Rect::new(-0.17, -0.23, 1.01, 0.94)),
        (b"Type1", b"Times-Roman") => Ink::Unknown,
        (b"TrueType" | b"Type1", b"Arial" | b"ArialMT") if enc.is_some() => Ink::Unknown,
        _ => return None,
    };
    Some(Font::Simple { space: Ink::Blank, other })
}

fn glyf_ink(face: &Face<'_>, gid: u16) -> Ink {
    if gid >= face.number_of_glyphs() {
        return Ink::Unknown;
    }
    if has_table(face, &[b"COLR", b"SVG ", b"sbix", b"CBDT", b"EBDT", b"gvar"]) {
        return Ink::Unknown;
    }
    let extent = (|| {
        let loca = table(face, b"loca")?;
        let head = table(face, b"head")?;
        let off = |i: usize| match head.get(50..52)? {
            [0, 0] => Some(2 * u16::from_be_bytes(loca.get(2 * i..2 * i + 2)?.try_into().ok()?) as usize),
            [0, 1] => Some(u32::from_be_bytes(loca.get(4 * i..4 * i + 4)?.try_into().ok()?) as usize),
            _ => None,
        };
        let (a, b) = (off(gid as usize)?, off(1 + gid as usize)?);
        let glyph = table(face, b"glyf")?.get(a..b)?;
        if glyph.is_empty() || glyph.get(..2) == Some(&[0, 0]) {
            return Some(Ink::Blank);
        }
        let r = face.glyph_bounding_box(GlyphId(gid))?;
        let em = f64::from(face.units_per_em());
        Some(Ink::Bounds(Rect::new(r.x_min as f64 / em, r.y_min as f64 / em, r.x_max as f64 / em, r.y_max as f64 / em)))
    })();
    extent.unwrap_or(Ink::Unknown)
}

// Type 3 programs can paint beyond their declared FontBBox. Calculate a hull
// from simple filled paths; do not guess for images, nested programs or strokes.
fn filled_ink(bytes: &[u8], m: [f64; 6]) -> Option<Ink> {
    let mut pts = Vec::new();
    let mut paint = Vec::new();
    let pt = |x: f64, y: f64| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
    for op in Content::decode(bytes).ok()?.operations {
        let nums = op.operands.iter().map(|v| v.as_float().ok().map(f64::from)).collect::<Option<Vec<_>>>()?;
        if !nums.iter().all(|n| n.is_finite()) {
            return None;
        }
        match (op.operator.as_str(), nums.as_slice()) {
            ("d1", [_, _, _, _, _, _]) | ("d0", [_, _]) | ("h", []) | ("w", [_]) => {}
            ("m" | "l", [x, y]) => pts.push(pt(*x, *y)),
            ("c", [x, y, x1, y1, x2, y2]) => pts.extend([pt(*x, *y), pt(*x1, *y1), pt(*x2, *y2)]),
            ("v" | "y", [x, y, x1, y1]) => pts.extend([pt(*x, *y), pt(*x1, *y1)]),
            ("re", [x, y, w, h]) => pts.extend([pt(*x, *y), pt(x + w, *y), pt(*x, y + h), pt(x + w, y + h)]),
            ("f" | "F" | "f*", []) => paint.append(&mut pts),
            ("n", []) => pts.clear(),
            ("B", []) if pts.is_empty() => {}
            _ => return None,
        }
    }
    if !paint.iter().all(|(x, y)| x.is_finite() && y.is_finite()) {
        return None;
    }
    Some(Rect::of(&paint).map_or(Ink::Blank, Ink::Bounds))
}

fn type3(d: &Document, f: &Dictionary) -> Option<Box<[GlyphPaint; 256]>> {
    let matrix = floats::<6>(obj(d, f, b"FontMatrix")?)?;
    let procs = obj(d, f, b"CharProcs")?.as_dict().ok()?;
    let dif = obj(d, f, b"Encoding")?.as_dict().ok()?.get_deref(b"Differences", d).ok()?.as_array().ok()?;
    let mut programs = BTreeMap::new();
    let mut code = 0usize;
    for entry in dif {
        match entry {
            Object::Integer(i) => code = usize::try_from(*i).ok()?,
            Object::Name(key) if code < 256 => {
                let st = procs.get_deref(key, d).ok()?.as_stream().ok()?;
                if programs.insert(code, st.get_plain_content().ok()?).is_some() {
                    return None;
                }
                code += 1;
            }
            _ => return None,
        }
    }
    let normal_matrix = matrix.iter().zip([0.001, 0., 0., 0.001, 0., 0.]).all(|(a, b)| (a - b).abs() < 1e-9);
    let mut out = Box::new([GlyphPaint::default(); 256]);
    for (code, bytes) in programs {
        let title = normal_matrix.then(|| title_outline(&bytes)).flatten();
        out[code] = GlyphPaint {
            ink: if let Some(letter) = title {
                // Across the verified master programs the path control points are in
                // [28,-100,951,789]. Their own line width is 20, so for inherited
                // miter <= 10 the conservative stroked hull adds 100 font units.
                if letter == ' ' { Ink::Blank } else { Ink::Bounds(Rect::new(-0.073, -0.201, 1.052, 0.890)) }
            } else {
                filled_ink(&bytes, matrix).unwrap_or(Ink::Unknown)
            },
            title,
            ..Default::default()
        };
    }
    Some(out)
}

// Compare paths with the verified public master, not serialized font/program/CMap bytes.
// Only this small, operand-only language occurs in the title. Do not skip unknown syntax.
// Each row of title-outlines.txt is the Unicode label and exact integral path operands
// from the March 2026 form's title, separated by a tab (label is a Unicode code point in hex). No taxpayer fields are stored.
fn title_outline(bytes: &[u8]) -> Option<char> {
    use std::fmt::Write;
    if bytes.len() > 8192 {
        return None;
    }
    let mut path = String::new();
    for line in bytes.split(|b| matches!(b, b'\r' | b'\n')) {
        let body = line.split(|&b| b == b'%').next()?;
        for token in body.split(|b| matches!(b, 0 | 9 | 12 | 32)).filter(|s| !s.is_empty()) {
            if !path.is_empty() {
                path.push(' ');
            }
            let token = std::str::from_utf8(token).ok()?;
            if matches!(token, "d1" | "w" | "m" | "l" | "c" | "h" | "B") {
                path.push_str(token);
            } else {
                let (whole, dec) = token.split_once('.').unwrap_or((token, ""));
                if !dec.bytes().all(|b| b == b'0') {
                    return None;
                }
                let n = match whole {
                    "" | "+" | "-" if !dec.is_empty() => 0,
                    _ => whole.parse::<i32>().ok()?,
                };
                write!(path, "{n}").ok()?;
            }
        }
    }
    include_str!("title-outlines.txt")
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .find(|(_, reference)| *reference == path)
        .and_then(|(label, _)| char::from_u32(u32::from_str_radix(label, 16).ok()?))
}

struct NoDraw;
impl ttf_parser::OutlineBuilder for NoDraw {
    fn move_to(&mut self, _: f32, _: f32) {}
    fn line_to(&mut self, _: f32, _: f32) {}
    fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {}
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
    fn close(&mut self) {}
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsorted_table_directory_keeps_the_glyph_bounds() {
        // DevExpress writes glyf, head, loca, maxp, hhea, ...: valid outlines, unsorted records.
        let sorted = include_bytes!("../../tests/review-fixtures/footer-dejavu.ttf").to_vec();
        let end = 12 + 16 * usize::from(u16::from_be_bytes([sorted[4], sorted[5]]));
        let mut unsorted = sorted.clone();
        let records: Vec<u8> = sorted[12..end].as_chunks::<16>().0.iter().rev().flatten().copied().collect();
        unsorted[12..end].copy_from_slice(&records);
        let (a, b) = (Face::parse(&sorted, 0).unwrap(), Face::parse(&unsorted, 0).unwrap());
        let ink: Vec<_> = (0..a.number_of_glyphs()).map(|g| format!("{:?}", glyf_ink(&a, g))).collect();
        assert!(ink.iter().any(|i| i.starts_with("Bounds")));
        assert_eq!(ink, (0..b.number_of_glyphs()).map(|g| format!("{:?}", glyf_ink(&b, g))).collect::<Vec<_>>());
        // An unsupported table must be found too, wherever its record is.
        for tag in [b"head", b"glyf"] {
            assert!(has_table(&b, &[tag]) && table(&b, tag) == table(&a, tag));
        }
    }
    #[test]
    fn local_vector_bounds_come_from_the_path_and_the_font_matrix() {
        // An isolated vector icon, in font space. No PDF form or overlaid data.
        let mat = [0.001, 0., 0., 0.001, 0.5, 1.];
        let Ink::Bounds(r) = filled_ink(b"10 20 30 40 re f", mat).unwrap() else { panic!("painted rectangle") };
        assert!((r.x - 0.51).abs() < 1e-6 && (r.b - 1.06).abs() < 1e-6);
        assert!(matches!(filled_ink(b"10 20 m n", mat), Some(Ink::Blank)));
        assert!(filled_ink(b"/Icon Do", mat).is_none());
    }
}
