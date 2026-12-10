//! 글꼴과 색. 한글은 Windows의 맑은 고딕을 우선 쓰고, 없으면 시스템 글꼴 대체에 맡긴다.

use eframe::egui::{
    self, Color32, FontData, FontFamily, FontId, TextStyle,
    epaint::text::{FontInsert, FontPriority, InsertFontFamily},
};

pub const INK: Color32 = Color32::from_rgb(27, 48, 55);
pub const TEAL: Color32 = Color32::from_rgb(20, 99, 93);
pub const ERROR: Color32 = Color32::from_rgb(190, 40, 60);
pub const OK: Color32 = Color32::from_rgb(20, 120, 80);
pub const MUTED: Color32 = Color32::from_rgb(100, 110, 115);

/// 화면 틀(런처 띠·왼쪽 메뉴)의 짙은 청록과 그 위의 글자 색
pub const SIDEBAR: Color32 = Color32::from_rgb(0x17, 0x34, 0x31);
pub const SIDEBAR_ON: Color32 = TEAL;
pub const SIDEBAR_HOVER: Color32 = Color32::from_rgb(0x21, 0x44, 0x3F);
pub const SIDEBAR_TEXT: Color32 = Color32::from_rgb(0xDC, 0xE9, 0xE7);
pub const SIDEBAR_MUTED: Color32 = Color32::from_rgb(0x9F, 0xC2, 0xBD);
/// 왼쪽 메뉴 로고 선 색
pub const LOGO_LIGHT: Color32 = Color32::from_rgb(0x7F, 0xD1, 0xC4);
/// 도구 화면 바탕
pub const APP_BG: Color32 = Color32::from_rgb(0xF4, 0xF8, 0xF8);
/// 화면 틀의 구분선
pub const LINE: Color32 = Color32::from_rgb(0xD5, 0xE1, 0xE2);

/// 런처 홈(확정 시안: 밝은 바탕, 흰 카드, 파란 아이콘)
pub const HOME_BG: Color32 = Color32::from_rgb(0xF3, 0xF6, 0xFB);
pub const HOME_LINE: Color32 = Color32::from_rgb(0xDC, 0xE3, 0xEE);
pub const HOME_INK: Color32 = Color32::from_rgb(0x1A, 0x24, 0x33);
pub const HOME_BLUE: Color32 = Color32::from_rgb(0x2B, 0x5B, 0xD7);
pub const HOME_ICON: Color32 = Color32::from_rgb(0x2F, 0x55, 0xB5);
pub const HOME_ICON_BG: Color32 = Color32::from_rgb(0xEA, 0xF1, 0xFD);
pub const HOME_ARROW: Color32 = Color32::from_rgb(0x5A, 0x6B, 0x85);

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
        // 선택된 버튼·선택 영역은 옅은 청록 바탕에 진한 청록 글자, 입력 칸 포커스 테두리도 청록.
        style.visuals.selection.bg_fill = Color32::from_rgb(204, 232, 228);
        style.visuals.selection.stroke = egui::Stroke::new(1.5, TEAL);
        style.visuals.hyperlink_color = TEAL;
        // 흰 카드 위에서도 입력 칸과 버튼이 보이도록 테두리와 바탕을 준다.
        style.visuals.extreme_bg_color = Color32::from_rgb(250, 252, 252);
        style.visuals.text_edit_bg_color = Some(Color32::from_rgb(250, 252, 252));
        let edge = egui::Stroke::new(1.0, Color32::from_rgb(182, 200, 203));
        style.visuals.widgets.inactive.bg_stroke = edge;
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(240, 245, 245);
        style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, TEAL);
        style.visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5, TEAL);
    });
}
