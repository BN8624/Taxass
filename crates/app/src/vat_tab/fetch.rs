//! 부가세 화면의 '위하고에서 받기': 확장이 위하고 회계 매입매출장(기수 전체)을 서버에서 받아 엑셀로 저장하면
//! 그 파일을 매입매출장으로 고르고 처리까지 한다. 급여 화면과 같은 확장 연결(payroll_link::shared)을 쓴다.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use super::{VatTab, confirm};
use crate::payroll_link::{self, Event, Wehago};
use crate::style;

#[derive(Default)]
pub(super) struct Fetch {
    pub(super) since: Option<Instant>,
    pub(super) started: bool,
    pub(super) status: String,
    pub(super) log: Vec<(String, bool)>,
}

impl VatTab {
    pub(super) fn wehago(&mut self) -> &Wehago {
        self.wehago.get_or_insert_with(payroll_link::shared)
    }

    pub(super) fn start_fetch(&mut self) {
        if self.fetch.since.is_some() {
            return;
        }
        self.fetch = Fetch::default();
        let w = self.wehago().clone();
        if let Err(e) = &w.extension {
            self.fetch.log.push((format!("확장 프로그램 파일을 풀지 못했습니다: {e}"), true));
            return;
        }
        match w.link.probe_vat() {
            Ok(()) => {
                self.fetch.since = Some(Instant::now());
                self.fetch.status = "위하고의 업체 확인 중".into();
            }
            Err(e) => self.fetch.log.push((e, true)),
        }
    }

    fn site(&mut self, company: String, year: i32, tab_id: i64) -> Result<(), String> {
        let ask = if self.company.is_empty() {
            format!(
                "위하고 {company} · {year}년 기수 매입매출장 전체를 받습니다.\n받은 뒤 부가세 업체를 고르고 처리 시작을 눌러 주세요."
            )
        } else {
            format!(
                "위하고 {company} · {year}년 기수 매입매출장 전체를 받아\n부가세 업체 '{}'(으)로 처리합니다.\n위하고에 열린 회사가 이 업체와 일치합니까?",
                self.company
            )
        };
        if !confirm("위하고 업체 확인", &ask) {
            return Err("자료를 받지 않았습니다.".into());
        }
        self.wehago().link.run_vat(company, year, tab_id)?;
        self.fetch.since = Some(Instant::now());
        self.fetch.status = "위하고 응답 대기 중".into();
        Ok(())
    }

    fn finish(&mut self, files: Vec<PathBuf>, todo: Vec<String>) -> Result<(), String> {
        let [file] = files.as_slice() else {
            return Err(if todo.is_empty() {
                "받은 매입매출장 파일을 찾지 못했습니다.".into()
            } else {
                "매입매출장을 받지 못했습니다. 위하고 탭의 기록을 확인해 주세요.".into()
            });
        };
        self.fetch.log.push((format!("받은 파일: {}", file.display()), false));
        self.file = Some(file.clone());
        if self.company.is_empty() {
            self.status = "매입매출장을 받았습니다. 업체를 고른 뒤 처리 시작을 누르세요.".into();
        } else {
            self.process();
        }
        Ok(())
    }

    pub(super) fn poll_fetch(&mut self, ctx: &egui::Context) {
        ctx.request_repaint_after(Duration::from_millis(if self.fetch.since.is_some() { 300 } else { 1000 }));
        let Some(since) = self.fetch.since else {
            return;
        };
        let Some(w) = self.wehago.clone() else {
            return;
        };
        for e in w.link.take_events() {
            if self.fetch.since.is_none() {
                break;
            }
            let r = match e {
                Event::Site { company, year, tab_id } => self.site(company, year, tab_id),
                Event::LedgerAccounts(_) => continue,
                Event::Started => {
                    self.fetch.started = true;
                    self.fetch.status = "받는 중".into();
                    Ok(())
                }
                Event::Refused(e) | Event::Failed(e) => Err(e),
                Event::Status(t) => {
                    self.fetch.status = t;
                    Ok(())
                }
                Event::Log { text, bad } => {
                    self.fetch.log.push((text, bad));
                    Ok(())
                }
                Event::Done { files, todo, .. } => {
                    self.fetch.since = None;
                    self.finish(files, todo)
                }
            };
            if let Err(e) = r {
                self.fetch.since = None;
                self.fetch.log.push((e, true));
            }
        }
        if self.fetch.since == Some(since) && !self.fetch.started && since.elapsed() > Duration::from_secs(30) {
            w.link.cancel();
            self.fetch.since = None;
            self.fetch.log.push(("위하고 탭이 답하지 않습니다. 탭을 새로 고친 뒤 다시 눌러 주세요.".into(), true));
        }
    }

    pub(super) fn stop_fetch(&mut self) {
        if self.fetch.since.take().is_none() {
            return;
        }
        if let Some(w) = &self.wehago {
            w.link.stop();
        }
        self.fetch.status.clear();
        self.fetch.log.push(("받기를 멈췄습니다.".into(), true));
    }

    pub(super) fn fetch_ui(&mut self, ui: &mut egui::Ui) {
        let Some(w) = self.wehago.clone() else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            let orange = Color32::from_rgb(190, 120, 20);
            if let Some(e) = w.link.error().or(w.register_error.clone()) {
                ui.label(RichText::new(format!("위하고 확장 프로그램 연결 불가: {e}")).color(style::ERROR).small());
            } else if let Some(why) = w.link.outdated() {
                ui.label(RichText::new(format!("● {why}")).color(orange).small());
            } else if let Some(b) = w.link.browser() {
                ui.label(RichText::new(format!("● 위하고 확장 프로그램 연결됨 ({b})")).color(style::OK).small());
            } else {
                ui.label(
                    RichText::new("● 위하고 확장 프로그램 연결 안 됨 (설치 방법은 급여·소득 집계 화면에 있습니다)")
                        .color(orange)
                        .small(),
                );
            }
            if self.fetch.since.is_some() {
                ui.label(RichText::new(&self.fetch.status).small().color(style::ACCENT));
            }
        });
        if self.fetch.log.is_empty() {
            return;
        }
        egui::Frame::new()
            .fill(Color32::WHITE)
            .stroke(egui::Stroke::new(1.0, style::LINE))
            .corner_radius(6.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().id_salt("vat-fetch-log").max_height(110.0).stick_to_bottom(true).show(
                    ui,
                    |ui| {
                        for (line, bad) in &self.fetch.log {
                            let text = RichText::new(line).small();
                            let text = if *bad { text.color(style::ERROR).strong() } else { text.color(style::INK) };
                            ui.add(egui::Label::new(text).wrap());
                        }
                    },
                );
            });
    }
}
