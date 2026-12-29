//! 부가세 화면의 '위하고에서 받기': 확장이 위하고 회계 매입매출장(기수 전체)을 서버에서 받아 엑셀로 저장하면
//! 그 파일을 매입매출장으로 고르고 처리까지 한다. 급여 화면과 같은 확장 연결(payroll_link::shared)을 쓴다.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Color32, RichText};

use super::{VatTab, confirm};
use crate::payroll_link::{self, Event, Trial, Wehago};
use crate::receiving::Wait;
use crate::style;
use crate::widgets::{self, Notice};
use vat::CompanySettings;

#[derive(Default)]
pub(super) struct Fetch {
    pub(super) wait: Option<Wait>,
    company_at_start: Option<CompanySettings>,
    pub(super) status: String,
    pub(super) log: Vec<(String, bool)>,
}

impl VatTab {
    pub(super) fn wehago(&mut self) -> &Wehago {
        self.wehago.get_or_insert_with(payroll_link::shared)
    }

    pub(super) fn start_fetch(&mut self) {
        if self.fetch.wait.is_some() {
            return;
        }
        self.fetch = Fetch::default();
        self.notice = None;
        if self.company.is_empty() {
            self.fail("위하고에서 받기 전에 부가세 업체를 추가하고 선택하세요.".into());
            return;
        }
        match self.store.get(&self.company) {
            Ok(settings) if settings.name == self.company => self.fetch.company_at_start = Some(settings),
            Ok(_) => {
                self.fail("업체 설정 이름이 선택한 업체와 다릅니다.".into());
                return;
            }
            Err(e) => {
                self.fail(e);
                return;
            }
        }
        let w = self.wehago().clone();
        if let Err(e) = &w.extension {
            self.fail(format!("확장 프로그램 파일을 풀지 못했습니다: {e}"));
            return;
        }
        match w.link.probe_vat() {
            Ok(()) => {
                self.processed = None;
                self.fetch.wait = Some(Wait::page());
                self.fetch.status = "위하고의 업체 확인 중".into();
            }
            Err(e) => self.fail(e),
        }
    }

    fn fail(&mut self, text: String) {
        self.fetch.wait = None;
        self.fetch.log.push((text.clone(), true));
        self.notice = Notice::bad(text).map(|n| Notice { again: true, ..n });
    }

    fn verified_fetch_company(&self) -> Result<&CompanySettings, String> {
        let expected = self.fetch.company_at_start.as_ref().ok_or("받기 시작 시 확인한 업체가 없습니다.")?;
        if self.company != expected.name
            || !self.store.get(&expected.name).is_ok_and(|now| super::same_settings(&now, expected))
        {
            return Err("받기 시작 후 업체 또는 설정이 바뀌어 파일을 적용하지 않았습니다. 다시 받으세요.".into());
        }
        Ok(expected)
    }

    fn site(&mut self, company: String, year: i32, tab_id: i64) -> Result<(), String> {
        let selected = &self.verified_fetch_company()?.name;
        let ask = format!(
            "위하고 {company} · {year}년 기수 매입매출장 전체를 받아\n부가세 업체 '{selected}'(으)로 처리합니다.\n위하고에 열린 회사가 이 업체와 일치합니까?"
        );
        if !confirm("위하고 업체 확인", &ask) {
            return Err("자료를 받지 않았습니다.".into());
        }
        if !company.split_whitespace().flat_map(str::chars).eq(selected.split_whitespace().flat_map(str::chars))
            && !confirm(
                "업체명 불일치",
                &format!(
                    "위하고 상호 '{company}'와 Taxass 업체 '{}'의 이름이 다릅니다. 같은 업체의 자료임을 확인했습니까?",
                    self.company
                ),
            )
        {
            return Err("업체 이름이 달라 받지 않았습니다.".into());
        }
        self.wehago().link.run_vat(company, year, tab_id)?;
        self.fetch.wait = Some(Wait::page());
        self.fetch.status = "위하고 응답 대기 중".into();
        Ok(())
    }

    fn finish(&mut self, files: Vec<PathBuf>, todo: Vec<String>, totals: Trial) -> Result<(), String> {
        let settings = self.verified_fetch_company()?.clone();
        if !todo.is_empty() {
            return Err("매입매출장을 완전히 받지 못했습니다. 위하고 탭의 기록을 확인해 주세요.".into());
        }
        let [file] = files.as_slice() else {
            return Err("받은 매입매출장 파일을 하나로 확인할 수 없습니다.".into());
        };
        self.fetch.log.push((format!("받은 파일: {}", super::file_name(file)), false));
        self.file = Some(file.clone());
        self.picked_period = None;
        self.direct_source = Some(super::DirectSource {
            file: file.clone(),
            company: settings.name.clone(),
            digest: super::file_digest(file).ok(),
        });
        let matched = matches!(totals, Trial::Match(_));
        self.unmatched_file = (!matched).then(|| file.clone());
        self.process_file(file.clone(), Ok(settings), super::InputKind::Direct);
        match (&self.processed, &mut self.notice) {
            (Some(p), notice) if matched => {
                let count = super::money(p.source.len().into());
                *notice = Notice::ok(format!("거래 {count}건을 받았습니다. 위하고 월계와 건수·금액이 같습니다."));
            }
            (Some(_), _) => {}
            (None, Some(notice)) => {
                notice.again = true;
                self.fetch.log.push((notice.text.clone(), true));
            }
            (None, None) => {}
        }
        // 복수거래를 찾는 도우미는 못 찾아도 까닭을 적는다. 비어 있으면 그 기능이 없는 도우미가 받은 것이다. [VAT-D04]
        let unchecked = self.processed.as_ref().map_or(0, |p| {
            let rows = p.result.unclassified.iter().map(|&i| &p.result.rows[i].t);
            rows.filter(|t| t.account_name.starts_with("복수거래") && t.split_note.is_empty()).count()
        });
        if unchecked > 0 {
            self.fetch.log.push((
                format!("이전 도우미가 받아 복수거래 {unchecked}건의 계정을 찾지 않았습니다. Taxass 도우미와 위하고 탭을 새로 고친 뒤 다시 받으세요."),
                true,
            ));
        }
        Ok(())
    }

    pub(super) fn poll_fetch(&mut self, ctx: &egui::Context) {
        ctx.request_repaint_after(Duration::from_millis(if self.fetch.wait.is_some() { 300 } else { 1000 }));
        let Some((w, wait)) = self.wehago.clone().zip(self.fetch.wait.as_mut()) else {
            return;
        };
        for e in wait.poll(&w.link, &mut self.fetch.status, &mut self.fetch.log) {
            if self.fetch.wait.is_none() {
                break;
            }
            let r = match e {
                Event::Site { company, year, tab_id, .. } => self.site(company, year, tab_id),
                Event::Failed(e) => Err(e),
                Event::Done { files, todo, trial, .. } => {
                    self.fetch.wait = None;
                    self.finish(files, todo, trial)
                }
                _ => continue,
            };
            if let Err(e) = r {
                self.fail(e);
            }
        }
    }

    pub(super) fn stop_fetch(&mut self) {
        if self.fetch.wait.take().is_none() {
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
                crate::widgets::helper_missing(
                    ui,
                    crate::payroll_link::started(),
                    "위하고 확장 프로그램 연결 안 됨 (설치 방법은 급여·소득 집계 화면에 있습니다)",
                );
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
            self.diagnose.ui(ui, crate::diagnose::Target::Vat);
            if self.fetch.wait.is_some() {
                ui.label(RichText::new(&self.fetch.status).small().color(style::ACCENT));
            }
        });
    }

    pub(super) fn log_ui(&self, ui: &mut egui::Ui) {
        if self.fetch.log.is_empty() {
            ui.label(RichText::new("위하고에서 받으면 진행 기록이 여기에 나옵니다.").color(style::MUTED));
        }
        widgets::record_lines(ui, "vat-fetch-log", &self.fetch.log, self.fetch.wait.is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use vat::SettingsStore;

    #[test]
    fn a_new_company_takes_the_name_open_in_wehago_accounting() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = tab(dir.path());
        let link = t.wehago().link.clone();
        let ctx = egui::Context::default();
        let name = |t: &VatTab| t.form.as_ref().unwrap().name.clone();
        let screen = |company: &str, year: Option<i32>| serde_json::json!({"access":true, "tabs":1, "mains":1, "company":company, "year":year, "gisu":16});

        link.show_for_test(screen("전에 열린 업체", None));
        t.new_company();
        t.fill_open_company(&ctx);
        assert_eq!(name(&t), "", "다시 물은 답이 오기 전에는 넣지 않는다");
        link.show_for_test(screen("인사 업체", Some(2024)));
        t.fill_open_company(&ctx);
        assert_eq!(name(&t), "");
        link.show_for_test(screen("주식회사 가상", None));
        t.fill_open_company(&ctx);
        assert_eq!(name(&t), "주식회사 가상");

        t.form.as_mut().unwrap().name = "고친 이름".into();
        t.fill_open_company(&ctx);
        assert_eq!(name(&t), "고친 이름");
        t.form = Some(super::super::CompanyForm::default());
        t.fill_open_company(&ctx);
        assert_eq!(name(&t), "", "설정 수정 창에는 넣지 않는다");
    }

    fn tab(dir: &Path) -> VatTab {
        let store = SettingsStore::new(dir.join("companies.json"));
        let settings = CompanySettings::basic("가상 A", "기본").unwrap();
        store.save(&settings).unwrap();
        store.save(&CompanySettings::basic("가상 B", "기본").unwrap()).unwrap();
        let (link, mut rx) = crate::payroll_link::Link::connected();
        let mut tab = VatTab {
            view: Default::default(),
            companies: store.load_all().unwrap(),
            store,
            company: settings.name.clone(),
            file: None,
            direct_source: None,
            picked_period: None,
            unmatched_file: None,
            processed: None,
            status: String::new(),
            notice: None,
            form: None,
            review: Default::default(),
            wehago: Some(Wehago {
                link: std::sync::Arc::new(link),
                extension: Ok(PathBuf::new()),
                register_error: None,
            }),
            diagnose: Default::default(),
            fetch: Fetch::default(),
        };
        tab.start_fetch();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&rx.try_recv().unwrap()).unwrap()["type"], "probeVat");
        tab
    }

    #[test]
    fn completed_download_uses_only_the_approved_company_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut tab = tab(dir.path());
        let input =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct/가상상사-매입매출장-2026.xlsx");
        tab.company = "가상 B".into();
        assert!(tab.finish(vec![input.clone()], vec![], Trial::Match(2)).is_err());
        assert!(tab.file.is_none() && tab.processed.is_none());
        tab.company = "가상 A".into();
        tab.store.save(&CompanySettings::basic("가상 A", "택시").unwrap()).unwrap();
        assert!(tab.finish(vec![input.clone()], vec![], Trial::Match(2)).is_err());
        tab.store.save(&CompanySettings::basic("가상 A", "기본").unwrap()).unwrap();
        tab.finish(vec![input], vec![], Trial::Match(2)).unwrap();
        assert!(tab.is_current());
        let result = tab.processed.as_mut().unwrap();
        assert_eq!(result.company, "가상 A");
        result.export_to(&dir.path().join("검토.xlsx")).unwrap();
        tab.company = "가상 B".into();
        assert!(tab.settings_for_file(tab.file.as_ref().unwrap()).is_err());
        assert_eq!(tab.settings_for_file(&dir.path().join("다른 수동 파일.xlsx")).unwrap().name, "가상 B");
    }

    /// [VAT-D07] 설정을 고쳐 다시 처리해도 고른 기간과 받은 원장이라는 사실을 지킨다.
    #[test]
    fn reprocessing_keeps_the_picked_period_and_the_received_kind() {
        let dir = tempfile::tempdir().unwrap();
        let source =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct/가상상사-매입매출장-2026.xlsx");
        let input = dir.path().join("받은 원장.xlsx");
        std::fs::copy(&source, &input).unwrap();
        let mut tab = tab(dir.path());
        tab.finish(vec![input.clone()], vec![], Trial::Match(2)).unwrap();
        let first = tab.processed.as_ref().unwrap().result.period.unwrap();
        let periods = tab.processed.as_ref().unwrap().result.periods.clone();
        let other = periods.into_iter().find(|p| *p != first).expect("시험 원장에 다른 기간이 있어야 한다");
        tab.change_period(&other.label());
        tab.process();
        let p = tab.processed.as_ref().unwrap();
        assert_eq!(p.result.period, Some(other));
        assert!(p.input_kind == super::super::InputKind::Direct && p.pending_checks().is_empty());

        let mut book = std::fs::read(&input).unwrap();
        book.push(0);
        std::fs::write(&input, book).unwrap();
        assert!(tab.input_kind(&input) == super::super::InputKind::Manual, "받은 뒤 고친 파일은 손으로 넣은 원장이다");

        tab.finish(vec![source.clone()], vec![], Trial::Match(2)).unwrap();
        assert_eq!(tab.processed.as_ref().unwrap().result.period, Some(first), "새로 받으면 기본 기간으로 시작한다");
        tab.change_period(&other.label());
        tab.choose_file(source);
        assert!(tab.picked_period.is_none());
    }

    /// [EXT-D10] 월계와 같다는 상태값이 왔을 때만 초록 줄로 알린다.
    #[test]
    fn green_line_needs_the_matching_state_and_problems_stay_on_screen() {
        let dir = tempfile::tempdir().unwrap();
        let input =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct/가상상사-매입매출장-2026.xlsx");
        for (state, good) in
            [(Trial::Match(2), true), (Trial::Differs, false), (Trial::Noted, false), (Trial::Unknown, false)]
        {
            let mut tab = tab(dir.path());
            tab.finish(vec![input.clone()], vec![], state).unwrap();
            let green = tab.notice.as_ref().is_some_and(|n| n.good && n.text.contains("월계와 건수·금액이 같습니다"));
            assert_eq!(green, good, "{state:?} {:?}", tab.notice);
            assert_eq!(tab.processed.as_ref().unwrap().unmatched_message().is_none(), good, "{state:?}");
        }
        let mut tab = tab(dir.path());
        let broken = dir.path().join("깨진 파일.xlsx");
        std::fs::write(&broken, b"x").unwrap();
        tab.finish(vec![broken], vec![], Trial::Match(2)).unwrap();
        let notice = tab.notice.clone().unwrap();
        assert!(!notice.good && notice.again && notice.text.contains("다시 받거나"), "{notice:?}");
        assert!(tab.fetch.log.iter().any(|(_, bad)| *bad));
        tab.choose_file(dir.path().join("a.txt"));
        assert!(tab.notice.as_ref().is_some_and(|n| !n.good && !n.again));
        tab.choose_file(input);
        assert!(tab.notice.is_none(), "새 파일을 고르면 앞 안내를 지운다");
    }

    /// [VAT-D02] 월계와 맞춰 보지 못한 사실은 과세기간을 바꾸거나 다시 처리해도 화면과 결과 엑셀에 남는다.
    #[test]
    fn unmatched_totals_stay_on_screen_and_in_the_saved_workbook() {
        let dir = tempfile::tempdir().unwrap();
        let received =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct/가상상사-매입매출장-2026.xlsx");
        let input = dir.path().join("받은 원장.xlsx");
        std::fs::copy(received, &input).unwrap();
        let shown = |tab: &mut VatTab| {
            let ctx = eframe::egui::Context::default();
            crate::style::install(&ctx);
            let mut texts = vec![];
            for _ in 0..2 {
                let screen_rect =
                    Some(eframe::egui::Rect::from_min_size(Default::default(), eframe::egui::vec2(1280.0, 800.0)));
                let mut out =
                    ctx.run_ui(eframe::egui::RawInput { screen_rect, ..Default::default() }, |ui| tab.notices_ui(ui));
                out.textures_delta.clear();
                texts = (out.shapes.iter())
                    .filter_map(|s| match &s.shape {
                        eframe::egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
                        _ => None,
                    })
                    .collect();
            }
            texts.iter().any(|t| t.contains("확인하지 못했습니다"))
        };
        let saved = |tab: &mut VatTab, name: &str| {
            let out = dir.path().join(name);
            let p = tab.processed.as_mut().unwrap();
            p.confirm_manual_checks(|_| true).unwrap();
            p.export_to(&out).unwrap();
            let grids = vat::parse::read_grids(&out).unwrap();
            let checks = grids.iter().find(|sheet| sheet.name == "검산").unwrap();
            let label = vat::parse::Value::Str("위하고 월계 대조".into());
            checks.rows.iter().filter(|row| row.contains(&label)).count()
        };
        for (state, warned) in [(Trial::Match(2), false), (Trial::Noted, true), (Trial::Unknown, true)] {
            let mut tab = tab(dir.path());
            tab.finish(vec![input.clone()], vec![], state).unwrap();
            assert_eq!((shown(&mut tab), saved(&mut tab, "a.xlsx")), (warned, warned as usize), "{state:?} 받은 뒤");
            let labels: Vec<String> =
                tab.processed.as_ref().unwrap().result.periods.iter().map(|p| p.label()).collect();
            assert!(labels.len() > 1);
            for label in &labels {
                tab.notice = Notice::ok("결과 엑셀을 저장했습니다.");
                assert_eq!(shown(&mut tab), warned, "저장 줄이 경고를 가리지 않는다");
                let same = tab.processed.as_ref().unwrap().result.period.unwrap().label() == *label;
                tab.change_period(label);
                assert!(tab.notice.is_none(), "앞 기간의 저장 줄은 지운다 {same}");
                assert_eq!(
                    (shown(&mut tab), saved(&mut tab, "b.xlsx")),
                    (warned, warned as usize),
                    "{state:?} {label}"
                );
            }
            tab.process();
            assert_eq!((shown(&mut tab), saved(&mut tab, "c.xlsx")), (warned, warned as usize), "{state:?} 다시 처리");
            tab.choose_file(dir.path().join("다른 원장.xlsx"));
            assert!(!shown(&mut tab), "다른 파일을 고르면 앞 파일의 경고를 지운다");
        }
        let mut tab = tab(dir.path());
        tab.finish(vec![input.clone()], vec![], Trial::Noted).unwrap();
        tab.finish(vec![input.clone()], vec![], Trial::Match(2)).unwrap();
        assert!(!shown(&mut tab), "다시 받아 같으면 지운다");
    }

    #[test]
    fn compound_purchase_from_an_old_helper_is_reported() {
        let read = |change: &dyn Fn(&str) -> Option<String>| {
            let dir = tempfile::tempdir().unwrap();
            let mut tab = tab(dir.path());
            let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../payroll/tests/direct/가상상사-매입매출장-복수거래.xlsx");
            let grid = &vat::parse::read_grids(&source).unwrap()[0];
            let mut book = rust_xlsxwriter::Workbook::new();
            let sheet = book.add_worksheet();
            for (r, row) in grid.rows.iter().enumerate() {
                for (c, v) in row.iter().enumerate() {
                    let at = (r as u32, c as u16);
                    match v {
                        vat::parse::Value::Number(n) => {
                            sheet.write_number(at.0, at.1, *n).unwrap();
                        }
                        vat::parse::Value::Str(s) => {
                            if let Some(s) = change(s) {
                                sheet.write_string(at.0, at.1, s).unwrap();
                            }
                        }
                        _ => {}
                    }
                }
            }
            let input = dir.path().join("받은 파일.xlsx");
            book.save(&input).unwrap();
            tab.finish(vec![input], vec![], Trial::Match(2)).unwrap();
            assert!(tab.processed.is_some());
            tab.fetch.log.iter().any(|(m, bad)| *bad && m.contains("복수거래 1건"))
        };
        assert!(!read(&|s| Some(s.into())));
        assert!(read(&|s| (s != "복수거래 계정" && !s.starts_with("원재료(153)")).then(|| s.into())));
    }

    /// [APP-D01] 기록은 첫 탭 아래에, 합계와 요약은 결과 요약 탭에 스크롤 없이 보인다.
    #[test]
    fn log_and_result_each_fit_in_their_own_tab() {
        const SCREEN: egui::Vec2 = egui::vec2(973.0, 760.0);
        fn frame(tab: &mut VatTab, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
            fn collect(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect)>) {
                match shape {
                    egui::Shape::Text(t) => {
                        let rect = t.galley.rect.translate(t.pos.to_vec2());
                        if clip.contains_rect(rect.shrink(1.0)) {
                            out.push((t.galley.job.text.clone(), rect));
                        }
                    }
                    egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
                    _ => {}
                }
            }
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN);
            let input = egui::RawInput { events, screen_rect: Some(screen), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                tab.tabs(ui);
                crate::shell::title(ui, crate::shell::Tool::Vat.label());
                tab.ui(ui);
            });
            out.textures_delta.clear();
            let mut shown = vec![];
            for s in &out.shapes {
                collect(&s.shape, s.clip_rect.intersect(screen), &mut shown);
            }
            shown
        }
        let has = |shown: &[(String, egui::Rect)], text: &str| shown.iter().any(|(s, _)| s.contains(text));
        let dir = tempfile::tempdir().unwrap();
        let mut tab = tab(dir.path());
        let source =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct/가상상사-매입매출장-복수거래.xlsx");
        tab.finish(vec![source], vec![], Trial::Match(2)).unwrap();
        for n in 1..=5 {
            tab.fetch.log.push((format!("기록 {n}"), false));
        }
        tab.fetch.wait = None;
        let ctx = egui::Context::default();
        crate::style::install(&ctx);
        frame(&mut tab, &ctx, vec![]);
        let shown = frame(&mut tab, &ctx, vec![]);
        for text in ["처리 시작", "과세기간", "결과 엑셀 저장", "✓ 거래", "자세한 기록 (6줄)"] {
            assert!(has(&shown, text), "{text}: {shown:?}");
        }
        assert!(!has(&shown, "기록 5"), "잘 끝난 기록은 접는다");
        tab.fetch.log.push(("문제 줄".into(), true));
        frame(&mut tab, &ctx, vec![]);
        for _ in 0..30 {
            frame(&mut tab, &ctx, vec![]);
        }
        let shown = frame(&mut tab, &ctx, vec![]);
        for text in ["기록 1", "기록 5", "문제 줄"] {
            assert!(has(&shown, text), "{text}: {shown:?}");
        }
        assert!(!has(&shown, "세금계산서 계"));
        let pos = shown.iter().find(|(s, _)| s == "결과 요약").unwrap().1.center();
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(&mut tab, &ctx, vec![egui::Event::PointerMoved(pos), click(true)]);
        frame(&mut tab, &ctx, vec![click(false)]);
        let shown = frame(&mut tab, &ctx, vec![]);
        for text in ["과세기간", "엑셀 저장", "매수", "합계금액", "요약", "세금계산서 계", "검산"]
        {
            assert!(has(&shown, text), "{text}: {shown:?}");
        }
        assert!(!has(&shown, "기록 5") && !has(&shown, "처리 시작"));
    }

    #[test]
    fn processing_needs_a_file_and_receiving_comes_first() {
        fn fills(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
            match shape {
                egui::Shape::Rect(r) if r.fill == style::ACCENT => out.push(r.rect),
                egui::Shape::Vec(v) => v.iter().for_each(|s| fills(s, out)),
                _ => {}
            }
        }
        fn blue(tab: &mut VatTab) -> Vec<String> {
            let ctx = egui::Context::default();
            crate::style::install(&ctx);
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(973.0, 760.0)));
            let mut names = vec![];
            for _ in 0..2 {
                let input = egui::RawInput { screen_rect, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| tab.input_ui(ui));
                out.textures_delta.clear();
                let mut rects = vec![];
                out.shapes.iter().for_each(|s| fills(&s.shape, &mut rects));
                names = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) if rects.iter().any(|r| r.contains(t.pos)) => {
                            Some(t.galley.job.text.clone())
                        }
                        _ => None,
                    })
                    .collect();
            }
            names
        }
        let dir = tempfile::tempdir().unwrap();
        let mut tab = tab(dir.path());
        tab.fetch = Fetch::default();
        assert_eq!(blue(&mut tab), ["위하고에서 받기"]);
        tab.file = Some(dir.path().join("가상.xlsx"));
        assert_eq!(blue(&mut tab), ["처리 시작"]);
    }

    #[test]
    fn no_local_company_means_no_direct_download() {
        let dir = tempfile::tempdir().unwrap();
        let mut tab = tab(dir.path());
        let (link, mut commands) = crate::payroll_link::Link::connected();
        tab.wehago.as_mut().unwrap().link = std::sync::Arc::new(link);
        tab.fetch = Fetch::default();
        tab.company.clear();
        tab.start_fetch();
        assert!(commands.try_recv().is_err());
        assert!(tab.fetch.wait.is_none() && tab.fetch.log.iter().any(|(m, bad)| *bad && m.contains("업체")));
        assert!(tab.finish(vec![dir.path().join("orphan.xlsx")], vec![], Trial::Match(2)).is_err());
        assert!(tab.file.is_none());
    }

    #[test]
    fn unreadable_settings_do_not_allow_export_of_cached_result() {
        let dir = tempfile::tempdir().unwrap();
        let mut tab = tab(dir.path());
        let input =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct/가상상사-매입매출장-2026.xlsx");
        tab.finish(vec![input], vec![], Trial::Match(2)).unwrap();
        assert!(tab.check_current("저장하").is_ok());
        tab.store.doc.write(b"[").unwrap();
        assert!(tab.check_current("저장하").is_err());
    }
}
