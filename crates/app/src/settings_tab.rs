//! 설정 화면: 백업 되돌리기. 파일을 바꾸는 일은 다시 켜진 앱이 저장 파일을 열기 전에 한다. [APP-D06]

use chrono::{Datelike, NaiveDate};
use eframe::egui::{self, Color32, RichText};
use storage::Backup;

use crate::style;
use crate::widgets::{self, Notice};

#[derive(Default)]
pub struct SettingsTab {
    backups: Vec<Backup>,
    asking: Option<Backup>,
    last: Option<String>,
    failure: Option<String>,
    notice: Option<Notice>,
}

fn day_label(day: NaiveDate) -> String {
    let names = ["월", "화", "수", "목", "금", "토", "일"];
    format!("{day} ({})", names[day.weekday().num_days_from_monday() as usize])
}

fn note(backup: &Backup, today: NaiveDate) -> String {
    let ago = match (today - backup.day).num_days() {
        ..=0 => "오늘".to_string(),
        days => format!("{days}일 전"),
    };
    match backup.before_restore {
        Some(time) => format!("{ago} {} 되돌리기 직전", time.format("%H:%M")),
        None => ago,
    }
}

/// 마지막 자동 백업의 때. 파일 시각이 이름의 날짜와 다르면(사본을 옮긴 경우 등) 날짜만 적는다.
fn last_daily(backups: &[Backup], made: impl Fn(&Backup) -> Option<chrono::NaiveDateTime>) -> Option<String> {
    let backup = backups.iter().filter(|b| b.before_restore.is_none()).max_by_key(|b| b.day)?;
    let time = made(backup).filter(|at| at.date() == backup.day).map(|at| at.format(" %H:%M").to_string());
    Some(format!("마지막 자동 백업 · {}{}", day_label(backup.day), time.unwrap_or_default()))
}

fn modified(backup: &Backup) -> Option<chrono::NaiveDateTime> {
    let time = std::fs::metadata(&backup.path).ok()?.modified().ok()?;
    Some(chrono::DateTime::<chrono::Local>::from(time).naive_local())
}

impl SettingsTab {
    pub fn open(&mut self) {
        (self.asking, self.notice) = (None, None);
        self.failure = storage::backup_failure();
        match storage::backups() {
            Ok(found) => self.backups = found,
            Err(e) => {
                self.backups.clear();
                self.notice = Notice::bad(e);
            }
        }
        self.last = last_daily(&self.backups, modified);
    }

    /// `working`이면 받기·계산이 끝날 때까지 되돌리지 못한다. 다시 켤 준비가 끝났으면 true(이 창을 닫는다).
    pub fn ui(&mut self, ui: &mut egui::Ui, working: bool) -> bool {
        if let Some(notice) = &self.notice {
            notice.ui(ui);
        }
        ui.add_space(6.0);
        let today = chrono::Local::now().date_naive();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Frame::group(ui.style()).fill(Color32::WHITE).corner_radius(8.0).inner_margin(18.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let muted = |text: &str| RichText::new(text).color(style::MUTED);
                ui.label(RichText::new("백업 되돌리기").font(style::bold(18.0)));
                ui.label(muted("하루에 한 번, 앱을 켤 때 자동으로 백업합니다. 최근 10개를 남깁니다."));
                if let Some(reason) = &self.failure {
                    let text = format!(
                        "오늘 자동 백업을 하지 못했습니다. 디스크 공간을 확인한 뒤 Taxass를 다시 켜면 다시 백업합니다. ({reason})"
                    );
                    ui.label(RichText::new(text).color(style::ERROR));
                }
                if let Some(last) = &self.last {
                    let color = if self.failure.is_some() { style::MUTED } else { style::OK };
                    ui.label(RichText::new(last).color(color));
                }
                if working {
                    ui.label(RichText::new("받기나 계산이 끝난 뒤에 되돌릴 수 있습니다.").color(style::ERROR));
                }
                ui.add_space(8.0);
                if self.backups.is_empty() {
                    ui.separator();
                    ui.label(muted("아직 백업이 없습니다."));
                }
                for backup in &self.backups {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.set_min_height(30.0);
                        let day = ui.label(day_label(backup.day));
                        ui.add_space(150.0 - day.rect.width());
                        ui.label(muted(&note(backup, today)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled(!working, egui::Button::new("되돌리기")).clicked() {
                                self.asking = Some(backup.clone());
                            }
                        });
                    });
                }
                ui.separator();
                ui.add_space(4.0);
                ui.label(muted("급여 장부, 카드매출 내역, 업체 설정, 제로페이 업체가 모두 그날 상태로 돌아갑니다."));
                ui.label(muted("직접 저장한 엑셀은 바뀌지 않습니다. 앱이 받아 둔 임시 자료는 다시 켜질 때 지워지니 필요하면 다시 받으세요."));
            });
        });
        self.ask_ui(ui.ctx(), today, working)
    }

    fn ask_ui(&mut self, ctx: &egui::Context, today: NaiveDate, working: bool) -> bool {
        let Some(backup) = self.asking.clone() else { return false };
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("restore-backup")).show(ctx, |ui| {
            ui.set_width(460.0);
            let time = backup.before_restore.map(|_| format!(" ({})", note(&backup, today))).unwrap_or_default();
            ui.label(RichText::new(format!("{}{time} 상태로 되돌릴까요?", backup.day)).font(style::bold(17.0)));
            ui.add_space(6.0);
            for text in [
                "그 뒤에 저장한 내용은 화면에서 사라집니다.",
                "지금 자료는 먼저 따로 백업하므로 다시 돌아올 수 있습니다.",
                "되돌린 뒤 Taxass가 자동으로 다시 켜집니다.",
            ] {
                ui.label(RichText::new(text).color(style::MUTED));
            }
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!working, widgets::main_button("되돌리기")).clicked() {
                    answer = Some(true);
                }
                if ui.button("취소").clicked() {
                    answer = Some(false);
                }
            });
        });
        let Some(yes) = answer else { return false };
        self.asking = None;
        if !yes {
            return false;
        }
        let result = storage::prepare_restore(&backup, chrono::Local::now().naive_local()).and_then(|()| {
            crate::update::restart().map_err(|e| {
                storage::cancel_restore();
                format!("Taxass를 다시 켜지 못해 되돌리지 않았습니다. ({e})")
            })
        });
        if let Err(e) = result {
            self.open();
            self.notice = Notice::bad(e);
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_backup_says_when_it_was_made() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let time = chrono::NaiveTime::from_hms_opt(14, 5, 9);
        let backup = |d, before_restore| Backup { path: Default::default(), day: day(d), before_restore };
        assert_eq!(day_label(day(30)), "2026-12-30 (수)");
        assert_eq!(note(&backup(30, None), day(30)), "오늘");
        assert_eq!(note(&backup(24, None), day(30)), "6일 전");
        assert_eq!(note(&backup(29, time), day(30)), "1일 전 14:05 되돌리기 직전");
    }

    #[test]
    fn the_last_daily_backup_shows_its_time_only_when_the_file_agrees() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let backup = |d, before_restore| Backup { path: Default::default(), day: day(d), before_restore };
        let all = [backup(30, chrono::NaiveTime::from_hms_opt(14, 5, 9)), backup(29, None), backup(28, None)];
        let shown = |d| last_daily(&all, |_| day(d).and_hms_opt(9, 2, 0)).unwrap();
        assert_eq!(shown(29), "마지막 자동 백업 · 2026-12-29 (화) 09:02");
        assert_eq!(shown(30), "마지막 자동 백업 · 2026-12-29 (화)");
        assert_eq!(last_daily(&all[..1], |_| None), None);
    }
}
