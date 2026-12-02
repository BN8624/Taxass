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

/// 한글 글꼴 후보. 앞에서부터 처음 찾은 것을 쓴다.
const KOREAN_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\malgun.ttf",
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/System/Library/Fonts/AppleSDGothicNeo.ttc",
];

pub fn install(ctx: &egui::Context) {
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
