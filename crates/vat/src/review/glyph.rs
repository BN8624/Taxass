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
    pub fn layer_at(&self, rect: Rect) -> bool {
        self.paint.as_ref().is_some_and(|p| p.layers.iter().any(|r| r.touches(rect)))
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
        // pdf-extract emits an empty string for a CID without a Unicode mapping.
        // A shown but undecodable glyph must not turn an amount cell into a blank.
        if c.is_empty() || !c.trim().is_empty() {
            let em = (size * trm.m22).abs();
            let end = trm.m31 + w * (size * trm.m11).abs();
            if let Some(word) = self.active.filter(|w| w.conditional) {
                // A layer's content is neither trusted text nor a blank. Retain
                // its position even if the glyph itself could not be decoded.
                let y = self.height - trm.m32;
                if ![em, end, y, trm.m12, trm.m21].into_iter().all(f64::is_finite)
                    || em <= 0.
                    || end <= trm.m31
                    || trm.m11 <= 0.
                    || trm.m22 <= 0.
                    || trm.m21.abs() >= 0.001
                    || trm.m12.abs() >= 0.001
                {
                    return Err(std::io::Error::other(FLATTEN).into());
                }
                if let Some(p) = &mut self.paint {
                    p.layers.push(Rect::new(trm.m31, y - em, end, y + 0.25 * em).padded(word.stroke_pad));
                }
                return Ok(());
            }
            let readable = !c.is_empty()
                && self.active.is_none_or(|w| {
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
                group: self.active.map_or(0, |w| w.group),
                x: trm.m31,
                end: trm.m31 + w * (size * trm.m11).abs(),
                y: self.height - trm.m32,
                text: if c.is_empty() { "�".into() } else { c.into() },
            });
        }
        Ok(())
    }
}
