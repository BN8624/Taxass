//! 건별산출 화면. 원본 건별_v5.0.html과 같은 입력 항목을 같은 기본값으로 보여 준다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use cpc::{Failure, PreparedOutput, Request, RunResult, TermInput};
use eframe::egui::{self, Color32, RichText};

mod receive;

use self::receive::{Receive, Source};
use crate::cpc_presets::{Preset, PresetStore};
use crate::style;
use crate::widgets::{self, Notice, amount_edit, amount_error, amount_note, amount_value, digits_edit};

const EXCEL_EXTENSIONS: [&str; 3] = ["xlsx", "xlsm", "xls"];
/// 기록 줄에서 문제를 뜻하는 표시(원본 그대로)
const TROUBLE: [&str; 4] = ["❌", "🛑", "⚠️", "🚨"];
const UNITS: [i64; 4] = [10, 100, 1000, 10000];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Term,
    Month,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum TermMode {
    #[default]
    Off,
    Split,
    Whole,
}

/// 한 기의 금액 입력. 원본처럼 예정·확정과 일괄 값을 따로 두어, 방식을 바꿔도 다른 방식의 값이 넘어가지 않는다.
#[derive(Default)]
struct TermFields {
    mode: TermMode,
    preliminary: String,
    final_: String,
    whole: String,
}

impl TermFields {
    /// 원본 버튼: 두 방식은 서로 배타적이며, 켜진 방식을 다시 누르면 꺼진다.
    fn toggle(&mut self, mode: TermMode) {
        self.mode = if self.mode == mode { TermMode::Off } else { mode };
    }

    fn input(&self) -> TermInput {
        match self.mode {
            TermMode::Off => TermInput::Off,
            TermMode::Split => {
                TermInput::Split { preliminary: amount_value(&self.preliminary), final_: amount_value(&self.final_) }
            }
            TermMode::Whole => TermInput::Whole(amount_value(&self.whole)),
        }
    }
}

struct Job {
    cancel: Arc<AtomicBool>,
    rx: Receiver<RunResult<PreparedOutput>>,
}

struct LogLine {
    time: String,
    text: String,
}

pub struct CpcTab {
    /// 직접 넣은 엑셀. 지금 쓸 원본은 `source_file`로 읽는다.
    file: Option<PathBuf>,
    receive: Receive,
    taxable: bool,
    tab: Tab,
    term1: TermFields,
    term2: TermFields,
    months: [String; 12],
    unit_250: bool,
    unit: i64,
    min_amount: String,
    max_amount: String,
    item: String,
    base_account: String,
    other_account: String,
    tax_code: String,
    logs: Vec<LogLine>,
    job: Option<Job>,
    /// 기간별 결과를 로그에 보여 준 뒤 저장 창을 띄울 결과(남은 화면 그리기 횟수)
    pending_save: Option<(PreparedOutput, u8)>,
    /// 업체별 기본값: 업체 목록은 부가세 집계의 업체 설정과 같다. 비어 있으면 업체를 고르지 않은 것.
    presets: PresetStore,
    companies: Vec<String>,
    company: String,
    /// 지금 칸의 값이 어디서 왔는지 업체 줄에 보여 줄 안내
    preset_note: String,
    /// 업체 설정 파일을 읽지 못한 오류(읽으면 지운다)
    companies_error: Option<String>,
    notice: Option<Notice>,
    /// 마지막으로 저장한 결과의 업체·조건. 화면 값이 이와 달라지면 저장 완료 줄을 지운다.
    saved: Option<(String, Request)>,
}

impl Default for CpcTab {
    fn default() -> Self {
        let mut tab = Self::blank();
        tab.refresh_companies();
        tab
    }
}

impl CpcTab {
    /// 처음 기본값만 든 화면(업체 목록을 읽지 않는다)
    fn blank() -> Self {
        Self {
            file: None,
            receive: Receive::default(),
            taxable: true,
            tab: Tab::Term,
            term1: TermFields::default(),
            term2: TermFields::default(),
            months: Default::default(),
            unit_250: false,
            unit: 1000,
            min_amount: String::new(),
            max_amount: String::new(),
            item: "건축자재".into(),
            base_account: "401".into(),
            other_account: "101".into(),
            tax_code: "14".into(),
            logs: Vec::new(),
            job: None,
            pending_save: None,
            presets: PresetStore::new(crate::paths::cpc_presets()),
            companies: Vec::new(),
            company: String::new(),
            preset_note: String::new(),
            companies_error: None,
            notice: None,
            saved: None,
        }
    }
}

fn now() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

fn is_excel(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXCEL_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn save_after_choosing(prepared: &PreparedOutput, choose: impl FnOnce() -> Option<PathBuf>) -> Result<bool, String> {
    let Some(mut target) = choose() else { return Ok(false) };
    if target.extension().is_none() {
        target.set_extension("xlsx");
    }
    if crate::paths::same_file(&target, prepared.source()) {
        return Err("원본 엑셀과 다른 이름으로 저장하세요. 다시 실행하면 같은 결과가 나옵니다.".into());
    }
    prepared.write_if_current(&target)?;
    Ok(true)
}

fn section(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style()).fill(Color32::WHITE).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

impl CpcTab {
    pub fn is_busy(&self) -> bool {
        self.working() || self.receive.busy()
    }

    fn working(&self) -> bool {
        self.job.is_some() || self.pending_save.is_some()
    }

    fn source_file(&self) -> Option<&PathBuf> {
        match self.receive.source {
            Source::Wehago => self.receive.file(),
            Source::Excel => self.file.as_ref(),
        }
    }

    fn log(&mut self, text: impl Into<String>) {
        self.logs.push(LogLine { time: now(), text: text.into() });
    }

    fn set_taxable(&mut self, taxable: bool) {
        self.taxable = taxable;
        if self.company.is_empty() {
            self.tax_code = if taxable { "14" } else { "20" }.into();
            self.item = if taxable { "건축자재" } else { "본인부담액" }.into();
        } else {
            self.load_preset();
        }
        self.rebuild_received();
    }

    pub fn refresh_companies(&mut self) {
        let store = vat::SettingsStore::new(crate::paths::companies());
        match store.load_all() {
            Ok(all) => {
                self.companies = all.into_keys().collect();
                self.companies_error = None;
            }
            // 읽지 못하면 목록을 그대로 두고 알린다.
            Err(e) => self.companies_error = Some(format!("⚠️ 업체 목록을 읽지 못했습니다. {e}")),
        }
        if !self.company.is_empty() && !self.companies.contains(&self.company) {
            self.company.clear();
            self.preset_note.clear();
        }
    }

    fn current_preset(&self) -> Preset {
        Preset {
            item: self.item.clone(),
            tax_code: self.tax_code.clone(),
            base_account: self.base_account.clone(),
            other_account: self.other_account.clone(),
            unit: self.unit,
            min_amount: self.min_amount.clone(),
            max_amount: self.max_amount.clone(),
        }
    }

    /// 고른 업체의 과세·면세 기본값을 칸에 채운다. 기억한 값이 없으면 처음 기본값을 쓴다.
    fn load_preset(&mut self) {
        let mode = if self.taxable { "과세" } else { "면세" };
        let preset = match self.presets.get(&self.company, self.taxable) {
            Ok(Some(p)) => {
                self.preset_note = format!("이 업체의 {mode} 매출에 마지막으로 쓴 값을 불러왔습니다.");
                p
            }
            found => {
                self.preset_note = match found {
                    Err(e) => format!("⚠️ 기본값을 넣었습니다. {e}"),
                    _ => format!("기억한 {mode} 값이 없어 기본값을 넣었습니다. 실행에 성공하면 이 값을 기억합니다."),
                };
                let mut p = CpcTab::blank().current_preset();
                p.tax_code = if self.taxable { "14" } else { "20" }.into();
                p.item = if self.taxable { "건축자재" } else { "본인부담액" }.into();
                p
            }
        };
        self.item = preset.item;
        self.tax_code = preset.tax_code;
        self.base_account = preset.base_account;
        self.other_account = preset.other_account;
        self.unit = if UNITS.contains(&preset.unit) { preset.unit } else { 1000 };
        self.min_amount = preset.min_amount;
        self.max_amount = preset.max_amount;
    }

    fn remember_preset(&mut self) {
        if self.company.is_empty() {
            return;
        }
        match self.presets.save(&self.company, self.taxable, &self.current_preset()) {
            Ok(()) => self.log(format!("💾 {} 업체의 옵션을 기억했습니다.", self.company)),
            Err(e) => self.log(format!("⚠️ {e}")),
        }
    }

    fn unit_250_active(&self) -> bool {
        self.tab == Tab::Month && !self.taxable && self.unit_250
    }

    pub fn choose_file(&mut self, path: PathBuf) {
        if self.is_busy() {
            return;
        }
        if !is_excel(&path) {
            self.notice = Notice::bad(".xlsx, .xlsm 또는 .xls 엑셀 파일만 선택할 수 있습니다.");
            return;
        }
        self.notice = None;
        self.receive.source = Source::Excel;
        self.file = Some(path);
    }

    fn request(&self, source: &Path) -> Request {
        let periods = match self.tab {
            Tab::Term => cpc::term_periods(self.term1.input(), self.term2.input()),
            Tab::Month => {
                let mut amounts = [0i64; 12];
                for (a, text) in amounts.iter_mut().zip(&self.months) {
                    *a = amount_value(text);
                }
                cpc::month_periods(&amounts)
            }
        };
        Request {
            file_name: file_name(source),
            taxable: self.taxable,
            periods,
            covered: match self.receive.source {
                Source::Wehago => self.receive.covered(),
                Source::Excel => None,
            },
            unit_250: self.unit_250_active(),
            unit: self.unit,
            min_amount: amount_value(&self.min_amount),
            max_amount: amount_value(&self.max_amount),
            item: self.item.clone(),
            tax_code: self.tax_code.clone(),
            base_account: self.base_account.clone(),
            other_account: self.other_account.clone(),
        }
    }

    fn inputs(&self) -> Option<(String, Request)> {
        Some((self.company.clone(), self.request(self.source_file()?)))
    }

    /// 지금 쓰는 금액 칸 가운데 금액이 아닌 글이 있는지. 고르지 않은 구분의 칸은 계산에 쓰지 않으므로 보지 않는다.
    fn bad_amount(&self) -> bool {
        let mut used: Vec<&String> = match self.tab {
            Tab::Term => [&self.term1, &self.term2]
                .into_iter()
                .flat_map(|t| match t.mode {
                    TermMode::Off => vec![],
                    TermMode::Split => vec![&t.preliminary, &t.final_],
                    TermMode::Whole => vec![&t.whole],
                })
                .collect(),
            Tab::Month => self.months.iter().collect(),
        };
        if !self.unit_250_active() {
            used.extend([&self.min_amount, &self.max_amount]);
        }
        used.into_iter().any(|text| amount_error(text).is_some())
    }

    fn start(&mut self, ctx: &egui::Context) {
        self.start_with(ctx, crate::vat_tab::confirm);
    }

    fn start_with(&mut self, ctx: &egui::Context, ask: impl FnOnce(&str, &str) -> bool) {
        if self.bad_amount() {
            return;
        }
        let Some(source) = self.source_file().cloned() else {
            self.notice = Notice::bad(match self.receive.source {
                Source::Wehago => "먼저 위하고에서 카드 매출을 받아 주세요.",
                Source::Excel => "원본 엑셀 파일을 선택해 주세요.",
            });
            return;
        };
        let req = self.request(&source);
        if req.total() <= 0 {
            self.notice = Notice::bad("배분할 금액을 입력해 주세요.");
            return;
        }
        if self.receive.source == Source::Wehago {
            if self.receive.differs() {
                self.notice = Notice::bad(receive::DIFFERS);
                return;
            }
            if !self.receive.matched() && !ask("월계 대조 못 함", receive::UNCHECKED) {
                return;
            }
        }
        self.notice = None;
        self.saved = None;
        self.logs.clear();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let flag = cancel.clone();
        let path = source;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = cpc::prepare_file(&req, &path, &|| flag.load(Ordering::Relaxed));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.job = Some(Job { cancel, rx });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        // 저장 창은 화면을 멈추므로, 기간별 결과가 로그에 그려진 다음에 띄운다.
        if let Some((out, frames)) = self.pending_save.take() {
            if frames > 0 {
                self.pending_save = Some((out, frames - 1));
                ctx.request_repaint();
            } else {
                self.save(&out);
            }
            return;
        }
        let Some(job) = &self.job else { return };
        match job.rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(TryRecvError::Disconnected) => {
                self.job = None;
                self.log("❌ 오류: 처리 중 예기치 않게 멈췄습니다.");
                self.notice = Notice::bad("처리 중 예기치 않게 멈췄습니다. 다시 실행해 주세요.");
            }
            Ok(result) => {
                self.job = None;
                for line in result.logs {
                    self.log(line);
                }
                match result.outcome {
                    Ok(out) => {
                        for note in &out.output.notes {
                            self.log(note);
                        }
                        self.log("📊 기간별 결과");
                        for p in &out.output.periods {
                            self.log(format!("   {}", p.describe()));
                        }
                        self.pending_save = Some((out, 2));
                        ctx.request_repaint();
                    }
                    Err(Failure::Cancelled) => {}
                    Err(Failure::Input(msg) | Failure::Error(msg)) => {
                        self.notice = Notice::bad(msg);
                    }
                }
            }
        }
    }

    fn save(&mut self, prepared: &PreparedOutput) {
        let out = &prepared.output;
        let mut dialog = rfd::FileDialog::new()
            .set_title("결과 엑셀 저장")
            .set_file_name(&out.file_name)
            .add_filter("엑셀 통합 문서", &["xlsx"]);
        // 받은 자료는 앱 폴더에 있어 저장할 곳으로 권하지 않는다.
        if self.receive.source == Source::Excel
            && let Some(dir) = prepared.source().parent()
        {
            dialog = dialog.set_directory(dir);
        }
        match save_after_choosing(prepared, || dialog.save_file()) {
            Ok(false) => {
                self.log("저장을 취소했습니다. 다시 실행하면 같은 결과가 나옵니다.");
            }
            Ok(true) => {
                self.log("🎉 작업 성공!");
                self.remember_preset();
                self.saved = self.inputs();
                self.notice = Notice::ok(format!(
                    "결과 엑셀을 저장했습니다.  합계 {}원 · {}건",
                    cpc::js::group(out.sum),
                    out.count
                ));
            }
            Err(msg) => {
                self.log(format!("❌ 오류: {msg}"));
                self.notice = Notice::bad(msg);
            }
        }
    }

    fn save_logs(&mut self) {
        let name = format!("건별산출_로그_{}.txt", chrono::Local::now().format("%Y-%m-%d"));
        let Some(path) = rfd::FileDialog::new().set_file_name(&name).add_filter("텍스트", &["txt"]).save_file()
        else {
            return;
        };
        let mut text = String::from("=== 건별산출 작업 로그 ===\n");
        for l in &self.logs {
            text.push_str(&format!("[{}] {}\n", l.time, l.text));
        }
        if let Err(e) = std::fs::write(&path, text) {
            self.notice = Notice::bad(format!("기록을 저장할 수 없습니다: {e}"));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let busy = self.is_busy();

        // 끌어 놓은 파일: 처리 중에는 받지 않는다.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(first) = dropped.into_iter().next() {
            self.choose_file(first);
        }
        let hovering = !busy && ctx.input(|i| !i.raw.hovered_files.is_empty());

        if self.notice.as_ref().is_some_and(|n| n.good) && self.inputs() != self.saved {
            self.notice = None;
        }
        // 실행 단추가 아래쪽에 있어, 알림은 스크롤되지 않는 자리에 둔다.
        if let Some(notice) = &self.notice {
            notice.ui(ui);
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(640.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.add_space(6.0);
                    ui.add_enabled_ui(!busy, |ui| self.company_section(ui));
                    self.file_section(ui, busy, hovering);
                    ui.add_enabled_ui(!busy, |ui| {
                        self.amount_section(ui);
                        self.option_section(ui);
                    });
                    self.run_section(ui, &ctx);
                    self.log_section(ui);
                });
            });
        });
    }

    fn company_section(&mut self, ui: &mut egui::Ui) {
        section(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("업체");
                let mut picked = self.company.clone();
                egui::ComboBox::from_id_salt("cpc-company")
                    .width(260.0)
                    .selected_text(if picked.is_empty() { "선택 안 함".to_string() } else { picked.clone() })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut picked, String::new(), "선택 안 함");
                        for c in &self.companies {
                            ui.selectable_value(&mut picked, c.clone(), c);
                        }
                    });
                if picked != self.company {
                    self.company = picked;
                    if self.company.is_empty() {
                        self.preset_note.clear();
                    } else {
                        self.load_preset();
                    }
                    self.company_changed();
                }
            });
            let note = if let Some(e) = &self.companies_error {
                e.as_str()
            } else if self.company.is_empty() {
                if self.companies.is_empty() {
                    "업체는 부가세 집계의 업체 설정에서 추가합니다. 업체를 고르면 품명·계정·유형·단위·금액을 기억합니다."
                } else {
                    "업체를 고르면 그 업체가 마지막으로 쓴 품명·계정·유형·단위·금액을 채웁니다."
                }
            } else {
                self.preset_note.as_str()
            };
            ui.label(RichText::new(note).small().color(style::MUTED));
        });
    }

    fn file_section(&mut self, ui: &mut egui::Ui, busy: bool, hovering: bool) {
        let stroke = if hovering {
            egui::Stroke::new(2.0, style::ACCENT)
        } else {
            egui::Stroke::new(1.0, Color32::from_gray(190))
        };
        egui::Frame::new()
            .fill(if hovering { style::ACCENT_SOFT } else { Color32::WHITE })
            .stroke(stroke)
            .corner_radius(8.0)
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        let source = &mut self.receive.source;
                        ui.radio_value(source, Source::Wehago, RichText::new("위하고에서 받기").strong());
                        ui.add_space(16.0);
                        ui.radio_value(source, Source::Excel, RichText::new("엑셀 직접 넣기").strong());
                    });
                });
                ui.add_space(6.0);
                if self.receive.source == Source::Wehago {
                    self.receive_ui(ui);
                    return;
                }
                ui.horizontal(|ui| {
                    let pick = ui.add_enabled(!busy, egui::Button::new(RichText::new("엑셀 선택").strong()));
                    if pick.clicked()
                        && let Some(p) = rfd::FileDialog::new().add_filter("엑셀", &EXCEL_EXTENSIONS).pick_file()
                    {
                        self.choose_file(p);
                    }
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("버튼으로 선택하거나 엑셀 파일을 여기에 끌어 놓으세요.")
                                .small()
                                .color(style::MUTED),
                        );
                        match &self.file {
                            Some(p) => ui.label(RichText::new(file_name(p)).strong().color(style::ACCENT)),
                            None => ui.label(RichText::new("파일 없음").color(style::MUTED)),
                        };
                    });
                });
            });
    }

    fn amount_section(&mut self, ui: &mut egui::Ui) {
        section(ui, |ui| {
            ui.horizontal(|ui| {
                let mut taxable = self.taxable;
                ui.radio_value(&mut taxable, true, RichText::new("과세 매출").strong());
                ui.add_space(16.0);
                ui.radio_value(&mut taxable, false, RichText::new("면세 매출").strong());
                if taxable != self.taxable {
                    self.set_taxable(taxable);
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Term, RichText::new("기수별").strong());
                ui.selectable_value(&mut self.tab, Tab::Month, RichText::new("월별").strong());
            });
            ui.add_space(4.0);
            match self.tab {
                Tab::Term => {
                    term_ui(ui, "1기", &mut self.term1);
                    ui.add_space(4.0);
                    term_ui(ui, "2기", &mut self.term2);
                }
                Tab::Month => {
                    if !self.taxable {
                        ui.checkbox(&mut self.unit_250, "[면세] 1,000원 시작 + 250원 단위 + 자투리");
                    }
                    let field = ((ui.available_width() - 2.0 * 44.0 - 3.0 * 8.0) / 2.0).max(120.0);
                    for pair in 0..6 {
                        ui.horizontal(|ui| {
                            for i in [pair * 2, pair * 2 + 1] {
                                ui.add_sized([44.0, 24.0], egui::Label::new(format!("{}월", i + 1)));
                                amount_edit(ui, &mut self.months[i], "0", field);
                            }
                        });
                        amount_note(ui, [pair * 2, pair * 2 + 1].map(|i| self.months[i].as_str()));
                    }
                }
            }
        });
    }

    fn option_section(&mut self, ui: &mut egui::Ui) {
        let fixed = self.unit_250_active();
        section(ui, |ui| {
            egui::Grid::new("options").num_columns(4).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("단위");
                ui.add_enabled_ui(!fixed, |ui| {
                    egui::ComboBox::from_id_salt("unit").selected_text(cpc::js::group(self.unit)).show_ui(ui, |ui| {
                        for u in UNITS {
                            ui.selectable_value(&mut self.unit, u, cpc::js::group(u));
                        }
                    });
                });
                ui.label("품명");
                crate::ime::hangul_edit(ui, egui::TextEdit::singleline(&mut self.item).desired_width(180.0));
                ui.end_row();

                ui.label("최소금액");
                ui.add_enabled_ui(!fixed, |ui| amount_edit(ui, &mut self.min_amount, "미입력=자동", 160.0));
                ui.label("최대금액");
                ui.add_enabled_ui(!fixed, |ui| amount_edit(ui, &mut self.max_amount, "예: 350,000", 180.0));
                ui.end_row();
            });
            if !fixed {
                amount_note(ui, [self.min_amount.as_str(), &self.max_amount]);
            }
            ui.horizontal(|ui| {
                ui.label("계정");
                digits_edit(ui, &mut self.base_account, 52.0);
                ui.label("/");
                digits_edit(ui, &mut self.other_account, 52.0);
                ui.add_space(16.0);
                ui.label("유형");
                digits_edit(ui, &mut self.tax_code, 40.0);
            });
            if fixed {
                ui.label(
                    RichText::new("250원 모드에서는 단위·최소·최대금액을 쓰지 않습니다.").small().color(style::MUTED),
                );
            }
        });
    }

    fn run_section(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.add_space(4.0);
        let size = egui::vec2(ui.available_width(), 42.0);
        if self.working() {
            let stop = egui::Button::new(RichText::new("멈추기").strong().color(Color32::WHITE)).fill(style::ERROR);
            if ui.add_sized(size, stop).clicked()
                && let Some(job) = &self.job
            {
                job.cancel.store(true, Ordering::Relaxed);
                self.log("🛑 비상정지! 작업을 안전하게 멈춥니다...");
            }
        } else {
            let run =
                egui::Button::new(RichText::new("실행").strong().size(16.0).color(Color32::WHITE)).fill(style::ACCENT);
            let bad = self.bad_amount();
            if ui.add_enabled_ui(!bad && !self.receive.busy(), |ui| ui.add_sized(size, run).clicked()).inner {
                self.start(ctx);
            }
            if bad {
                ui.label(RichText::new("빨간 금액 칸을 고치면 실행할 수 있습니다.").small().color(style::MUTED));
            }
        }
    }

    fn log_section(&mut self, ui: &mut egui::Ui) {
        if self.logs.is_empty() {
            return;
        }
        ui.add_space(4.0);
        // 저장 창을 띄우기 전에 기간별 결과를 볼 수 있게, 저장을 마칠 때까지는 펴 둔다.
        let trouble = self.logs.iter().any(|l| TROUBLE.iter().any(|m| l.text.contains(m)));
        let open = trouble || self.is_busy() || self.saved.is_none();
        section(ui, |ui| {
            widgets::record(ui, "cpc-log", self.logs.len(), open, |ui| {
                if ui.small_button("기록 저장").clicked() {
                    self.save_logs();
                }
                egui::ScrollArea::vertical().max_height(180.0).stick_to_bottom(true).show(ui, |ui| {
                    for l in &self.logs {
                        let color = if TROUBLE.iter().any(|m| l.text.contains(m)) {
                            style::ERROR
                        } else if ["✅", "🎉"].iter().any(|m| l.text.contains(m)) {
                            style::OK
                        } else {
                            style::INK
                        };
                        ui.label(RichText::new(format!("[{}] {}", l.time, l.text)).small().color(color));
                    }
                });
            });
        });
    }
}

fn term_ui(ui: &mut egui::Ui, label: &str, term: &mut TermFields) {
    egui::Frame::new().fill(style::PANEL).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("■ {label}")).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let whole = term.mode == TermMode::Whole;
                if ui.add(egui::Button::selectable(whole, "일괄").frame_when_inactive(true)).clicked() {
                    term.toggle(TermMode::Whole);
                }
                let split = term.mode == TermMode::Split;
                if ui.add(egui::Button::selectable(split, "예정/확정").frame_when_inactive(true)).clicked() {
                    term.toggle(TermMode::Split);
                }
            });
        });
        match term.mode {
            TermMode::Off => {}
            TermMode::Split => {
                amount_row(ui, "예정", &mut term.preliminary);
                amount_row(ui, "확정", &mut term.final_);
            }
            TermMode::Whole => amount_row(ui, "일괄", &mut term.whole),
        }
    });
}

fn amount_row(ui: &mut egui::Ui, label: &str, text: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([44.0, 24.0], egui::Label::new(RichText::new(label).small().color(style::MUTED)));
        amount_edit(ui, text, "0", ui.available_width());
    });
    amount_note(ui, [text.as_str()]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_that_is_not_an_amount_blocks_the_run_only_where_it_is_used() {
        let ctx = egui::Context::default();
        let seen = |tab: &mut CpcTab| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200., 1400.))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| tab.ui(ui));
            out.textures_delta.clear();
            format!("{:?}", out.shapes)
        };
        let mut tab = CpcTab::blank();
        tab.tab = Tab::Month;
        tab.months[0] = "1,000,000".into();
        assert!(!tab.bad_amount() && !seen(&mut tab).contains("빨간 금액 칸"));
        tab.months[1] = "-1,000".into();
        let text = seen(&mut tab);
        assert!(text.contains("-1,000") && text.contains("숫자와 쉼표만") && text.contains("빨간 금액 칸"));
        tab.start(&ctx);
        assert!(tab.bad_amount() && tab.job.is_none() && tab.notice.is_none());
        tab.tab = Tab::Term;
        assert!(!tab.bad_amount());
        tab.min_amount = "1,000.50".into();
        assert!(tab.bad_amount());
        (tab.tab, tab.taxable, tab.unit_250) = (Tab::Month, false, true);
        tab.months[1].clear();
        assert!(!tab.bad_amount(), "250원 모드는 최소·최대금액을 쓰지 않는다");
    }

    #[test]
    fn each_term_mode_keeps_its_own_amounts_like_the_original() {
        // 원본은 예정·확정과 일괄 값을 따로 둔다. 예정에 적은 금액이 일괄로 넘어가면 안 된다.
        let mut term = TermFields::default();
        term.toggle(TermMode::Split);
        term.preliminary = "1,000,000".into();
        term.final_ = "2,000,000".into();
        term.toggle(TermMode::Whole);
        assert!(matches!(term.input(), TermInput::Whole(0)));
        term.whole = "5,000,000".into();
        term.toggle(TermMode::Split);
        assert!(matches!(term.input(), TermInput::Split { preliminary: 1_000_000, final_: 2_000_000 }));
        term.toggle(TermMode::Split);
        assert!(matches!(term.input(), TermInput::Off));
        term.toggle(TermMode::Whole);
        assert!(matches!(term.input(), TermInput::Whole(5_000_000)));
    }

    #[test]
    fn problems_stay_on_screen_until_the_next_action() {
        let ctx = egui::Context::default();
        let mut tab = CpcTab::blank();
        tab.start(&ctx);
        assert!(tab.notice.as_ref().is_some_and(|n| !n.good && n.text.contains("위하고")));
        tab.receive.source = Source::Excel;
        tab.start(&ctx);
        assert!(tab.notice.as_ref().is_some_and(|n| !n.good && n.text.contains("선택")));
        tab.choose_file("a.txt".into());
        assert!(tab.file.is_none() && tab.notice.as_ref().is_some_and(|n| !n.good));
        tab.choose_file("a.xlsx".into());
        assert!(tab.notice.is_none());
        tab.start(&ctx);
        assert!(tab.job.is_none() && tab.notice.as_ref().is_some_and(|n| n.text.contains("금액")));
    }

    #[test]
    fn the_saved_line_goes_away_when_the_inputs_change() {
        type Change = fn(&mut CpcTab);
        let changes: [(&str, Change); 5] = [
            ("그대로", |_| {}),
            ("금액", |t| t.term1.whole = "20000".into()),
            ("월별", |t| t.tab = Tab::Month),
            ("업체", |t| t.company = "가상 B".into()),
            ("품명", |t| t.item = "다른 품명".into()),
        ];
        for (name, change) in changes {
            let ctx = egui::Context::default();
            style::install(&ctx);
            let mut tab = CpcTab::blank();
            tab.choose_file("a.xlsx".into());
            tab.term1.mode = TermMode::Whole;
            tab.term1.whole = "10000".into();
            tab.saved = tab.inputs();
            tab.notice = Notice::ok("결과 엑셀을 저장했습니다.");
            let draw = |tab: &mut CpcTab| {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| tab.ui(ui));
                out.textures_delta.clear();
            };
            draw(&mut tab);
            assert!(tab.notice.is_some());
            change(&mut tab);
            draw(&mut tab);
            assert_eq!(tab.notice.is_some(), name == "그대로", "{name}");
        }
    }

    #[test]
    fn replacing_source_while_save_dialog_is_open_preserves_existing_target() {
        use cpc::parse::Cell;
        use rust_xlsxwriter::Workbook;
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.xlsx");
        let target = dir.path().join("target.xlsx");
        let write_source = |date: &str| {
            let mut book = Workbook::new();
            let ws = book.add_worksheet();
            ws.write_row(0, 0, ["전표일자", "합계"]).unwrap();
            ws.write_string(1, 0, date).unwrap();
            ws.write_number(1, 1, 10_000).unwrap();
            book.save(&source).unwrap();
        };
        let mut ui = CpcTab::blank();
        ui.term1.mode = TermMode::Whole;
        ui.term1.whole = "10000".into();
        ui.taxable = false;
        write_source("2024-01-07");
        let prepare = || cpc::prepare_file(&ui.request(&source), &source, &|| false).outcome.unwrap();
        let original = prepare();
        std::fs::write(&target, b"existing output").unwrap();
        let result = save_after_choosing(&original, || {
            write_source("2024-01-13");
            Some(target.clone())
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"existing output");
        let fresh = prepare();
        assert!(save_after_choosing(&fresh, || Some(target.clone())).unwrap());
        let back = cpc::read_first_sheet(&target).unwrap();
        assert_eq!(back.rows.len(), 1);
        assert_eq!(back.rows[0][2], Cell::Number(13.0));
        assert_eq!(back.rows[0][11], Cell::Number(10_000.0));
    }
}
