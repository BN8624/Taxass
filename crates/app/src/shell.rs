//! 화면 틀: 런처 홈(업무 바로가기 카드), 도구 화면의 왼쪽 메뉴, 화면 안 위쪽 탭. 모두 같은 밝은 파랑 시안.

use eframe::egui::{self, Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, epaint::Shadow, pos2, vec2};

use crate::style;

/// 앱의 도구. 런처 카드와 왼쪽 메뉴가 이 목록에서 나온다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Payroll,
    Vat,
    Cpc,
    Ledger,
    Card,
    Receivables,
    Zeropay,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Withholding,
    Vat,
    Books,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Withholding, Group::Vat, Group::Books];

    fn label(self) -> &'static str {
        match self {
            Group::Withholding => "원천세",
            Group::Vat => "부가세",
            Group::Books => "장부 검토",
        }
    }
}

impl Tool {
    /// 런처 카드 순서(한 줄에 3개씩).
    pub const LAUNCHER: [Tool; 7] =
        [Tool::Payroll, Tool::Vat, Tool::Cpc, Tool::Ledger, Tool::Card, Tool::Receivables, Tool::Zeropay];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Payroll => "급여·소득 집계",
            Tool::Vat => "부가세 집계",
            Tool::Cpc => "건별산출",
            Tool::Ledger => "거래처 원장 대조",
            Tool::Card => "카드매출",
            Tool::Receivables => "카드미수금",
            Tool::Zeropay => "제로페이",
        }
    }

    fn launcher_label(self) -> &'static str {
        match self {
            Tool::Ledger => "거래처 원장",
            other => other.label(),
        }
    }

    pub fn group(self) -> Group {
        match self {
            Tool::Payroll => Group::Withholding,
            Tool::Vat | Tool::Cpc | Tool::Card | Tool::Receivables | Tool::Zeropay => Group::Vat,
            Tool::Ledger => Group::Books,
        }
    }

    /// 왼쪽 메뉴에 보이는 순서대로 그 묶음의 도구
    pub fn in_group(group: Group) -> impl Iterator<Item = Tool> {
        [Tool::Payroll, Tool::Vat, Tool::Cpc, Tool::Card, Tool::Receivables, Tool::Zeropay, Tool::Ledger]
            .into_iter()
            .filter(move |t| t.group() == group)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Home,
    Settings,
    Tool(Tool),
}

/// 홈 카드 크기·간격(확정 시안: 흰 카드 3열, 아이콘·화살표·이름)
const CARD_HEIGHT: f32 = 152.0;
const CARD_GAP: f32 = 17.0;
const PER_ROW: usize = 3;
/// 홈 내용의 왼쪽·오른쪽 여백과 카드 줄의 최대 폭
const HOME_MARGIN: f32 = 80.0;
const HOME_MAX_WIDTH: f32 = 1120.0;

/// 런처 카드의 (줄, 칸) 자리. 도구가 늘면 3개씩 다음 줄로 넘어간다.
fn tile_slot(index: usize) -> (usize, usize) {
    (index / PER_ROW, index % PER_ROW)
}

pub fn home(ui: &mut egui::Ui, version: &str) -> Option<Screen> {
    let mut picked = None;
    egui::Panel::top("home-top")
        .frame(
            egui::Frame::new()
                .fill(Color32::WHITE)
                .inner_margin(egui::Margin { left: HOME_MARGIN as i8, right: 32, top: 22, bottom: 22 })
                .stroke(Stroke::new(1.0, style::LINE)),
        )
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                home_logo(ui);
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Taxass").font(style::bold(16.0)).color(style::INK));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if gear(ui, false, true).clicked() {
                        picked = Some(Screen::Settings);
                    }
                });
            });
        });
    egui::Panel::bottom("home-foot")
        .frame(egui::Frame::new().fill(style::APP_BG).inner_margin(egui::Margin::symmetric(32, 12)))
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(version).size(12.0).color(style::MUTED));
            });
        });
    egui::CentralPanel::default().frame(egui::Frame::new().fill(style::APP_BG)).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let area = ui.max_rect();
            let width = (area.width() - 2.0 * HOME_MARGIN).clamp(300.0, HOME_MAX_WIDTH);
            let left = area.left() + HOME_MARGIN;
            ui.add_space(52.0);
            ui.horizontal(|ui| {
                ui.add_space(HOME_MARGIN);
                ui.label(egui::RichText::new("업무 바로가기").font(style::bold(40.0)).color(style::INK));
            });
            ui.add_space(30.0);
            let card_w = (width - CARD_GAP * (PER_ROW - 1) as f32) / PER_ROW as f32;
            let top = ui.cursor().min.y;
            let rows = Tool::LAUNCHER.len().div_ceil(PER_ROW);
            for (i, tool) in Tool::LAUNCHER.into_iter().enumerate() {
                let (row, col) = tile_slot(i);
                let min = pos2(left + col as f32 * (card_w + CARD_GAP), top + row as f32 * (CARD_HEIGHT + CARD_GAP));
                if card(ui, Rect::from_min_size(min, vec2(card_w, CARD_HEIGHT)), tool).clicked() {
                    picked = Some(Screen::Tool(tool));
                }
            }
            // 스크롤 영역이 카드 높이를 알도록 자리를 잡는다.
            ui.allocate_space(vec2(width, rows as f32 * (CARD_HEIGHT + CARD_GAP) + 24.0));
        });
    });
    picked
}

/// 파란 네모 로고(네 칸 격자). 홈 위쪽 줄과 왼쪽 메뉴에 쓴다.
fn home_logo(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8.0, style::ACCENT);
    let stroke = Stroke::new(1.6, Color32::WHITE);
    for (dx, dy) in [(0.0, 0.0), (8.0, 0.0), (0.0, 8.0), (8.0, 8.0)] {
        let cell = Rect::from_min_size(rect.min + vec2(9.0 + dx, 9.0 + dy), vec2(6.0, 6.0));
        p.rect_stroke(cell, 1.5, stroke, StrokeKind::Middle);
    }
}

/// 흰 카드 하나: 왼쪽 위 아이콘, 오른쪽 위 화살표, 아래 도구 이름
fn card(ui: &mut egui::Ui, rect: Rect, tool: Tool) -> egui::Response {
    let resp = ui
        .interact(rect, ui.make_persistent_id(("card", tool.label())), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    // 화면 읽기 프로그램에 단추와 그 이름으로 알린다.
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tool.launcher_label()));
    let hovered = resp.hovered();
    let p = ui.painter();
    if hovered {
        let shadow = Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(18) };
        p.add(shadow.as_shape(rect, CornerRadius::same(14)));
    }
    let border = if hovered || resp.has_focus() { style::ACCENT } else { style::LINE };
    p.rect_filled(rect, 14.0, Color32::WHITE);
    p.rect_stroke(rect, 14.0, Stroke::new(1.0, border), StrokeKind::Inside);
    let icon_box = Rect::from_min_size(rect.min + vec2(21.0, 33.0), vec2(43.0, 43.0));
    p.rect_filled(icon_box, 8.0, style::ACCENT_SOFT);
    icon(p, icon_box.center(), tool, style::ICON);
    let shift = if hovered { 3.0 } else { 0.0 };
    arrow(p, pos2(rect.right() - 32.0 + shift, rect.top() + 46.0), if hovered { style::ACCENT } else { style::MUTED });
    p.text(
        pos2(rect.left() + 21.0, rect.top() + 105.0),
        Align2::LEFT_CENTER,
        tool.launcher_label(),
        style::bold(18.0),
        style::INK,
    );
    resp
}

/// 오른쪽 화살표(→)
fn arrow(p: &egui::Painter, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.4, color);
    p.line_segment([center - vec2(6.0, 0.0), center + vec2(6.0, 0.0)], stroke);
    p.line_segment([center + vec2(6.0, 0.0), center + vec2(1.5, -4.5)], stroke);
    p.line_segment([center + vec2(6.0, 0.0), center + vec2(1.5, 4.5)], stroke);
}

/// 도구별 선 아이콘(20×20 안에 그린다)
fn icon(p: &egui::Painter, c: egui::Pos2, tool: Tool, color: Color32) {
    let s = Stroke::new(1.5, color);
    let r = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(c + vec2(x, y), vec2(w, h));
    let line = |a: (f32, f32), b: (f32, f32)| p.line_segment([c + vec2(a.0, a.1), c + vec2(b.0, b.1)], s);
    match tool {
        // 지폐
        Tool::Payroll => {
            p.rect_stroke(r(-9.0, -6.0, 18.0, 12.0), 2.0, s, StrokeKind::Middle);
            p.circle_stroke(c, 2.8, s);
            line((-6.0, 0.0), (-5.0, 0.0));
            line((5.0, 0.0), (6.0, 0.0));
        }
        // 영수증(아래 톱니)
        Tool::Vat => {
            let pts = [
                (-6.0, -8.0),
                (6.0, -8.0),
                (6.0, 8.0),
                (4.0, 6.5),
                (2.0, 8.0),
                (0.0, 6.5),
                (-2.0, 8.0),
                (-4.0, 6.5),
                (-6.0, 8.0),
            ];
            let mut points: Vec<egui::Pos2> = pts.iter().map(|&(x, y)| c + vec2(x, y)).collect();
            points.push(points[0]);
            p.add(egui::Shape::line(points, s));
            line((-3.0, -4.0), (3.0, -4.0));
            line((-3.0, -1.0), (3.0, -1.0));
            line((-3.0, 2.0), (1.0, 2.0));
        }
        // 계산기
        Tool::Cpc => {
            p.rect_stroke(r(-6.5, -8.5, 13.0, 17.0), 2.0, s, StrokeKind::Middle);
            p.rect_stroke(r(-3.5, -5.5, 7.0, 3.5), 0.5, s, StrokeKind::Middle);
            for (x, y) in [(-2.5, 1.5), (2.5, 1.5), (-2.5, 5.0), (2.5, 5.0)] {
                p.circle_filled(c + vec2(x, y), 0.9, color);
            }
        }
        // 장부
        Tool::Ledger => {
            p.rect_stroke(r(-7.0, -8.5, 14.0, 17.0), 2.0, s, StrokeKind::Middle);
            line((-3.0, -8.5), (-3.0, 8.5));
            line((0.0, -4.0), (4.0, -4.0));
            line((0.0, -1.0), (4.0, -1.0));
        }
        // 카드
        Tool::Card | Tool::Receivables => {
            p.rect_stroke(r(-9.0, -6.5, 18.0, 13.0), 2.0, s, StrokeKind::Middle);
            line((-9.0, -2.5), (9.0, -2.5));
            line((-6.0, 3.0), (-2.5, 3.0));
            if tool == Tool::Receivables {
                line((1.0, 2.0), (3.0, 4.0));
                line((3.0, 4.0), (7.0, 0.0));
            }
        }
        // QR 코드
        Tool::Zeropay => {
            for (x, y) in [(-8.0, -8.0), (2.0, -8.0), (-8.0, 2.0)] {
                p.rect_stroke(r(x, y, 6.0, 6.0), 1.0, s, StrokeKind::Middle);
            }
            line((2.0, 2.5), (4.0, 2.5));
            line((6.5, 2.0), (6.5, 4.0));
            line((2.5, 6.5), (5.0, 6.5));
            line((5.0, 5.0), (8.0, 8.0));
        }
    }
}

/// 집 모양 아이콘(왼쪽 메뉴의 홈)
fn home_icon(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    let s = Stroke::new(1.5, color);
    let pts = [(-7.0, -1.0), (0.0, -7.0), (7.0, -1.0), (7.0, 7.0), (-7.0, 7.0)];
    let mut points: Vec<egui::Pos2> = pts.iter().map(|&(x, y)| c + vec2(x, y)).collect();
    points.push(points[0]);
    p.add(egui::Shape::line(points, s));
    p.add(egui::Shape::line(vec![c + vec2(-2.0, 7.0), c + vec2(-2.0, 2.0), c + vec2(2.0, 2.0), c + vec2(2.0, 7.0)], s));
}

/// 왼쪽 메뉴 한 줄의 아이콘
#[derive(Clone, Copy)]
enum NavIcon {
    Home,
    Tool(Tool),
}

/// 도구 화면의 왼쪽 메뉴(흰 바탕, 아이콘 줄). 누른 화면을 돌려준다.
/// `locked`면 지금 화면 밖으로 옮기지 못한다(건별산출 처리 중).
pub fn sidebar(ui: &mut egui::Ui, current: Option<Tool>, locked: bool, version: &str) -> Option<Screen> {
    let mut picked = None;
    egui::Panel::left("menu")
        .exact_size(232.0)
        .resizable(false)
        .show_separator_line(false)
        .frame(
            egui::Frame::new().fill(Color32::WHITE).stroke(Stroke::new(1.0, style::LINE)).inner_margin(egui::Margin {
                left: 14,
                right: 14,
                top: 20,
                bottom: 18,
            }),
        )
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                home_logo(ui);
                ui.add_space(3.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(egui::RichText::new("Taxass").font(style::bold(16.0)).color(style::INK));
                    ui.label(egui::RichText::new("세무 실무 도구 모음").size(11.5).color(style::MUTED));
                });
            });
            ui.add_space(18.0);
            if nav_item(ui, "홈", NavIcon::Home, false, !locked).clicked() {
                picked = Some(Screen::Home);
            }
            for group in Group::ALL {
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(group.label()).font(style::bold(11.5)).color(style::MUTED));
                });
                ui.add_space(2.0);
                for tool in Tool::in_group(group) {
                    let on = Some(tool) == current;
                    if nav_item(ui, tool.label(), NavIcon::Tool(tool), on, !locked || on).clicked() && !on {
                        picked = Some(Screen::Tool(tool));
                    }
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(version).size(12.0).color(style::MUTED));
                });
            });
        });
    picked
}

/// 왼쪽 메뉴 한 줄: 아이콘과 이름. 고른 줄은 옅은 파랑 바탕에 파란 굵은 글자.
fn nav_item(ui: &mut egui::Ui, text: &str, glyph: NavIcon, on: bool, enabled: bool) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), 40.0), if enabled { Sense::click() } else { Sense::hover() });
    // 화면 읽기 프로그램에 단추로 알리고, 지금 화면인 줄만 '선택됨'을 붙인다.
    resp.widget_info(|| {
        if on {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, true, text)
        } else {
            egui::WidgetInfo::labeled(egui::Role::Button, enabled, text)
        }
    });
    let p = ui.painter();
    let hovered = enabled && resp.hovered();
    if on {
        p.rect_filled(rect, 9.0, style::ACCENT_SOFT);
    } else if hovered {
        p.rect_filled(rect, 9.0, style::NAV_HOVER);
    }
    let color = match (on, enabled) {
        (true, _) => style::ACCENT,
        (false, true) => style::NAV_TEXT,
        (false, false) => style::MUTED.gamma_multiply(0.5),
    };
    let center = pos2(rect.left() + 20.0, rect.center().y);
    match glyph {
        NavIcon::Home => home_icon(p, center, color),
        NavIcon::Tool(tool) => icon(p, center, tool, color),
    }
    let font = if on { style::bold(14.0) } else { egui::FontId::proportional(14.0) };
    p.text(pos2(rect.left() + 40.0, rect.center().y), Align2::LEFT_CENTER, text, font, color);
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// 한 도구 안의 보기를 바꾸는 위쪽 탭(회색 칸 안의 알약 모양). 도구를 옮기는 것은 왼쪽 메뉴만 한다. [APP-D01]
pub fn tabs<T: Copy + PartialEq>(ui: &mut egui::Ui, current: &mut T, items: &[(T, &str)]) {
    egui::Frame::new().fill(style::TABS_BG).corner_radius(11.0).inner_margin(4.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (value, label) in items {
                if tab(ui, label, value == current).clicked() {
                    *current = *value;
                }
            }
        });
    });
    ui.add_space(14.0);
}

fn tab(ui: &mut egui::Ui, label: &str, on: bool) -> egui::Response {
    let font = if on { style::bold(14.0) } else { egui::FontId::proportional(14.0) };
    let color = if on { style::ACCENT } else { style::NAV_TEXT };
    let galley = ui.painter().layout_no_wrap(label.into(), font, color);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 32.0, 34.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, label));
    let p = ui.painter();
    if on {
        let shadow = Shadow { offset: [0, 1], blur: 3, spread: 0, color: Color32::from_black_alpha(20) };
        p.add(shadow.as_shape(rect, CornerRadius::same(8)));
        p.rect_filled(rect, 8.0, Color32::WHITE);
    } else if resp.hovered() {
        p.rect_filled(rect, 8.0, Color32::from_white_alpha(140));
    }
    p.galley(pos2(rect.left() + 16.0, rect.center().y - galley.size().y / 2.0), galley, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 오른쪽 위의 설정 단추(톱니바퀴). 설정 화면이 열려 있으면 `on`.
pub fn gear(ui: &mut egui::Ui, on: bool, enabled: bool) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), sense);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, on, "설정"));
    let active = on || resp.has_focus() || (enabled && resp.hovered());
    let color = match (active, enabled) {
        (true, _) => style::ACCENT,
        (false, true) => style::NAV_TEXT,
        (false, false) => style::MUTED.gamma_multiply(0.5),
    };
    let p = ui.painter();
    p.rect_filled(rect, 8.0, if on { style::ACCENT_SOFT } else { Color32::WHITE });
    let border = if active { style::ACCENT } else { style::LINE };
    p.rect_stroke(rect, 8.0, Stroke::new(1.0, border), StrokeKind::Inside);
    let line = Stroke::new(1.5, color);
    let step = std::f32::consts::TAU / 8.0;
    // 톱니 여덟 개: 이뿌리, 이끝 두 점, 이뿌리
    let points = (0..8)
        .flat_map(|i| [(-0.30, 6.6), (-0.19, 9.2), (0.19, 9.2), (0.30, 6.6)].map(|(a, r)| ((i as f32 + a) * step, r)))
        .map(|(angle, r)| rect.center() + r * egui::Vec2::angled(angle))
        .collect();
    p.add(egui::Shape::closed_line(points, line));
    p.circle_stroke(rect.center(), 2.8, line);
    let resp = resp.on_hover_text("설정");
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

pub fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(style::bold(26.0)).color(style::INK));
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_wraps_three_per_row() {
        let slots: Vec<_> = (0..Tool::LAUNCHER.len()).map(tile_slot).collect();
        assert_eq!(slots, [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (2, 0)]);
        assert_eq!(tile_slot(7), (2, 1));
    }

    #[test]
    fn every_tool_has_one_menu_line_and_one_tile() {
        let menu: Vec<Tool> = Group::ALL.into_iter().flat_map(Tool::in_group).collect();
        for tool in Tool::LAUNCHER {
            assert_eq!(menu.iter().filter(|t| **t == tool).count(), 1, "{tool:?}");
        }
        assert_eq!(menu.len(), Tool::LAUNCHER.len());
        assert_eq!(
            menu,
            [Tool::Payroll, Tool::Vat, Tool::Cpc, Tool::Card, Tool::Receivables, Tool::Zeropay, Tool::Ledger],
            "메뉴 묶음: 원천세 / 부가세 / 장부 검토"
        );
    }
}
