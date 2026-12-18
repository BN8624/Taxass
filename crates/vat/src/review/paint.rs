//! pdf-extract reports text even when it is not painted and does not report all path
//! painting operators. Read the graphics stream alongside its glyph callbacks. It records
//! local obstructions so unrelated cells can still be compared.
use pdf_extract::{
    Dictionary, Document, Object, ObjectId, Stream,
    content::{Content, Operation},
};
use std::collections::VecDeque;
const BAD: &str = "표시 상태를 확인할 수 없는 PDF입니다. 일반 인쇄 PDF를 선택하세요.";
#[derive(Clone, Copy, Debug)]
pub(super) struct Rect {
    pub x: f64,
    pub y: f64,
    pub r: f64,
    pub b: f64,
}
impl Rect {
    pub fn new(x: f64, y: f64, r: f64, b: f64) -> Self {
        Self { x: x.min(r), y: y.min(b), r: x.max(r), b: y.max(b) }
    }
    fn of(points: &[(f64, f64)]) -> Option<Self> {
        let &(x, y) = points.first()?;
        let mut s = Self::new(x, y, x, y);
        for &(v, w) in points {
            s.x = s.x.min(v);
            s.r = s.r.max(v);
            s.y = s.y.min(w);
            s.b = s.b.max(w);
        }
        Some(s)
    }
    fn intersect(self, v: Self) -> Self {
        Self { x: self.x.max(v.x), y: self.y.max(v.y), r: self.r.min(v.r), b: self.b.min(v.b) }
    }
    pub fn touches(self, v: Self) -> bool {
        self.r >= v.x && self.x <= v.r && self.b >= v.y && self.y <= v.b
    }
    pub fn flip(self, h: f64) -> Self {
        Self { x: self.x, r: self.r, y: h - self.b, b: h - self.y }
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Word {
    pub dark: bool,
    pub clip: Rect,
    pub group: usize,
}
#[derive(Default)]
pub(super) struct Paint {
    pub words: VecDeque<Word>,
    pub shapes: Vec<Rect>,
    pub rules: Vec<Rect>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Color {
    Gray,
    Rgb,
    Cmyk,
    Unknown,
}

impl Color {
    fn named(name: &[u8]) -> Self {
        match name {
            b"DeviceGray" => Self::Gray,
            b"DeviceRGB" => Self::Rgb,
            b"DeviceCMYK" => Self::Cmyk,
            _ => Self::Unknown,
        }
    }
    fn dark(self, n: impl Fn(usize) -> Result<f64, String>, stroke: bool) -> Result<bool, String> {
        Ok(match self {
            Self::Gray => n(0)? <= if stroke { 0.65 } else { 0.35 },
            Self::Rgb => n(0)?.max(n(1)?).max(n(2)?) <= 0.45,
            Self::Cmyk => n(3)? >= 0.65,
            Self::Unknown => false,
        })
    }
}

fn resource<'a>(d: &'a Document, id: ObjectId, kind: &[u8], name: &[u8]) -> Option<&'a Object> {
    let (direct, indirect) = d.get_page_resources(id).ok()?;
    direct
        .into_iter()
        .chain(indirect.into_iter().filter_map(|id| d.get_dictionary(id).ok()))
        .find_map(|r| r.get_deref(kind, d).ok()?.as_dict().ok()?.get_deref(name, d).ok())
}

fn box_from(d: &Document, dict: &Dictionary, key: &[u8], s: &State) -> Option<Rect> {
    let [x0, y0, x1, y1] = dict.get_deref(key, d).ok()?.as_array().ok()?.as_slice() else { return None };
    let num = |o: &Object| d.dereference(o).ok()?.1.as_float().ok().map(f64::from).filter(|n| n.is_finite());
    let (x0, y0, x1, y1) = (num(x0)?, num(y0)?, num(x1)?, num(y1)?);
    Rect::of(&[s.pt(x0, y0), s.pt(x0, y1), s.pt(x1, y0), s.pt(x1, y1)])
}

#[derive(Clone)]
struct State {
    m: [f64; 6],
    clip: Rect,
    dark: bool,
    stroke: bool,
    fill_color: Color,
    stroke_color: Color,
    fill_opaque: bool,
    stroke_opaque: bool,
    no_mask: bool,
    normal_blend: bool,
    supported_gs: bool,
    mode: i64,
    native_font: bool,
}
impl State {
    fn pt(&self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.m;
        (a * x + c * y + e, b * x + d * y + f)
    }
    fn concat(&mut self, v: [f64; 6]) {
        let [a, b, c, d, _, _] = self.m;
        let (tx, ty) = self.pt(v[4], v[5]);
        self.m = [a * v[0] + c * v[1], b * v[0] + d * v[1], a * v[2] + c * v[3], b * v[2] + d * v[3], tx, ty];
    }
    fn opaque(&self) -> bool {
        self.fill_opaque && self.stroke_opaque && self.no_mask && self.normal_blend && self.supported_gs
    }
    fn apply_ext_gstate(&mut self, d: &Document, dict: &Dictionary) {
        for (key, member) in dict.iter() {
            let value = d.dereference(member).ok().map(|(_, o)| o);
            let num_one = value.and_then(|o| o.as_float().ok()) == Some(1.);
            let name = value.and_then(|o| o.as_name().ok());
            match key.as_slice() {
                b"CA" => self.stroke_opaque = num_one,
                b"ca" => self.fill_opaque = num_one,
                b"SMask" => self.no_mask = name == Some(b"None"),
                b"BM" => self.normal_blend = matches!(name, Some(b"Normal" | b"Compatible")),
                // These parameters do not change whether basic dark glyphs are visible.
                b"Type" | b"LW" | b"LC" | b"LJ" | b"ML" | b"D" | b"RI" | b"FL" | b"SM" => {}
                // Rendering effects (including a font replacement) which this reader cannot prove.
                _ => self.supported_gs = false,
            }
        }
    }
}
impl Paint {
    pub fn scan_for_extraction(d: &mut Document, id: ObjectId) -> Result<Self, String> {
        let content = d.get_page_content(id).map_err(|_| BAD)?;
        let decoded = Content::decode(&content).map_err(|_| BAD)?;
        let paint = Self::scan(d, id, &decoded)?;
        let mut ops = Vec::with_capacity(decoded.operations.len());
        for mut op in decoded.operations {
            match op.operator.as_str() {
                // pdf-extract descends into XObjects (including images) and may panic on
                // unfamiliar colors or optional content; their paint is accounted for above.
                "Do" | "sh" | "gs" | "cs" | "CS" | "sc" | "scn" | "SC" | "SCN" | "BDC" | "BMC" | "EMC" | "DP" => {}
                "'" | "\"" => {
                    if op.operator == "\"" {
                        ops.push(Operation::new("Tw", vec![op.operands.remove(0)]));
                        ops.push(Operation::new("Tc", vec![op.operands.remove(0)]));
                    }
                    ops.push(Operation::new("T*", Vec::new()));
                    op.operator = "Tj".into();
                    ops.push(op);
                }
                _ => ops.push(op),
            }
        }
        // Install a new in-memory stream for this page, not a mutation of a shared
        // Contents object (other pages still need to be checked for a second form).
        let data = Content { operations: ops }.encode().map_err(|_| BAD)?;
        let stream = d.add_object(Stream::new(Dictionary::new(), data));
        d.get_object_mut(id).and_then(Object::as_dict_mut).map_err(|_| BAD)?.set("Contents", stream);
        Ok(paint)
    }

    fn scan(d: &Document, id: ObjectId, decoded: &Content<Vec<Operation>>) -> Result<Self, String> {
        let fonts = d.get_page_fonts(id).map_err(|_| BAD)?;
        let mut o = Self::default();
        let mut stack = Vec::new();
        let mut s = State {
            m: [1., 0., 0., 1., 0., 0.],
            clip: Rect::new(-1e7, -1e7, 1e7, 1e7),
            dark: true,
            stroke: true,
            fill_color: Color::Gray,
            stroke_color: Color::Gray,
            fill_opaque: true,
            stroke_opaque: true,
            no_mask: true,
            normal_blend: true,
            supported_gs: true,
            mode: 0,
            native_font: false,
        };
        let mut pts: Vec<(f64, f64)> = Vec::new();
        let mut paths: Vec<(Rect, bool)> = Vec::new();
        let mut curved = false;
        let mut group = 0;
        let finish = |pts: &mut Vec<(f64, f64)>, paths: &mut Vec<(Rect, bool)>, curved: &mut bool| {
            if let Some(r) = Rect::of(pts) {
                let corners = pts.iter().all(|&(x, y)| (x == r.x || x == r.r) && (y == r.y || y == r.b));
                let axis = pts.windows(2).all(|p| p[0].0 == p[1].0 || p[0].1 == p[1].1);
                let rectangle = !*curved
                    && corners
                    && axis
                    && pts.len() >= 4
                    && [(r.x, r.y), (r.r, r.y), (r.r, r.b), (r.x, r.b)].iter().all(|p| pts.contains(p));
                paths.push((r, rectangle));
            }
            pts.clear();
            *curved = false;
        };
        let mut pending_clip = false;
        for op in &decoded.operations {
            let v = &op.operands;
            let n = |i: usize| -> Result<f64, String> {
                let x = match v.get(i) {
                    Some(Object::Integer(x)) => *x as f64,
                    Some(Object::Real(x)) => f64::from(*x),
                    _ => return Err(BAD.into()),
                };
                if !x.is_finite() {
                    return Err(BAD.into());
                }
                Ok(x)
            };
            let code = op.operator.as_str();
            match code {
                "q" => stack.push(s.clone()),
                "Q" => s = stack.pop().ok_or(BAD)?,
                "cm" => s.concat([n(0)?, n(1)?, n(2)?, n(3)?, n(4)?, n(5)?]),
                "g" | "rg" | "k" => {
                    s.fill_color = match code {
                        "rg" => Color::Rgb,
                        "k" => Color::Cmyk,
                        _ => Color::Gray,
                    };
                    s.dark = s.fill_color.dark(n, false)?;
                }
                "G" | "RG" | "K" => {
                    s.stroke_color = match code {
                        "RG" => Color::Rgb,
                        "K" => Color::Cmyk,
                        _ => Color::Gray,
                    };
                    s.stroke = s.stroke_color.dark(n, true)?;
                }
                "cs" | "CS" => {
                    let name = v.first().and_then(|o| o.as_name().ok()).ok_or(BAD)?;
                    let color = resource(d, id, b"ColorSpace", name)
                        .and_then(|o| o.as_name().ok())
                        .map_or_else(|| Color::named(name), Color::named);
                    // PDF resets to black for the device color spaces.
                    if code == "cs" {
                        s.fill_color = color;
                        s.dark = color != Color::Unknown;
                    } else {
                        s.stroke_color = color;
                        s.stroke = color != Color::Unknown;
                    }
                }
                "sc" | "scn" => s.dark = s.fill_color.dark(n, false)?,
                "SC" | "SCN" => s.stroke = s.stroke_color.dark(n, true)?,
                "gs" => {
                    let name = v.first().and_then(|o| o.as_name().ok()).ok_or(BAD)?;
                    if let Some(dict) = resource(d, id, b"ExtGState", name).and_then(|o| o.as_dict().ok()) {
                        s.apply_ext_gstate(d, dict);
                    } else {
                        s.supported_gs = false;
                    }
                }
                "Do" | "sh" => {
                    let name = v.first().and_then(|o| o.as_name().ok()).ok_or(BAD)?;
                    let bounds = if code == "Do" {
                        resource(d, id, b"XObject", name).and_then(|o| o.as_stream().ok()).and_then(|obj| {
                            match obj.dict.get_deref(b"Subtype", d).ok()?.as_name().ok()? {
                                b"Image" => Rect::of(&[s.pt(0., 0.), s.pt(0., 1.), s.pt(1., 0.), s.pt(1., 1.)]),
                                b"Form" => {
                                    let mut form = s.clone();
                                    if obj.dict.has(b"Matrix") {
                                        let vals = obj.dict.get_deref(b"Matrix", d).ok()?.as_array().ok()?;
                                        let matrix: Vec<_> = vals
                                            .iter()
                                            .map(|o| o.as_float().ok().map(f64::from).filter(|n| n.is_finite()))
                                            .collect::<Option<_>>()?;
                                        form.concat(matrix.try_into().ok()?);
                                    }
                                    box_from(d, &obj.dict, b"BBox", &form)
                                }
                                _ => None,
                            }
                        })
                    } else {
                        resource(d, id, b"Shading", name)
                            .and_then(|o| o.as_dict().ok().or_else(|| o.as_stream().ok().map(|st| &st.dict)))
                            .and_then(|dict| box_from(d, dict, b"BBox", &s))
                    };
                    // With no provable bounds, PDF allows shading to fill the whole
                    // current clipping region. Never take absent bbox as no paint.
                    let r = bounds.unwrap_or(s.clip).intersect(s.clip);
                    if r.x < r.r && r.y < r.b {
                        o.shapes.push(r);
                    }
                }
                "Tr" => {
                    s.mode = v.first().and_then(|o| o.as_i64().ok()).ok_or(BAD)?;
                    if !(0..=3).contains(&s.mode) {
                        return Err(BAD.into());
                    }
                }
                "Tf" => {
                    let name = v.first().and_then(|o| o.as_name().ok()).ok_or(BAD)?;
                    s.native_font = fonts
                        .get(name)
                        .and_then(|f| f.get(b"Subtype").ok())
                        .and_then(|v| v.as_name().ok())
                        .is_some_and(|v| v != b"Type3");
                }
                "BT" => group += 1,
                "TJ" | "Tj" | "'" | "\"" => {
                    let count = if code == "TJ" {
                        v.first()
                            .and_then(|o| o.as_array().ok())
                            .ok_or(BAD)?
                            .iter()
                            .filter(|x| matches!(x, Object::String(..)))
                            .count()
                    } else {
                        let index = if code == "\"" {
                            n(0)?;
                            n(1)?;
                            2
                        } else {
                            0
                        };
                        if v.len() != index + 1 || !matches!(v[index], Object::String(..)) {
                            return Err(BAD.into());
                        }
                        1
                    };
                    let fill = s.dark;
                    let stroke = s.stroke;
                    let dark = s.native_font
                        && s.opaque()
                        && match s.mode {
                            0 => fill,
                            1 => stroke,
                            2 => fill && stroke,
                            _ => false,
                        };
                    if o.words.len() + count > 180_000 {
                        return Err(BAD.into());
                    }
                    o.words.extend(std::iter::repeat_n(Word { dark, clip: s.clip, group }, count));
                }
                "m" => {
                    finish(&mut pts, &mut paths, &mut curved);
                    pts.push(s.pt(n(0)?, n(1)?));
                }
                "l" => pts.push(s.pt(n(0)?, n(1)?)),
                "c" | "v" | "y" => {
                    curved = true;
                    for i in (0..v.len()).step_by(2) {
                        pts.push(s.pt(n(i)?, n(i + 1)?));
                    }
                }
                "re" => {
                    finish(&mut pts, &mut paths, &mut curved);
                    let (x, y, w, h) = (n(0)?, n(1)?, n(2)?, n(3)?);
                    for (a, b) in [(x, y), (x + w, y), (x + w, y + h), (x, y + h)] {
                        pts.push(s.pt(a, b));
                    }
                }
                "h" => {}
                "W" | "W*" => pending_clip = true,
                "n" | "s" | "S" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                    finish(&mut pts, &mut paths, &mut curved);
                    if code != "n" {
                        for &(r, _) in &paths {
                            // Only unfilled, dark, axis-aligned lines can serve as printed cell edges.
                            if matches!(code, "S" | "s")
                                && s.stroke
                                && s.opaque()
                                && ((r.r - r.x).abs() < 0.03 || (r.b - r.y).abs() < 0.03)
                            {
                                o.rules.push(r.intersect(s.clip));
                            }
                            o.shapes.push(r.intersect(s.clip));
                        }
                    }
                    if pending_clip {
                        let [(r, true)] = paths.as_slice() else {
                            return Err("사각형이 아닌 PDF 클리핑은 지원하지 않습니다.".into());
                        };
                        s.clip = s.clip.intersect(*r);
                        pending_clip = false;
                    }
                    paths.clear();
                }
                "ET" | "Tm" | "Tc" | "Tw" | "TL" | "Tz" | "Ts" | "TD" | "Td" | "T*" | "w" | "J" | "j" | "M" | "d"
                | "i" | "ri" | "MP" | "BDC" | "BMC" | "EMC" | "DP" => {}
                // An unclassified command may change positioning or paint an unknown area.
                // Never trust a text-only interpretation in that case.
                _ => return Err(format!("{BAD} (지원하지 않는 그리기 명령: {code})")),
            }
        }
        if !stack.is_empty() {
            return Err(BAD.into());
        }
        Ok(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdf_extract::dictionary;

    fn synthetic(content: &[u8]) -> (Document, ObjectId) {
        let mut d = Document::load_mem(include_bytes!("../../tests/review-fixtures/return.pdf")).unwrap();
        let id = d.get_pages()[&1];
        let p = d.get_dictionary(id).unwrap();
        let mut res = p.get_deref(b"Resources", &d).unwrap().as_dict().unwrap().clone();
        let font = d.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let form = d.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 10.into(), 5.into()],
                "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 2.into(), 3.into()]
            },
            b"not processed".to_vec(),
        ));
        res.set("Font", dictionary! { "T" => font });
        res.set("XObject", dictionary! { "F" => form });
        res.set(
            "ExtGState",
            dictionary! {
                "OK" => dictionary! { "CA" => 1, "ca" => 1, "SMask" => "None" },
                "Fade" => dictionary! { "ca" => Object::Real(0.25) },
                "Mask" => dictionary! { "SMask" => dictionary! { "S" => "Luminosity" } }
            },
        );
        res.set(
            "Shading",
            dictionary! { "S" => dictionary! { "BBox" => vec![30.into(), 10.into(), 40.into(), 20.into()] } },
        );
        let stream = d.add_object(Stream::new(Dictionary::new(), content.to_vec()));
        let page = d.get_object_mut(id).unwrap().as_dict_mut().unwrap();
        page.set("Resources", res);
        page.set("Contents", stream);
        (d, id)
    }

    #[test]
    fn text_color_opacity_and_quote_aliases_keep_original_word_order() {
        let (mut d, id) = synthetic(
            br#"BT /T 10 Tf 12 TL
            /Artifact BMC /Aside <<>> DP (one) Tj EMC
            /DeviceRGB cs 0 0 0 sc (two) '
            /DeviceGray cs 1 sc (three) Tj
            /DeviceCMYK cs 0 0 0 1 scn 0 0 (four) "
            q /Pattern cs /P scn (five) Tj Q
            q /Fade gs (six) Tj /OK gs (seven) Tj Q
            q /Mask gs (eight) Tj Q (nine) Tj ET"#,
        );
        let p = Paint::scan_for_extraction(&mut d, id).unwrap();
        assert_eq!(
            p.words.iter().map(|w| w.dark).collect::<Vec<_>>(),
            [true, true, false, true, false, false, true, false, true]
        );
        let normalized = Content::decode(&d.get_page_content(id).unwrap()).unwrap();
        let ops: Vec<_> = normalized.operations.iter().map(|o| o.operator.as_str()).collect();
        assert_eq!(ops.iter().filter(|code| **code == "Tj").count(), 9);
        assert_eq!(ops.iter().filter(|code| **code == "T*").count(), 2);
        assert!(ops.windows(4).any(|w| w == ["Tw", "Tc", "T*", "Tj"]));
        let mut page = super::super::glyph::Page { paint: Some(p), ..Default::default() };
        pdf_extract::output_doc_page(&d, &mut page, 1).unwrap();
        let visible: String = page.chars.iter().filter(|g| g.readable).map(|g| g.text.as_str()).collect();
        assert_eq!(visible, "onetwofoursevennine");
    }

    #[test]
    fn form_and_shading_use_transformed_clipped_local_bounds() {
        let (mut d, id) = synthetic(b"q 2 0 0 2 100 200 cm /F Do Q q 0 0 35 30 re W n /S sh Q");
        let p = Paint::scan_for_extraction(&mut d, id).unwrap();
        assert_eq!(p.shapes.len(), 2);
        assert!(p.shapes[0].touches(Rect::new(104., 206., 124., 216.)));
        assert!(!p.shapes[0].touches(Rect::new(102., 204., 103., 205.)));
        assert!(p.shapes[1].touches(Rect::new(30., 10., 35., 20.)));
        assert!(!p.shapes[1].touches(Rect::new(36., 12., 40., 20.)));
        let normalized = Content::decode(&d.get_page_content(id).unwrap()).unwrap();
        assert!(normalized.operations.iter().all(|o| !matches!(o.operator.as_str(), "Do" | "sh")));
    }
}
