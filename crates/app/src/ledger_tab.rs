//! 거래처 원장 대조 화면. 거래처별 초기이월과 계정별 원장 두 파일을 넣어 대조하고,
//! 잔액 유형별 거래처 목록·이상거래·코드 없는 전표를 보여 주며, 원장을 인쇄(A4 세로 HTML을
//! 기본 브라우저로 엶)하거나 전달용 엑셀로 저장한다. 원본 BN8624/ledger 웹 화면(app.js)의 동작을 따른다.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use ledger::Report;
use ledger::model::{Category, PostingReference, ResultRow};
use ledger::output::LineKind;

use crate::style;
use crate::widgets::won;

mod fetch;

const EXCEL_EXTENSIONS: [&str; 3] = ["xls", "xlsx", "xlsm"];
const CATEGORY_LABELS: [&str; 4] = ["마감월 발생분", "두 달 뒤 정산", "기초이월 그대로", "이상거래"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Typed,
    Anomaly,
    Unassigned,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AnomalyView {
    All,
    Truncation,
}

/// 목록 조건. 바뀌면 선택을 비운다(원본과 같음).
#[derive(Clone, PartialEq, Eq, Debug)]
struct Filter {
    view: View,
    anomaly: AnomalyView,
    search: String,
    /// 계정 키(코드, 없으면 이름). 비면 모든 계정.
    account: String,
    /// 잔액 유형. 없으면 전체(유형별 거래에서만 씀).
    category: Option<Category>,
}

impl Filter {
    /// 목록에 보일 줄인지(app.js `drawRows`와 같은 조건).
    fn shows(&self, row: &ResultRow) -> bool {
        let anomaly = self.view == View::Anomaly;
        let group = if anomaly { row.category == Category::Review } else { row.category != Category::Review };
        let search = self.search.trim().to_lowercase();
        group
            && (self.account.is_empty() || row.vendor.account.key() == self.account)
            && (anomaly || self.category.is_none_or(|c| row.category == c))
            && (!anomaly || self.anomaly == AnomalyView::All || !row.truncations.is_empty())
            && (search.is_empty()
                || format!("{} {}", row.vendor.name, row.vendor.code).to_lowercase().contains(&search))
    }
}

/// 원장 창에 띄운 거래처(같은 거래처 코드의 계정들)
struct VendorWindow {
    name: String,
    code: String,
    keys: Vec<String>,
    accounts: Vec<String>,
    current: usize,
}

/// 위하고에서 바로 받은 원장을 대조할 때 함께 쓰는 것
#[derive(Clone)]
struct Direct {
    request: ledger::DirectReview,
    /// 결과 안내 맨 앞에 붙는 시산표 대조 문장
    notes: Vec<String>,
    /// 요청한 계정이 모두 시산표와 같을 때만 그 계정 수
    matched: Option<usize>,
}

struct Review {
    report: Report,
    file_names: Vec<String>,
    filter: Filter,
    selected: BTreeSet<String>,
    vendor: Option<VendorWindow>,
    /// 시산표와 같은 계정 수와, 초록 줄로 대신할 안내 맨 앞 문장의 수
    trial: Option<(usize, usize)>,
}

impl Review {
    fn new(report: Report, files: &[PathBuf]) -> Self {
        // 처음 볼 탭: 유형별 거래가 있으면 그것, 코드 없음만 있으면 그것, 아니면 이상거래.
        let view = if report.rows.iter().any(|r| r.category != Category::Review) {
            View::Typed
        } else if !report.unassigned.is_empty() && report.rows.is_empty() {
            View::Unassigned
        } else {
            View::Anomaly
        };
        Self {
            report,
            file_names: files.iter().map(|p| file_name(p)).collect(),
            filter: Filter {
                view,
                anomaly: AnomalyView::All,
                search: String::new(),
                account: String::new(),
                category: None,
            },
            selected: BTreeSet::new(),
            vendor: None,
            trial: None,
        }
    }

    fn visible(&self) -> Vec<&ResultRow> {
        self.report.rows.iter().filter(|r| self.filter.shows(r)).collect()
    }

    /// 일괄 인쇄·엑셀 대상: 고른 원장, 없으면 지금 목록 전체.
    fn chosen_keys(&self) -> Vec<String> {
        if self.selected.is_empty() {
            self.visible().iter().map(|r| r.vendor.key()).collect()
        } else {
            self.selected.iter().cloned().collect()
        }
    }

    /// 전체 원장: 탭·선택과 상관없이 잔액이 남은 거래처 전체(유형별 거래 다음 이상거래).
    fn every_key(&self) -> Vec<String> {
        self.report.rows.iter().map(|r| r.vendor.key()).collect()
    }

    fn open_vendor(&mut self, row_key: &str) {
        let Some(row) = self.report.rows.iter().find(|r| r.vendor.key() == row_key) else { return };
        let same: Vec<&ResultRow> = self.report.rows.iter().filter(|r| r.vendor.code == row.vendor.code).collect();
        self.vendor = Some(VendorWindow {
            name: row.vendor.name.clone(),
            code: row.vendor.code.clone(),
            keys: same.iter().map(|r| r.vendor.key()).collect(),
            accounts: same.iter().map(|r| r.vendor.account.name().to_string()).collect(),
            current: same.iter().position(|r| r.vendor.key() == row_key).unwrap_or(0),
        });
    }
}

#[derive(Default)]
pub struct LedgerTab {
    wehago: Option<crate::payroll_link::Wehago>,
    diagnose: crate::diagnose::Panel,
    fetch: Option<fetch::Fetch>,
    companies: Vec<String>,
    /// 열린 화면 대신 업체·기수를 직접 적는다.
    manual: bool,
    company: String,
    company_code: String,
    gisu: String,
    /// 위하고에서 받은 두 파일의 요청과, 도우미가 합계잔액시산표와 맞춰 본 결과 문장(결과 안내 맨 앞에 붙인다).
    direct: Option<Direct>,
    files: Vec<PathBuf>,
    error: String,
    /// 저장·인쇄 결과 안내(잠깐 보인다)
    notice: Option<(String, f64)>,
    job: Option<Receiver<Result<Report, String>>>,
    review: Option<Review>,
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn blank_or_won(value: i64) -> String {
    if value == 0 { String::new() } else { won(value) }
}

fn category_colors(category: Category) -> (Color32, Color32) {
    match category {
        Category::Recent => (Color32::from_rgb(0xCC, 0xE8, 0xE4), Color32::from_rgb(0x0E, 0x4A, 0x45)),
        Category::TwoMonths => (Color32::from_rgb(0xDD, 0xE7, 0xF7), Color32::from_rgb(0x1F, 0x3F, 0x73)),
        Category::Opening => (Color32::from_rgb(0xFF, 0xF1, 0xDC), Color32::from_rgb(0x7A, 0x43, 0x00)),
        Category::Review => (Color32::from_rgb(0xFB, 0xE3, 0xE6), Color32::from_rgb(0x8A, 0x1C, 0x2B)),
    }
}

fn badge(ui: &mut egui::Ui, text: &str, (bg, fg): (Color32, Color32)) {
    egui::Frame::new().fill(bg).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
        ui.label(RichText::new(text).size(12.0).color(fg));
    });
}

fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).strong().color(Color32::WHITE)).fill(style::ACCENT)
}

/// 원본 행 위치(날짜 · 시트 n행, 초기이월이면 날짜 대신 `초기이월`)
fn source_text(report: &Report, posting: &PostingReference) -> String {
    let date = posting.date.map_or_else(|| "초기이월".to_string(), |d| d.to_string());
    format!("{date} · {} {}행", report.source_sheet(posting), posting.source.row)
}

impl LedgerTab {
    pub fn is_busy(&self) -> bool {
        self.job.is_some() || self.receiving()
    }

    /// 넣은 파일 받기(app.js `takeFiles`): 결과를 보고 있거나 두 개 이상이면 새로, 아니면 덧붙인다.
    fn take_files(&mut self, incoming: Vec<PathBuf>) {
        if incoming.is_empty() || self.is_busy() {
            return;
        }
        let excel = |p: &PathBuf| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| EXCEL_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        };
        if !incoming.iter().all(excel) {
            self.error = "엑셀 파일(.xls, .xlsx, .xlsm)을 넣으세요.".into();
            return;
        }
        if let Some(big) =
            incoming.iter().find(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > ledger::MAX_FILE as u64))
        {
            self.error = format!(
                "{}의 용량이 파일당 {}MB를 초과합니다. {}",
                file_name(big),
                ledger::MAX_FILE_MIB,
                ledger::TOO_LARGE_HINT
            );
            return;
        }
        let next = if incoming.len() >= 2 || self.review.is_some() {
            incoming
        } else {
            self.files.iter().cloned().chain(incoming).collect()
        };
        if next.len() > 2 {
            self.error = "파일 두 개를 넣으세요. 바꿀 파일은 ×를 눌러 빼세요.".into();
            return;
        }
        if next.len() == 2 && crate::paths::same_file(&next[0], &next[1]) {
            self.error = "같은 파일이 들어왔습니다. 두 종류의 원장을 하나씩 넣으세요.".into();
            return;
        }
        self.files = next;
        self.direct = None;
        self.review = None;
        self.error.clear();
    }

    fn start(&mut self, ctx: &egui::Context) {
        if self.is_busy() || self.files.len() != 2 {
            return;
        }
        // 새 대조를 읽기 전에 앞 결과를 놓아 큰 원장 두 개가 메모리를 함께 쓰지 않게 한다.
        self.review = None;
        self.error.clear();
        let files = self.files.clone();
        let direct = self.direct.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = match direct {
                Some(direct) => ledger::review_direct_paths(&files, &direct.request).map(|mut report| {
                    report.coverage.splice(0..0, direct.notes);
                    report
                }),
                None => ledger::review_paths(&files),
            }
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.job = Some(rx);
    }

    fn poll(&mut self) {
        let Some(rx) = &self.job else { return };
        match rx.try_recv() {
            Ok(Ok(report)) => {
                let mut review = Review::new(report, &self.files);
                review.trial = self.direct.as_ref().and_then(|d| Some((d.matched?, d.notes.len())));
                self.review = Some(review);
                self.job = None;
            }
            Ok(Err(message)) => {
                self.error = message;
                self.job = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.error = "원장 처리 중 오류가 발생했습니다.".into();
                self.job = None;
            }
        }
    }

    fn change_files(&mut self) {
        self.direct = None;
        self.files.clear();
        self.review = None;
        self.error.clear();
    }

    fn say(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.notice = Some((text.into(), ctx.input(|i| i.time) + 5.7));
    }

    fn report_error(&mut self, message: String) {
        if self.review.as_ref().is_some_and(|r| r.report.sources_changed()) {
            self.review = None;
        }
        self.error = message;
    }

    fn print(&mut self, keys: Vec<String>) {
        let Some(review) = &self.review else { return };
        if keys.is_empty() {
            return;
        }
        let result = ledger::print_page(&review.report, &keys)
            .and_then(|html| {
                review.report.check_output()?;
                Ok(html)
            })
            .map_err(|e| format!("{e:#}"))
            .and_then(|html| open_print_page(&html));
        self.error.clear();
        if let Err(message) = result {
            self.report_error(message);
        }
    }

    fn save(&mut self, ctx: &egui::Context, keys: Vec<String>) {
        self.save_with(ctx, keys, |name, dir| {
            let mut dialog = rfd::FileDialog::new()
                .set_title("거래처원장 엑셀 저장")
                .add_filter("Excel 통합 문서", &["xlsx"])
                .set_file_name(crate::paths::file_name_part(name));
            if let Some(dir) = dir {
                dialog = dialog.set_directory(dir);
            }
            dialog.save_file()
        });
    }

    fn save_with(
        &mut self,
        ctx: &egui::Context,
        keys: Vec<String>,
        choose: impl FnOnce(&str, Option<&Path>) -> Option<PathBuf>,
    ) {
        self.error.clear();
        let Some(review) = &self.review else { return };
        let (bytes, name) = match ledger::ledger_xlsx(&review.report, &keys) {
            Ok(out) => out,
            Err(e) => return self.report_error(format!("{e:#}")),
        };
        let Some(mut path) = choose(&name, self.files.first().and_then(|p| crate::paths::save_dir(p)).as_deref())
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("xlsx");
        }
        if self.files.iter().any(|source| crate::paths::same_file(&path, source)) {
            self.error = "넣은 원장 파일과 다른 이름으로 저장하세요.".into();
            return;
        }
        if let Err(e) = review.report.check_output() {
            return self.report_error(format!("{e:#}"));
        }
        match std::fs::write(&path, bytes) {
            Ok(()) => self.say(ctx, "엑셀 파일을 저장했습니다."),
            Err(e) => self.error = format!("엑셀 파일을 저장할 수 없습니다: {e}"),
        }
    }

    /// 받기와 대조의 소식 처리. 화면이 보이지 않아도 부른다. [EXT-D14]
    pub fn tick(&mut self, ctx: &egui::Context) {
        self.poll();
        self.poll_fetch(ctx);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() && self.review.as_ref().is_none_or(|r| r.vendor.is_none()) {
            self.take_files(dropped);
        }

        let mut action = None;
        // 거래처 원장 창이 열려 있으면 화면을 덮으므로 그 창 안에 보인다.
        if !self.error.is_empty() && self.review.as_ref().is_none_or(|r| r.vendor.is_none()) {
            crate::widgets::strip(ui, Some(false), &self.error, None);
            ui.add_space(6.0);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("위하고에서 받거나 엑셀 두 개를 넣어 거래처별 마감 잔액을 대조합니다.")
                    .color(style::MUTED),
            );
            if let Some(review) = &self.review {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("파일 바꾸기").clicked() {
                        action = Some(Action::ChangeFiles);
                    }
                    let any = !review.report.rows.is_empty() && !review.report.needs_company_confirmation();
                    if ui.add_enabled(any, egui::Button::new("전체 원장 엑셀 저장")).clicked() {
                        action = Some(Action::Save(review.every_key()));
                    }
                    if ui.add_enabled(any, egui::Button::new("전체 원장 인쇄")).clicked() {
                        action = Some(Action::Print(review.every_key()));
                    }
                });
            }
        });
        ui.add_space(6.0);

        // 알림은 원장 창 위에도 보이도록 화면 아래 가운데에 띄운다(원본의 알림 줄).
        if let Some((text, until)) = &self.notice {
            if ctx.input(|i| i.time) < *until {
                egui::Area::new(egui::Id::unique("ledger-notice"))
                    .order(egui::Order::Tooltip)
                    .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -28.0))
                    .show(&ctx, |ui| {
                        egui::Frame::new()
                            .fill(style::INK)
                            .corner_radius(8.0)
                            .inner_margin(egui::Margin::symmetric(16, 10))
                            .show(ui, |ui| {
                                ui.label(RichText::new(text).color(Color32::WHITE));
                            });
                    });
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            } else {
                self.notice = None;
            }
        }

        if self.review.is_some() {
            if let Some(a) = self.results_ui(ui) {
                action = Some(a);
            }
        } else {
            self.intake_ui(ui, &ctx);
            self.accounts_ui(&ctx);
        }
        if let Some(a) = self.vendor_window(&ctx) {
            action = Some(a);
        }

        match action {
            Some(Action::ConfirmCompany) => {
                if let Some(review) = &mut self.review
                    && let Err(e) = review.report.confirm_company()
                {
                    self.report_error(format!("{e:#}"));
                }
            }
            Some(Action::ChangeFiles) => self.change_files(),
            Some(Action::Print(keys)) => self.print(keys),
            Some(Action::Save(keys)) => self.save(&ctx, keys),
            None => {}
        }
    }

    fn intake_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let busy = self.is_busy();
        let hovering = !busy && ctx.input(|i| !i.raw.hovered_files.is_empty());
        egui::Frame::new()
            .fill(Color32::WHITE)
            .stroke(egui::Stroke::new(1.0, style::LINE))
            .corner_radius(14.0)
            .inner_margin(20.0)
            .show(ui, |ui| {
                ui.set_max_width(640.0);
                self.fetch_ui(ui);
                ui.add_space(10.0);
                let stroke = if hovering { style::ACCENT } else { Color32::from_rgb(0xA9, 0xBC, 0xDB) };
                let fill = if hovering { style::ACCENT_SOFT } else { style::PANEL };
                egui::Frame::new()
                    .fill(fill)
                    .stroke(egui::Stroke::new(2.0, stroke))
                    .corner_radius(8.0)
                    .inner_margin(18.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("직접 받기가 어려우면 엑셀 파일 두 개를 여기에 놓으세요")
                                    .font(style::bold(16.0)),
                            );
                            ui.label(RichText::new("거래처별 초기이월 · 계정별 원장").color(style::MUTED));
                            ui.add_space(4.0);
                            if ui.add_enabled(!busy, egui::Button::new("엑셀 선택")).clicked()
                                && let Some(picked) =
                                    rfd::FileDialog::new().add_filter("엑셀", &EXCEL_EXTENSIONS).pick_files()
                            {
                                self.take_files(picked);
                            }
                        });
                    });
                ui.add_space(8.0);
                let mut remove = None;
                for (i, path) in self.files.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(file_name(path)).on_hover_text(path.display().to_string());
                        if ui.add_enabled(!busy, egui::Button::new("×").small()).on_hover_text("빼기").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.direct = None;
                    self.files.remove(i);
                    self.error.clear();
                }
                ui.add_space(4.0);
                let label = if self.job.is_some() { "대조 중…" } else { "엑셀로 대조" };
                ui.horizontal(|ui| {
                    if ui.add_enabled(!busy && self.files.len() == 2, primary(label)).clicked() {
                        self.start(ctx);
                    }
                    if !busy && self.files.len() == 1 {
                        ui.label(RichText::new("← 엑셀을 하나 더 넣으면 켜집니다").small().color(style::MUTED));
                    }
                });
                if self.job.is_some() {
                    ui.spinner();
                }
            });
    }

    fn results_ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let review = self.review.as_mut()?;
        let mut action = None;
        let report = &review.report;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} · {} 기준 · 잔액 0원 제외 {}건",
                    report.company, report.period.end, report.zero
                ))
                .color(style::MUTED),
            );
            review.file_names.iter().for_each(|name| file_chip(ui, name));
        });
        if report.needs_company_confirmation() {
            ui.strong(format!("아래 데이터 탭에는 회사명이 없습니다. {} 자료가 맞는지 확인하세요.", report.company));
            for sheet in report.unmarked_sheets() {
                ui.label(sheet);
            }
            if ui.button("이 회사 자료로 포함").clicked() {
                action = Some(Action::ConfirmCompany);
            }
        }
        if let Some((count, _)) = review.trial {
            crate::widgets::strip(ui, Some(true), &format!("✓ 시산표와 {count}개 계정 잔액이 모두 같습니다."), None);
        }
        for line in report.coverage.iter().skip(review.trial.map_or(0, |(_, notes)| notes)) {
            ui.label(RichText::new(format!("· {line}")).color(Color32::from_rgb(0x7A, 0x43, 0x00)));
        }
        ui.add_space(6.0);

        let before = review.filter.clone();
        let typed = report.rows.iter().filter(|r| r.category != Category::Review).count();
        let anomalies = report.rows.len() - typed;
        let truncations: usize = report.rows.iter().map(|r| r.truncations.len()).sum();
        let unassigned = report.unassigned.len();

        egui::Frame::new()
            .fill(Color32::WHITE)
            .stroke(egui::Stroke::new(1.0, style::LINE))
            .corner_radius(14.0)
            .inner_margin(egui::Margin { left: 16, right: 16, top: 4, bottom: 12 })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let mut tab = |ui: &mut egui::Ui, view: View, text: String| {
                        let on = review.filter.view == view;
                        let rich = if on {
                            RichText::new(text).font(style::bold(15.0))
                        } else {
                            RichText::new(text).size(15.0)
                        };
                        if ui.add(egui::Button::selectable(on, rich)).clicked() {
                            review.filter.view = view;
                        }
                    };
                    tab(ui, View::Typed, format!("유형별 거래 {typed}"));
                    tab(ui, View::Anomaly, format!("이상거래 {anomalies}"));
                    if unassigned > 0 {
                        tab(ui, View::Unassigned, format!("코드 없음 {unassigned}"));
                    }
                });
                ui.separator();
                if review.filter.view == View::Unassigned {
                    unassigned_table(ui, &review.report);
                    return;
                }
                if review.filter.view == View::Anomaly {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut review.filter.anomaly, AnomalyView::All, "전체 이상거래");
                        ui.selectable_value(
                            &mut review.filter.anomaly,
                            AnomalyView::Truncation,
                            format!("절사 차액 확인 {truncations}건"),
                        );
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    crate::ime::hangul_edit(
                        ui,
                        egui::TextEdit::singleline(&mut review.filter.search)
                            .hint_text("거래처명 또는 코드 검색")
                            .desired_width(240.0),
                    );
                    let account_label = if review.filter.account.is_empty() {
                        "모든 계정".to_string()
                    } else {
                        review
                            .report
                            .balances
                            .keys()
                            .find(|a| a.key() == review.filter.account)
                            .map_or_else(|| review.filter.account.clone(), |a| a.name().to_string())
                    };
                    egui::ComboBox::from_id_salt("ledger-account").selected_text(account_label).width(180.0).show_ui(
                        ui,
                        |ui| {
                            ui.selectable_value(&mut review.filter.account, String::new(), "모든 계정");
                            for account in review.report.balances.keys() {
                                ui.selectable_value(
                                    &mut review.filter.account,
                                    account.key().to_string(),
                                    account.name(),
                                );
                            }
                        },
                    );
                    if review.filter.view == View::Typed {
                        ui.add_space(8.0);
                        ui.selectable_value(&mut review.filter.category, None, "전체");
                        for (category, label) in
                            [Category::Recent, Category::TwoMonths, Category::Opening].into_iter().zip(CATEGORY_LABELS)
                        {
                            ui.selectable_value(&mut review.filter.category, Some(category), label);
                        }
                    }
                });
                if review.filter != before {
                    review.selected.clear();
                }
                // 표가 선택(`selected`)을 고치는 동안에도 줄을 빌려 쓰도록 필드를 따로 빌린다.
                let visible: Vec<&ResultRow> = review.report.rows.iter().filter(|r| review.filter.shows(r)).collect();
                egui::Frame::new()
                    .fill(style::ACCENT_SOFT)
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let label = if review.selected.is_empty() {
                                format!("현재 목록 전체 원장 {}건", visible.len())
                            } else {
                                format!("선택 원장 {}건", review.selected.len())
                            };
                            ui.label(RichText::new(label).strong());
                            let any = !visible.is_empty() && !review.report.needs_company_confirmation();
                            if ui.add_enabled(any, primary("일괄 인쇄")).clicked() {
                                action = Some(Action::Print(review.chosen_keys()));
                            }
                            if ui.add_enabled(any, egui::Button::new("거래처원장만 엑셀 저장")).clicked() {
                                action = Some(Action::Save(review.chosen_keys()));
                            }
                        });
                    });
                ui.add_space(4.0);
                if visible.is_empty() {
                    let text =
                        if review.filter.anomaly == AnomalyView::Truncation && review.filter.view == View::Anomaly {
                            "이 조건에 해당하는 절사 차액이 없습니다."
                        } else {
                            "이 조건에 해당하는 거래처원장이 없습니다."
                        };
                    ui.label(RichText::new(text).color(style::MUTED));
                    return;
                }
                let truncation =
                    review.filter.view == View::Anomaly && review.filter.anomaly == AnomalyView::Truncation;
                let open = vendor_table(ui, &review.report, truncation, &visible, &mut review.selected);
                drop(visible);
                if let Some(key) = open {
                    review.open_vendor(&key);
                }
            });
        action
    }

    /// 원장 창: 날짜·적요·차변·대변·잔액, 월계·누계. 원장 인쇄와 전달용 엑셀은 이 거래처의 계정 전체.
    fn vendor_window(&mut self, ctx: &egui::Context) -> Option<Action> {
        let review = self.review.as_mut()?;
        let window = review.vendor.as_mut()?;
        let mut action = None;
        let mut close = false;
        let report = &review.report;
        let error = &self.error;
        let modal = egui::Modal::new(egui::Id::unique("ledger-vendor")).show(ctx, |ui| {
            ui.set_width(780.0);
            if !error.is_empty() {
                crate::widgets::strip(ui, Some(false), error, None);
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(&window.name).font(style::bold(20.0)).color(style::INK));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("닫기").clicked() {
                        close = true;
                    }
                });
            });
            ui.label(
                RichText::new(format!("{} · {} ~ {}", window.code, report.period.start, report.period.end))
                    .color(style::MUTED),
            );
            if window.accounts.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    for (i, account) in window.accounts.iter().enumerate() {
                        if ui.add(egui::Button::selectable(window.current == i, account.as_str())).clicked() {
                            window.current = i;
                        }
                    }
                });
            }
            ui.separator();
            let key = &window.keys[window.current];
            if let Some(row) = report.rows.iter().find(|r| &r.vendor.key() == key) {
                ledger_table(ui, &row.vendor);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!report.needs_company_confirmation(), primary("전달용 엑셀 저장")).clicked()
                    {
                        action = Some(Action::Save(window.keys.clone()));
                    }
                    if ui.add_enabled(!report.needs_company_confirmation(), egui::Button::new("원장 인쇄")).clicked()
                    {
                        action = Some(Action::Print(window.keys.clone()));
                    }
                });
            });
        });
        if close || modal.should_close() {
            review.vendor = None;
        }
        action
    }
}

enum Action {
    ConfirmCompany,
    ChangeFiles,
    Print(Vec<String>),
    Save(Vec<String>),
}

/// 거래처 표(목록에 보일 줄만 받는다). 누른 거래처의 원장 키를 돌려준다.
fn vendor_table(
    ui: &mut egui::Ui,
    report: &Report,
    truncation: bool,
    rows: &[&ResultRow],
    selected: &mut BTreeSet<String>,
) -> Option<String> {
    let mut open = None;
    let all = !selected.is_empty() && selected.len() == rows.len();
    let mut toggle_all = None;
    let mut toggles = Vec::new();
    let headers: [&str; 3] = if truncation {
        ["발생액 및 원본", "지급액 및 원본", "차액"]
    } else {
        ["잔액 유형", "마감 잔액", "확인 사유"]
    };
    // 절사 보기는 한 거래처에 대응이 여러 개면 줄을 나눈다.
    let lines: Vec<(usize, Option<usize>)> = if truncation {
        rows.iter().enumerate().flat_map(|(i, r)| (0..r.truncations.len()).map(move |t| (i, Some(t)))).collect()
    } else {
        (0..rows.len()).map(|i| (i, None)).collect()
    };
    let heights = lines.iter().map(|&(i, t)| match t {
        Some(t) => {
            let n = rows[i].truncations[t].charges.len().max(1);
            22.0 + 18.0 * n as f32
        }
        None => 30.0,
    });
    let mut table = TableBuilder::new(ui)
        .id_salt("ledger-vendors")
        .striped(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(32.0))
        .column(Column::remainder().at_least(180.0).clip(true))
        .column(Column::exact(140.0))
        .column(Column::exact(if truncation { 220.0 } else { 140.0 }))
        .column(Column::exact(if truncation { 220.0 } else { 130.0 }))
        .column(Column::exact(if truncation { 110.0 } else { 260.0 }).clip(true));
    table = table.min_scrolled_height(200.0).auto_shrink([false, false]);
    table
        .header(30.0, |mut header| {
            header.col(|ui| {
                let mut checked = all;
                if ui.checkbox(&mut checked, "").on_hover_text("목록의 원장 전체 선택").changed() {
                    toggle_all = Some(checked);
                }
            });
            header.col(|ui| {
                ui.strong("거래처");
            });
            header.col(|ui| {
                ui.strong("계정과목");
            });
            for (i, h) in headers.iter().enumerate() {
                header.col(|ui| {
                    if i == 0 || (!truncation && i == 2) {
                        ui.strong(*h);
                    } else {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.strong(*h);
                        });
                    }
                });
            }
        })
        .body(|body| {
            body.heterogeneous_rows(heights, |mut table_row| {
                let (i, t) = lines[table_row.index()];
                let row = rows[i];
                let key = row.vendor.key();
                let first = t.is_none_or(|t| t == 0);
                table_row.col(|ui| {
                    if first {
                        let mut checked = selected.contains(&key);
                        if ui.checkbox(&mut checked, "").changed() {
                            toggles.push((key.clone(), checked));
                        }
                    }
                });
                table_row.col(|ui| {
                    if first {
                        if ui.link(RichText::new(&row.vendor.name).strong()).on_hover_text("원장 열기").clicked() {
                            open = Some(key.clone());
                        }
                        ui.label(RichText::new(&row.vendor.code).small().color(style::MUTED));
                    }
                });
                table_row.col(|ui| {
                    if first {
                        ui.label(row.vendor.account.name());
                    }
                });
                match t {
                    Some(t) => {
                        let entry = &row.truncations[t];
                        table_row.col(|ui| money_with_sources(ui, report, entry.accrued, &entry.charges));
                        table_row
                            .col(|ui| money_with_sources(ui, report, entry.paid, std::slice::from_ref(&entry.payment)));
                        table_row.col(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(format!("{}원", won(entry.difference())));
                            });
                        });
                    }
                    None => {
                        table_row.col(|ui| {
                            badge(ui, CATEGORY_LABELS[row.category as usize - 1], category_colors(row.category));
                        });
                        table_row.col(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(format!("{}원", won(row.balance)));
                            });
                        });
                        table_row.col(|ui| {
                            ui.label(RichText::new(&row.reason).color(style::MUTED)).on_hover_text(&row.reason);
                        });
                    }
                }
            });
        });
    match toggle_all {
        Some(true) => *selected = rows.iter().map(|r| r.vendor.key()).collect(),
        Some(false) => selected.clear(),
        None => {}
    }
    for (key, on) in toggles {
        if on {
            selected.insert(key);
        } else {
            selected.remove(&key);
        }
    }
    open
}

fn money_with_sources(ui: &mut egui::Ui, report: &Report, amount: i64, sources: &[PostingReference]) {
    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(format!("{}원", won(amount)));
        for source in sources {
            ui.label(RichText::new(source_text(report, source)).small().color(style::MUTED));
        }
    });
}

/// 코드 없음: 거래처 코드가 빠진 전표의 원본 행
fn unassigned_table(ui: &mut egui::Ui, report: &Report) {
    TableBuilder::new(ui)
        .id_salt("ledger-unassigned")
        .striped(true)
        .auto_shrink([false, false])
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(110.0).clip(true))
        .column(Column::exact(50.0))
        .column(Column::exact(130.0).clip(true))
        .column(Column::remainder().at_least(120.0).clip(true))
        .columns(Column::exact(100.0), 3)
        .column(Column::exact(110.0).clip(true))
        .header(28.0, |mut header| {
            for (i, h) in ["계정과목", "날짜", "원장 거래처명", "적요", "차변", "대변", "계정 원장 잔액", "원본 행"]
                .into_iter()
                .enumerate()
            {
                header.col(|ui| {
                    if (4..7).contains(&i) {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.strong(h);
                        });
                    } else {
                        ui.strong(h);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(26.0, report.unassigned.len(), |mut row| {
                let entry = &report.unassigned[row.index()];
                let tx = &entry.transaction;
                row.col(|ui| {
                    ui.label(entry.account.name());
                });
                row.col(|ui| {
                    ui.label(tx.date.format("%m-%d").to_string());
                });
                row.col(|ui| {
                    ui.label(if entry.name.is_empty() { "—" } else { entry.name.as_str() });
                });
                row.col(|ui| {
                    ui.label(&tx.memo).on_hover_text(&tx.memo);
                });
                for value in [blank_or_won(tx.debit), blank_or_won(tx.credit), won(entry.balance)] {
                    row.col(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(value);
                        });
                    });
                }
                row.col(|ui| {
                    ui.label(format!("{} {}행", report.source_sheet_name(tx.source), tx.source.row));
                });
            });
        });
}

/// 원장 창의 표. 월계·누계 줄은 회색 바탕.
fn ledger_table(ui: &mut egui::Ui, vendor: &ledger::model::Vendor) {
    let lines = ledger::output::ledger_lines(vendor);
    let shaded = Color32::from_rgb(0xE6, 0xEB, 0xF2);
    TableBuilder::new(ui)
        .id_salt("ledger-lines")
        .striped(false)
        .max_scroll_height(460.0)
        .min_scrolled_height(460.0)
        .auto_shrink([false, true])
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(60.0))
        .column(Column::remainder().at_least(220.0).clip(true))
        .columns(Column::exact(120.0), 3)
        .header(28.0, |mut header| {
            for (i, h) in ["날짜", "적요", "차변", "대변", "잔액"].into_iter().enumerate() {
                header.col(|ui| {
                    if i >= 2 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.strong(h);
                        });
                    } else {
                        ui.strong(h);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(24.0, lines.len(), |mut row| {
                let line = &lines[row.index()];
                let total = matches!(line.kind, LineKind::Month | LineKind::Cumulative);
                let label = match line.kind {
                    LineKind::Month => "월계",
                    LineKind::Cumulative => "누계",
                    _ => line.memo,
                };
                let cells = [
                    line.date.map_or_else(String::new, |d| d.format("%m-%d").to_string()),
                    label.to_string(),
                    blank_or_won(line.debit),
                    blank_or_won(line.credit),
                    line.balance.map_or_else(String::new, won),
                ];
                for (i, text) in cells.into_iter().enumerate() {
                    row.col(|ui| {
                        if total {
                            ui.painter().rect_filled(ui.max_rect().expand2(egui::vec2(4.0, 2.0)), 0.0, shaded);
                        }
                        let rich = if total { RichText::new(text).strong() } else { RichText::new(text) };
                        if i >= 2 {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(rich);
                            });
                        } else {
                            ui.label(rich);
                        }
                    });
                }
            });
        });
}

/// 인쇄 HTML을 임시 폴더에 쓰고 기본 브라우저로 연다. 한 시간 지난 인쇄 파일은 지운다.
fn open_print_page(html: &str) -> Result<(), String> {
    let dir = std::env::temp_dir().join("Taxass").join("print");
    std::fs::create_dir_all(&dir).map_err(|e| format!("인쇄 파일을 만들 수 없습니다: {e}"))?;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if old.is_some_and(|age| age.as_secs() > 3600) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let path = dir.join(format!("거래처원장_인쇄_{stamp}.html"));
    std::fs::write(&path, html).map_err(|e| format!("인쇄 파일을 만들 수 없습니다: {e}"))?;
    open_with_default_app(&path)
}

#[cfg(windows)]
fn open_with_default_app(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let verb = wide("open".as_ref());
    let file = wide(path.as_os_str());
    // SAFETY: 두 문자열은 0으로 끝나고 호출 동안 살아 있다.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as usize > 32 {
        Ok(())
    } else {
        Err("인쇄 화면을 기본 브라우저로 열 수 없습니다.".into())
    }
}

#[cfg(not(windows))]
fn open_with_default_app(path: &Path) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("인쇄 화면을 열 수 없습니다: {e}"))
}

/// 줄바꿈 배치 안의 `Frame`은 다음 줄로 넘어가지 않고 남은 폭에 글자를 접어 세로로 길어진다. 폭을 먼저 재서 넘긴다.
fn file_chip(ui: &mut egui::Ui, name: &str) {
    let text = egui::WidgetText::from(RichText::new(name).size(13.0));
    let wide = Some(egui::TextWrapMode::Extend);
    let galley = text.into_galley(ui, wide, f32::INFINITY, egui::TextStyle::Body);
    if galley.size().x + 22.0 > ui.available_size_before_wrap().x {
        ui.end_row();
    }
    egui::Frame::new()
        .fill(Color32::WHITE)
        .stroke(egui::Stroke::new(1.0, style::LINE))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| ui.add(egui::Label::new(galley).wrap_mode(egui::TextWrapMode::Extend)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_file_names_move_to_the_next_row_instead_of_folding() {
        let names = [
            "가상문화교육원 가상지점(가상일)-계정별원장-20260101-20261231.xlsx",
            "가상문화교육원 가상지점(가상일)-거래처별초기이월-20260101-20261231.xlsx",
        ];
        for width in [640., 900., 1300.] {
            let ctx = egui::Context::default();
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.)));
            let mut height = 0.;
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| {
                height = ui
                    .horizontal_wrapped(|ui| {
                        ui.label("가상문화교육원 가상지점(가상일) · 2026-12-31 기준 · 잔액 0원 제외 1건");
                        names.iter().for_each(|n| file_chip(ui, n));
                    })
                    .response
                    .rect
                    .height();
            });
            out.textures_delta.clear();
            assert!(height < 100., "폭 {width}: 높이 {height}");
            let mut rows = vec![];
            for s in &out.shapes {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.job.text.ends_with(".xlsx")
                {
                    rows.push(t.galley.rows.len());
                    assert!(t.pos.x + t.galley.size().x <= width, "폭 {width}");
                }
            }
            assert_eq!(rows, [1, 1], "폭 {width}");
        }
    }

    #[test]
    fn won_puts_commas_and_keeps_the_sign() {
        assert_eq!(won(0), "0");
        assert_eq!(won(1_234_567), "1,234,567");
        assert_eq!(won(-5_500), "-5,500");
        assert_eq!(blank_or_won(0), "");
    }

    fn filter(view: View) -> Filter {
        Filter { view, anomaly: AnomalyView::All, search: String::new(), account: String::new(), category: None }
    }

    #[test]
    fn take_files_appends_until_two_and_rejects_more_or_the_same_file() {
        let dir = std::env::temp_dir().join(format!("taxass-ledger-tab-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.xlsx");
        let b = dir.join("b.xlsx");
        let c = dir.join("c.xlsx");
        for p in [&a, &b, &c] {
            std::fs::write(p, b"x").unwrap();
        }
        let mut tab = LedgerTab::default();
        tab.take_files(vec![dir.join("메모.txt")]);
        assert_eq!(tab.error, "엑셀 파일(.xls, .xlsx, .xlsm)을 넣으세요.");
        tab.take_files(vec![a.clone()]);
        tab.take_files(vec![b.clone()]);
        assert_eq!(tab.files, [a.clone(), b.clone()]);
        assert!(tab.error.is_empty());
        tab.take_files(vec![c.clone()]);
        assert_eq!(tab.error, "파일 두 개를 넣으세요. 바꿀 파일은 ×를 눌러 빼세요.");
        assert_eq!(tab.files.len(), 2);
        // 두 개를 한꺼번에 넣으면 새로 바꾼다.
        tab.take_files(vec![c.clone(), a.clone()]);
        assert_eq!(tab.files, [c.clone(), a.clone()]);
        tab.files.clear();
        tab.take_files(vec![a.clone(), a.clone()]);
        assert_eq!(tab.error, "같은 파일이 들어왔습니다. 두 종류의 원장을 하나씩 넣으세요.");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn filters_follow_the_original_list() {
        use ledger::model::{Account, BalanceSide, Vendor};
        let row = |code: &str, name: &str, account: &str, category: Category| ResultRow {
            vendor: Vendor {
                account: Account { code: account.into(), name: format!("계정{account}"), side: BalanceSide::Debit },
                code: code.into(),
                name: name.into(),
                opening: 0,
                opening_source: None,
                transactions: Vec::new(),
            },
            category,
            balance: 1,
            buckets: [0; 4],
            reason: String::new(),
            truncations: Vec::new(),
        };
        let recent = row("000001", "가상상사", "108", Category::Recent);
        let opening = row("000002", "가상물산", "251", Category::Opening);
        let review = row("000003", "가상기공", "108", Category::Review);

        let typed = filter(View::Typed);
        assert!(typed.shows(&recent) && typed.shows(&opening) && !typed.shows(&review));
        let anomaly = filter(View::Anomaly);
        assert!(!anomaly.shows(&recent) && anomaly.shows(&review));
        // 절사 차액 보기는 대응이 있는 줄만.
        let truncation = Filter { anomaly: AnomalyView::Truncation, ..filter(View::Anomaly) };
        assert!(!truncation.shows(&review));

        let by_account = Filter { account: "251".into(), ..filter(View::Typed) };
        assert!(!by_account.shows(&recent) && by_account.shows(&opening));
        let by_category = Filter { category: Some(Category::Recent), ..filter(View::Typed) };
        assert!(by_category.shows(&recent) && !by_category.shows(&opening));
        // 잔액 유형은 이상거래 탭에서 쓰지 않는다.
        let anomaly_category = Filter { category: Some(Category::Recent), ..filter(View::Anomaly) };
        assert!(anomaly_category.shows(&review));
        let by_code = Filter { search: " 000002 ".into(), ..filter(View::Typed) };
        assert!(!by_code.shows(&recent) && by_code.shows(&opening));
        let by_name = Filter { search: "상사".into(), ..filter(View::Typed) };
        assert!(by_name.shows(&recent) && !by_name.shows(&opening));
    }
}

#[cfg(test)]
#[path = "ledger_company_tests.rs"]
mod company_tests;
