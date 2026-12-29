use super::{
    Tab, latest,
    receive::{Stage, month_ends},
};
use crate::{
    payroll_link::{self, Screen, Want},
    style, widgets,
};
use eframe::egui::{self, Ui};
use std::time::Duration;

impl Tab {
    pub fn is_busy(&self) -> bool {
        self.output.busy()
            || self.task.is_some()
            || self.receiver.busy()
            || self.payout.as_ref().is_some_and(|p| p.busy())
    }

    pub fn receiving(&self) -> bool {
        self.output.busy()
            || !matches!(self.receiver.stage, Stage::Idle)
            || self.payout.as_ref().is_some_and(|p| p.busy())
    }

    pub(super) fn reset_source(&mut self) {
        self.return_to_payout = false;
        self.receiver = Default::default();
        self.received = None;
        self.owner = None;
        self.unassigned.clear();
        self.groups = Default::default();
        self.result = None;
        self.selected = None;
        self.purchases.clear();
    }

    pub(super) fn refresh_company(&mut self) {
        self.reset_source();
        payroll_link::shared().link.look_again();
    }

    pub(super) fn compare_received(&mut self) {
        let Some(data) = self.received.clone() else { return };
        let purchases = self.purchases.clone();
        self.unassigned.clear();
        self.result = None;
        self.selected = None;
        self.task = Some(std::thread::spawn(move || {
            ledger::receivables::review_direct(&data.files, &data.request, &data.code, &purchases)
                .map_err(|e| format!("{e:#}"))
        }));
    }

    pub(super) fn direct_ui(&mut self, ui: &mut Ui) {
        if let Some(data) = &self.received {
            let refresh = ui
                .horizontal_wrapped(|ui| {
                    ui.strong(&data.label);
                    ui.add(widgets::main_button("다른업체조회")).clicked()
                })
                .inner;
            if refresh {
                self.refresh_company();
                return;
            }
            ui.small(
                "거래처 코드 순서 · 원장 잔액은 거래처별 초기이월에 마감일까지의 차변과 대변을 반영한 금액입니다.",
            );
            if data.verified {
                ui.colored_label(style::OK, "기수 전체 합계잔액시산표 일치");
            } else {
                ui.colored_label(style::ERROR, "기수 전체 합계잔액시산표 확인 필요");
                for note in &data.notes {
                    ui.label(note);
                }
            }
            ui.horizontal_wrapped(|ui| {
                if self.purchase_buttons(ui) {
                    self.compare_received();
                }
                if ui.button("원장 다시 받기").clicked() {
                    self.reset_source();
                }
            });
            self.purchase_names(ui);
            return;
        }
        let w = payroll_link::shared();
        if self.receiver.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&self.receiver.status);
                if ui.button("멈추기").clicked() {
                    w.link.stop();
                    self.reset_source();
                }
            });
            return;
        }
        if ui.add(widgets::main_button("다른업체조회")).clicked() {
            self.refresh_company();
        }
        if let Stage::Choose { site, index, end } = &mut self.receiver.stage {
            ui.strong(format!("{} · 제{}기 · 업체코드 {}", site.company, site.gisu, site.company_code));
            let mut run = false;
            let mut cancel = false;
            ui.horizontal_wrapped(|ui| {
                ui.label("계정");
                let selected = index.map_or_else(
                    || "선택하세요".into(),
                    |i| format!("[{}] {}", site.accounts[i].code, site.accounts[i].name),
                );
                egui::ComboBox::from_id_salt("card-account").width(210.).selected_text(selected).show_ui(ui, |ui| {
                    for (i, a) in site.accounts.iter().enumerate() {
                        ui.add_enabled_ui(a.selectable, |ui| {
                            ui.selectable_value(index, Some(i), format!("[{}] {}", a.code, a.name));
                        })
                        .response
                        .on_disabled_hover_text(&a.note);
                    }
                });
                ui.label("마감월");
                egui::ComboBox::from_id_salt("card-cutoff").selected_text(end.format("%Y년 %m월").to_string()).show_ui(
                    ui,
                    |ui| {
                        for day in month_ends(site, latest()).into_iter().rev() {
                            ui.selectable_value(end, day, day.format("%Y년 %m월").to_string());
                        }
                    },
                );
                run = ui.add_enabled(index.is_some(), widgets::main_button("원장 받기 및 대조")).clicked();
                cancel = ui.button("취소").clicked();
            });
            ui.horizontal_wrapped(|ui| {
                self.purchase_buttons(ui);
            });
            self.purchase_names(ui);
            if cancel {
                self.reset_source();
            } else if run {
                self.result = self.receiver.receive(&w).err().map(Err);
                ui.ctx().request_repaint();
            }
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        if let Some(e) = w.extension.as_ref().err().cloned().or(w.register_error.clone()).or_else(|| w.link.error()) {
            ui.colored_label(style::ERROR, e);
            return;
        }
        match w.link.screen(Want::Ledger) {
            Screen::Waiting => {
                ui.label(w.link.waiting_text());
            }
            Screen::Blocked(why) => {
                if widgets::strip(ui, Some(false), &why, Some("다시 확인")) {
                    w.link.look_again();
                }
            }
            Screen::Open(open) => {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("{} · 제{}기", open.company, open.gisu.unwrap_or_default()));
                    if ui.add(widgets::main_button("계정 조회")).clicked() {
                        self.result = self.receiver.probe(&w, open).err().map(Err);
                        ui.ctx().request_repaint();
                    }
                });
            }
        }
        ui.small("위하고 T 회계 메인화면에서 업체를 열어 두세요. 계정별원장과 거래처별 초기이월을 함께 받습니다.");
    }

    fn purchase_names(&self, ui: &mut Ui) {
        for path in &self.purchases {
            ui.small(path.file_name().unwrap_or_default().to_string_lossy()).on_hover_text(path.display().to_string());
        }
    }
}
