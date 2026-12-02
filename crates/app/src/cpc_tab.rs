//! 건별산출 화면. 원본 건별_v5.0.html과 같은 입력 항목을 같은 기본값으로 보여 준다.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use cpc::{Failure, Output, Request, RunResult, TermInput};
use eframe::egui::{self, Color32, RichText};

use crate::style;
use crate::widgets::{amount_edit, amount_value, digits_edit};

const EXCEL_EXTENSIONS: [&str; 3] = ["xlsx", "xlsm", "xls"];
const UNITS: [i64; 4] = [10, 100, 1000, 10000];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Term,
    Month,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TermMode {
    Off,
    Split,
    Whole,
}

#[derive(Default)]
struct TermFields {
    mode: Option<TermMode>,
    a: String,
    b: String,
}

impl TermFields {
    fn mode(&self) -> TermMode {
        self.mode.unwrap_or(TermMode::Off)
    }

    fn input(&self) -> TermInput {
        match self.mode() {
            TermMode::Off => TermInput::Off,
            TermMode::Split => TermInput::Split { preliminary: amount_value(&self.a), final_: amount_value(&self.b) },
            TermMode::Whole => TermInput::Whole(amount_value(&self.a)),
        }
    }
}

struct Job {
    cancel: Arc<AtomicBool>,
    rx: Receiver<RunResult>,
    source: PathBuf,
}

struct LogLine {
    time: String,
    text: String,
}

pub struct CpcTab {
    file: Option<PathBuf>,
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
}

impl Default for CpcTab {
    fn default() -> Self {
        Self {
            file: None,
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
        }
    }
}

fn now() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

fn alert(title: &str, text: &str, level: rfd::MessageLevel) {
    rfd::MessageDialog::new().set_title(title).set_description(text).set_level(level).show();
}

fn is_excel(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXCEL_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn section(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style()).fill(Color32::WHITE).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

impl CpcTab {
    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    fn log(&mut self, text: impl Into<String>) {
        self.logs.push(LogLine { time: now(), text: text.into() });
    }

    fn set_taxable(&mut self, taxable: bool) {
        self.taxable = taxable;
        self.tax_code = if taxable { "14" } else { "20" }.into();
        self.item = if taxable { "건축자재" } else { "본인부담액" }.into();
    }

    fn unit_250_active(&self) -> bool {
        self.tab == Tab::Month && !self.taxable && self.unit_250
    }

    pub fn choose_file(&mut self, path: PathBuf) {
        if self.is_busy() {
            return;
        }
        if !is_excel(&path) {
            alert("건별산출", ".xlsx, .xlsm 또는 .xls 엑셀 파일만 선택할 수 있습니다.", rfd::MessageLevel::Warning);
            return;
        }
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

    fn start(&mut self, ctx: &egui::Context) {
        let Some(source) = self.file.clone() else {
            alert("건별산출", "원본 엑셀 파일을 선택해주세요.", rfd::MessageLevel::Warning);
            return;
        };
        let req = self.request(&source);
        if req.total() <= 0 {
            alert("건별산출", "배분할 금액을 입력해주세요.", rfd::MessageLevel::Warning);
            return;
        }
        self.logs.clear();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let flag = cancel.clone();
        let path = source.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = cpc::run_file(&req, &path, &|| flag.load(Ordering::Relaxed));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.job = Some(Job { cancel, rx, source });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else { return };
        match job.rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(TryRecvError::Disconnected) => {
                self.job = None;
                self.log("❌ 오류: 처리 중 예기치 않게 멈췄습니다.");
            }
            Ok(result) => {
                let source = job.source.clone();
                self.job = None;
                for line in result.logs {
                    self.log(line);
                }
                match result.outcome {
                    Ok(out) => self.save(&source, &out),
                    Err(Failure::Cancelled) => {}
                    Err(Failure::Input(msg) | Failure::Error(msg)) => {
                        alert("건별산출", &msg, rfd::MessageLevel::Warning);
                    }
                }
            }
        }
    }

    fn save(&mut self, source: &Path, out: &Output) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("결과 엑셀 저장")
            .set_file_name(&out.file_name)
            .add_filter("엑셀 통합 문서", &["xlsx"]);
        if let Some(dir) = source.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(target) = dialog.save_file() else {
            self.log("저장을 취소했습니다. 다시 실행하면 같은 결과가 나옵니다.");
            return;
        };
        match cpc::write_output(&target, out) {
            Ok(()) => {
                self.log("🎉 작업 성공!");
                alert(
                    "건별산출",
                    &format!("완료!\n합계: {}원\n건수: {}건", cpc::js::group(out.sum), out.count),
                    rfd::MessageLevel::Info,
                );
            }
            Err(msg) => {
                self.log(format!("❌ 오류: {msg}"));
                alert("건별산출", &msg, rfd::MessageLevel::Error);
            }
        }
    }

    fn save_logs(&self) {
        if self.logs.is_empty() {
            alert("건별산출", "저장할 로그가 없습니다.", rfd::MessageLevel::Info);
            return;
        }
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
            alert("건별산출", &format!("로그를 저장할 수 없습니다: {e}"), rfd::MessageLevel::Error);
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

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(640.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.add_space(6.0);
                    self.file_section(ui, busy, hovering);
                    ui.add_enabled_ui(!busy, |ui| {
                        self.amount_section(ui);
                        self.option_section(ui);
                    });
                    self.run_section(ui, &ctx, busy);
                    self.log_section(ui);
                });
            });
        });
    }

    fn file_section(&mut self, ui: &mut egui::Ui, busy: bool, hovering: bool) {
        let stroke = if hovering {
            egui::Stroke::new(2.0, style::TEAL)
        } else {
            egui::Stroke::new(1.0, Color32::from_gray(190))
        };
        egui::Frame::new()
            .fill(if hovering { Color32::from_rgb(228, 242, 240) } else { Color32::WHITE })
            .stroke(stroke)
            .corner_radius(8.0)
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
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
                            Some(p) => ui.label(RichText::new(file_name(p)).strong().color(style::TEAL)),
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

    fn run_section(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool) {
        ui.add_space(4.0);
        let size = egui::vec2(ui.available_width(), 42.0);
        if busy {
            let stop = egui::Button::new(RichText::new("중단").strong().color(Color32::WHITE)).fill(style::ERROR);
            if ui.add_sized(size, stop).clicked()
                && let Some(job) = &self.job
            {
                job.cancel.store(true, Ordering::Relaxed);
                self.log("🛑 비상정지! 작업을 안전하게 멈춥니다...");
            }
        } else {
            let run =
                egui::Button::new(RichText::new("실행").strong().size(16.0).color(Color32::WHITE)).fill(style::TEAL);
            if ui.add_sized(size, run).clicked() {
                self.start(ctx);
            }
        }
    }

    fn log_section(&mut self, ui: &mut egui::Ui) {
        if self.logs.is_empty() {
            return;
        }
        ui.add_space(4.0);
        section(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("작업 로그").small().strong().color(style::MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("로그 저장").clicked() {
                        self.save_logs();
                    }
                });
            });
            egui::ScrollArea::vertical().max_height(180.0).stick_to_bottom(true).show(ui, |ui| {
                for l in &self.logs {
                    let color = if ["❌", "🛑", "⚠️", "🚨"].iter().any(|m| l.text.contains(m)) {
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
    }
}

fn term_ui(ui: &mut egui::Ui, label: &str, term: &mut TermFields) {
    egui::Frame::new().fill(Color32::from_rgb(244, 248, 248)).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("■ {label}")).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // 원본처럼 두 버튼은 서로 배타적이며, 다시 누르면 꺼진다.
                let whole = term.mode() == TermMode::Whole;
                if ui.add(egui::Button::selectable(whole, "일괄").frame_when_inactive(true)).clicked() {
                    term.mode = Some(if whole { TermMode::Off } else { TermMode::Whole });
                }
                let split = term.mode() == TermMode::Split;
                if ui.add(egui::Button::selectable(split, "예정/확정").frame_when_inactive(true)).clicked() {
                    term.mode = Some(if split { TermMode::Off } else { TermMode::Split });
                }
            });
        });
        match term.mode() {
            TermMode::Off => {}
            TermMode::Split => {
                amount_row(ui, "예정", &mut term.a);
                amount_row(ui, "확정", &mut term.b);
            }
            TermMode::Whole => amount_row(ui, "일괄", &mut term.a),
        }
    });
}

fn amount_row(ui: &mut egui::Ui, label: &str, text: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([44.0, 24.0], egui::Label::new(RichText::new(label).small().color(style::MUTED)));
        amount_edit(ui, text, "0", ui.available_width());
    });
}
