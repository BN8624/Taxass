// 제로페이 화면: 업체 등록·기간·저장 폴더를 고르고 받기 진행을 보여 준다. 제로페이 창과 받기는 작업 프로세스가 맡는다.
//! 원본 zeropay `dashboard.html`의 화면과 동작을 egui로 옮겼다. 작업 프로세스(`Taxass.exe --zeropay-worker`)에
//! 원본 대시보드와 같은 명령을 보내고, 작업 프로세스가 보내는 화면 상태를 그대로 그린다.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use chrono::{Datelike, FixedOffset, Utc};
use eframe::egui::{self, Color32, RichText, Stroke};
use uuid::Uuid;
use zeropay::state::{PortalKey, Status};
use zeropay::{Action, Choice, Model, Update};

use crate::style;
use crate::widgets::section;

const WAIT: Color32 = Color32::from_rgb(0x87, 0x55, 0x0C);
const FIRST_YEAR: i32 = 2018;

/// 기간 빠른 선택(원본의 전월·현재월·올해·1~4분기)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Preset {
    Relative(i32),
    ThisYear,
    Quarter(u32),
}

impl Preset {
    const ALL: [(Preset, &'static str); 7] = [
        (Preset::Relative(-1), "전월"),
        (Preset::Relative(0), "현재월"),
        (Preset::ThisYear, "올해"),
        (Preset::Quarter(1), "1분기"),
        (Preset::Quarter(2), "2분기"),
        (Preset::Quarter(3), "3분기"),
        (Preset::Quarter(4), "4분기"),
    ];
}

type Ym = (i32, u32);

/// 한국 시간 기준 이번 달(원본과 같음)
fn this_month() -> Ym {
    let today = Utc::now().with_timezone(&FixedOffset::east_opt(9 * 3600).expect("+9시간")).date_naive();
    (today.year(), today.month())
}

/// 빠른 선택을 눌렀을 때의 (시작, 끝). 분기는 지금 고른 시작 연도를 기준으로 한다.
fn preset_period(preset: Preset, now: Ym, from_year: i32) -> (Ym, Ym) {
    match preset {
        Preset::Relative(delta) => {
            let index = now.0 * 12 + now.1 as i32 - 1 + delta;
            let m = (index.div_euclid(12), index.rem_euclid(12) as u32 + 1);
            (m, m)
        }
        Preset::ThisYear => ((now.0, 1), (now.0, 12)),
        Preset::Quarter(q) => ((from_year, q * 3 - 2), (from_year, q * 3)),
    }
}

fn month_count(from: Ym, to: Ym) -> i32 {
    12 * (to.0 - from.0) + to.1 as i32 - from.1 as i32 + 1
}

fn month_text((y, m): Ym) -> String {
    format!("{y:04}-{m:02}")
}

fn parse_month(text: &str) -> Option<Ym> {
    let (y, m) = text.split_once('-')?;
    Some((y.parse().ok()?, m.parse().ok()?))
}

/// 작업 프로세스와의 연결. 놓으면 입력이 닫혀 작업 프로세스도 끝난다.
struct Worker {
    _child: Child,
    stdin: ChildStdin,
    /// 받은 소식. `None`은 작업 프로세스가 끝났다는 뜻.
    rx: Receiver<Option<Update>>,
}

impl Worker {
    fn spawn(ctx: &egui::Context) -> Result<Self, String> {
        if !cfg!(windows) {
            return Err("제로페이는 Windows에서만 쓸 수 있습니다.".into());
        }
        let exe = std::env::current_exe().map_err(|e| format!("실행 파일 위치를 알 수 없습니다: {e}"))?;
        let mut command = Command::new(exe);
        command.arg(zeropay::WORKER_ARG).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command.spawn().map_err(|e| format!("제로페이 작업을 시작하지 못했습니다: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err("제로페이 작업과 연결하지 못했습니다.".into());
        };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Ok(update) = serde_json::from_str::<Update>(&line) {
                    let _ = tx.send(Some(update));
                    ctx.request_repaint();
                }
            }
            let _ = tx.send(None);
            ctx.request_repaint();
        });
        Ok(Self { _child: child, stdin, rx })
    }

    fn send(&mut self, action: &Action) -> bool {
        let Ok(line) = serde_json::to_string(action) else { return false };
        writeln!(self.stdin, "{line}").and_then(|()| self.stdin.flush()).is_ok()
    }
}

#[derive(Default)]
pub struct ZeropayTab {
    worker: Option<Worker>,
    model: Option<Model>,
    /// 작업 프로세스를 쓸 수 없는 이유
    fatal: Option<String>,
    picked: BTreeSet<Uuid>,
    period: Option<(Ym, Ym)>,
    preset: Option<Preset>,
    register: Option<String>,
    /// 여러 매장 가운데 고른 것
    store: Option<PortalKey>,
    /// 작업을 시작하는 명령을 보내고 아직 화면 상태를 받지 못함
    awaiting: bool,
}

impl ZeropayTab {
    /// 받기·엑셀 합치기가 진행 중이거나 제로페이 창이 열려 있는지(Taxass 창을 닫기 전에 묻는다).
    /// 작업 프로세스는 제로페이 창을 다 연 뒤에 상태를 보내므로, 시작 명령을 보낸 뒤 답을 기다리는 동안도 작업 중으로 본다.
    pub fn is_working(&self) -> bool {
        self.worker.is_some() && (self.awaiting || self.model.as_ref().is_some_and(|m| m.busy))
    }

    /// 작업 프로세스 소식을 반영한다. 다른 화면에 있어도 매 화면 부른다.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.worker else { return };
        let updates: Vec<Option<Update>> = worker.rx.try_iter().collect();
        for update in updates {
            match update {
                Some(Update::Model(model)) => {
                    if self.period.is_none() {
                        let now = this_month();
                        self.period =
                            Some((parse_month(&model.from).unwrap_or(now), parse_month(&model.to).unwrap_or(now)));
                    }
                    self.picked.retain(|id| model.shops.iter().any(|s| s.id == *id));
                    self.model = Some(*model);
                    self.awaiting = false;
                }
                Some(Update::Focus) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Some(Update::Fatal { message }) => {
                    self.fatal = Some(message);
                    self.worker = None;
                }
                None => {
                    if self.fatal.is_none() {
                        self.fatal = Some(
                            "제로페이 작업이 멈췄습니다. 다시 시작을 누르세요. 받은 구간은 저장돼 있습니다.".into(),
                        );
                    }
                    self.worker = None;
                }
            }
            if self.worker.is_none() {
                break;
            }
        }
    }

    fn send(&mut self, action: Action) {
        let Some(worker) = &mut self.worker else { return };
        self.awaiting |= matches!(
            action,
            Action::Start { .. }
                | Action::Resume
                | Action::Retry
                | Action::Manual { .. }
                | Action::Register { .. }
                | Action::Reauth { .. }
        );
        if !worker.send(&action) {
            self.worker = None;
            self.fatal = Some("제로페이 작업과 연결이 끊겼습니다. 다시 시작을 누르세요.".into());
        }
    }

    fn start_worker(&mut self, ctx: &egui::Context) {
        self.model = None;
        self.awaiting = false;
        match Worker::spawn(ctx) {
            Ok(worker) => {
                self.worker = Some(worker);
                self.fatal = None;
                self.send(Action::Ready);
            }
            Err(e) => self.fatal = Some(e),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.worker.is_none() && self.fatal.is_none() {
            self.start_worker(&ctx);
        }
        self.poll(&ctx);
        ui.label(
            RichText::new(
                "업체마다 따로 로그인한 제로페이 화면에서 결제내역을 받아 엑셀 한 파일로 합칩니다. 제로페이 화면은 별도 창으로 열립니다.",
            )
            .color(style::MUTED),
        );
        ui.add_space(10.0);

        if let Some(message) = self.fatal.clone() {
            notice(ui, &message, true);
            ui.add_space(6.0);
            if ui.button("다시 시작").clicked() {
                self.fatal = None;
                self.start_worker(&ctx);
            }
            return;
        }
        let Some(model) = self.model.clone() else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("제로페이 작업을 준비하는 중…");
            });
            return;
        };

        let mut actions = Vec::new();
        message_ui(ui, &model);
        let choice = model.choice.as_ref();
        if choice.is_none() {
            self.store = None;
        }
        egui::ScrollArea::vertical().id_salt("zeropay_scroll").auto_shrink([false, false]).show(ui, |ui| {
            if let Some(choice) = choice.filter(|_| model.active.is_none()) {
                choice_ui(ui, choice, false, &mut self.store, &mut actions);
            }
            ui.columns(2, |cols| {
                section(&mut cols[0], "업체", |ui| self.shops_ui(ui, &model, &mut actions));
                section(&mut cols[1], "조회 기간", |ui| self.period_ui(ui, &model, &mut actions));
            });
            if let Some(job) = &model.job {
                ui.add_space(10.0);
                section(ui, "다운로드 진행", |ui| job_ui(ui, &model, job, &mut self.store, &mut actions));
            }
        });
        if let Some(action) = self.register_ui(&ctx) {
            actions.push(action);
        }
        for action in actions {
            self.send(action);
        }
    }

    fn shops_ui(&mut self, ui: &mut egui::Ui, model: &Model, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!model.busy, egui::Button::new("+ 업체 등록")).clicked() {
                    self.register = Some(String::new());
                }
                let all = !model.shops.is_empty() && self.picked.len() == model.shops.len();
                let label = if all { "선택 해제" } else { "전체 선택" };
                if ui.add_enabled(!model.shops.is_empty(), egui::Button::new(label).frame(false)).clicked() {
                    if all {
                        self.picked.clear();
                    } else {
                        self.picked = model.shops.iter().map(|s| s.id).collect();
                    }
                }
            });
        });
        ui.add_space(4.0);
        if model.shops.is_empty() {
            egui::Frame::new()
                .stroke(Stroke::new(1.0, style::LINE))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(12, 20))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| ui.label(RichText::new("등록된 업체가 없습니다.").color(style::MUTED)));
                });
            return;
        }
        for (i, shop) in model.shops.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            ui.horizontal(|ui| {
                let mut on = self.picked.contains(&shop.id);
                if ui.checkbox(&mut on, RichText::new(&shop.name).strong()).changed() {
                    if on {
                        self.picked.insert(shop.id);
                    } else {
                        self.picked.remove(&shop.id);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!model.busy, egui::Button::new("다시 로그인").frame(false)).clicked() {
                        actions.push(Action::Reauth { id: shop.id });
                    }
                    let how = if shop.saved { "자동 로그인" } else { "세션 사용" };
                    ui.label(RichText::new(how).small().color(style::MUTED));
                });
            });
        }
    }

    fn period_ui(&mut self, ui: &mut egui::Ui, model: &Model, actions: &mut Vec<Action>) {
        let now = this_month();
        let (mut from, mut to) = self.period.unwrap_or((now, now));
        let newest = (now.0 + 1).max(from.0).max(to.0);
        let oldest = FIRST_YEAR.min(from.0).min(to.0);
        let years: Vec<i32> = (oldest..=newest).rev().collect();
        let mut changed = false;
        egui::Grid::new("zeropay_period").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label(RichText::new("시작").color(style::MUTED).strong());
            ui.horizontal(|ui| changed |= month_picker(ui, "zp_from", &mut from, &years));
            ui.end_row();
            ui.label(RichText::new("종료").color(style::MUTED).strong());
            ui.horizontal(|ui| changed |= month_picker(ui, "zp_to", &mut to, &years));
            ui.end_row();
        });
        if changed {
            self.preset = None;
        }
        ui.horizontal_wrapped(|ui| {
            for (preset, label) in Preset::ALL {
                if ui.selectable_label(self.preset == Some(preset), label).clicked() {
                    (from, to) = preset_period(preset, now, from.0);
                    self.preset = Some(preset);
                }
            }
        });
        self.period = Some((from, to));
        let months = month_count(from, to);
        if months > 0 {
            ui.label(RichText::new(format!("{months}개월 · 엑셀 한 파일로 저장")).small().color(style::MUTED));
        } else {
            ui.label(RichText::new("종료월은 시작월과 같거나 이후여야 합니다.").small().color(WAIT));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("저장 폴더").strong());
                ui.add(
                    egui::Label::new(RichText::new(model.folder.display().to_string()).small().color(style::MUTED))
                        .wrap(),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("폴더 바꾸기").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title("결제내역 저장 폴더")
                        .set_directory(&model.folder)
                        .pick_folder()
                {
                    actions.push(Action::SetFolder { path });
                }
            });
        });
        ui.add_space(6.0);
        let enabled = !self.picked.is_empty() && model.can_start && months > 0;
        let button = egui::Button::new(RichText::new("자료 받기").font(style::bold(15.0)).color(Color32::WHITE))
            .fill(if enabled { style::ACCENT } else { Color32::from_gray(170) })
            .corner_radius(10.0)
            .min_size(egui::vec2(ui.available_width(), 38.0));
        if ui.add_enabled(enabled, button).clicked() {
            let shops = model.shops.iter().filter(|s| self.picked.contains(&s.id)).map(|s| s.id).collect();
            actions.push(Action::Start { shops, start_month: month_text(from), end_month: month_text(to) });
        }
        // 받다 만 작업이 있으면 새로 받을 수 없다(원본과 같음). 단추가 왜 꺼졌는지 알린다.
        let unfinished = model.job.as_ref().is_some_and(|j| j.output.is_none());
        if !model.busy && unfinished {
            ui.add(
                egui::Label::new(
                    RichText::new("받다 만 작업이 있습니다. 아래 다운로드 진행에서 남은 구간을 마저 받으면 새로 받을 수 있습니다.")
                        .small()
                        .color(style::MUTED),
                )
                .wrap(),
            );
        } else if self.picked.is_empty() && !model.shops.is_empty() && !model.busy {
            ui.label(RichText::new("받을 업체를 골라 주세요.").small().color(style::MUTED));
        }
    }

    /// 업체 등록 창: 상호를 넣으면 작업 프로세스가 제로페이 로그인 창을 연다.
    fn register_ui(&mut self, ctx: &egui::Context) -> Option<Action> {
        let name = self.register.as_mut()?;
        let mut action = None;
        let mut close = false;
        egui::Modal::new(egui::Id::unique("zeropay-register")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label(RichText::new("업체 등록").font(style::bold(17.0)));
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new("상호를 입력한 뒤 제로페이 창에서 로그인하세요. 로그인 정보는 이 Windows 계정으로 암호화해 보관합니다.")
                        .color(style::MUTED),
                )
                .wrap(),
            );
            ui.add_space(8.0);
            ui.label(RichText::new("상호").small().strong().color(style::MUTED));
            let edit =
                crate::ime::hangul_edit(ui, egui::TextEdit::singleline(name).char_limit(80).desired_width(f32::INFINITY));
            if !edit.has_focus() && name.is_empty() {
                edit.request_focus();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ok = !name.trim().is_empty();
                    let open = egui::Button::new(RichText::new("제로페이 로그인 열기").color(Color32::WHITE).strong())
                        .fill(style::ACCENT);
                    if (ui.add_enabled(ok, open).clicked() || (enter && ok)) && action.is_none() {
                        action = Some(Action::Register { name: name.trim().to_string() });
                        close = true;
                    }
                    if ui.button("취소").clicked() {
                        close = true;
                    }
                });
            });
        });
        if close {
            self.register = None;
        }
        action
    }
}

fn job_ui(
    ui: &mut egui::Ui,
    model: &Model,
    job: &zeropay::state::Job,
    picked: &mut Option<PortalKey>,
    actions: &mut Vec<Action>,
) {
    let choosing = model.choice.as_ref().filter(|_| model.active.is_some());
    let total = job.segments.len();
    let done = job.segments.iter().filter(|s| s.status.done()).count();
    let queued = job.segments.iter().any(|s| matches!(s.status, Status::Queued));
    let review = job.segments.iter().any(|s| matches!(s.status, Status::Review(_)));
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !model.busy && review && ui.button("실패 구간 다시 받기").clicked() {
                actions.push(Action::Retry);
            }
            if job.output.is_some() {
                if ui.button("폴더 열기").clicked() {
                    actions.push(Action::Open);
                }
            } else if model.running {
                if ui.button("일시정지").clicked() {
                    actions.push(Action::Pause);
                }
            } else if !model.busy && (done == total || queued) {
                let label = if done == total { "엑셀 저장 다시 시도" } else { "이어서 받기" };
                if ui.button(label).clicked() {
                    actions.push(Action::Resume);
                }
            }
        });
    });
    let fraction = if total == 0 { 0.0 } else { done as f32 / total as f32 };
    // 진행 막대 바탕은 입력 칸 바탕(거의 흰색)이라 흰 카드 위에서 안 보이므로 회청색으로 둔다.
    ui.scope(|ui| {
        ui.visuals_mut().extreme_bg_color = style::TABS_BG;
        ui.add(egui::ProgressBar::new(fraction).fill(style::ACCENT).desired_height(10.0));
    });
    ui.add_space(6.0);
    egui::Frame::new().fill(style::PANEL).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let what = if job.output.is_some() {
            "엑셀 저장 완료"
        } else if model.merging {
            "엑셀을 만드는 중"
        } else if choosing.is_some() {
            "매장 선택을 기다리는 중"
        } else if model.running {
            "다운로드 중"
        } else {
            "저장된 작업"
        };
        ui.label(RichText::new(format!("{what} · {done} / {total} 구간")).strong());
        let location = job
            .output
            .as_ref()
            .map_or_else(|| format!("{} ~ {}", job.period.from, job.period.to), |p| p.display().to_string());
        ui.add(egui::Label::new(RichText::new(location).small().color(style::MUTED)).wrap());
    });
    if let Some(choice) = choosing {
        ui.add_space(8.0);
        choice_ui(ui, choice, true, picked, actions);
    }
    ui.add_space(4.0);
    for (index, segment) in job.segments.iter().enumerate() {
        ui.separator();
        ui.horizontal(|ui| {
            fixed(ui, 200.0, egui::Label::new(RichText::new(&segment.shop_name).strong()).truncate());
            fixed(ui, 210.0, egui::Label::new(format!("{} ~ {}", segment.period.from, segment.period.to)));
            let state = if model.active == Some(index) {
                if choosing.is_some() { "매장 선택 필요" } else { "처리 중" }
            } else {
                match &segment.status {
                    Status::Queued => "대기",
                    file if file.uncounted() => "다운로드 완료 · 파일 건수 미대조",
                    Status::File(_) => "다운로드 완료",
                    Status::Empty => "내역 없음",
                    Status::Login(_) => "로그인 필요",
                    Status::Review(_) => "확인 필요",
                }
            };
            let color = if segment.status.done() { style::ACCENT } else { WAIT };
            ui.label(RichText::new(state).small().color(color));
            let fix = match segment.status {
                Status::Login(_) => Some(("로그인 열기", Action::Reauth { id: segment.shop_id })),
                Status::Review(_) => Some(("직접 다운로드", Action::Manual { index })),
                _ => None,
            };
            if let Some((label, action)) = fix
                && !model.busy
                && ui.add(egui::Button::new(label).frame(false)).clicked()
            {
                actions.push(action);
            }
        });
        if let Status::Login(detail) | Status::Review(detail) = &segment.status {
            ui.add(egui::Label::new(RichText::new(detail).small().color(Color32::from_rgb(0x84, 0x59, 0x18))).wrap());
        }
    }
}

fn fixed(ui: &mut egui::Ui, width: f32, label: egui::Label) {
    ui.allocate_ui_with_layout(egui::vec2(width, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(width);
        ui.add(label);
    });
}

fn month_picker(ui: &mut egui::Ui, id: &str, m: &mut Ym, years: &[i32]) -> bool {
    let before = *m;
    egui::ComboBox::from_id_salt(format!("{id}_year")).selected_text(format!("{}년", m.0)).width(84.0).show_ui(
        ui,
        |ui| {
            for &y in years {
                ui.selectable_value(&mut m.0, y, format!("{y}년"));
            }
        },
    );
    egui::ComboBox::from_id_salt(format!("{id}_month")).selected_text(format!("{}월", m.1)).width(64.0).show_ui(
        ui,
        |ui| {
            for mo in 1..=12 {
                ui.selectable_value(&mut m.1, mo, format!("{mo}월"));
            }
        },
    );
    *m != before
}

fn message_ui(ui: &mut egui::Ui, model: &Model) {
    if model.choice.is_none() && !model.message.is_empty() {
        notice(ui, &model.message, model.trouble);
        ui.add_space(8.0);
    }
}

fn business_text(business: &str) -> String {
    match business.get(..10) {
        Some(no) if no.is_ascii() => format!("{}-{}-{}", &no[..3], &no[3..5], &no[5..]),
        _ => business.to_owned(),
    }
}

/// [ZERO-D03] 매장이 여럿일 때 제로페이 창 대신 여기서 고른다. 미리 골라 두지 않는다.
fn choice_ui(
    ui: &mut egui::Ui,
    choice: &Choice,
    receiving: bool,
    picked: &mut Option<PortalKey>,
    actions: &mut Vec<Action>,
) {
    if !choice.stores.iter().any(|s| Some(&s.key) == picked.as_ref()) {
        *picked = None;
    }
    let shown = egui::Frame::new()
        .fill(Color32::from_rgb(0xFD, 0xF3, 0xDC))
        .stroke(Stroke::new(1.0, Color32::from_rgb(0xEC, 0xD3, 0x9A)))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = format!("{}에서 받을 매장을 골라 주세요", choice.shop);
            ui.add(egui::Label::new(RichText::new(title).strong().color(WAIT)).wrap());
            ui.label(RichText::new("매장이 여러 곳입니다. 이 업체는 처음 한 번만 묻습니다.").small().color(WAIT));
            ui.add_space(6.0);
            egui::Frame::new().fill(Color32::WHITE).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (i, store) in choice.stores.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    // 이름과 사업자번호가 같은 매장이 또 있으면 관리번호로 가른다.
                    let number = business_text(&store.key.business);
                    let twin = choice
                        .stores
                        .iter()
                        .filter(|s| s.name == store.name && business_text(&s.key.business) == number)
                        .count()
                        > 1;
                    let name = if store.name.is_empty() || twin {
                        format!("{} ({})", store.name, store.key.store).trim().to_owned()
                    } else {
                        store.name.clone()
                    };
                    ui.horizontal(|ui| {
                        ui.radio_value(picked, Some(store.key.clone()), name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(number).small().color(style::MUTED));
                        });
                    });
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = if receiving { "이 매장으로 받기" } else { "이 매장으로 연결" };
                let ok = egui::Button::new(RichText::new(label).color(Color32::WHITE).strong()).fill(style::ACCENT);
                if ui.add_enabled(picked.is_some(), ok).clicked()
                    && let Some(key) = picked.clone()
                {
                    actions.push(Action::Choose { key });
                }
                if ui.button("취소").clicked() {
                    actions.push(Action::CancelChoice);
                }
            });
        });
    // 기본 창 크기에서는 단추가 화면 아래로 잘리므로, 상자가 새로 나타날 때 한 번 보이게 내린다.
    let frame = ui.ctx().cumulative_frame_nr();
    let last = ui
        .ctx()
        .data_mut(|d| d.get_temp_mut_or_default::<Option<u64>>(egui::Id::unique("zeropay-choice")).replace(frame));
    if last.is_none_or(|last| last + 1 < frame) {
        shown.response.scroll_to_me(None);
    }
    ui.add_space(8.0);
}

/// 알림 줄(원본의 message 칸). 오류면 붉은 바탕.
fn notice(ui: &mut egui::Ui, text: &str, error: bool) {
    let (fill, line, color) = if error {
        (Color32::from_rgb(0xFB, 0xE3, 0xE6), Color32::from_rgb(0xF0, 0xC4, 0xCA), style::ERROR)
    } else {
        (Color32::from_rgb(0xE3, 0xF0, 0xE9), Color32::from_rgb(0xCF, 0xDF, 0xD4), Color32::from_rgb(0x25, 0x4E, 0x3D))
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, line))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [APP-D04]
    #[test]
    fn a_problem_from_the_worker_is_red_and_guidance_is_not() {
        for (trouble, red) in [(true, true), (false, false)] {
            let model = Model {
                shops: vec![],
                from: "2026-01".into(),
                to: "2026-01".into(),
                folder: "out".into(),
                can_start: true,
                job: None,
                message: "가상 안내".into(),
                trouble,
                active: None,
                running: false,
                busy: false,
                merging: false,
                choice: None,
            };
            let ctx = egui::Context::default();
            style::install(&ctx);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| message_ui(ui, &model));
            out.textures_delta.clear();
            let color = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text == "가상 안내" => {
                    Some(t.galley.job.sections[0].format.color)
                }
                _ => None,
            });
            assert_eq!(color.unwrap() == style::ERROR, red);
        }
    }

    #[test]
    fn several_stores_are_chosen_here_and_nothing_is_chosen_in_advance() {
        let shop =
            zeropay::state::Shop { id: Uuid::nil(), name: "가상 상점".into(), secret: None, portal_key: None };
        let period = zeropay::state::Period::from_months("2026-01", "2026-03").unwrap();
        let store = |id: &str, name: &str| zeropay::StoreView {
            key: PortalKey { business: "00000000010000".into(), store: id.into() },
            name: name.into(),
        };
        let choice = Choice {
            shop: "가상 상점".into(),
            stores: vec![store("S1", "가상 본점"), store("S2", "가상 지점"), store("S3", "가상 지점")],
        };
        for binding in [true, false] {
            let job = zeropay::state::Job::new(period, "out".into(), std::slice::from_ref(&shop)).unwrap();
            let model = Model {
                shops: vec![],
                from: "2026-01".into(),
                to: "2026-03".into(),
                folder: "out".into(),
                can_start: false,
                job: Some(job),
                message: String::new(),
                trouble: false,
                active: Some(0),
                running: true,
                busy: true,
                merging: false,
                choice: binding.then(|| choice.clone()),
            };
            let ctx = egui::Context::default();
            style::install(&ctx);
            let (mut picked, mut actions) = (None, vec![]);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                message_ui(ui, &model);
                job_ui(ui, &model, model.job.as_ref().unwrap(), &mut picked, &mut actions);
            });
            assert!(picked.is_none() && actions.is_empty());
            out.textures_delta.clear();
            let shown: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
                    _ => None,
                })
                .collect();
            let has = |text: &str| shown.iter().any(|s| s.contains(text));
            assert_eq!(has("가상 상점에서 받을 매장을 골라 주세요") && has("이 매장으로 받기"), binding);
            assert_eq!(has("가상 본점") && has("가상 지점 (S2)") && has("가상 지점 (S3)"), binding);
            assert!(!has("가상 본점 ("));
            assert_eq!(has("000-00-00001"), binding);
            assert_eq!(has("매장 선택을 기다리는 중 · 0 / 1 구간") && has("매장 선택 필요"), binding);
            assert_eq!(has("다운로드 중 · 0 / 1 구간") && has("처리 중"), !binding);
        }
    }

    #[test]
    fn presets_follow_the_dashboard() {
        let now = (2026, 1);
        assert_eq!(preset_period(Preset::Relative(-1), now, 2026), ((2025, 12), (2025, 12)));
        assert_eq!(preset_period(Preset::Relative(0), now, 2026), ((2026, 1), (2026, 1)));
        assert_eq!(preset_period(Preset::ThisYear, now, 2024), ((2026, 1), (2026, 12)));
        // 분기는 지금 고른 시작 연도를 기준으로 한다.
        assert_eq!(preset_period(Preset::Quarter(4), now, 2024), ((2024, 10), (2024, 12)));
        assert_eq!(month_count((2025, 11), (2026, 2)), 4);
        assert!(month_count((2026, 3), (2026, 2)) <= 0);
        assert_eq!(month_text((2026, 3)), "2026-03");
        assert_eq!(parse_month("2026-03"), Some((2026, 3)));
    }
}
