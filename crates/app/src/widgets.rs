//! 금액·숫자 입력 칸.

use eframe::egui::{
    self, Align2, TextEdit,
    text::{CCursor, CCursorRange},
};

/// 숫자만 남기고 세 자리마다 쉼표를 넣는다. 빈 값은 빈 값으로 둔다.
pub fn format_amount(raw: &str) -> String {
    let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_start_matches('0');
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

/// 음수를 받는 정수 칸 값: 앞의 `-`와 숫자만 남기고 쉼표를 넣는다.
pub fn format_signed(raw: &str) -> String {
    let neg = raw.trim_start().starts_with('-');
    let body = format_amount(raw);
    match (neg, body.is_empty()) {
        (true, true) => "-".into(),
        (true, false) => format!("-{body}"),
        (false, _) => body,
    }
}

/// 보완 칸의 값. 비었으면 `None`, 정수가 아니거나 범위를 넘으면 오류.
/// (.NET `long.TryParse(AllowLeadingSign | AllowThousands)`와 같은 규칙)
pub fn parse_signed(text: &str, allow_negative: bool) -> Result<Option<i64>, ()> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let (neg, body) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    if body.is_empty()
        || !body.starts_with(|c: char| c.is_ascii_digit())
        || !body.chars().all(|c| c.is_ascii_digit() || c == ',')
    {
        return Err(());
    }
    let digits: String = body.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_start_matches('0');
    if digits.len() > 15 {
        return Err(());
    }
    let n: i64 = if digits.is_empty() { 0 } else { digits.parse().map_err(|_| ())? };
    let n = if neg { -n } else { n };
    if !allow_negative && n < 0 {
        return Err(());
    }
    Ok(Some(n))
}

/// 음수도 받는 오른쪽 정렬 정수 칸(쉼표 자동).
pub fn signed_edit(ui: &mut egui::Ui, text: &mut String, width: f32) -> egui::Response {
    let mut out = TextEdit::singleline(text)
        .align(Align2::RIGHT_CENTER)
        .desired_width(width)
        .min_size(egui::vec2(width, 0.0))
        .show(ui);
    let response = out.response.response;
    if response.changed() {
        let formatted = format_signed(text);
        if formatted != *text {
            *text = formatted;
            let end = CCursor::new(text.chars().count());
            out.state.cursor.set_char_range(Some(CCursorRange::one(end)));
            out.state.store(ui.ctx(), response.id);
        }
    }
    response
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
        assert_eq!(format_signed("-12345"), "-12,345");
        assert_eq!(format_signed("-"), "-");
        assert_eq!(format_signed("12a"), "12");
    }

    #[test]
    fn parses_signed() {
        assert_eq!(parse_signed("", true), Ok(None));
        assert_eq!(parse_signed("-1,000", true), Ok(Some(-1000)));
        assert_eq!(parse_signed("+5", false), Ok(Some(5)));
        assert_eq!(parse_signed("-1", false), Err(()));
        assert_eq!(parse_signed("1.5", true), Err(()));
        assert_eq!(parse_signed("-", true), Err(()));
        assert_eq!(parse_signed("1000000000000000", true), Err(()));
    }
}
