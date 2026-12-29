//! 여러 화면이 함께 쓰는 조각: 금액·숫자 입력 칸, 흰 카드 묶음.

use eframe::egui::{
    self, Align2, TextEdit,
    text::{CCursor, CCursorRange},
};

/// 금액 칸이 받는 최대 자릿수(999조 원). 이보다 길면 정수로 읽을 수 없거나 합계가 넘칠 수 있다.
const MAX_DIGITS: usize = 15;

/// 금액으로 받을 수 없는 까닭. 음수·소수·글자를 지워 다른 금액으로 만들지 않고 알린다.
pub fn amount_error(text: &str) -> Option<&'static str> {
    if text.trim().chars().any(|c| !c.is_ascii_digit() && c != ',') {
        return Some("숫자와 쉼표만 쓸 수 있습니다");
    }
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    (digits.trim_start_matches('0').len() > MAX_DIGITS).then_some("15자리까지만 쓸 수 있습니다")
}

/// 세 자리마다 쉼표를 넣는다. 빈 값은 빈 값으로, 금액이 아닌 글은 적은 그대로 둔다.
pub fn format_amount(raw: &str) -> String {
    if amount_error(raw).is_some() {
        return raw.to_string();
    }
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

/// 쉼표를 뺀 정수 값. 비었거나 금액이 아니면 0. 금액이 아닌 글은 부르는 쪽이 `amount_error`로 먼저 막는다.
pub fn amount_value(text: &str) -> i64 {
    if amount_error(text).is_some() {
        return 0;
    }
    text.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)
}

/// 금액 칸 아래에 까닭을 한 줄로 적는다. 여러 칸이 틀려도 같은 말은 한 번만 적는다.
pub fn amount_note<'a>(ui: &mut egui::Ui, texts: impl IntoIterator<Item = &'a str>) {
    let whys: std::collections::BTreeSet<_> = texts.into_iter().filter_map(amount_error).collect();
    for why in whys {
        ui.label(egui::RichText::new(why).small().color(crate::style::ERROR));
    }
}

/// 쉼표가 자동으로 붙는 오른쪽 정렬 금액 칸. 금액이 아닌 글은 그대로 두고 빨갛게 보인다.
pub fn amount_edit(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
    ui.scope(|ui| {
        if amount_error(text).is_some() {
            let red = egui::Stroke::new(1.0, crate::style::ERROR);
            let visuals = ui.visuals_mut();
            visuals.override_text_color = Some(crate::style::ERROR);
            visuals.selection.stroke = red;
            for state in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active] {
                state.bg_stroke = red;
            }
        }
        amount_field(ui, text, hint, width)
    })
    .inner
}

fn amount_field(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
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

/// 제목 아래에 남겨 두는 결과 한 줄. 다음 동작을 시작하면 지운다. [APP-D04]
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub good: bool,
    pub text: String,
    /// 문제일 때 줄 오른쪽에 `다시 받기`를 둔다.
    pub again: bool,
}

impl Notice {
    pub fn ok(text: impl Into<String>) -> Option<Self> {
        Some(Self { good: true, text: format!("✓ {}", text.into()), again: false })
    }

    pub fn bad(text: impl Into<String>) -> Option<Self> {
        Some(Self { good: false, text: text.into(), again: false })
    }

    /// `다시 받기`를 눌렀는지 돌려준다.
    pub fn ui(&self, ui: &mut egui::Ui) -> bool {
        let clicked = strip(ui, Some(self.good), &self.text, self.again.then_some("다시 받기"));
        ui.add_space(6.0);
        clicked
    }
}

/// 접어 두는 `자세한 기록`. open이 바뀔 때만 저절로 펴고 접으며, 그 사이에는 사용자가 누른 대로 둔다. [APP-D04]
pub fn record(ui: &mut egui::Ui, id: &str, count: usize, open: bool, add: impl FnOnce(&mut egui::Ui)) {
    let memory = egui::Id::unique((id, "auto-open"));
    let turned = ui.data(|d| d.get_temp::<bool>(memory)) != Some(open);
    ui.data_mut(|d| d.insert_temp(memory, open));
    egui::CollapsingHeader::new(format!("자세한 기록 ({count}줄)"))
        .id_salt(id)
        .open(turned.then_some(open))
        .show(ui, add);
}

/// `record`에 문제 줄만 빨갛게 적는다. 받는 중이거나 문제 줄이 있으면 펴 둔다.
pub fn record_lines(ui: &mut egui::Ui, id: &str, lines: &[(String, bool)], busy: bool) {
    if lines.is_empty() {
        return;
    }
    record(ui, id, lines.len(), busy || lines.iter().any(|(_, bad)| *bad), |ui| {
        egui::Frame::new()
            .fill(egui::Color32::WHITE)
            .stroke(egui::Stroke::new(1.0, crate::style::LINE))
            .corner_radius(6.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt((id, "lines"))
                    .max_height(200.0)
                    .auto_shrink([false, true])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for (line, bad) in lines {
                            let text = egui::RichText::new(line).small();
                            let text = if *bad {
                                text.color(crate::style::ERROR).strong()
                            } else {
                                text.color(crate::style::INK)
                            };
                            ui.add(egui::Label::new(text).wrap());
                        }
                    });
            });
    });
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

pub fn won(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if value < 0 {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_amounts() {
        assert_eq!(format_amount(""), "");
        assert_eq!(format_amount("0"), "0");
        assert_eq!(format_amount("1234567"), "1,234,567");
        for bad in ["1,2a34", "-1,000", "1,000.50", "1,000원", "(500)"] {
            assert_eq!((format_amount(bad).as_str(), amount_value(bad)), (bad, 0));
            assert!(amount_error(bad).is_some());
        }
        assert!(["", "0", "1,000", "10,00", " 1000 "].iter().all(|ok| amount_error(ok).is_none()));
        assert_eq!(format_amount("0012"), "12");
        assert_eq!(amount_value("12,000,000"), 12_000_000);
        assert_eq!(amount_value(""), 0);
    }

    /// [APP-D04] 기록은 문제가 생길 때 한 번 펴고, 그 뒤 사용자가 접으면 그대로 둔다.
    #[test]
    fn record_opens_itself_only_when_trouble_appears() {
        let ctx = egui::Context::default();
        let shown = |lines: &[(String, bool)], events: Vec<egui::Event>| {
            let mut header = egui::Pos2::ZERO;
            let mut body = false;
            for i in 0..30 {
                let input = egui::RawInput {
                    events: if i == 0 { events.clone() } else { vec![] },
                    time: Some(ctx.input(|i| i.time) + 0.1),
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| record_lines(ui, "시험", lines, false));
                out.textures_delta.clear();
                body = false;
                for s in &out.shapes {
                    if let egui::Shape::Text(t) = &s.shape {
                        if t.galley.job.text.starts_with("자세한 기록") {
                            header = t.pos + egui::vec2(5.0, 5.0);
                        }
                        body |= t.galley.job.text == "첫 줄";
                    }
                }
            }
            (body, header)
        };
        let click = |pos| {
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            vec![egui::Event::PointerMoved(pos), press(true), press(false)]
        };
        let mut lines = vec![("첫 줄".to_string(), false)];
        assert!(!shown(&lines, vec![]).0, "잘 끝난 기록은 접는다");
        lines.push(("문제".into(), true));
        let (open, header) = shown(&lines, vec![]);
        assert!(open, "문제가 생기면 편다");
        assert!(!shown(&lines, click(header)).0, "사용자가 접으면 접힌다");
        lines.push(("또 다른 줄".into(), true));
        assert!(!shown(&lines, vec![]).0, "접은 것을 다시 펴지 않는다");
    }

    #[test]
    fn amounts_stop_at_fifteen_digits() {
        // 15자리(999조)를 넘는 숫자는 잘라 다른 금액으로 만들지 않고 막는다.
        assert_eq!(amount_value("123456789012345"), 123_456_789_012_345);
        let long = "1234567890123456789";
        assert_eq!((format_amount(long).as_str(), amount_value(long)), (long, 0));
        assert!(amount_error(long).unwrap().contains("15자리"));
    }
}
