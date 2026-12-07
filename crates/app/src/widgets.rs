//! 금액·숫자 입력 칸.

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
