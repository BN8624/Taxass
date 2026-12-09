//! 화면 틀: 런처 홈(글자 타일), 도구 화면의 왼쪽 메뉴, 부가세 묶음 위쪽 탭.

use eframe::egui::{self, Align2, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, epaint::Shadow, pos2, vec2};

use crate::style;

/// 앱의 도구. 런처 타일과 왼쪽 메뉴가 이 목록에서 나온다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Payroll,
    Vat,
    Cpc,
    Ledger,
    Card,
    Zeropay,
}

/// 왼쪽 메뉴의 묶음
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
    /// 런처 타일 순서(한 줄에 4개씩).
    pub const LAUNCHER: [Tool; 6] = [Tool::Payroll, Tool::Vat, Tool::Cpc, Tool::Ledger, Tool::Card, Tool::Zeropay];
    /// 부가세 화면 위쪽 탭 순서.
    pub const VAT_TABS: [Tool; 4] = [Tool::Vat, Tool::Cpc, Tool::Card, Tool::Zeropay];

    /// 왼쪽 메뉴와 화면 제목에 쓰는 이름
    pub fn label(self) -> &'static str {
        match self {
            Tool::Payroll => "급여·소득 집계",
            Tool::Vat => "부가세 집계",
            Tool::Cpc => "건별산출",
            Tool::Ledger => "거래처 원장 대조",
            Tool::Card => "카드매출",
            Tool::Zeropay => "제로페이",
        }
    }

    /// 런처 타일 아래 이름
    fn launcher_label(self) -> &'static str {
        match self {
            Tool::Ledger => "거래처 원장",
            other => other.label(),
        }
    }

    /// 타일 안의 글자
    fn tile_text(self) -> &'static str {
        match self {
            Tool::Payroll => "급여",
            Tool::Vat => "부가세",
            Tool::Cpc => "건별",
            Tool::Ledger => "원장",
            Tool::Card => "카드",
            Tool::Zeropay => "제로",
        }
    }

    fn tile_color(self) -> Color32 {
        match self {
            Tool::Payroll => Color32::from_rgb(0x1F, 0x6F, 0xD0),
            Tool::Vat => Color32::from_rgb(0x6A, 0x48, 0xC8),
            Tool::Cpc => Color32::from_rgb(0xC2, 0x41, 0x0C),
            Tool::Ledger => Color32::from_rgb(0x45, 0x6B, 0x12),
            Tool::Card => Color32::from_rgb(0x0B, 0x7A, 0x68),
            Tool::Zeropay => Color32::from_rgb(0xB0, 0x24, 0x7A),
        }
    }

    pub fn group(self) -> Group {
        match self {
            Tool::Payroll => Group::Withholding,
            Tool::Vat | Tool::Cpc | Tool::Card | Tool::Zeropay => Group::Vat,
            Tool::Ledger => Group::Books,
        }
    }

    /// 자료를 아직 확인하지 못한 도구('확인 전' 표시)
    pub fn pending(self) -> bool {
        matches!(self, Tool::Card | Tool::Zeropay)
    }

    /// 왼쪽 메뉴에 보이는 순서대로 그 묶음의 도구
    pub fn in_group(group: Group) -> impl Iterator<Item = Tool> {
        [Tool::Payroll, Tool::Vat, Tool::Cpc, Tool::Card, Tool::Zeropay, Tool::Ledger]
            .into_iter()
            .filter(move |t| t.group() == group)
    }
}

/// 지금 보이는 화면
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Home,
    Tool(Tool),
}

const TILE: f32 = 84.0;
const TILE_CELL: f32 = 112.0;
const TILE_GAP: Vec2 = vec2(36.0, 28.0);
const PER_ROW: usize = 4;
const BADGE_BG: Color32 = Color32::from_rgb(0xFF, 0xE3, 0xB0);
const BADGE_TEXT: Color32 = Color32::from_rgb(0x6B, 0x3A, 0x00);
type Vec2 = egui::Vec2;

/// 런처 타일의 (줄, 칸) 자리. 도구가 늘면 4개씩 다음 줄로 넘어간다.
fn tile_slot(index: usize) -> (usize, usize) {
    (index / PER_ROW, index % PER_ROW)
}

/// 격자 모양 로고(둥근 사각형 안에 세로 두 줄, 가로 두 줄).
fn logo(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
    let p = ui.painter();
    let stroke = Stroke::new(2.0, color);
    let r = Rect::from_min_size(rect.min + vec2(3.0, 3.0), vec2(22.0, 22.0));
    p.rect_stroke(r, 5.0, stroke, StrokeKind::Middle);
    for x in [9.0, 15.0] {
        p.line_segment([rect.min + vec2(x, 3.0), rect.min + vec2(x, 25.0)], stroke);
    }
    for y in [11.0, 17.0] {
        p.line_segment([rect.min + vec2(3.0, y), rect.min + vec2(25.0, y)], stroke);
    }
}

/// 런처 홈. 누른 타일의 도구를 돌려준다.
pub fn home(ui: &mut egui::Ui, version: &str) -> Option<Tool> {
    let mut picked = None;
    egui::Panel::top("home-top")
        .frame(
            egui::Frame::new()
                .fill(Color32::WHITE)
                .inner_margin(egui::Margin::symmetric(32, 14))
                .stroke(Stroke::new(1.0, style::LINE)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                logo(ui, style::TEAL);
                ui.label(egui::RichText::new("TaxLoom").font(style::bold(18.0)).color(style::INK));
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
    egui::CentralPanel::default().frame(egui::Frame::new().fill(style::SIDEBAR)).show(ui, |ui| {
        let area = ui.max_rect();
        stripes(ui.painter(), area);
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("무엇을 할까요?").font(style::bold(26.0)).color(Color32::WHITE));
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new("타일을 누르면 바로 그 도구가 열립니다.")
                    .size(14.0)
                    .color(Color32::from_rgb(0xB9, 0xD3, 0xCF)),
            );
        });
        ui.add_space(28.0);
        let columns = Tool::LAUNCHER.len().min(PER_ROW) as f32;
        let width = columns * TILE_CELL + (columns - 1.0) * TILE_GAP.x;
        let cell_h = TILE + 10.0 + 22.0;
        let left = area.center().x - width / 2.0;
        let top = ui.cursor().min.y;
        for (i, tool) in Tool::LAUNCHER.into_iter().enumerate() {
            let (row, col) = tile_slot(i);
            let min = pos2(left + col as f32 * (TILE_CELL + TILE_GAP.x), top + row as f32 * (cell_h + TILE_GAP.y));
            let cell = Rect::from_min_size(min, vec2(TILE_CELL, cell_h));
            if tile(ui, cell, tool).clicked() {
                picked = Some(tool);
            }
        }
    });
    picked
}

/// 띠 바탕의 옅은 사선 무늬
fn stripes(painter: &egui::Painter, area: Rect) {
    let p = painter.with_clip_rect(area);
    let stroke = Stroke::new(2.0, Color32::from_white_alpha(9));
    let mut x = area.left() - area.height();
    while x < area.right() {
        p.line_segment([pos2(x, area.top()), pos2(x + area.height(), area.bottom())], stroke);
        x += 22.0;
    }
}

/// 둥근 사각형 글자 타일 하나와 그 아래 이름
fn tile(ui: &mut egui::Ui, cell: Rect, tool: Tool) -> egui::Response {
    let resp = ui
        .interact(cell, ui.make_persistent_id(("tile", tool.label())), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let lift = if resp.hovered() { -3.0 } else { 0.0 };
    let rect = Rect::from_center_size(pos2(cell.center().x, cell.top() + 6.0 + TILE / 2.0 + lift), vec2(TILE, TILE));
    let p = ui.painter();
    let radius = CornerRadius::same(22);
    let shadow = Shadow {
        offset: [0, if resp.hovered() { 10 } else { 6 }],
        blur: if resp.hovered() { 18 } else { 14 },
        spread: 0,
        color: Color32::from_black_alpha(if resp.hovered() { 90 } else { 72 }),
    };
    p.add(shadow.as_shape(rect, radius));
    p.rect_filled(rect, radius, tool.tile_color());
    // 아래쪽 어두운 띠와 위쪽 밝은 선으로 버튼처럼 보이게 한다.
    let bottom = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 4.0), rect.max);
    p.with_clip_rect(bottom).rect_filled(rect, radius, Color32::from_black_alpha(46));
    let top = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + 2.0));
    p.with_clip_rect(top).rect_filled(rect, radius, Color32::from_white_alpha(56));
    let size = if tool.tile_text().chars().count() > 2 { 21.0 } else { 24.0 };
    p.text(rect.center(), Align2::CENTER_CENTER, tool.tile_text(), style::bold(size), Color32::WHITE);
    if tool.pending() {
        let galley = p.layout_no_wrap("확인 전".into(), style::bold(11.0), BADGE_TEXT);
        let badge = Rect::from_min_size(
            pos2(rect.right() + 14.0 - galley.size().x - 14.0, rect.top() - 8.0),
            galley.size() + vec2(14.0, 4.0),
        );
        p.rect_filled(badge, CornerRadius::same(99), BADGE_BG);
        p.galley(badge.min + vec2(7.0, 2.0), galley, BADGE_TEXT);
    }
    p.text(
        pos2(cell.center().x, rect.bottom() - lift + 10.0),
        Align2::CENTER_TOP,
        tool.launcher_label(),
        egui::FontId::proportional(14.0),
        Color32::WHITE,
    );
    if resp.has_focus() {
        p.rect_stroke(cell.expand(4.0), 12.0, Stroke::new(2.0, style::LOGO_LIGHT), StrokeKind::Outside);
    }
    resp
}

/// 도구 화면의 왼쪽 메뉴. 누른 화면을 돌려준다. `locked`면 지금 화면 밖으로 옮기지 못한다(건별산출 처리 중).
pub fn sidebar(ui: &mut egui::Ui, current: Tool, locked: bool, version: &str) -> Option<Screen> {
    let mut picked = None;
    egui::Panel::left("menu")
        .exact_size(220.0)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(style::SIDEBAR).inner_margin(egui::Margin::symmetric(12, 20)))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                logo(ui, style::LOGO_LIGHT);
                ui.add_space(2.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(egui::RichText::new("TaxLoom").font(style::bold(18.0)).color(Color32::WHITE));
                    ui.label(egui::RichText::new("세무 실무 도구 모음").size(12.0).color(style::SIDEBAR_MUTED));
                });
            });
            ui.add_space(20.0);
            if nav_item(ui, "홈", false, false, !locked).clicked() {
                picked = Some(Screen::Home);
            }
            for group in Group::ALL {
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new(group.label()).size(12.0).color(style::SIDEBAR_MUTED));
                });
                ui.add_space(2.0);
                for tool in Tool::in_group(group) {
                    let on = tool == current;
                    if nav_item(ui, tool.label(), on, tool.pending(), !locked || on).clicked() && !on {
                        picked = Some(Screen::Tool(tool));
                    }
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new(version).size(12.0).color(style::SIDEBAR_MUTED));
                });
            });
        });
    picked
}

/// 왼쪽 메뉴 한 줄
fn nav_item(ui: &mut egui::Ui, text: &str, on: bool, pending: bool, enabled: bool) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), 40.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let hovered = enabled && resp.hovered();
    if on {
        p.rect_filled(rect, 6.0, style::SIDEBAR_ON);
    } else if hovered {
        p.rect_filled(rect, 6.0, style::SIDEBAR_HOVER);
    }
    let color = match (on || hovered, enabled) {
        (true, _) => Color32::WHITE,
        (false, true) => style::SIDEBAR_TEXT,
        (false, false) => style::SIDEBAR_MUTED.gamma_multiply(0.6),
    };
    let font = if on { style::bold(14.0) } else { egui::FontId::proportional(14.0) };
    p.text(pos2(rect.left() + 12.0, rect.center().y), Align2::LEFT_CENTER, text, font, color);
    if pending {
        let galley =
            p.layout_no_wrap("확인 전".into(), egui::FontId::proportional(11.0), Color32::from_rgb(0xF5, 0xDD, 0xA9));
        let badge = Rect::from_min_size(
            pos2(rect.right() - 12.0 - galley.size().x - 12.0, rect.center().y - galley.size().y / 2.0 - 1.0),
            galley.size() + vec2(12.0, 2.0),
        );
        p.rect_filled(badge, 4.0, Color32::from_rgb(0x4A, 0x3F, 0x22));
        p.galley(badge.min + vec2(6.0, 1.0), galley, Color32::WHITE);
    }
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// 부가세 묶음 화면 위쪽 탭. 누른 도구를 돌려준다.
pub fn vat_tabs(ui: &mut egui::Ui, current: Tool, locked: bool) -> Option<Tool> {
    let mut picked = None;
    let line_y = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for tool in Tool::VAT_TABS {
            let on = tool == current;
            let enabled = !locked || on;
            if vat_tab(ui, tool, on, enabled).clicked() && !on {
                picked = Some(tool);
            }
        }
    });
    let bottom = line_y.response.rect.bottom();
    let full = ui.max_rect();
    ui.painter().line_segment([pos2(full.left(), bottom), pos2(full.right(), bottom)], Stroke::new(1.0, style::LINE));
    ui.add_space(12.0);
    picked
}

fn vat_tab(ui: &mut egui::Ui, tool: Tool, on: bool, enabled: bool) -> egui::Response {
    let font = if on { style::bold(15.0) } else { egui::FontId::proportional(15.0) };
    let color = if on { style::INK } else { style::MUTED };
    let galley = ui.painter().layout_no_wrap(tool.label().into(), font, color);
    let badge = tool.pending().then(|| {
        ui.painter().layout_no_wrap(
            "확인 전".into(),
            egui::FontId::proportional(11.0),
            Color32::from_rgb(0x7A, 0x43, 0x00),
        )
    });
    let badge_w = badge.as_ref().map_or(0.0, |b| b.size().x + 12.0 + 6.0);
    let (rect, resp) = ui.allocate_exact_size(
        vec2(galley.size().x + badge_w + 32.0, 44.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let p = ui.painter();
    let text_pos = pos2(rect.left() + 16.0, rect.center().y - galley.size().y / 2.0);
    let text_w = galley.size().x;
    p.galley(text_pos, galley, color);
    if let Some(b) = badge {
        let r = Rect::from_min_size(
            pos2(text_pos.x + text_w + 6.0, rect.center().y - b.size().y / 2.0 - 1.0),
            b.size() + vec2(12.0, 2.0),
        );
        p.rect_filled(r, 4.0, Color32::from_rgb(0xFF, 0xF1, 0xDC));
        p.galley(r.min + vec2(6.0, 1.0), b, Color32::from_rgb(0x7A, 0x43, 0x00));
    }
    if on {
        p.rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 3.0), rect.max), 0.0, style::TEAL);
    } else if enabled && resp.hovered() {
        p.rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 3.0), rect.max), 0.0, style::LINE);
    }
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// 도구 화면 제목(부가세 묶음은 위쪽 탭이 제목을 대신한다)
pub fn title(ui: &mut egui::Ui, tool: Tool) {
    ui.label(egui::RichText::new(tool.label()).font(style::bold(24.0)).color(style::INK));
    ui.add_space(4.0);
}

/// 자료를 아직 보지 못한 도구 자리
pub fn pending_ui(ui: &mut egui::Ui, tool: Tool) {
    let folder = match tool {
        Tool::Card => "card_sales",
        _ => "zeropay",
    };
    ui.add_space(12.0);
    egui::Frame::new()
        .fill(Color32::from_rgb(0xFB, 0xFC, 0xFC))
        .stroke(Stroke::new(1.0, Color32::from_rgb(0xB6, 0xC8, 0xCB)))
        .corner_radius(10.0)
        .inner_margin(20.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(640.0));
            ui.label(
                egui::RichText::new(format!("{} · 확인 전", tool.label())).font(style::bold(16.0)).color(style::INK),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!("PC의 {folder} 자료를 확인한 뒤 이 화면을 만듭니다.")).color(style::MUTED),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_wraps_four_per_row() {
        let slots: Vec<_> = (0..Tool::LAUNCHER.len()).map(tile_slot).collect();
        assert_eq!(slots, [(0, 0), (0, 1), (0, 2), (0, 3), (1, 0), (1, 1)]);
        assert_eq!(tile_slot(8), (2, 0));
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
            [Tool::Payroll, Tool::Vat, Tool::Cpc, Tool::Card, Tool::Zeropay, Tool::Ledger],
            "메뉴 묶음: 원천세 / 부가세 / 장부 검토"
        );
        assert!(Tool::VAT_TABS.iter().all(|t| t.group() == Group::Vat));
    }
}
