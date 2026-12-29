//! [CPC-D01] 건별산출의 '위하고에서 받기'. 부가세와 같은 매입매출장 받기(`run_vat`)로 연도 전체를 받아 두고,
//! 고른 기간의 매출 카과(면세면 카면)만 담은 엑셀을 앱 폴더에 만들어 손으로 넣은 원본과 똑같이 처리한다.
//! 확장은 기수 시작 연도의 1월 1일부터 기말까지 받는다. 첫 기수가 짧으면 그 해 끝까지 들어 있지 않다. [CPC-D02]

use std::collections::BTreeSet;
use std::path::PathBuf;

use chrono::{Datelike, Days, Months, NaiveDate};
use eframe::egui::{self, RichText};
use rust_decimal::prelude::ToPrimitive;

use super::CpcTab;
use crate::payroll_link::{self, Event, Trial, Wehago};
use crate::receiving::Wait;
use crate::style;
use crate::widgets::{self, Notice};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Wehago,
    Excel,
}

/// 이름, 첫 달, 끝 달
const SPANS: [(&str, u32, u32); 7] = [
    ("1분기", 1, 3),
    ("2분기", 4, 6),
    ("3분기", 7, 9),
    ("4분기", 10, 12),
    ("상반기", 1, 6),
    ("하반기", 7, 12),
    ("전체", 1, 12),
];
const FIRST_HALF: usize = 4;
const SECOND_HALF: usize = 5;

struct Sale {
    date: NaiveDate,
    kind: String,
    amount: f64,
}

/// 월계와 다르면 계산을 막는다. 같은 수신 파일을 다시 넣어 넘기도록 안내하지 않는다. [CPC-D02]
pub(super) const DIFFERS: &str = "받은 거래가 위하고 월계와 달라 계산하지 않습니다. ‘다시 받기’를 누르세요. 계속 다르면 위하고에서 새로 저장해 월계와 같은지 확인한 매입매출장 엑셀을 ‘엑셀 직접 넣기’로 넣으세요.";
pub(super) const UNCHECKED: &str = "받은 거래가 위하고 월계와 같은지 대조하지 못했습니다. 아래 기록의 까닭을 보고 위하고 매입매출장의 건수·금액과 직접 비교하세요.\n\n비교했고 계속 계산할까요?";

/// 받아 둔 한 해의 카드 매출
struct Got {
    company: String,
    year: i32,
    /// 받은 날. 아직 오지 않은 달은 조회한 것으로 보지 않는다.
    day: NaiveDate,
    /// 위하고에 실제로 물은 첫날과 끝날
    range: Option<(NaiveDate, NaiveDate)>,
    trial: Trial,
    sales: Vec<Sale>,
}

pub(super) struct Receive {
    pub(super) source: Source,
    year: i32,
    span: usize,
    wehago: Option<Wehago>,
    wait: Option<Wait>,
    status: String,
    got: Option<Got>,
    /// 고른 기간만 담아 만든 엑셀과 그 건수·날수
    file: Option<(PathBuf, usize, usize)>,
    root: PathBuf,
}

/// 신고는 기간이 끝난 다음 달에 하므로 한 달 반 전이 든 반기를 처음 값으로 둔다.
fn opening(today: NaiveDate) -> (i32, usize) {
    let day = today - Days::new(45);
    (day.year(), if day.month() > 6 { SECOND_HALF } else { FIRST_HALF })
}

impl Default for Receive {
    fn default() -> Self {
        let (year, span) = opening(chrono::Local::now().date_naive());
        Self {
            source: Source::Wehago,
            year,
            span,
            wehago: None,
            wait: None,
            status: String::new(),
            got: None,
            file: None,
            root: crate::paths::received_dir(),
        }
    }
}

impl Receive {
    pub(super) fn file(&self) -> Option<&PathBuf> {
        self.file.as_ref().map(|(path, ..)| path)
    }

    pub(super) fn busy(&self) -> bool {
        self.wait.is_some()
    }

    pub(super) fn matched(&self) -> bool {
        self.got.as_ref().is_some_and(|got| matches!(got.trial, Trial::Match(_)))
    }

    pub(super) fn differs(&self) -> bool {
        self.got.as_ref().is_some_and(|got| got.trial == Trial::Differs)
    }

    /// 고른 기간 가운데 실제로 물은 날. 받은 달까지만이고, 거래가 없는 달도 조회한 것이다. [CPC-D02]
    pub(super) fn covered(&self) -> Option<(NaiveDate, NaiveDate)> {
        let got = self.got.as_ref().filter(|got| got.year == self.year)?;
        let (_, from, to) = SPANS[self.span];
        let end = |y, m| NaiveDate::from_ymd_opt(y, m, 1)?.checked_add_months(Months::new(1))?.pred_opt();
        let (first, last) = got.range?;
        Some((
            NaiveDate::from_ymd_opt(self.year, from, 1)?.max(first),
            end(self.year, to)?.min(end(got.day.year(), got.day.month())?).min(last),
        ))
    }

    fn label(&self) -> String {
        format!("{}년 {}", self.year, SPANS[self.span].0)
    }

    /// 받아 둔 자료에서 고른 기간과 유형만 엑셀로 만든다.
    /// 임시 파일 정리 목록에 적지 못했으면 false를 돌려준다.
    fn build(&mut self, kind: &str) -> Result<bool, String> {
        self.file = None;
        let Some(got) = self.got.as_ref().filter(|got| got.year == self.year) else { return Ok(true) };
        let (_, from, to) = SPANS[self.span];
        let sales: Vec<&Sale> = got
            .sales
            .iter()
            .filter(|s| s.kind == kind && s.date.year() == self.year && (from..=to).contains(&s.date.month()))
            .collect();
        let days = sales.iter().filter(|s| s.amount != 0.0).map(|s| s.date).collect::<BTreeSet<_>>().len();
        if days == 0 {
            return Err(format!("{}에 {kind} 매출이 없습니다.", self.label()));
        }
        let make = || -> Result<Vec<u8>, rust_xlsxwriter::XlsxError> {
            let mut book = rust_xlsxwriter::Workbook::new();
            let sheet = book.add_worksheet();
            sheet.write_row(0, 0, ["전표일자", "합계"])?;
            for (row, sale) in (1..).zip(&sales) {
                sheet.write_string(row, 0, sale.date.to_string())?;
                sheet.write_number(row, 1, sale.amount)?;
            }
            book.save_to_buffer()
        };
        let bytes = make().map_err(|e| format!("받은 자료를 엑셀로 만들지 못했습니다: {e}"))?;
        let company = crate::paths::file_name_part(&got.company);
        let path = format!("Taxass 부가세자료/건별산출/{company}-{kind}-{}.xlsx", self.label());
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let (file, listed) = crate::received::store(&self.root, &path, &data)?;
        self.file = Some((file, sales.len(), days));
        Ok(listed)
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.split_whitespace().flat_map(str::chars).eq(b.split_whitespace().flat_map(str::chars))
}

impl CpcTab {
    fn card_kind(&self) -> &'static str {
        if self.taxable { "카과" } else { "카면" }
    }

    pub fn connect(&mut self) {
        self.receive.wehago.get_or_insert_with(payroll_link::shared);
    }

    fn start_receive(&mut self) {
        if self.is_busy() {
            return;
        }
        self.notice = None;
        self.connect();
        let Some(w) = self.receive.wehago.clone() else { return };
        let asked = match &w.extension {
            Err(e) => Err(format!("확장 프로그램 파일을 풀지 못했습니다: {e}")),
            Ok(_) => w.link.probe_vat(),
        };
        match asked {
            Ok(()) => {
                self.receive.got = None;
                self.receive.file = None;
                self.receive.wait = Some(Wait::page());
                self.receive.status = "위하고의 업체 확인 중".into();
            }
            Err(e) => self.receive_failed(e),
        }
    }

    fn receive_failed(&mut self, text: String) {
        self.receive.wait = None;
        self.log(format!("❌ {text}"));
        self.notice = Notice::bad(text);
    }

    fn receive_site(
        &mut self,
        company: String,
        year: i32,
        tab_id: i64,
        mut ask: impl FnMut(&str, &str) -> bool,
    ) -> Result<(), String> {
        if year != self.receive.year {
            return Err(format!(
                "위하고에 {year}년 기수가 열려 있습니다. 위하고에서 {}년 기수를 열거나 여기서 연도를 바꾼 뒤 다시 받으세요.",
                self.receive.year
            ));
        }
        let text = format!(
            "위하고 {company} · {}의 {} 매출을 받습니다.\n이 업체가 맞습니까?",
            self.receive.label(),
            self.card_kind()
        );
        if !ask("위하고 업체 확인", &text) {
            return Err("자료를 받지 않았습니다.".into());
        }
        if !self.company.is_empty() && !same_name(&company, &self.company) {
            let text = format!(
                "위하고 상호 '{company}'와 여기서 고른 업체 '{}'의 이름이 다릅니다. 같은 업체의 자료임을 확인했습니까?",
                self.company
            );
            if !ask("업체명 불일치", &text) {
                return Err("업체 이름이 달라 받지 않았습니다.".into());
            }
        }
        let day = chrono::Local::now().date_naive();
        self.receive.got =
            Some(Got { company: company.clone(), year, day, range: None, trial: Trial::Unknown, sales: vec![] });
        let link = self.receive.wehago.as_ref().ok_or("위하고 연결이 없습니다.")?.link.clone();
        link.run_vat(company, year, tab_id)?;
        self.receive.wait = Some(Wait::page());
        self.receive.status = "위하고 응답 대기 중".into();
        Ok(())
    }

    fn receive_done(
        &mut self,
        files: &[PathBuf],
        todo: &[String],
        trial: Trial,
        range: Option<(NaiveDate, NaiveDate)>,
    ) -> Result<(), String> {
        let mut got = self.receive.got.take().ok_or("받기 시작 때 확인한 업체가 없습니다. 다시 받으세요.")?;
        let ([file], []) = (files, todo) else {
            return Err("매입매출장을 완전히 받지 못했습니다. 위하고 탭의 기록을 확인해 주세요.".into());
        };
        if range.is_none() {
            return Err("위하고에 물은 조회기간을 확인하지 못했습니다. 다시 받으세요.".into());
        }
        (got.trial, got.range) = (trial, range);
        for t in vat::parse::parse_workbook(file)? {
            if t.division == "매출" && ["카과", "카면"].contains(&t.original_type.as_str()) {
                let amount = t.total_amount.to_f64().ok_or("카드 매출 금액을 읽지 못했습니다.")?;
                got.sales.push(Sale { date: t.date, kind: t.original_type, amount });
            }
        }
        self.receive.got = Some(got);
        self.build_received()
    }

    fn build_received(&mut self) -> Result<(), String> {
        if !self.receive.build(self.card_kind())? {
            self.log(format!("⚠️ {}", crate::received::UNLISTED));
        }
        Ok(())
    }

    /// 기간이나 과세·면세를 바꾸면 받아 둔 한 해 자료에서 다시 고른다.
    pub(super) fn rebuild_received(&mut self) {
        if self.receive.got.is_none() {
            return;
        }
        self.notice = self.build_received().err().and_then(Notice::bad);
    }

    /// 다른 업체를 고르면 앞 업체에서 받은 자료를 쓰지 않는다.
    pub(super) fn company_changed(&mut self) {
        let other = |got: &Got| !self.company.is_empty() && !same_name(&got.company, &self.company);
        if self.receive.got.as_ref().is_some_and(other) {
            self.receive.got = None;
            self.receive.file = None;
            self.notice = Notice::bad("업체를 바꿔 앞에서 받은 자료를 비웠습니다. 다시 받으세요.");
        }
    }

    /// 다른 메뉴가 열려 있거나 최소화돼도 받기가 이어지게 `App::logic`이 부른다. [EXT-D14]
    pub fn tick(&mut self) {
        let mut lines = vec![];
        let r = &mut self.receive;
        let Some((w, wait)) = r.wehago.clone().zip(r.wait.as_mut()) else { return };
        let events = wait.poll(&w.link, &mut r.status, &mut lines);
        for (text, bad) in lines {
            // 매입 복수거래의 계정은 건별산출에 쓰지 않는다.
            if !text.starts_with("복수거래") {
                self.log(if bad { format!("⚠️ {text}") } else { text });
            }
        }
        for event in events {
            if !self.receive.busy() {
                break;
            }
            let result = match event {
                Event::Site { company, year, tab_id, .. } => self
                    .receive_site(company, year, tab_id, crate::vat_tab::confirm)
                    .inspect_err(|_| self.receive.got = None),
                Event::Failed(e) => {
                    self.receive.got = None;
                    Err(e)
                }
                Event::Done { files, todo, trial, range, .. } => {
                    self.receive.wait = None;
                    self.receive_done(&files, &todo, trial, range)
                }
                _ => continue,
            };
            if let Err(e) = result {
                self.receive_failed(e);
            }
        }
    }

    fn stop_receive(&mut self) {
        if self.receive.wait.take().is_none() {
            return;
        }
        if let Some(w) = &self.receive.wehago {
            w.link.stop();
        }
        self.receive.got = None;
        self.log("🛑 받기를 멈췄습니다.");
    }

    pub(super) fn receive_ui(&mut self, ui: &mut egui::Ui) {
        let receiving = self.receive.busy();
        let before = (self.receive.year, self.receive.span);
        ui.add_enabled_ui(!self.is_busy(), |ui| {
            ui.horizontal_wrapped(|ui| {
                let r = &mut self.receive;
                let now = chrono::Local::now().year();
                egui::ComboBox::from_id_salt("cpc-year").width(84.0).selected_text(format!("{}년", r.year)).show_ui(
                    ui,
                    |ui| {
                        for year in (now - 5..=now).rev() {
                            ui.selectable_value(&mut r.year, year, format!("{year}년"));
                        }
                    },
                );
                for (i, (name, ..)) in SPANS.iter().enumerate() {
                    let on = r.span == i;
                    let text =
                        if on { RichText::new(*name).strong().color(style::ACCENT) } else { RichText::new(*name) };
                    let mut button = egui::Button::new(text);
                    if on {
                        button = button.fill(style::ACCENT_SOFT).stroke(egui::Stroke::new(1.0, style::ACCENT));
                    }
                    if ui.add(button).clicked() {
                        r.span = i;
                    }
                }
            });
        });
        if before != (self.receive.year, self.receive.span) {
            self.rebuild_received();
        }
        ui.add_space(6.0);
        let kind = self.card_kind();
        ui.horizontal(|ui| {
            if receiving {
                if ui.button("멈추기").clicked() {
                    self.stop_receive();
                }
                ui.label(RichText::new(&self.receive.status).small().color(style::ACCENT));
                return;
            }
            let again = self.receive.file.is_some();
            let button = if again { egui::Button::new("다시 받기") } else { widgets::main_button("   받기   ") };
            if ui.add_enabled(!self.is_busy(), button).clicked() {
                self.start_receive();
            }
            if !again {
                ui.label(RichText::new(format!("매입매출장의 {kind} 매출만 가져옵니다.")).small().color(style::MUTED));
            }
        });
        if let (Some(got), Some((_, count, days))) = (&self.receive.got, &self.receive.file) {
            ui.add_space(6.0);
            let count = widgets::won(*count as i64);
            let text =
                format!("{} · {} · {kind} {count}건 · 매출이 있는 날 {days}일", got.company, self.receive.label());
            let differs = got.trial == Trial::Differs;
            let (fill, line, ink) = if differs {
                (style::ERROR_SOFT, style::ERROR, style::ERROR)
            } else {
                (style::OK_SOFT, style::OK_LINE, style::OK)
            };
            egui::Frame::new()
                .fill(fill)
                .stroke(egui::Stroke::new(1.0, line))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(text).strong().color(ink));
                });
            if differs {
                ui.label(RichText::new(DIFFERS).small().color(style::ERROR));
            } else if !matches!(got.trial, Trial::Match(_)) {
                let text = "위하고 월계와 같은지 확인하지 못했습니다. 아래 기록을 보고 위하고 매입매출장과 비교하세요.";
                ui.label(RichText::new(text).small().color(style::ERROR));
            }
        }
        // 연결에 문제가 있을 때만 보인다.
        let Some(w) = &self.receive.wehago else { return };
        if let Some(e) = w.link.error().or(w.register_error.clone()) {
            ui.label(RichText::new(format!("위하고 확장 프로그램 연결 불가: {e}")).small().color(style::ERROR));
        } else if let Some(why) = w.link.outdated() {
            ui.label(RichText::new(format!("● {why}")).small().color(style::ERROR));
        } else if w.link.browser().is_none() {
            let missing = "위하고 확장 프로그램 연결 안 됨 (설치 방법은 급여·소득 집계 화면에 있습니다)";
            widgets::helper_missing(ui, payroll_link::started(), missing);
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn ledger(path: &Path) {
        let mut book = rust_xlsxwriter::Workbook::new();
        let sheet = book.add_worksheet();
        let head = ["구분", "전표일자", "번호", "거래처", "사업자(주민)번호", "품명", "공급가액", "부가세", "합계"];
        sheet.write_row(0, 0, head).unwrap();
        sheet.write_row(0, 9, ["매입/매출\n유형", "Code", "계정과목", "카드사명", "카드번호"]).unwrap();
        for (row, (side, date, amount, kind)) in (1..).zip([
            ("매출", "2026-01-05", 11_000, "17.카과"),
            ("매출", "2026-07-05", 22_000, "17.카과"),
            ("매출", "2026-07-05", 33_000, "17.카과"),
            ("매출", "2026-08-01", 5_000, "18.카면"),
            ("매출", "2026-10-02", 44_000, "17.카과"),
            ("매출", "2026-07-06", 99_000, "11.과세"),
            ("매입", "2026-07-07", 55_000, "57.카과"),
            ("매출", "2027-01-05", 66_000, "17.카과"),
        ]) {
            let tax = if kind.ends_with("카면") { 0 } else { amount / 11 };
            sheet.write_row(row, 0, [side, date, "1", "가상상사", "", "품명"]).unwrap();
            sheet.write_row(row, 6, [amount - tax, tax, amount]).unwrap();
            sheet.write_row(row, 9, [kind, "401", "상품매출", "", ""]).unwrap();
        }
        book.save(path).unwrap();
    }

    fn tab(dir: &Path) -> (CpcTab, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let (link, rx) = payroll_link::Link::connected();
        let mut tab = CpcTab::blank();
        tab.receive.wehago =
            Some(Wehago { link: std::sync::Arc::new(link), extension: Ok(PathBuf::new()), register_error: None });
        tab.receive.root = dir.join("received");
        (tab.receive.year, tab.receive.span) = (2026, SECOND_HALF);
        (tab, rx)
    }

    fn dates(tab: &CpcTab) -> Vec<(cpc::parse::Cell, cpc::parse::Cell)> {
        let table = cpc::read_first_sheet(tab.source_file().unwrap()).unwrap();
        table.rows.into_iter().map(|r| (r[0].clone(), r[1].clone())).collect()
    }

    #[test]
    fn a_received_year_is_filtered_by_period_and_kind() {
        let dir = tempfile::tempdir().unwrap();
        let (mut tab, mut rx) = tab(dir.path());
        let input = dir.path().join("받은 원장.xlsx");
        ledger(&input);
        tab.start_receive();
        assert!(rx.try_recv().unwrap().contains("probeVat") && tab.is_busy());
        let link = tab.receive.wehago.as_ref().unwrap().link.clone();
        link.push_for_test(Event::Site {
            company: "가상상사".into(),
            company_code: String::new(),
            year: 2026,
            tab_id: 7,
        });
        for event in link.take_events() {
            if let Event::Site { company, year, tab_id, .. } = event {
                tab.receive_site(company, year, tab_id, |_, text| text.contains("가상상사 · 2026년 하반기의 카과"))
                    .unwrap();
            }
        }
        assert!(rx.try_recv().unwrap().contains("runVat"));
        tab.receive.wait = None;
        let year = Some((day(2026, 1, 1), day(2026, 12, 31)));
        tab.receive_done(std::slice::from_ref(&input), &[], Trial::Match(2), year).unwrap();
        assert_eq!(tab.receive.file.as_ref().map(|f| (f.1, f.2)), Some((3, 2)));
        use cpc::parse::Cell;
        let row = |d: &str, n: f64| (Cell::Text(d.into()), Cell::Number(n));
        assert_eq!(dates(&tab), [row("2026-07-05", 22e3), row("2026-07-05", 33e3), row("2026-10-02", 44e3)]);

        tab.receive.span = 6;
        tab.rebuild_received();
        assert_eq!(dates(&tab).len(), 4, "다음 해 거래는 넣지 않는다");
        tab.set_taxable(false);
        assert_eq!(dates(&tab), [row("2026-08-01", 5e3)]);
        tab.receive.span = 0;
        tab.rebuild_received();
        assert!(tab.source_file().is_none() && tab.notice.as_ref().unwrap().text.contains("카면 매출이 없습니다"));
        tab.set_taxable(true);
        assert_eq!(dates(&tab), [row("2026-01-05", 11e3)]);
        assert!(tab.notice.is_none());

        let excel = dir.path().join("직접.xlsx");
        tab.choose_file(excel.clone());
        assert_eq!(tab.source_file(), Some(&excel), "파일을 넣으면 엑셀 직접 넣기로 바뀐다");
        tab.receive.source = Source::Wehago;
        tab.company = "가상 상사".into();
        tab.company_changed();
        assert!(tab.source_file().is_some());
        tab.company = "다른상사".into();
        tab.company_changed();
        assert!(tab.source_file().is_none() && tab.receive.got.is_none());
    }

    #[test]
    fn a_wrong_year_company_or_partial_answer_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let (mut tab, mut rx) = tab(dir.path());
        let other = tab.receive_site("가상상사".into(), 2025, 7, |_, _| panic!("묻기 전에 멈춘다"));
        assert!(other.unwrap_err().contains("2025년 기수"));
        assert!(tab.receive_site("가상상사".into(), 2026, 7, |_, _| false).is_err());
        tab.company = "다른상사".into();
        assert!(tab.receive_site("가상상사".into(), 2026, 7, |title, _| title != "업체명 불일치").is_err());
        assert!(rx.try_recv().is_err(), "확인하지 않으면 받지 않는다");
        let input = dir.path().join("받은 원장.xlsx");
        ledger(&input);
        for todo in [vec![], vec!["매입매출장".to_string()]] {
            let files: &[PathBuf] = if todo.is_empty() { &[] } else { std::slice::from_ref(&input) };
            tab.receive.got = Some(Got {
                company: "가상상사".into(),
                year: 2026,
                day: day(2026, 12, 30),
                range: None,
                trial: Trial::Unknown,
                sales: vec![],
            });
            assert!(
                tab.receive_done(files, &todo, Trial::Match(1), Some((day(2026, 1, 1), day(2026, 12, 31)))).is_err()
            );
            assert!(tab.receive.got.is_none() && tab.source_file().is_none());
        }
    }

    #[test]
    fn only_a_checked_range_and_total_can_be_calculated() {
        let dir = tempfile::tempdir().unwrap();
        let (mut tab, _rx) = tab(dir.path());
        let input = dir.path().join("받은 원장.xlsx");
        ledger(&input);
        let ctx = egui::Context::default();
        (tab.term2.mode, tab.term2.whole) = (super::super::TermMode::Whole, "300000".into());
        let blank = |on| {
            let (company, trial) = ("가상상사".into(), Trial::Unknown);
            Some(Got { company, year: 2026, day: on, range: None, trial, sales: vec![] })
        };
        let receive = |tab: &mut CpcTab, trial| {
            tab.receive.got = blank(day(2026, 10, 5));
            let year = Some((day(2026, 1, 1), day(2026, 12, 31)));
            tab.receive_done(std::slice::from_ref(&input), &[], trial, year).unwrap();
        };
        receive(&mut tab, Trial::Differs);
        tab.start_with(&ctx, |_, _| panic!("다르면 묻지 않고 막는다"));
        assert!(tab.job.is_none() && tab.notice.as_ref().unwrap().text.contains("월계와 달라"));
        for trial in [Trial::Noted, Trial::Unknown] {
            receive(&mut tab, trial);
            tab.start_with(&ctx, |_, _| false);
            assert!(tab.job.is_none());
            tab.start_with(&ctx, |_, _| true);
            assert!(tab.job.take().is_some());
        }
        receive(&mut tab, Trial::Match(2));
        let covered = |tab: &CpcTab| tab.request(tab.source_file().unwrap()).covered;
        assert_eq!(covered(&tab), Some((day(2026, 7, 1), day(2026, 10, 31))), "아직 오지 않은 달은 조회 범위가 아니다");
        tab.receive.span = 2;
        tab.rebuild_received();
        assert_eq!(covered(&tab), Some((day(2026, 7, 1), day(2026, 9, 30))));
        tab.start_with(&ctx, |_, _| panic!("월계가 같으면 묻지 않는다"));
        let done = tab.job.take().unwrap().rx.recv().unwrap();
        assert!(matches!(done.outcome, Err(cpc::Failure::Error(e)) if e.contains("조회 범위")));
        // 9월에 끝나는 짧은 첫 기수는 12월에 받아도 9월까지만 물은 것이다.
        tab.receive.span = SECOND_HALF;
        tab.receive.got = blank(day(2026, 12, 30));
        let asked = Some((day(2026, 1, 1), day(2026, 9, 30)));
        tab.receive_done(std::slice::from_ref(&input), &[], Trial::Match(2), asked).unwrap();
        assert_eq!(covered(&tab), Some((day(2026, 7, 1), day(2026, 9, 30))));
        tab.start_with(&ctx, |_, _| panic!("월계가 같으면 묻지 않는다"));
        let done = tab.job.take().unwrap().rx.recv().unwrap();
        assert!(matches!(done.outcome, Err(cpc::Failure::Error(e)) if e.contains("조회 범위")));
        tab.receive.got = blank(day(2026, 12, 30));
        assert!(tab.receive_done(std::slice::from_ref(&input), &[], Trial::Match(2), None).is_err());
        tab.choose_file(input.clone());
        assert_eq!(covered(&tab), None);
    }

    #[test]
    fn the_first_period_is_the_half_being_filed() {
        assert_eq!(opening(day(2026, 12, 30)), (2026, SECOND_HALF));
        assert_eq!(opening(day(2027, 1, 25)), (2026, SECOND_HALF));
        assert_eq!(opening(day(2027, 7, 25)), (2027, FIRST_HALF));
    }
}
