#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Taxass: 급여·소득 집계, 부가세 집계, 건별산출, 카드매출, 제로페이, 거래처 원장 대조를 한 창에서 쓰는 Windows 앱.

mod card_tab;
mod cpc_presets;
mod cpc_tab;
mod diagnose;
mod employer_names;
mod ime;
mod ledger_tab;
mod paths;
mod payroll_link;
mod payroll_tab;
mod receivables_tab;
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
mod received;
mod receiving;
mod saved_returns;
mod settings_tab;
mod shell;
mod single;
mod startup;
mod style;
mod update;
mod vat_review;
mod vat_tab;
mod widgets;
mod zeropay_tab;

use eframe::egui;
use shell::{Screen, Tool};

/// 화면에 보이는 버전: `0.1.0 (커밋)`
pub const VERSION: &str = concat!(env!("TAXASS_VERSION"), " (", env!("TAXASS_BUILD"), ")");

struct Taxass {
    screen: Screen,
    payroll: payroll_tab::PayrollTab,
    vat: vat_tab::VatTab,
    cpc: cpc_tab::CpcTab,
    ledger: ledger_tab::LedgerTab,
    card: card_tab::CardTab,
    receivables: receivables_tab::Tab,
    zeropay: zeropay_tab::ZeropayTab,
    settings: settings_tab::SettingsTab,
    update: update::Updater,
    /// 제로페이 받기 중에 창을 닫으려 하면 묻는다.
    confirm_close: bool,
    close_anyway: bool,
    /// 첫 화면에서 창을 모니터 위쪽 가운데로 옮겼는지.
    placed: bool,
}

impl Taxass {
    fn new(cc: &eframe::CreationContext<'_>, files: Vec<std::path::PathBuf>) -> Self {
        startup::mark_started();
        style::install(&cc.egui_ctx);
        payroll_link::update_extension();
        let mut app = Self {
            screen: Screen::Home,
            payroll: payroll_tab::PayrollTab::default(),
            vat: vat_tab::VatTab::default(),
            cpc: cpc_tab::CpcTab::default(),
            ledger: ledger_tab::LedgerTab::default(),
            card: card_tab::CardTab::default(),
            receivables: Default::default(),
            zeropay: zeropay_tab::ZeropayTab::default(),
            settings: Default::default(),
            update: update::Updater::default(),
            confirm_close: false,
            close_anyway: false,
            placed: false,
        };
        // 실행 파일에 엑셀을 끌어 놓거나 "연결 프로그램"으로 열면 그 파일을 바로 연다.
        app.open_files(files);
        app
    }

    /// 도구를 고르기 전에 받은 파일: 한 개면 건별산출 원본, 여러 개면 급여·소득 집계 원천 자료로 본다.
    fn open_files(&mut self, mut files: Vec<std::path::PathBuf>) {
        match files.len() {
            0 => {}
            1 => {
                self.cpc.choose_file(files.remove(0));
                self.screen = Screen::Tool(Tool::Cpc);
            }
            _ => {
                self.payroll.import(files, None);
                self.screen = Screen::Tool(Tool::Payroll);
            }
        }
    }

    /// 끊으면 안 되는 작업(받기·계산·저장). 끝날 때까지 업데이트를 시작하지 못한다.
    fn is_working(&self) -> bool {
        self.payroll.is_busy()
            || self.vat.is_busy()
            || self.cpc.is_busy()
            || self.ledger.is_busy()
            || self.receivables.is_busy()
            || self.card.is_busy()
            || self.zeropay.is_working()
    }

    fn update_ui(&mut self, ui: &mut egui::Ui) {
        let working = self.is_working();
        if self.update.ui(ui, working) {
            // 새 버전은 이 프로세스가 끝나기를 기다리고 있다.
            std::process::exit(0);
        }
    }

    /// 최소화한 창을 닫을 때는 `ui`가 돌지 않으므로 `logic`에서 막는다. 묻는 창이 보이도록 창을 되돌린다. [EXT-D14]
    fn guard_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let ask = !self.close_anyway && (self.confirm_close || self.zeropay.is_working());
        self.confirm_close |= ask;
        // 파일을 바꾸는 도중에 창이 닫히면 실행 파일이 없는 채로 남을 수 있다.
        if ask || self.update.installing() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if ctx.input(|i| i.viewport().minimized == Some(true)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
    }

    /// 제로페이 작업 중에 창을 닫으면 제로페이 창과 받기가 멈추므로 한 번 묻는다. 받은 구간은 저장돼 있어 이어서 받을 수 있다.
    fn confirm_close_ui(&mut self, ctx: &egui::Context) {
        if !self.confirm_close {
            return;
        }
        egui::Modal::new(egui::Id::unique("confirm-close")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(egui::RichText::new("제로페이 작업 중입니다").font(style::bold(16.0)));
            ui.add_space(4.0);
            ui.label(
                "지금 닫으면 제로페이 창과 받기가 멈춥니다. 받은 구간은 저장돼 있어 다음에 [이어서 받기]로 계속할 수 있습니다.",
            );
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("닫기").clicked() {
                    self.close_anyway = true;
                    self.confirm_close = false;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if ui.button("닫지 않기").clicked() {
                    self.confirm_close = false;
                }
            });
        });
    }

    fn go(&mut self, screen: Screen) {
        if screen == Screen::Tool(Tool::Receivables) && self.screen != screen {
            self.receivables.resume();
        }
        if screen == Screen::Tool(Tool::Ledger) && self.screen != screen {
            self.ledger.connect();
        }
        if screen == Screen::Tool(Tool::Cpc) && self.screen != screen {
            // 부가세 집계에서 업체를 추가·삭제했을 수 있다.
            self.cpc.refresh_companies();
            self.cpc.connect();
        }
        if screen == Screen::Settings && self.screen != screen {
            self.settings.open();
        }
        self.screen = screen;
    }
}

impl Taxass {
    /// 켜자마자 창을 모니터 위쪽 가운데에 둔다. 화면이 낮으면 작업 표시줄에
    /// 가리지 않도록 높이를 줄인다. 모니터 크기를 아직 모르면 다음 화면에서 다시 본다.
    fn place_window(&mut self, ctx: &egui::Context) {
        let (monitor, outer, inner) =
            ctx.input(|i| (i.viewport().monitor_size, i.viewport().outer_rect, i.viewport().inner_rect));
        let (Some(monitor), Some(outer), Some(inner)) = (monitor, outer, inner) else { return };
        self.placed = true;
        let frame = outer.size() - inner.size();
        let height = inner.height().min(monitor.y - frame.y - TASKBAR_ROOM).max(MIN_HEIGHT);
        if height < inner.height() {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(inner.width(), height)));
        }
        let x = ((monitor.x - outer.width()) * 0.5).max(0.0);
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, 0.0)));
    }
}

/// 작업 표시줄과 여유를 위해 모니터 아래쪽에 남기는 높이.
const TASKBAR_ROOM: f32 = 56.0;
const MIN_HEIGHT: f32 = 600.0;

impl eframe::App for Taxass {
    /// `ui`는 창이 최소화되거나 가려지면 돌지 않고, 화면마다의 `ui`는 그 메뉴가 열려 있을 때만 돈다.
    /// 받은 자료의 저장과 다음 단계는 여기서 해야 멈추지 않는다. [EXT-D14]
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.zeropay.poll(ctx);
        self.payroll.tick();
        self.vat.tick(ctx);
        self.cpc.tick();
        self.ledger.tick(ctx);
        self.receivables.tick();
        self.guard_close(ctx);
        if self.payroll.is_busy()
            || self.vat.is_busy()
            || self.cpc.is_busy()
            || self.ledger.is_busy()
            || self.receivables.is_busy()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.placed {
            self.place_window(ui.ctx());
        }
        self.confirm_close_ui(ui.ctx());
        self.update_ui(ui);
        let version = format!("버전 {VERSION}");
        let tool = match self.screen {
            Screen::Home => {
                let dropped: Vec<std::path::PathBuf> =
                    ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
                self.open_files(dropped);
                if let Some(screen) = shell::home(ui, &version) {
                    self.go(screen);
                }
                return;
            }
            Screen::Settings => None,
            Screen::Tool(tool) => Some(tool),
        };
        // 건별산출이 처리 중이면 다른 화면으로 옮기지 못한다.
        let locked = self.cpc.is_busy() || self.ledger.receiving() || self.receivables.receiving();
        let mut next = shell::sidebar(ui, tool, locked, &version);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(style::APP_BG).inner_margin(egui::Margin {
                left: 36,
                right: 36,
                top: 22,
                bottom: 12,
            }))
            .show(ui, |ui| {
                if tool == Some(Tool::Vat) {
                    self.vat.tabs(ui);
                }
                ui.horizontal(|ui| {
                    shell::title(ui, tool.map_or("설정", Tool::label));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if shell::gear(ui, tool.is_none(), !locked).clicked() {
                            next = Some(Screen::Settings);
                        }
                        if tool == Some(Tool::Payroll) {
                            self.payroll.result_buttons(ui);
                        }
                    });
                });
                let Some(tool) = tool else {
                    let working = self.is_working();
                    if self.settings.ui(ui, working) {
                        std::process::exit(0);
                    }
                    return;
                };
                match tool {
                    Tool::Payroll => self.payroll.ui(ui),
                    Tool::Vat => self.vat.ui(ui),
                    Tool::Cpc => self.cpc.ui(ui),
                    Tool::Ledger => self.ledger.ui(ui),
                    Tool::Card => self.card.ui(ui),
                    Tool::Receivables => self.receivables.ui(ui),
                    Tool::Zeropay => self.zeropay.ui(ui),
                }
            });
        if let Some(screen) = next {
            self.go(screen);
        }
    }
}

fn main() {
    if vat_review::worker() || update::watcher() {
        return;
    }
    // 크롬·엣지가 확장 프로그램(Taxass 도우미 또는 예전 카드매출 도우미)의 연결 도우미로 띄운 경우에는
    // 화면 없이 메시지만 옮긴다. 붙을 파이프는 확장의 인사말로 정한다.
    if let Some(id) = cardsales::native_host::caller_extension_id() {
        cardsales::native_host::run_choosing_pipe(|first| payroll_link::pipe_for(&id, first));
        return;
    }
    // 제로페이 화면이 띄운 작업 프로세스: 제로페이 창을 열고 받기를 진행한다.
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some(zeropay::WORKER_ARG) {
        let _ = storage::attach(&paths::database_file());
        zeropay::worker::run();
        return;
    }
    startup::install_panic_hook();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let files: Vec<std::path::PathBuf> = update::begin(args).into_iter().map(Into::into).collect();
    let title = format!("Taxass {VERSION}");
    if !single::acquire(&title, !files.is_empty()) {
        update::shown();
        return;
    }
    // 실패하면 창을 띄우지 않고 끝낸다. 업데이트 직후면 쓰던 버전으로 되돌아간다. [APP-D05] [APP-D06]
    if let Err(e) = storage::init(&paths::database_file(), &paths::old_sources()) {
        startup::show_error(&e);
        return;
    }
    std::thread::spawn(|| storage::backup(&chrono::Local::now().format("%Y-%m-%d").to_string()));
    received::clear(&paths::received_dir());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([760.0, MIN_HEIGHT])
            .with_drag_and_drop(true),
        renderer: startup::renderer(),
        ..Default::default()
    };
    match eframe::run_native("Taxass", options, Box::new(|cc| Ok(Box::new(Taxass::new(cc, files))))) {
        Ok(()) => update::shown(),
        Err(e) => startup::handle_failure(&e.to_string()),
    }
}
