#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! TaxLoom: 급여·소득 집계, 부가세 집계, 건별산출을 한 창에서 쓰는 Windows 앱.

mod cpc_presets;
mod cpc_tab;
mod ime;
mod paths;
mod payroll_tab;
mod startup;
mod style;
mod vat_tab;
mod widgets;

use eframe::egui;

/// 화면에 보이는 버전: `0.1.0 (커밋)`
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("TAXLOOM_BUILD"), ")");

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Payroll,
    Vat,
    Cpc,
}

impl Tool {
    const ALL: [Tool; 3] = [Tool::Payroll, Tool::Vat, Tool::Cpc];

    fn label(self) -> &'static str {
        match self {
            Tool::Payroll => "급여·소득 집계",
            Tool::Vat => "부가세 집계",
            Tool::Cpc => "건별산출",
        }
    }
}

struct TaxLoom {
    tool: Tool,
    payroll: payroll_tab::PayrollTab,
    vat: vat_tab::VatTab,
    cpc: cpc_tab::CpcTab,
}

impl TaxLoom {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        startup::mark_started();
        style::install(&cc.egui_ctx);
        let mut cpc = cpc_tab::CpcTab::default();
        let mut tool = Tool::Payroll;
        let mut payroll = payroll_tab::PayrollTab::default();
        // 실행 파일에 엑셀을 끌어 놓거나 "연결 프로그램"으로 열면 그 파일을 바로 연다.
        // 한 개면 건별산출 원본, 여러 개면 급여·소득 집계 원천 자료로 본다.
        let args: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
        match args.len() {
            0 => {}
            1 => {
                cpc.choose_file(args[0].clone());
                tool = Tool::Cpc;
            }
            _ => payroll.import(args, None),
        }
        Self { tool, payroll, vat: vat_tab::VatTab::default(), cpc }
    }
}

impl eframe::App for TaxLoom {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("tools").show(ui, |ui| {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(egui::RichText::new("TaxLoom").size(22.0).strong().color(style::INK));
                ui.add_space(18.0);
                let busy = self.cpc.is_busy();
                for tool in Tool::ALL {
                    let selected = self.tool == tool;
                    let text = egui::RichText::new(tool.label()).size(15.0);
                    let resp = ui.add_enabled(!busy || selected, egui::Button::selectable(selected, text));
                    if resp.clicked() {
                        if tool == Tool::Cpc && self.tool != Tool::Cpc {
                            // 부가세 집계에서 업체를 추가·삭제했을 수 있다.
                            self.cpc.refresh_companies();
                        }
                        self.tool = tool;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(format!("버전 {VERSION}")).small().color(style::MUTED));
                });
            });
            ui.add_space(8.0);
        });

        egui::CentralPanel::default().show(ui, |ui| match self.tool {
            Tool::Payroll => self.payroll.ui(ui),
            Tool::Vat => self.vat.ui(ui),
            Tool::Cpc => self.cpc.ui(ui),
        });
    }
}

fn main() {
    startup::install_panic_hook();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("TaxLoom {VERSION}"))
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([760.0, 600.0])
            .with_drag_and_drop(true),
        renderer: startup::renderer(),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native("TaxLoom", options, Box::new(|cc| Ok(Box::new(TaxLoom::new(cc))))) {
        startup::handle_failure(&e.to_string());
    }
}
