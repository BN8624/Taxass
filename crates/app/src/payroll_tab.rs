//! 급여·소득 집계 화면. 원천 파일 선택, 월별 미리보기, 인원·퇴사 검토, 저장.
//!
//! 신고서·연말 조정 칸(D1, H23~H25, I23·J23)은 결과 엑셀에서 사람이 채우므로 앱에서 받지 않는다.

// 월 번호(1~12)를 원본과 같은 첨자로 쓴다.
#![allow(clippy::needless_range_loop)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText};
use payroll::{LABELS, Ledger, Review, Sheet, num, num_opt};

use crate::style;

/// 미리보기에 보이는 급여 열(결과 양식의 열 번호). 사람이 판단할 부분은 급여뿐이고,
/// 일용직·사업소득·기타소득은 원천 자료 그대로 결과 엑셀에 들어가므로 화면에 표로 띄우지 않는다.
const PREVIEW_COLS: [usize; 10] = [2, 3, 5, 6, 7, 8, 9, 10, 11, 12];

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Sources,
    Summary,
}

/// 인원·퇴사 검토 화면의 판단(적용 전)
struct ReviewDraft {
    draft: Review,
    only_flagged: bool,
}

pub struct PayrollTab {
    files: BTreeMap<String, Sheet>,
    ledger: Option<Ledger>,
    amended: bool,
    view: View,
    status: String,
    edit: Option<ReviewDraft>,
}

impl Default for PayrollTab {
    fn default() -> Self {
        Self {
            files: BTreeMap::new(),
            ledger: None,
            amended: false,
            view: View::Sources,
            status: "같은 사업장·연도의 월별 급여대장 12개를 선택하세요. 일용직·사업소득·기타소득은 자료가 있는 것만 추가합니다."
                .into(),
            edit: None,
        }
    }
}

fn alert(text: &str) {
    rfd::MessageDialog::new().set_title("파일 확인").set_description(text).set_level(rfd::MessageLevel::Warning).show();
}

fn confirm(text: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title("급여·소득 집계")
        .set_description(text)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn records(has: bool, n: i64) -> String {
    if has { format!("{n}건") } else { "미입력".into() }
}

impl PayrollTab {
    fn monthly_count(files: &BTreeMap<String, Sheet>) -> usize {
        files.values().filter(|s| s.kind == payroll::MONTHLY).count()
    }

    /// 원본 `Import`: 파일을 읽어 자리(월·유형)에 넣고, 12개월이 모이면 집계한다.
    pub fn import(&mut self, paths: Vec<PathBuf>, expected: Option<&str>) {
        if paths.is_empty() {
            return;
        }
        let list = match paths.iter().map(|p| Sheet::read(p)).collect::<Result<Vec<_>, _>>() {
            Ok(l) => l,
            Err(e) => return alert(&e),
        };
        if let Some(kind) = expected
            && list.iter().any(|s| s.kind != kind)
        {
            return alert(&format!("{kind} 원천 파일을 선택하세요."));
        }
        let mut slots: Vec<String> = list.iter().map(Sheet::slot).collect();
        slots.sort();
        slots.dedup();
        if slots.len() != list.len() {
            return alert("같은 월의 급여대장 또는 같은 유형의 집계 파일을 중복 선택했습니다.");
        }
        let full_batch = list.iter().filter(|s| s.kind == payroll::MONTHLY).count() == 12;
        let mut next =
            if full_batch && Self::monthly_count(&self.files) > 0 { BTreeMap::new() } else { self.files.clone() };
        for s in list {
            next.insert(s.slot(), s);
        }
        let result = if Self::monthly_count(&next) == 12 {
            let sources: Vec<Sheet> = next.values().cloned().collect();
            match Ledger::build(&sources) {
                Ok(l) => Some(l),
                Err(e) => return alert(&e),
            }
        } else {
            None
        };
        if self.amended && !confirm("원천 자료를 교체하면 입력한 보완값이 초기화됩니다. 계속할까요?")
        {
            return;
        }
        self.files = next;
        self.ledger = result;
        self.amended = false;
        self.edit = None;
        match &self.ledger {
            None => {
                self.status = format!("{}개 선택됨. 남은 월별 급여대장을 추가하세요.", self.files.len());
            }
            Some(l) => {
                self.status = format!(
                    "급여대장 12개월 · 일용직 {} · 사업소득 {} · 기타소득 {}   |   월별 집계를 저장할 수 있습니다.",
                    records(l.has_daily, l.day_records),
                    records(l.has_business, l.biz_records),
                    records(l.has_other, l.other_records)
                );
                self.view = View::Summary;
            }
        }
    }

    /// 선택 사항인 유형(일용직·사업소득·기타소득)을 뺀다.
    fn remove(&mut self, kind: &str) {
        if self.amended && !confirm("원천 자료를 바꾸면 입력한 보완값이 초기화됩니다. 계속할까요?")
        {
            return;
        }
        let mut next = self.files.clone();
        next.remove(kind);
        self.ledger = if Self::monthly_count(&next) == 12 {
            let sources: Vec<Sheet> = next.values().cloned().collect();
            match Ledger::build(&sources) {
                Ok(l) => Some(l),
                Err(e) => return alert(&e),
            }
        } else {
            None
        };
        self.files = next;
        self.amended = false;
        self.edit = None;
    }

    fn pick(&mut self, expected: Option<&str>) {
        let title = match expected {
            None => "원천 엑셀 선택".to_string(),
            Some(k) => format!("{k} 엑셀 선택"),
        };
        let dialog = rfd::FileDialog::new().set_title(&title).add_filter("Excel 통합 문서", &["xlsx"]);
        let paths = if expected.is_none() || expected == Some(payroll::MONTHLY) {
            dialog.pick_files().unwrap_or_default()
        } else {
            dialog.pick_file().into_iter().collect()
        };
        self.import(paths, expected);
    }

    fn save(&mut self) {
        let Some(ledger) = &self.ledger else { return };
        let year = if ledger.year == 0 { "급여소득".to_string() } else { ledger.year.to_string() };
        let mut dialog = rfd::FileDialog::new()
            .set_title("결과 엑셀 저장")
            .add_filter("Excel 통합 문서", &["xlsx"])
            .set_file_name(format!("최종결과물_{year}.xlsx"));
        if let Some(dir) = self.files.values().next().and_then(|s| s.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(mut path) = dialog.save_file() else { return };
        if path.extension().is_none() {
            path.set_extension("xlsx");
        }
        let sources: Vec<Sheet> = self.files.values().cloned().collect();
        match payroll::save(&path, ledger, &sources, true) {
            Ok(()) => {
                self.status = format!("저장 완료 · {}", file_name(&path));
                rfd::MessageDialog::new()
                    .set_title("급여·소득 집계")
                    .set_description(format!(
                        "결과를 저장했습니다.\n{}\n\n원천에 없는 항목은 ‘작성 안내’에서 확인하세요.",
                        path.display()
                    ))
                    .set_level(rfd::MessageLevel::Info)
                    .show();
            }
            Err(e) => alert(&e),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() && self.edit.is_none() {
            self.import(dropped, None);
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());

        if self.edit.is_some() {
            self.edit_ui(ui);
            return;
        }

        ui.add_space(6.0);
        ui.label(RichText::new(&self.status).color(style::MUTED));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.view, View::Sources, RichText::new("원천 파일").strong());
            let summary = ui.add_enabled(
                self.ledger.is_some(),
                egui::Button::selectable(self.view == View::Summary, RichText::new("월별 집계").strong()),
            );
            if summary.clicked() {
                self.view = View::Summary;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = self.ledger.is_some();
                let save =
                    egui::Button::new(RichText::new("결과 엑셀 저장").strong().color(Color32::WHITE)).fill(style::TEAL);
                if ui.add_enabled(ready, save).clicked() {
                    self.save();
                }
                if ui.add_enabled(ready, egui::Button::new("인원·퇴사 검토")).clicked() {
                    self.open_edit();
                }
            });
        });
        ui.separator();
        match self.view {
            View::Sources => self.sources_ui(ui, hovering),
            View::Summary => self.summary_ui(ui),
        }
    }

    fn sources_ui(&mut self, ui: &mut egui::Ui, hovering: bool) {
        let stroke = if hovering {
            egui::Stroke::new(2.0, style::TEAL)
        } else {
            egui::Stroke::new(1.0, Color32::from_gray(190))
        };
        egui::Frame::new()
            .fill(if hovering { Color32::from_rgb(228, 242, 240) } else { Color32::WHITE })
            .stroke(stroke)
            .corner_radius(8.0)
            .inner_margin(16.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let pick_all = egui::Button::new(RichText::new("엑셀 파일 선택").strong().color(Color32::WHITE)).fill(style::TEAL);
                if ui.add(pick_all).clicked() {
                    self.pick(None);
                }
                ui.label(RichText::new("파일을 한꺼번에 끌어 놓거나 유형별로 나누어 선택하세요.").small().color(style::MUTED));
                ui.add_space(8.0);
                let mut action: Option<(bool, &'static str)> = None; // (선택이면 true, 유형)
                egui::Grid::new("payroll-sources").num_columns(3).spacing([16.0, 10.0]).show(ui, |ui| {
                    for kind in payroll::TYPES {
                        ui.label(RichText::new(kind).strong());
                        let group: Vec<&Sheet> = self.files.values().filter(|s| s.kind == kind).collect();
                        let text = if group.is_empty() {
                            RichText::new("선택 전").color(style::MUTED)
                        } else if kind == payroll::MONTHLY {
                            let mut months: Vec<u32> = group.iter().map(|s| s.month).collect();
                            months.sort_unstable();
                            let list = months.iter().map(|m| format!("{m}월")).collect::<Vec<_>>().join(", ");
                            RichText::new(format!("{} / 12개월   ·   {list}", group.len())).color(style::INK)
                        } else {
                            RichText::new(file_name(&group[0].path)).color(style::INK)
                        };
                        let has = !group.is_empty();
                        ui.add(egui::Label::new(text).truncate());
                        ui.horizontal(|ui| {
                            if ui.button("선택").clicked() {
                                action = Some((true, kind));
                            }
                            if kind != payroll::MONTHLY && has && ui.button("빼기").clicked() {
                                action = Some((false, kind));
                            }
                        });
                        ui.end_row();
                    }
                });
                match action {
                    Some((true, kind)) => self.pick(Some(kind)),
                    Some((false, kind)) => self.remove(kind),
                    None => {}
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new("급여대장의 월은 파일명 끝의 연월(사업장명-YYYYMM.xlsx)로 구분합니다. 다른 소득 자료는 유형별로 한 개씩 추가할 수 있습니다.")
                        .small()
                        .color(style::MUTED),
                );
            });
    }

    fn summary_ui(&mut self, ui: &mut egui::Ui) {
        let Some(ledger) = &self.ledger else { return };
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("payroll-summary").striped(true).min_col_width(64.0).spacing([14.0, 6.0]).show(ui, |ui| {
                ui.label(RichText::new("월").strong());
                for c in PREVIEW_COLS {
                    ui.label(RichText::new(LABELS[c - 1]).strong().small());
                }
                ui.end_row();
                for m in 1..=12 {
                    ui.label(format!("{m}월"));
                    for c in PREVIEW_COLS {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(num_opt(ledger.v[m][c]));
                        });
                    }
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!(
                    "일용직 {} · 사업소득 {} · 기타소득 {}은(는) 원천 자료 그대로 결과 엑셀에 들어갑니다.",
                    records(ledger.has_daily, ledger.day_records),
                    records(ledger.has_business, ledger.biz_records),
                    records(ledger.has_other, ledger.other_records)
                ))
                .small()
                .color(style::MUTED),
            );
            ui.label(
                RichText::new(
                    "급여 인원은 지급액이 있는 사원만 셉니다. 휴직·재입사·연말 퇴사처럼 판단이 필요한 경우는 ‘인원·퇴사 검토’에서 확인하세요.",
                )
                .small()
                .color(style::MUTED),
            );
        });
    }

    fn open_edit(&mut self) {
        let Some(l) = &self.ledger else { return };
        self.edit = Some(ReviewDraft { draft: l.review.clone(), only_flagged: false });
    }

    fn edit_ui(&mut self, ui: &mut egui::Ui) {
        let Some(ledger) = self.ledger.clone() else {
            self.edit = None;
            return;
        };
        let mut close: Option<bool> = None;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("인원·퇴사 검토").size(18.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = egui::Button::new(RichText::new("적용").strong().color(Color32::WHITE)).fill(style::TEAL);
                if ui.add(ok).clicked() {
                    close = Some(true);
                }
                if ui.button("취소").clicked() {
                    close = Some(false);
                }
                let edit = self.edit.as_mut().expect("검토 화면");
                if ui.button("원래 추정으로").clicked() {
                    edit.draft = ledger.default_review.clone();
                }
                ui.checkbox(&mut edit.only_flagged, "확인 필요한 사원만");
            });
        });
        ui.label(
            RichText::new(
                "칸을 누르면 그 달 급여 인원에 넣거나 뺍니다(색칠된 칸이 인원). 퇴사월은 사원마다 고릅니다. \
                 주황색 사원은 급여대장만으로 판단하기 어려운 경우입니다(이름에 마우스를 올리면 이유가 보입니다).",
            )
            .color(style::MUTED),
        );
        ui.separator();

        let edit = self.edit.as_mut().expect("검토 화면");
        let totals = ledger.review_totals(&edit.draft);
        let base = ledger.review_totals(&ledger.default_review);
        let orange = Color32::from_rgb(196, 110, 0);
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("payroll-review").striped(true).spacing([4.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new("사원코드").strong().small());
                ui.label(RichText::new("성명").strong().small());
                ui.label(RichText::new("퇴사").strong().small());
                for m in 1..=12 {
                    ui.vertical_centered(|ui| ui.label(RichText::new(format!("{m}월")).strong().small()));
                }
                ui.label(RichText::new("확인할 점").strong().small());
                ui.end_row();

                for (i, e) in ledger.employees.iter().enumerate() {
                    let flags = e.flags();
                    if edit.only_flagged && flags.is_empty() {
                        continue;
                    }
                    let changed = edit.draft.counted[i] != ledger.default_review.counted[i]
                        || edit.draft.exit[i] != ledger.default_review.exit[i];
                    let name_color = if !flags.is_empty() { orange } else { style::INK };
                    ui.label(RichText::new(&e.code).color(name_color));
                    let name = if changed { format!("{} ✎", e.name) } else { e.name.clone() };
                    let note = flags.iter().map(|f| f.describe()).collect::<Vec<_>>().join("\n");
                    let name_label = ui.label(RichText::new(name).color(name_color).strong());
                    if !note.is_empty() {
                        name_label.on_hover_text(&note);
                    }
                    let current = edit.draft.exit[i];
                    let label = |x: Option<u32>| x.map_or("계속 근무".to_string(), |m| format!("{m}월 퇴사"));
                    egui::ComboBox::from_id_salt(("exit", i)).selected_text(label(current)).width(96.0).show_ui(
                        ui,
                        |ui| {
                            ui.selectable_value(&mut edit.draft.exit[i], None, label(None));
                            for m in e.listed() {
                                ui.selectable_value(&mut edit.draft.exit[i], Some(m), label(Some(m)));
                            }
                        },
                    );
                    for m in 1..=12usize {
                        let Some(row) = e.months[m] else {
                            ui.vertical_centered(|ui| ui.label(RichText::new("·").color(Color32::from_gray(190))));
                            continue;
                        };
                        let counted = edit.draft.counted[i][m];
                        let is_exit = edit.draft.exit[i] == Some(m as u32);
                        let pay = num(row.gross);
                        let mut text = RichText::new(if is_exit { format!("{pay} 퇴") } else { pay });
                        text = if counted {
                            text.color(style::INK)
                        } else {
                            text.color(Color32::from_gray(150)).strikethrough()
                        };
                        let mut button = egui::Button::new(text.small())
                            .fill(if counted { Color32::from_rgb(204, 232, 228) } else { Color32::WHITE })
                            .min_size(egui::vec2(88.0, 24.0));
                        if is_exit {
                            button = button.stroke(egui::Stroke::new(1.5, style::ERROR));
                        }
                        let mut tip = format!("{m}월 지급액 {}원", num(row.gross));
                        if row.vehicle != 0 {
                            tip.push_str(&format!(" · 자가운전 {}원", num(row.vehicle)));
                        }
                        tip.push_str(&format!(" · 소득세 {}원 · 지방소득세 {}원", num(row.tax[0]), num(row.tax[1])));
                        if row.refund() {
                            tip.push_str(" (환급)");
                        }
                        tip.push_str(&format!("\n누적 지급액(자가운전 제외) {}원", num(e.cumulative(m as u32))));
                        tip.push_str(if counted {
                            "\n누르면 인원에서 뺍니다."
                        } else {
                            "\n누르면 인원에 넣습니다."
                        });
                        if ui.add(button).on_hover_text(tip).clicked() {
                            edit.draft.counted[i][m] = !counted;
                        }
                    }
                    ui.label(RichText::new(note.replace('\n', " / ")).small().color(orange));
                    ui.end_row();
                }

                // 월 합계(바뀐 값은 청록색)
                let summary = |ui: &mut egui::Ui, title: &str, now: &[i64; 13], before: &[i64; 13]| {
                    ui.label("");
                    ui.label(RichText::new(title).strong().small());
                    ui.label("");
                    for m in 1..=12 {
                        let color = if now[m] != before[m] { style::TEAL } else { style::INK };
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(num(now[m])).strong().color(color))
                        });
                    }
                    ui.end_row();
                };
                summary(ui, "급여 인원", &totals.count, &base.count);
                summary(ui, "퇴사 인원", &totals.exits, &base.exits);
                summary(ui, "퇴사 누적급여", &totals.exit_pay, &base.exit_pay);
            });
        });

        match close {
            Some(true) => {
                let draft = self.edit.take().expect("검토 화면").draft;
                if let Some(l) = &mut self.ledger {
                    self.amended = draft != l.default_review;
                    l.apply_review(draft);
                }
                self.view = View::Summary;
                self.status = if self.amended {
                    "검토 결과를 반영했습니다. 결과 엑셀을 저장하세요.".into()
                } else {
                    "원래 추정대로 집계합니다. 결과 엑셀을 저장하세요.".into()
                };
            }
            Some(false) => self.edit = None,
            None => {}
        }
    }
}
