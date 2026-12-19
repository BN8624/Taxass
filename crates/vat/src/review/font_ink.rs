//! Conservative ink bounds used only when extracted text alone cannot establish visibility.
//! Coordinates are font-em units, not PDF page or character-advance coordinates.
use super::paint::Rect;
use pdf_extract::{Dictionary, Document, Object, content::Content};
use sha2::{Digest, Sha256};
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
    pub title: bool,
}
pub(super) enum Font {
    /// A simple, unmodified standard Helvetica. Code 32 has no ink.
    Helvetica,
    Cid {
        bytes: Vec<u8>,
        map: Option<Vec<u8>>,
        cache: BTreeMap<u16, Ink>,
        cff_gids: Option<BTreeMap<u16, u16>>,
    },
    Type3 {
        glyphs: Box<[GlyphPaint; 256]>,
    },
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
impl Font {
    pub fn from_resource(d: &Document, f: &Dictionary) -> Self {
        (|| {
            let subtype = obj(d, f, b"Subtype")?.as_name().ok()?;
            match subtype {
                b"Type1"
                    if obj(d, f, b"BaseFont")?.as_name().ok()? == b"Helvetica"
                        && !f.has(b"FontDescriptor")
                        && (!f.has(b"Encoding")
                            || matches!(
                                obj(d, f, b"Encoding")?.as_name().ok()?,
                                b"WinAnsiEncoding" | b"StandardEncoding"
                            )) =>
                {
                    Some(Self::Helvetica)
                }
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
                        let raw = face.raw_face();
                        if [b"COLR", b"SVG ", b"sbix", b"CBDT", b"EBDT", b"fvar"]
                            .iter()
                            .any(|tag| raw.table(Tag::from_bytes(tag)).is_some())
                        {
                            return None;
                        }
                        // ttf-parser gives raw charstring outlines. Only use the top matrix when
                        // no CID subfont adds its own transform.
                        let subfonts = read_fonts::ps::cff::CffFontRef::new_cff(
                            raw.table(Tag::from_bytes(b"CFF "))?,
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
                b"Type3" => type3(d, f).map(|glyphs| Self::Type3 { glyphs }),
                _ => None,
            }
        })()
        .unwrap_or(Self::Unknown)
    }
    pub fn glyphs(&mut self, bytes: &[u8]) -> Option<VecDeque<GlyphPaint>> {
        match self {
            Self::Helvetica => Some(
                bytes
                    .iter()
                    .map(|&b| GlyphPaint {
                        ink: if b == 32 { Ink::Blank } else { Ink::Bounds(Rect::new(-0.17, -0.23, 1.01, 0.94)) },
                        title: false,
                    })
                    .collect(),
            ),
            Self::Type3 { glyphs } => Some(bytes.iter().map(|&b| glyphs[b as usize]).collect()),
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
                            GlyphPaint { ink, title: false }
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    }
}

fn glyf_ink(face: &Face<'_>, gid: u16) -> Ink {
    if gid >= face.number_of_glyphs() {
        return Ink::Unknown;
    }
    let raw = face.raw_face();
    let table = |tag: &[u8; 4]| raw.table(Tag::from_bytes(tag));
    if [b"COLR", b"SVG ", b"sbix", b"CBDT", b"EBDT", b"gvar"].iter().any(|tag| table(tag).is_some()) {
        return Ink::Unknown;
    }
    let extent = (|| {
        let loca = table(b"loca")?;
        let head = table(b"head")?;
        let off = |i: usize| match head.get(50..52)? {
            [0, 0] => Some(2 * u16::from_be_bytes(loca.get(2 * i..2 * i + 2)?.try_into().ok()?) as usize),
            [0, 1] => Some(u32::from_be_bytes(loca.get(4 * i..4 * i + 4)?.try_into().ok()?) as usize),
            _ => None,
        };
        let (a, b) = (off(gid as usize)?, off(1 + gid as usize)?);
        let glyph = table(b"glyf")?.get(a..b)?;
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
    // The supported March 2026 form prints its fixed Korean title and option
    // labels with a small static Type 3 font. Recognize those exact outlines
    // and their Unicode map, not a font name or a claimed glyph bounding box.
    let mut hash = Sha256::new();
    for bytes in programs.values() {
        hash.update(u32::try_from(bytes.len()).ok()?.to_be_bytes());
        hash.update(bytes);
    }
    let ordinary = programs.keys().copied().eq(0..28)
        && matrix.iter().zip([0.001, 0., 0., 0.001, 0., 0.]).all(|(a, b)| (a - b).abs() < 1e-9)
        && hash.finalize().as_slice()
            == [
                0xed, 0xc3, 0x4e, 0x83, 0x2, 0xce, 0x28, 0xc2, 0xc, 0xaa, 0xb1, 0x4a, 0x98, 0x19, 0x43, 0xe3, 0x6,
                0xc5, 0x66, 0x50, 0x3b, 0xbe, 0xfa, 0x78, 0xbf, 0x48, 0xe2, 0x97, 0xb1, 0x53, 0x35, 0x5,
            ]
        && obj(d, f, b"ToUnicode")
            .and_then(|v| v.as_stream().ok())
            .and_then(|s| s.get_plain_content().ok())
            .is_some_and(|b| {
                Sha256::digest(b).as_slice()
                    == [
                        0x3, 0xfd, 0xe7, 0x5e, 0xd0, 0xb1, 0xa, 0xbd, 0x77, 0xfe, 0xc9, 0xd2, 0xc1, 0xd0, 0x82, 0xeb,
                        0xb3, 0x2f, 0x51, 0xad, 0x57, 0x1, 0xfc, 0xa7, 0xde, 0xce, 0xd4, 0x70, 0xf0, 0xef, 0x88, 0x6f,
                    ]
            });
    let mut out = Box::new([GlyphPaint::default(); 256]);
    for (code, bytes) in programs {
        out[code] = GlyphPaint {
            ink: if ordinary {
                // Across the verified master programs the path control points are in
                // [28,-100,951,789]. Their own line width is 20, so for inherited
                // miter <= 10 the conservative stroked hull adds 100 font units.
                if code == 5 { Ink::Blank } else { Ink::Bounds(Rect::new(-0.073, -0.201, 1.052, 0.890)) }
            } else {
                filled_ink(&bytes, matrix).unwrap_or(Ink::Unknown)
            },
            title: ordinary,
        };
    }
    Some(out)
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
    fn local_vector_bounds_come_from_the_path_and_the_font_matrix() {
        // An isolated vector icon, in font space. No PDF form or overlaid data.
        let mat = [0.001, 0., 0., 0.001, 0.5, 1.];
        let Ink::Bounds(r) = filled_ink(b"10 20 30 40 re f", mat).unwrap() else { panic!("painted rectangle") };
        assert!((r.x - 0.51).abs() < 1e-6 && (r.b - 1.06).abs() < 1e-6);
        assert!(matches!(filled_ink(b"10 20 m n", mat), Some(Ink::Blank)));
        assert!(filled_ink(b"/Icon Do", mat).is_none());
    }
}
