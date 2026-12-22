//! 글꼴과 색. 한글은 Windows의 맑은 고딕을 우선 쓰고, 없으면 시스템 글꼴 대체에 맡긴다.

use eframe::egui::{
    self, Color32, FontData, FontFamily, FontId, TextStyle,
    epaint::text::{FontInsert, FontPriority, InsertFontFamily},
};

pub const INK: Color32 = Color32::from_rgb(0x1A, 0x24, 0x33);
/// 강조색(주요 버튼, 고른 메뉴·탭, 링크)
pub const ACCENT: Color32 = Color32::from_rgb(0x2B, 0x5B, 0xD7);
/// 강조색의 옅은 바탕(고른 메뉴, 아이콘 칸)
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0xEA, 0xF1, 0xFD);
pub const ERROR: Color32 = Color32::from_rgb(190, 40, 60);
pub const OK: Color32 = Color32::from_rgb(20, 120, 80);
/// 알림 줄(widgets::strip)의 바탕과 테두리: 정상, 문제
pub const OK_SOFT: Color32 = Color32::from_rgb(0xE6, 0xF5, 0xEC);
pub const OK_LINE: Color32 = Color32::from_rgb(0xA9, 0xD8, 0xBB);
pub const ERROR_SOFT: Color32 = Color32::from_rgb(0xFD, 0xEC, 0xEC);
pub const ERROR_LINE: Color32 = Color32::from_rgb(0xF0, 0xB4, 0xB4);
/// 흐린 글자(설명, 묶음 이름, 버전)
pub const MUTED: Color32 = Color32::from_rgb(0x5A, 0x6B, 0x85);

pub const APP_BG: Color32 = Color32::from_rgb(0xF3, 0xF6, 0xFB);
/// 카드·메뉴의 테두리와 구분선
pub const LINE: Color32 = Color32::from_rgb(0xDC, 0xE3, 0xEE);
/// 카드 안의 옅은 회청색 칸(안내, 진행 기록, 끌어 놓는 자리)
pub const PANEL: Color32 = Color32::from_rgb(0xF6, 0xF8, 0xFC);
pub const ICON: Color32 = Color32::from_rgb(0x2F, 0x55, 0xB5);
/// 왼쪽 메뉴의 보통 글자와 마우스를 올린 줄 바탕
pub const NAV_TEXT: Color32 = Color32::from_rgb(0x33, 0x41, 0x5A);
pub const NAV_HOVER: Color32 = Color32::from_rgb(0xF1, 0xF4, 0xF9);
/// 위쪽 탭 묶음의 회색 바탕
pub const TABS_BG: Color32 = Color32::from_rgb(0xE6, 0xEC, 0xF5);

/// 한글 글꼴 후보. 앞에서부터 처음 찾은 것을 쓴다.
const KOREAN_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\malgun.ttf",
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/System/Library/Fonts/AppleSDGothicNeo.ttc",
];

/// 굵은 한글 글꼴 후보(런처 타일·제목). 없으면 보통 글꼴로 그린다.
const KOREAN_BOLD_FONTS: &[&str] =
    &[r"C:\Windows\Fonts\malgunbd.ttf", "/usr/share/fonts/truetype/nanum/NanumGothicBold.ttf"];

/// 굵은 글꼴을 넣었는지. 넣지 않은 이름의 글꼴 묶음을 쓰면 egui가 멈추므로 따로 기억한다.
static HAS_BOLD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// 굵은 글꼴. 굵은 한글 글꼴이 없으면 보통 글꼴.
pub fn bold(size: f32) -> FontId {
    if HAS_BOLD.get().copied().unwrap_or(false) {
        FontId::new(size, FontFamily::Name("bold".into()))
    } else {
        FontId::proportional(size)
    }
}

pub fn install(ctx: &egui::Context) {
    let bold = KOREAN_BOLD_FONTS.iter().find_map(|p| std::fs::read(p).ok());
    let _ = HAS_BOLD.set(bold.is_some());
    if let Some(bytes) = bold {
        ctx.add_font(FontInsert::new(
            "korean-bold",
            FontData::from_owned(bytes),
            vec![InsertFontFamily { family: FontFamily::Name("bold".into()), priority: FontPriority::Highest }],
        ));
    }
    if let Some(bytes) = KOREAN_FONTS.iter().find_map(|p| std::fs::read(p).ok()) {
        ctx.add_font(FontInsert::new(
            "korean",
            FontData::from_owned(bytes),
            vec![
                InsertFontFamily { family: FontFamily::Proportional, priority: FontPriority::Highest },
                InsertFontFamily { family: FontFamily::Monospace, priority: FontPriority::Lowest },
            ],
        ));
    }

    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(20.0)),
            (TextStyle::Body, FontId::proportional(14.5)),
            (TextStyle::Button, FontId::proportional(14.5)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 7.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 28.0;
        // 선택된 버튼·선택 영역은 옅은 파랑 바탕에 파란 테두리, 입력 칸 포커스 테두리도 파랑.
        style.visuals.selection.bg_fill = Color32::from_rgb(0xD9, 0xE5, 0xFB);
        style.visuals.selection.stroke = egui::Stroke::new(1.5, ACCENT);
        style.visuals.hyperlink_color = ACCENT;
        // 흰 카드 위에서도 입력 칸과 버튼이 보이도록 테두리와 바탕을 준다.
        style.visuals.extreme_bg_color = Color32::from_rgb(0xFB, 0xFC, 0xFE);
        style.visuals.text_edit_bg_color = Some(Color32::from_rgb(0xFB, 0xFC, 0xFE));
        let edge = egui::Stroke::new(1.0, Color32::from_rgb(0xC6, 0xD1, 0xE0));
        style.visuals.widgets.inactive.bg_stroke = edge;
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0xF4, 0xF7, 0xFB);
        style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xEC, 0xF2, 0xFC);
        style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, ACCENT);
        style.visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5, ACCENT);
        // 원장 창 같은 떠 있는 창도 흰 카드와 같은 바탕·테두리
        style.visuals.window_fill = Color32::WHITE;
        style.visuals.window_stroke = egui::Stroke::new(1.0, LINE);
        for w in
            [&mut style.visuals.widgets.inactive, &mut style.visuals.widgets.hovered, &mut style.visuals.widgets.active]
        {
            w.corner_radius = egui::CornerRadius::same(7);
        }
    });
}
