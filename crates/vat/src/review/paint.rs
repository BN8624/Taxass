//! pdf-extract reports text even when it is not painted and does not report all path
//! painting operators. Read the graphics stream alongside its glyph callbacks. Unsupported
//! first-page painting fails closed instead of guessing what the user sees.
use pdf_extract::{Document, Object, ObjectId, content::Content};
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
#[derive(Clone)]
struct State {
    m: [f64; 6],
    clip: Rect,
    dark: bool,
    stroke: bool,
    mode: i64,
    native_font: bool,
}
impl State {
    fn pt(&self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.m;
        (a * x + c * y + e, b * x + d * y + f)
    }
}
impl Paint {
    pub fn scan(d: &Document, id: ObjectId) -> Result<Self, String> {
        let content = d.get_page_content(id).map_err(|_| BAD)?;
        let decoded = Content::decode(&content).map_err(|_| BAD)?;
        let fonts = d.get_page_fonts(id).map_err(|_| BAD)?;
        let mut o = Self::default();
        let mut stack = Vec::new();
        let mut s = State {
            m: [1., 0., 0., 1., 0., 0.],
            clip: Rect::new(-1e7, -1e7, 1e7, 1e7),
            dark: true,
            stroke: true,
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
                "cm" => {
                    let [a, b, c, e, _, _] = s.m;
                    let (tx, ty) = s.pt(n(4)?, n(5)?);
                    s.m = [
                        a * n(0)? + c * n(1)?,
                        b * n(0)? + e * n(1)?,
                        a * n(2)? + c * n(3)?,
                        b * n(2)? + e * n(3)?,
                        tx,
                        ty,
                    ];
                }
                "g" => s.dark = n(0)? <= 0.35,
                "G" => s.stroke = n(0)? <= 0.65,
                "rg" | "RG" => {
                    let dark = n(0)?.max(n(1)?).max(n(2)?) <= 0.45;
                    if code == "rg" { s.dark = dark } else { s.stroke = dark }
                }
                "k" | "K" => {
                    let dark = n(3)? >= 0.65;
                    if code == "k" { s.dark = dark } else { s.stroke = dark }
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
                "TJ" | "Tj" => {
                    let count = if code == "TJ" {
                        v.first()
                            .and_then(|o| o.as_array().ok())
                            .ok_or(BAD)?
                            .iter()
                            .filter(|x| matches!(x, Object::String(..)))
                            .count()
                    } else {
                        1
                    };
                    let dark = s.native_font
                        && match s.mode {
                            0 => s.dark,
                            1 => s.stroke,
                            2 => s.dark && s.stroke,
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
                | "i" | "ri" | "MP" => {}
                // Cannot prove visibility behind images, soft masks, overprint, optional layers,
                // nested forms or unsupported painting. Never trust a text-only interpretation.
                _ => return Err(format!("{BAD} (지원하지 않는 그리기 명령: {code})")),
            }
        }
        if !stack.is_empty() {
            return Err(BAD.into());
        }
        Ok(o)
    }
}
