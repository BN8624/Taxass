#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! TaxLoom: 급여·소득 집계, 부가세 집계, 건별산출을 한 창에서 쓰는 Windows 앱.

mod cpc_tab;
mod ime;
mod payroll_tab;
mod startup;
mod style;
mod widgets;

use eframe::egui;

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
        Self { tool, payroll, cpc }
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
                        self.tool = tool;
                    }
                }
            });
            ui.add_space(8.0);
        });

        egui::CentralPanel::default().show(ui, |ui| match self.tool {
            Tool::Payroll => self.payroll.ui(ui),
            Tool::Vat => pending(ui, "부가세 집계", "Tally"),
            Tool::Cpc => self.cpc.ui(ui),
        });
    }
}

fn pending(ui: &mut egui::Ui, name: &str, old: &str) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(name).size(20.0).strong());
        ui.add_space(8.0);
        ui.label(format!("{name} 기능은 옮기는 중입니다. 완료될 때까지 기존 {old}을(를) 사용하세요."));
    });
}

fn main() {
    startup::install_panic_hook();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("TaxLoom")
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
