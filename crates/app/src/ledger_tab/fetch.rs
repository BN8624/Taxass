use super::{Direct, LedgerTab, primary, won};
use crate::payroll_link::{self, Event, LedgerSite, Open, Screen, Trial, Want};
use crate::{style, widgets};
use chrono::{Datelike, Months, NaiveDate};
use eframe::egui;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

pub(super) enum Fetch {
    Loading(Instant),
    Choose { site: LedgerSite, codes: BTreeSet<String>, cutoff: Option<NaiveDate> },
    Receiving { since: Instant, status: String, request: ledger::DirectReview, accounts: usize },
}

const UNSURE_TRIAL: &str =
    "위하고 합계잔액시산표와 대조한 결과를 확인하지 못했습니다. 시산표의 기말 잔액과 직접 맞춰 보세요.";
const MAIN_ACCOUNTS: [&str; 4] = ["외상매출금", "공사미수금", "외상매입금", "미지급금"];

fn main_rank(name: &str) -> Option<usize> {
    let name: String = name.split_whitespace().collect();
    MAIN_ACCOUNTS.iter().position(|m| *m == name)
}

fn arrange(mut site: LedgerSite) -> (LedgerSite, BTreeSet<String>) {
    site.accounts.sort_by(|a, b| {
        (main_rank(&a.name).unwrap_or(usize::MAX), &a.code).cmp(&(main_rank(&b.name).unwrap_or(usize::MAX), &b.code))
    });
    let codes =
        site.accounts.iter().filter(|a| a.selectable && main_rank(&a.name).is_some()).map(|a| a.code.clone()).collect();
    (site, codes)
}

fn cutoff_ui(ui: &mut egui::Ui, site: &LedgerSite, cutoff: &mut Option<NaiveDate>) {
    ui.horizontal(|ui| {
        ui.label("대조 마감월(기준일)");
        let auto = "자동 · 마지막 거래월";
        egui::ComboBox::from_id_salt("ledger-cutoff")
            .selected_text(cutoff.map_or_else(|| auto.to_owned(), |d| d.to_string()))
            .show_ui(ui, |ui| {
                ui.selectable_value(cutoff, None, auto);
                let mut month = site.from.with_day(1).unwrap();
                while month <= site.to {
                    let next = month.checked_add_months(Months::new(1)).unwrap();
                    let day = next.pred_opt().unwrap().min(site.to);
                    ui.selectable_value(cutoff, Some(day), day.to_string());
                    month = next;
                }
            });
    });
    ui.small("기수 전체를 받고 기준일까지 대조합니다. 거래가 없으면 자동 기준일은 기수 종료일입니다.");
}

impl LedgerTab {
    pub fn connect(&mut self) {
        self.wehago.get_or_insert_with(payroll_link::shared);
        self.companies = vat::SettingsStore::new(crate::paths::companies_file())
            .load_all()
            .map(|all| all.into_keys().collect())
            .unwrap_or_default();
    }

    pub fn receiving(&self) -> bool {
        self.fetch.is_some()
    }

    fn matches_site(&self, site: &LedgerSite) -> bool {
        self.company.replace(char::is_whitespace, "") == site.company.replace(char::is_whitespace, "")
            && self.gisu.trim().parse::<u32>() == Ok(site.gisu)
            && (self.company_code.trim().is_empty() || self.company_code.trim() == site.company_code)
    }

    fn probe(&mut self) -> Result<(), String> {
        let w = self.wehago.as_ref().ok_or("위하고 연결을 확인하세요.")?;
        w.extension.as_ref().map_err(Clone::clone)?;
        if let Some(e) = w.link.error().or_else(|| w.register_error.clone()) {
            return Err(e);
        }
        let gisu = self.gisu.trim().parse().map_err(|_| "위하고 기수를 숫자로 입력하세요.")?;
        w.link.probe_ledger(self.company.trim(), gisu, self.company_code.trim())?;
        self.fetch = Some(Fetch::Loading(Instant::now()));
        Ok(())
    }

    pub(super) fn poll_fetch(&mut self, ctx: &egui::Context) {
        let (since, limit) = match &self.fetch {
            Some(Fetch::Loading(since)) => (*since, 75),
            Some(Fetch::Receiving { since, .. }) => (*since, 160),
            _ => return,
        };
        ctx.request_repaint_after(Duration::from_millis(200));
        let Some(w) = &self.wehago else { return };
        for event in w.link.take_events() {
            match event {
                Event::LedgerAccounts(site)
                    if matches!(self.fetch, Some(Fetch::Loading(_))) && self.matches_site(&site) =>
                {
                    let (site, codes) = arrange(site);
                    self.fetch = Some(Fetch::Choose { site, codes, cutoff: None });
                    return;
                }
                Event::Refused(e) | Event::Failed(e) => {
                    self.error = e;
                    self.fetch = None;
                    return;
                }
                Event::Done { files, todo, mut notes, trial, .. } => {
                    if let Some(Fetch::Receiving { request, accounts, .. }) = self.fetch.take()
                        && files.len() == 2
                        && todo.is_empty()
                    {
                        self.take_files(files);
                        if self.error.is_empty() {
                            let matched = (trial == Trial::Match(accounts)).then_some(accounts);
                            if matched.is_none() && trial != Trial::Noted {
                                notes.insert(0, UNSURE_TRIAL.into());
                            }
                            self.direct = Some(Direct { request, notes, matched });
                            self.start(ctx);
                        }
                    } else {
                        self.error = "원장 두 파일을 모두 받지 못했습니다.".into();
                    }
                    return;
                }
                Event::Status(text) => {
                    if let Some(Fetch::Receiving { status, .. }) = &mut self.fetch {
                        *status = text;
                    }
                }
                Event::Started | Event::Log { .. } | Event::Progress { .. } => {}
                _ => {
                    self.fetch = None;
                    self.error = "선택한 업체·기수와 위하고 응답이 다릅니다.".into();
                    return;
                }
            }
        }
        if since.elapsed() > Duration::from_secs(limit) {
            w.link.cancel();
            self.fetch = None;
            self.error = "위하고 응답 시간이 지났습니다. 업체 메인화면에서 다시 시도하세요.".into();
        }
    }

    pub(super) fn fetch_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(fetch) = &self.fetch {
            let status = match fetch {
                Fetch::Loading(_) => "업체·기수 확인 및 계정 목록 조회 중",
                Fetch::Receiving { status, .. } => status,
                Fetch::Choose { .. } => return,
            };
            let mut stop = false;
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(status);
                stop = ui.button("받기 멈춤").clicked();
            });
            if stop {
                if let Some(w) = &self.wehago {
                    w.link.stop();
                }
                self.fetch = None;
            }
            return;
        }
        if !self.manual {
            self.open_company_ui(ui);
            return;
        }
        ui.label("위하고 업체 메인화면을 열고 대조할 업체와 기수를 지정하세요.");
        ui.horizontal_wrapped(|ui| {
            ui.label("업체");
            if !self.companies.is_empty() {
                egui::ComboBox::from_id_salt("ledger-company").selected_text("목록").width(70.).show_ui(ui, |ui| {
                    for name in &self.companies {
                        if ui.selectable_value(&mut self.company, name.clone(), name).changed() {
                            self.gisu.clear();
                            self.company_code.clear();
                        }
                    }
                });
            }
            ui.add(egui::TextEdit::singleline(&mut self.company).hint_text("업체명").desired_width(160.));
            ui.label("제");
            ui.add(egui::TextEdit::singleline(&mut self.gisu).desired_width(46.).hint_text("숫자"));
            ui.label("기");
            ui.add(
                egui::TextEdit::singleline(&mut self.company_code).hint_text("업체코드(동명 업체)").desired_width(135.),
            );
            if ui.add_enabled(self.job.is_none(), primary("위하고에서 받기")).clicked() {
                self.error.clear();
                if let Err(e) = self.probe() {
                    self.error = e;
                }
                ui.ctx().request_repaint();
            }
            if ui.button("열린 업체로 받기").clicked() {
                self.manual = false;
                self.error.clear();
            }
            self.diagnose.ui(ui, crate::diagnose::Target::Ledger);
        });
        ui.small(
            "같은 이름의 업체가 있으면 위하고 업체코드를 지정하세요. 다음 화면에서 계정과 대조 마감월을 선택합니다.",
        );
    }

    fn open_company_ui(&mut self, ui: &mut egui::Ui) {
        ui.ctx().request_repaint_after(Duration::from_millis(1000));
        let link = self.wehago.as_ref().map(|w| w.link.clone());
        match link.as_ref().map_or(Screen::Waiting, |l| l.screen(Want::Ledger)) {
            Screen::Open(open) => {
                let gisu = open.gisu.unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(format!("{} · 제{gisu}기", open.company)).font(style::bold(17.0)));
                        let code = if open.company_code.is_empty() {
                            String::new()
                        } else {
                            format!(" · 업체코드 {}", open.company_code)
                        };
                        ui.small(format!("위하고에 열린 화면에서 읽음{code}"));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(self.job.is_none(), widgets::main_button("위하고에서 받기")).clicked()
                        {
                            self.receive_open(open);
                        }
                        if ui.button("다른 업체").clicked() {
                            self.manual = true;
                        }
                    });
                });
            }
            Screen::Blocked(why) => {
                if widgets::strip(ui, Some(false), &why, Some("다시 확인"))
                    && let Some(link) = link
                {
                    link.look_again();
                }
            }
            Screen::Waiting => {
                widgets::strip(ui, None, link.as_ref().map_or("", |l| l.waiting_text()), None);
            }
        }
        self.diagnose.ui(ui, crate::diagnose::Target::Ledger);
    }

    fn receive_open(&mut self, open: Open) {
        self.company = open.company;
        self.gisu = open.gisu.map(|g| g.to_string()).unwrap_or_default();
        self.company_code = open.company_code;
        self.error.clear();
        if let Err(e) = self.probe() {
            self.error = e;
        }
    }

    pub(super) fn accounts_ui(&mut self, ctx: &egui::Context) {
        let Some(Fetch::Choose { site, codes, cutoff }) = &mut self.fetch else { return };
        let mut cancel = false;
        let mut run = false;
        let modal = egui::Modal::new(egui::Id::unique("ledger-accounts")).show(ctx, |ui| {
            ui.set_width(540.);
            ui.heading(format!("{} · 제{}기", site.company, site.gisu));
            ui.label(format!("위하고 업체코드: {}", site.company_code));
            if self.company_code.trim().is_empty() {
                ui.small("Taxass에 대조할 업체코드를 지정하지 않았습니다. 동명 업체라면 취소 후 코드를 입력하세요.");
            }
            ui.label(format!("전체 조회기간  {} ~ {}", site.from, site.to));
            cutoff_ui(ui, site, cutoff);
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("계정과목 · 거래처별 초기이월");
                if ui.button("전체 선택").clicked() {
                    codes.extend(site.accounts.iter().filter(|a| a.selectable).map(|a| a.code.clone()));
                }
                if ui.button("선택 해제").clicked() {
                    codes.clear();
                }
            });
            egui::ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                let mut others = false;
                for a in &site.accounts {
                    if !others && main_rank(&a.name).is_none() {
                        others = true;
                        ui.separator();
                        ui.small("그 밖의 계정 · 필요하면 체크하세요");
                    }
                    let mut selected = codes.contains(&a.code);
                    ui.horizontal(|ui| {
                        let check = ui.add_enabled(
                            a.selectable,
                            egui::Checkbox::new(&mut selected, format!("[{}] {}", a.code, a.name)),
                        );
                        if check.changed() {
                            if selected {
                                codes.insert(a.code.clone());
                            } else {
                                codes.remove(&a.code);
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if a.selectable {
                                ui.label(format!("{}원", won(a.amount)));
                            } else {
                                ui.label(egui::RichText::new(&a.note).color(style::MUTED));
                            }
                        });
                    });
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.colored_label(style::ACCENT, format!("{}개 선택", codes.len()));
                run = ui.add_enabled(!codes.is_empty(), primary("선택한 계정 받기")).clicked();
                cancel = ui.button("취소").clicked();
            });
        });
        if cancel || modal.should_close() {
            self.fetch = None;
        } else if run {
            let Some(w) = &self.wehago else { return };
            match w.link.run_ledger(site, codes) {
                Ok(()) => {
                    let request = ledger::DirectReview {
                        company: site.company.clone(),
                        company_code: site.company_code.clone(),
                        gisu: site.gisu,
                        start: site.from,
                        end: site.to,
                        cutoff: *cutoff,
                    };
                    self.fetch = Some(Fetch::Receiving {
                        since: Instant::now(),
                        status: "위하고 응답 대기 중".into(),
                        request,
                        accounts: codes.len(),
                    });
                    ctx.request_repaint();
                }
                Err(e) => {
                    self.fetch = None;
                    self.error = e;
                }
            }
        }
    }
}
