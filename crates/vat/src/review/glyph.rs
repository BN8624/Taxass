use pdf_extract::{MediaBox, OutputDev, OutputError, Transform};

// A character's baseline is more reliable than extraction order: forms commonly paint
// labels first and overlay entered values in an entirely separate PDF text stream.
#[derive(Clone, Debug)]
pub(super) struct Glyph {
    pub x: f64,
    pub y: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Default)]
pub(super) struct Page {
    pub chars: Vec<Glyph>,
    pub height: f64,
}
impl OutputDev for Page {
    fn begin_page(&mut self, _: u32, m: &MediaBox, _: Option<(f64, f64, f64, f64)>) -> Result<(), OutputError> {
        self.height = m.ury;
        Ok(())
    }
    fn end_page(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
    fn begin_word(&mut self) -> Result<(), OutputError> {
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
        if self.chars.len() >= 150_000 {
            return Err(std::io::Error::other("문자 수 제한").into());
        }
        if !c.trim().is_empty() {
            self.chars.push(Glyph {
                x: trm.m31,
                end: trm.m31 + w * (size * trm.m11).abs(),
                y: self.height - trm.m32,
                text: c.into(),
            });
        }
        Ok(())
    }
}
