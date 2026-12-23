use super::font_ink::Ink;
use super::paint::{FLATTEN, Paint, Rect, Word};
use pdf_extract::{MediaBox, OutputDev, OutputError, Transform};

// A character's baseline is more reliable than extraction order: forms commonly paint
// labels first and overlay entered values in an entirely separate PDF text stream.
#[derive(Clone, Debug)]
pub(super) struct Glyph {
    pub x: f64,
    pub y: f64,
    pub end: f64,
    pub text: String,
    pub readable: bool,
    pub group: usize,
    pub em: f64,
}

#[derive(Default)]
pub(super) struct Page {
    pub chars: Vec<Glyph>,
    pub paint: Option<Paint>,
    pub active: Option<Word>,
    pub height: f64,
    pub(super) title_candidates: Vec<usize>,
    pub strokes: Vec<(usize, Rect)>,
}
impl Page {
    pub fn bounds(&self, x: f64, y: f64) -> Option<Rect> {
        let p = self.paint.as_ref()?;
        let h: Vec<_> = p.rules.iter().filter(|s| s.b - s.y < 0.05 && s.x < x && x < s.r && s.r - s.x > 40.).collect();
        let top = h.iter().filter(|s| s.y < y).max_by(|a, b| a.y.total_cmp(&b.y))?;
        let bottom = h.iter().filter(|s| s.y > y).min_by(|a, b| a.y.total_cmp(&b.y))?;
        let mut left = top.x.max(bottom.x);
        let mut right = top.r.min(bottom.r);
        for s in &p.rules {
            if s.r - s.x < 0.05 && s.y <= y && y <= s.b && s.b - s.y > 6. {
                if s.x < x {
                    left = left.max(s.x);
                } else {
                    right = right.min(s.x);
                }
            }
        }
        if right - left < 12. || bottom.y - top.y > 32. {
            return None;
        }
        Some(Rect::new(left, top.y, right, bottom.y))
    }
    /// Paint in `rect` that cannot be read as text. Outlines of readable bold glyphs do not count.
    pub fn hidden_at(&self, rect: Rect) -> bool {
        self.paint.as_ref().is_some_and(|p| p.layers.iter().any(|r| r.touches(rect)))
            || self.strokes.iter().any(|(i, r)| !self.chars[*i].readable && r.touches(rect))
    }
    pub fn layer_at(&self, rect: Rect) -> bool {
        self.paint.as_ref().is_some_and(|p| p.layers.iter().any(|r| r.touches(rect)))
            || self.strokes.iter().any(|(i, r)| {
                let g = &self.chars[*i];
                r.touches(rect) && !(g.x >= rect.x && g.end <= rect.r && g.y >= rect.y && g.y <= rect.b)
            })
    }
    /// Some producers (WEHAGO) paint every character of the page as its own text object, so
    /// separate text objects are no evidence of separate amounts there.
    pub fn one_glyph_per_object(&self) -> bool {
        let mut groups: Vec<_> = self.chars.iter().map(|g| g.group).collect();
        groups.sort_unstable();
        groups.windows(2).all(|p| p[0] != p[1])
    }
    /// A printed column edge farther right on this row: the table continues past `x`.
    /// Such producers also draw borders cell by cell, too short for `bounds` in narrow columns.
    pub fn column_after(&self, x: f64, y: f64) -> bool {
        self.paint.as_ref().is_some_and(|p| {
            p.rules.iter().any(|s| s.r - s.x < 0.05 && s.b - s.y > 6. && s.x > x + 0.5 && s.y <= y && y <= s.b)
        })
    }
    /// Forget light cell backgrounds painted under the text. One painted after a glyph it touches stays a mark.
    pub fn drop_grounds(&mut self) {
        let Some(p) = &mut self.paint else { return };
        let mut under = vec![false; p.shapes.len()];
        for &(i, before) in &p.grounds {
            let r = p.shapes[i];
            under[i] = !self
                .chars
                .iter()
                .any(|g| g.group <= before && Rect::new(g.x, g.y - g.em, g.end, g.y + 0.25 * g.em).touches(r));
        }
        let mut under = under.into_iter();
        p.shapes.retain(|_| !under.next().unwrap_or(false));
        p.grounds.clear();
    }
    pub fn marked(&self, rect: Rect) -> bool {
        self.paint.as_ref().is_none_or(|p| p.shapes.iter().any(|s| s.touches(rect)))
    }
}
impl OutputDev for Page {
    fn begin_page(&mut self, _: u32, m: &MediaBox, _: Option<(f64, f64, f64, f64)>) -> Result<(), OutputError> {
        self.height = m.ury;
        if let Some(p) = &mut self.paint {
            for r in p.rules.iter_mut().chain(&mut p.shapes).chain(&mut p.layers) {
                *r = r.flip(self.height);
            }
        }
        Ok(())
    }
    fn end_page(&mut self) -> Result<(), OutputError> {
        // Normalize the static glyph positions to the printed period label, so
        // printing the entire form at another scale/translation remains valid.
        let origin = (!self.title_candidates.is_empty()).then(|| super::pdf::printed_period_origin(self)).flatten();
        for &i in &self.title_candidates {
            let g = &self.chars[i];
            let scale = g.em / 15.96;
            if !origin
                .is_some_and(|(x, y)| printed_title(&g.text, (g.x - x) / scale + 59.4, (g.y - y) / scale + 152.76))
                && let Some(p) = &mut self.paint
            {
                p.layers.push(Rect::new(g.x - 0.1 * g.em, g.y - 1.1 * g.em, g.x + 1.1 * g.em, g.y + 0.3 * g.em));
            }
        }
        if self.paint.as_ref().is_some_and(|p| !p.words.is_empty()) {
            return Err(std::io::Error::other("PDF 문자 순서 불일치").into());
        }
        Ok(())
    }
    fn begin_word(&mut self) -> Result<(), OutputError> {
        if let Some(p) = &mut self.paint {
            self.active = Some(p.words.pop_front().ok_or_else(|| std::io::Error::other("PDF 표시 순서 오류"))?);
        }
        Ok(())
    }
    fn end_word(&mut self) -> Result<(), OutputError> {
        if self.active.as_ref().and_then(|w| w.glyphs.as_ref()).is_some_and(|g| !g.is_empty()) {
            return Err(std::io::Error::other(FLATTEN).into());
        }
        Ok(())
    }
    fn end_line(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
    fn output_character(&mut self, trm: &Transform, w: f64, _: f64, size: f64, c: &str) -> Result<(), OutputError> {
        if ![trm.m31, trm.m32, trm.m11, w, size, self.height].into_iter().all(f64::is_finite) {
            return Err(std::io::Error::other("문자 위치 오류").into());
        }
        if self.chars.len() + self.paint.as_ref().map_or(0, |p| p.layers.len()) >= 150_000 {
            return Err(std::io::Error::other("문자 수 제한").into());
        }
        let em = (size * trm.m22).abs();
        let end = trm.m31 + w * (size * trm.m11).abs();
        let whitespace = !c.is_empty() && c.trim().is_empty();
        if let Some(word) = &mut self.active {
            let evidence = match &mut word.glyphs {
                Some(g) => g.pop_front().ok_or_else(|| std::io::Error::other(FLATTEN))?,
                None => Default::default(),
            };
            // An extracted token is not a visible amount when the underlying glyph
            // is empty or its ink cannot be bounded. Preserve the claimed position:
            // dropping the token alone would make a non-verifiable cell look empty.
            let money_token = c.chars().any(|ch| ch.is_ascii_digit()) || matches!(c, "," | "-" | "−" | "△" | "(" | ")");
            // Standard-font bytes identify digits and monetary punctuation independently
            // of both Unicode extraction and ink bounds. Never use bounds to override a conflict.
            let unverified_amount = match evidence.standard_code {
                Some(code) => {
                    let money_code = code.is_ascii_digit() || b",()-".contains(&code);
                    (money_token || money_code) && !(money_code && c.as_bytes() == [code])
                }
                None => money_token && matches!(evidence.ink, Ink::Unknown),
            };
            if unverified_amount || (!c.is_empty() && !whitespace && matches!(evidence.ink, Ink::Blank)) {
                if !(trm.m11 > 0.
                    && trm.m22 > 0.
                    && trm.m12 == 0.
                    && trm.m21 == 0.
                    && em > 0.
                    && em.is_finite()
                    && end.is_finite()
                    && end > trm.m31)
                {
                    return Err(std::io::Error::other(FLATTEN).into());
                }
                let p = self.paint.as_mut().ok_or_else(|| std::io::Error::other(FLATTEN))?;
                match evidence.ink {
                    Ink::Unknown if !word.clip_known => return Err(std::io::Error::other(FLATTEN).into()),
                    Ink::Unknown => p.layers.push(word.clip.flip(self.height)),
                    Ink::Bounds(r) => {
                        let sx = size * trm.m11;
                        let sy = size * trm.m22;
                        let x = trm.m31 + sx * r.x;
                        let y = trm.m32 + sy * r.y;
                        let right = trm.m31 + sx * r.r;
                        let top = trm.m32 + sy * r.b;
                        if ![x, y, right, top, word.stroke_pad].into_iter().all(f64::is_finite) {
                            return Err(std::io::Error::other(FLATTEN).into());
                        }
                        p.layers.push(Rect::new(x, y, right, top).padded(word.stroke_pad).flip(self.height));
                    }
                    Ink::Blank => {}
                }
                p.layers.push(Rect::new(trm.m31, trm.m32 - 0.25 * em, end, trm.m32 + em).flip(self.height));
                return Ok(());
            }
            let approved = evidence.title.is_some_and(|letter| c.chars().eq([letter]))
                && word.plain_fill
                && (!word.clip_known
                    || match evidence.ink {
                        Ink::Blank => true,
                        Ink::Bounds(r) => {
                            trm.m31 + r.x * em >= word.clip.x
                                && trm.m31 + r.r * em <= word.clip.r
                                && trm.m32 + r.y * em >= word.clip.y
                                && trm.m32 + r.b * em <= word.clip.b
                        }
                        Ink::Unknown => false,
                    })
                && !word.conditional
                && trm.m11 > 0.
                && trm.m22 > 0.
                && em > 0.
                && (trm.m11 * size / em - 1.).abs() < 0.001
                && trm.m12.abs() < 0.0001
                && trm.m21.abs() < 0.0001;
            if approved && !whitespace && !c.is_empty() {
                self.title_candidates.push(self.chars.len());
            }
            if word.conditional || word.stroke_pad > 0. || (word.type3 && !approved) || whitespace || c.is_empty() {
                let clip = word.clip;
                let ink = if evidence.title.is_some() && !word.plain_fill { Ink::Unknown } else { evidence.ink };
                let extent = match ink {
                    Ink::Blank if whitespace => return Ok(()),
                    Ink::Blank if c.is_empty() => Rect::new(trm.m31, trm.m32, end, trm.m32 + em),
                    Ink::Blank => return Err(std::io::Error::other(FLATTEN).into()),
                    Ink::Bounds(r) => {
                        let pt = |x: f64, y: f64| {
                            (trm.m31 + size * (trm.m11 * x + trm.m21 * y), trm.m32 + size * (trm.m12 * x + trm.m22 * y))
                        };
                        let points = [pt(r.x, r.y), pt(r.x, r.b), pt(r.r, r.y), pt(r.r, r.b)];
                        if !points.iter().all(|(x, y)| x.is_finite() && y.is_finite()) {
                            return Err(std::io::Error::other(FLATTEN).into());
                        }
                        Rect::of(&points).unwrap().padded(word.stroke_pad).intersect(clip)
                    }
                    Ink::Unknown if word.clip_known => clip,
                    Ink::Unknown => return Err(std::io::Error::other(FLATTEN).into()),
                };
                if !matches!(ink, Ink::Unknown)
                    && ((c.is_empty() && !word.type3 && !word.conditional)
                        || !whitespace
                            && !c.is_empty()
                            && word.dark
                            && !word.conditional
                            && !word.type3
                            && word.stroke_pad > 0.
                            && word.stroke_width <= 0.08 * em)
                {
                    self.strokes.push((self.chars.len(), extent.flip(self.height)));
                } else {
                    if extent.x <= extent.r
                        && extent.y <= extent.b
                        && let Some(p) = &mut self.paint
                    {
                        p.layers.push(extent.flip(self.height));
                    }
                    return Ok(());
                }
            }
        }
        if !whitespace {
            let readable = !c.is_empty()
                && self.active.as_ref().is_none_or(|w| {
                    let r = w.clip;
                    w.dark
                        && trm.m11 > 0.
                        && trm.m22 > 0.
                        && trm.m21.abs() < 0.001
                        && trm.m12.abs() < 0.001
                        && trm.m31 >= r.x - 0.2
                        && end <= r.r + 0.2
                        && trm.m32 >= r.y - 0.2
                        && trm.m32 + em * 0.68 <= r.b + 0.2
                });
            self.chars.push(Glyph {
                em,
                readable,
                group: self.active.as_ref().map_or(0, |w| w.group),
                x: trm.m31,
                end: trm.m31 + w * (size * trm.m11).abs(),
                y: self.height - trm.m32,
                text: if c.is_empty() { "�".into() } else { c.into() },
            });
        }
        Ok(())
    }
}

// Only the fixed title letters of the verified 2026.3.20 master form may be
// interpreted as static labels. Its font never supplies monetary or identity values.
fn printed_title(c: &str, x: f64, y: f64) -> bool {
    const TITLE: &[(&str, f64, f64)] = &[
        ("일", 74.40, 100.80),
        ("반", 89.64, 100.80),
        ("과", 105.00, 100.80),
        ("세", 120.24, 100.80),
        ("자", 135.48, 100.80),
        ("부", 158.04, 100.80),
        ("가", 173.40, 100.80),
        ("가", 188.64, 100.80),
        ("치", 203.88, 100.80),
        ("세", 219.24, 100.80),
        ("[", 246.84, 84.84),
        ("]", 261.00, 84.84),
        ("예", 267.24, 84.84),
        ("정", 284.04, 84.84),
        ("[", 308.88, 84.84),
        ("]", 323.04, 84.84),
        ("확", 329.28, 84.84),
        ("정", 346.08, 84.84),
        ("[", 246.84, 100.80),
        ("]", 261.00, 100.80),
        ("기", 267.24, 100.80),
        ("한", 284.04, 100.80),
        ("후", 300.84, 100.80),
        ("과", 317.64, 100.80),
        ("세", 334.44, 100.80),
        ("표", 351.24, 100.80),
        ("준", 368.04, 100.80),
        ("[", 246.84, 116.88),
        ("]", 261.00, 116.88),
        ("영", 267.24, 116.88),
        ("세", 284.04, 116.88),
        ("율", 300.84, 116.88),
        ("등", 325.68, 116.88),
        ("조", 350.40, 116.88),
        ("기", 367.20, 116.88),
        ("환", 384.00, 116.88),
        ("급", 400.80, 116.88),
        ("신", 420.96, 100.80),
        ("고", 437.76, 100.80),
        ("서", 454.56, 100.80),
    ];
    TITLE.iter().any(|&(letter, l, t)| c == letter && (x - l).abs() < 0.1 && (y - t).abs() < 0.1)
}

#[cfg(test)]
mod ink_tests {
    use super::*;
    use crate::review::font_ink::GlyphPaint;
    #[test]
    fn uncertain_ink_is_transformed_locally_or_requires_flattening() {
        let mut p = Page { height: 100., paint: Some(Paint::default()), ..Page::default() };
        let local = Ink::Bounds(Rect::new(1., 0., 2., 1.));
        let word = |ink| Word {
            dark: false,
            plain_fill: false,
            conditional: true,
            type3: false,
            stroke_width: 0.,
            stroke_pad: 2.,
            group: 1,
            clip: Rect::new(0., 0., 180., 100.),
            clip_known: false,
            glyphs: Some([GlyphPaint { ink, ..Default::default() }].into()),
        };
        let trm = Transform::row_major(1., 0., 0., 1., 5., 50.);
        p.active = Some(word(local));
        p.output_character(&trm, 0.3, 0., 10., "").unwrap();
        assert!(p.layer_at(Rect::new(24., 40., 26., 50.)));
        assert!(!p.layer_at(Rect::new(4., 39., 7., 52.)));
        p.active = Some(word(Ink::Unknown));
        assert!(p.output_character(&trm, 1., 0., 10., "x").is_err());
    }
}
