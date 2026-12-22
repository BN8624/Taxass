//! 여러 화면이 함께 쓰는 조각: 금액·숫자 입력 칸, 흰 카드 묶음.

use eframe::egui::{
    self, Align2, TextEdit,
    text::{CCursor, CCursorRange},
};

/// 금액 칸이 받는 최대 자릿수(999조 원). 이보다 길면 정수로 읽을 수 없거나 합계가 넘칠 수 있다.
const MAX_DIGITS: usize = 15;

/// 숫자만 남기고(앞 15자리까지) 세 자리마다 쉼표를 넣는다. 빈 값은 빈 값으로 둔다.
pub fn format_amount(raw: &str) -> String {
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_start_matches('0');
    let digits = &digits[..digits.len().min(MAX_DIGITS)];
    if digits.is_empty() {
        return if raw.chars().any(|c| c == '0') { "0".into() } else { String::new() };
    }
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 쉼표를 뺀 정수 값. 비었거나 숫자가 아니면 0.
pub fn amount_value(text: &str) -> i64 {
    text.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)
}

/// 쉼표가 자동으로 붙는 오른쪽 정렬 금액 칸.
pub fn amount_edit(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
    let mut out = TextEdit::singleline(text).hint_text(hint).align(Align2::RIGHT_CENTER).desired_width(width).show(ui);
    let response = out.response.response;
    if response.changed() {
        let formatted = format_amount(text);
        if formatted != *text {
            *text = formatted;
            let end = CCursor::new(text.chars().count());
            out.state.cursor.set_char_range(Some(CCursorRange::one(end)));
            out.state.store(ui.ctx(), response.id);
        }
    }
    response
}

/// 숫자만 받는 짧은 칸(계정·유형 코드).
pub fn digits_edit(ui: &mut egui::Ui, text: &mut String, width: f32) -> egui::Response {
    let resp = ui.add(TextEdit::singleline(text).align(Align2::CENTER_CENTER).desired_width(width));
    if resp.changed() {
        text.retain(|c| c.is_ascii_digit());
    }
    resp
}

/// 흰 카드 묶음(제목 + 내용). 카드매출·제로페이 화면.
pub fn section<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(egui::Color32::WHITE)
        .stroke(egui::Stroke::new(1.0, crate::style::LINE))
        .corner_radius(14.0)
        .inner_margin(egui::Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(title).font(crate::style::bold(16.0)).color(crate::style::INK));
            ui.add_space(4.0);
            add(ui)
        })
        .inner
}

/// 한 줄 알림 띠. good이 None이면 아직 모르는 상태(회색). button이 있으면 오른쪽에 두고, 눌렸는지 돌려준다.
pub fn strip(ui: &mut egui::Ui, good: Option<bool>, text: &str, button: Option<&str>) -> bool {
    use crate::style;
    let (fill, line, ink) = match good {
        Some(true) => (style::OK_SOFT, style::OK_LINE, style::OK),
        Some(false) => (style::ERROR_SOFT, style::ERROR_LINE, style::ERROR),
        None => (style::PANEL, style::LINE, style::MUTED),
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, line))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(16, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let row = |ui: &mut egui::Ui| ui.add(egui::Label::new(egui::RichText::new(text).color(ink)).wrap());
            let Some(button) = button else {
                row(ui);
                return false;
            };
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 120.0).max(120.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(width, ui.spacing().interact_size.y),
                    egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                    row,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.button(button).clicked()).inner
            })
            .inner
        })
        .inner
}

/// 도우미가 붙어 있지 않을 때의 상태 줄. 켠 직후에는 missing 대신 연결하는 중으로 보인다.
pub fn helper_missing(ui: &mut egui::Ui, since: std::time::Instant, missing: &str) {
    let (text, color) = if crate::payroll_link::connecting(since) {
        (crate::payroll_link::CONNECTING, crate::style::MUTED)
    } else {
        (missing, egui::Color32::from_rgb(190, 120, 20))
    };
    ui.label(egui::RichText::new(format!("● {text}")).color(color).small());
}

/// 화면에서 가장 먼저 누를 파란 단추.
pub fn main_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.to_string()).font(crate::style::bold(15.0)).color(egui::Color32::WHITE))
        .fill(crate::style::ACCENT)
        .min_size(egui::vec2(0.0, 36.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_amounts() {
        assert_eq!(format_amount(""), "");
        assert_eq!(format_amount("0"), "0");
        assert_eq!(format_amount("1234567"), "1,234,567");
        assert_eq!(format_amount("1,2a34"), "1,234");
        assert_eq!(format_amount("0012"), "12");
        assert_eq!(amount_value("12,000,000"), 12_000_000);
        assert_eq!(amount_value(""), 0);
    }

    #[test]
    fn amounts_stop_at_fifteen_digits() {
        // 더 긴 숫자를 붙여 넣어도 15자리(999조)까지만 받아, 값이 0이 되거나 합계가 넘치지 않게 한다.
        let long = "1234567890123456789";
        assert_eq!(format_amount(long), "123,456,789,012,345");
        assert_eq!(amount_value(&format_amount(long)), 123_456_789_012_345);
    }
}
