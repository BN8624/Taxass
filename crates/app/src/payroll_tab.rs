//! 급여·소득 집계. 원천 파일과 최종 결과 엑셀 미리보기만 둔다.
//! 업무용 DB와 확장 프로그램 사이의 작업 단위는 (업체 코드, 연도, 버전, 기간)이다.
use crate::employer_names::EmployerNames;
use crate::payroll_link::{self, Event, Screen, Want, Wehago};
use crate::receiving::Wait;
use crate::{paths, style, widgets};
use eframe::egui::{self, Color32, RichText};
use payroll::filing::{Batch, Book, Change, Entry, Office, Period, Status, Store, Version};
use payroll::output::{Preview, Sheets, save_review};
use payroll::{Ledger, MONTHLY, SETTLEMENT, Sheet, TYPES};
use std::path::PathBuf;
use std::time::Duration;

mod ask;
mod ledger_check;
pub(crate) mod print;
mod receive;
mod return_check;

/// 위하고에서 받을 수 있는 자료: (확장 프로그램의 키, 화면 이름). 업체마다 있는 자료가 달라 고르게 한다.
/// 중도퇴사자는 급여가 있을 때만 필요하므로 급여대장을 고르면 함께 받는다(`fetch_kinds`).
const FETCH_KINDS: [(&str, &str); 6] = [
    ("monthly", "급여대장"),
    ("daily", "일용직"),
    ("business", "사업소득"),
    ("other", "기타소득"),
    ("retirement", "퇴직소득"),
    ("interest", "이자배당소득"),
];

fn fetch_kinds(chosen: &[bool; 6]) -> Vec<&'static str> {
    let mut kinds = Vec::new();
    for (on, (key, _)) in chosen.iter().zip(FETCH_KINDS) {
        if *on {
            kinds.push(key);
            if key == "monthly" {
                kinds.push("exits");
            }
        }
    }
    kinds
}

/// `TYPES`와 같은 순서
const KEYS: [&str; TYPES.len()] = ["monthly", "daily", "business", "other", "exits", "retirement", "interest"];

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum View {
    #[default]
    Sources,
    Summary,
    Db,
}

#[derive(Default)]
struct Fetch {
    wait: Option<Wait>,
    status: String,
    log: Vec<(String, bool)>,
    kinds: Vec<&'static str>,
    target: Option<(Version, Period)>,
    /// 받기를 시킨 위하고 화면의 상호. 장부의 이름과 다를 수 있다. [PAY-D33]
    company: String,
    months: Vec<u32>,
    only: Option<Vec<u32>>,
    /// 누른 단추에 적힌 받을 연도. 없으면 확인한 위하고 화면의 연도 [PAY-D31]
    year: Option<i32>,
    prior_daily: bool,
    settlement: bool,
    /// 받는 동안 표에 보일 진행. 열쇠는 (TYPES 순서, 달), 연간 자료의 달은 0
    marks: std::collections::BTreeMap<(usize, u32), receive::Mark>,
    tax: ledger_check::TaxFetch,
    /// 덮어쓰는 중이면 저장된 장부의 버전. 그동안 `book`은 아직 저장하지 않은 새 장부다. [PAY-D24]
    replace: Option<Version>,
}

#[derive(Clone, Debug, PartialEq)]
struct Retry {
    code: String,
    year: i32,
    period: Period,
    kinds: Vec<&'static str>,
    months: Vec<u32>,
}

impl Retry {
    // 받은 뒤 사용자가 "자료 없음 확인"이나 "급여 없음"으로 채운 것은 다시 받지 않는다.
    fn left(&self, b: &Book) -> Option<Retry> {
        if b.office().code != self.code || b.ledger().year != self.year {
            return None;
        }
        let months: Vec<u32> =
            self.months.iter().copied().filter(|m| b.status()[0][*m as usize] == Status::Missing).collect();
        let kinds: Vec<&'static str> = self
            .kinds
            .iter()
            .copied()
            .filter(|k| match KEYS.iter().position(|x| x == k) {
                Some(0) => !months.is_empty(),
                Some(1) => b.unfilled(self.period, 1) || b.prior_daily_missing(self.period),
                Some(i) => b.unfilled(self.period, i),
                None => false,
            })
            .collect();
        (!kinds.is_empty()).then(|| Retry { kinds, months, ..self.clone() })
    }

    fn describe(&self) -> String {
        let mut parts = vec![];
        if !self.months.is_empty() {
            parts.push(format!("급여대장 {}월", month_list(&self.months)));
        }
        let rest: Vec<_> = self.kinds.iter().copied().filter(|k| *k != "monthly").collect();
        if !rest.is_empty() {
            parts.push(receive::kind_names(&rest));
        }
        parts.join(" · ")
    }
}

struct Rendered {
    version: payroll::filing::Review,
    cells: Sheets,
    /// 보고 있는 결과 시트(엑셀 시트 순서)
    sheet: usize,
    checked: bool,
    /// 다른 반기에 지급한 건의 노란 칸과, 표 아래 작은 표(사업·기타, 퇴직) [PAY-D23]
    noted: std::collections::HashSet<(usize, usize, usize)>,
    shifts: [Vec<payroll::shift::Row>; 2],
    /// 원장과 맞춰 본 결과. 원장을 받은 적이 없으면 None
    tax: Option<ledger_check::Checked>,
}

pub struct PayrollTab {
    db: Option<Store>,
    book: Option<Book>,
    offices: Vec<Office>,
    code: String,
    company: String,
    year: i32,
    years: Vec<i32>,
    years_of: Option<String>,
    other_year: bool,
    /// ‘바꾸기’로 편 업체·연도·신고 주기(장부가 열려 있으면 기간·결과 업체명) 칸
    show_setup: bool,
    db_unlocked: bool,
    db_rows: Option<Vec<Entry>>,
    /// `db_rows`와 함께 읽는 위하고 업체 연결 [PAY-D33]
    db_links: std::collections::BTreeMap<String, String>,
    semiannual: bool,
    deferred: bool,
    /// 일용직을 급여 귀속월에 맞춰 신고 [PAY-D19]
    employer: String,
    employers: EmployerNames,
    period: Period,
    view: View,
    status: String,
    error: String,
    zoom: f32,
    preview: Option<Rendered>,
    printing: Option<print::Job>,
    queued: receive::Queued,
    show_extension: bool,
    diagnose: crate::diagnose::Panel,
    wehago: Option<Wehago>,
    chosen: [bool; 6],
    /// 받을 자료의 `원장`
    tax_on: bool,
    /// 저장된 원장의 세금 줄 [PAY-D22]
    tax: Option<payroll::tax::Books>,
    fetch: Fetch,
    retry: Option<Retry>,
    /// 다 받은 뒤 위에 보일 결과. 장부가 그 뒤 바뀌면 보이지 않는다.
    received: Option<(Version, String)>,
    /// 받은 결과 줄과 함께만 보이는 줄. true면 받지 못했거나 확인할 것(빨강), false면 아직 끝나지 않은 달(회색)
    unmet: Vec<(bool, String)>,
    /// 0원 급여대장 안내. 장부가 바뀌면 지난 안내다. [EXT-D03]
    zero_pay: Option<(Version, String)>,
    return_check: return_check::Dialog,
    /// `다시 받기` 카드에서 고른 마감 기간. 없으면 가장 나중 것이다.
    fix: Option<Period>,
    ask: Option<ask::Ask>,
    /// `받을 연도`에서 고른 연도. 위하고에 열린 업체나 연도가 바뀌면 지운다. [PAY-D31]
    pick_year: Option<i32>,
    /// `다른 연도…`로 연도를 적는 중
    typing_year: bool,
    /// 마지막으로 본 위하고 인사 메인화면의 업체와 연도
    open_site: Option<(String, i32)>,
}

impl Default for PayrollTab {
    fn default() -> Self {
        Self {
            db: None,
            book: None,
            offices: vec![],
            code: String::new(),
            company: String::new(),
            year: chrono::Datelike::year(&chrono::Local::now()),
            years: vec![],
            years_of: None,
            other_year: false,
            show_setup: false,
            db_unlocked: false,
            db_rows: None,
            db_links: Default::default(),
            semiannual: true,
            deferred: false,
            employer: String::new(),
            employers: EmployerNames::new(paths::payroll_employers()),
            period: Period::All,
            view: View::Sources,
            status: String::new(),
            error: String::new(),
            zoom: 1.,
            preview: None,
            printing: None,
            queued: Default::default(),
            show_extension: false,
            diagnose: Default::default(),
            wehago: None,
            chosen: [true; 6],
            tax_on: true,
            tax: None,
            fetch: Fetch::default(),
            retry: None,
            received: None,
            unmet: vec![],
            zero_pay: None,
            return_check: Default::default(),
            fix: None,
            ask: None,
            pick_year: None,
            typing_year: false,
            open_site: None,
        }
    }
}

#[cfg(test)]
thread_local! {
    static ANSWER: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

#[cfg(test)]
thread_local!(static TODAY: std::cell::Cell<Option<chrono::NaiveDate>> = const { std::cell::Cell::new(None) });

fn today() -> chrono::NaiveDate {
    #[cfg(test)]
    if let Some(day) = TODAY.with(|t| t.get()) {
        return day;
    }
    chrono::Local::now().date_naive()
}

#[cfg(test)]
fn confirm(_: &str, _: impl Into<String>) -> bool {
    ANSWER.with(|a| a.get())
}

#[cfg(not(test))]
fn confirm(title: &str, text: impl Into<String>) -> bool {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(text.into())
        .set_buttons(rfd::MessageButtons::YesNo)
        .set_level(rfd::MessageLevel::Warning)
        .show()
        == rfd::MessageDialogResult::Yes
}

fn confirm_reopen(company: &str, year: i32, p: Period) -> bool {
    confirm(
        "마감 해제",
        format!(
            "{company} · {year}년 {} 마감을 해제합니다.\n당초 신고값 기록이 지워지고 다시 작성 중 상태가 됩니다.\n이미 신고한 값을 고치는 경우에는 해제 대신 ‘수정’을 쓰세요.",
            p.label()
        ),
    )
}

fn local_time(utc: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(utc, "%Y-%m-%d %H:%M:%S")
        .map(|t| t.and_utc().with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|_| utc.to_string())
}

fn month_list(months: &[u32]) -> String {
    months.iter().map(|m| if *m == 0 { "전년도 12".to_string() } else { m.to_string() }).collect::<Vec<_>>().join("·")
}

/// `상반기·하반기` 또는 `2·3·4월`
fn names(periods: &[Period]) -> String {
    let months: Vec<_> =
        periods.iter().filter_map(|p| if let Period::Month(m) = p { Some(*m as u32) } else { None }).collect();
    if months.is_empty() {
        periods.iter().map(|p| p.label()).collect::<Vec<_>>().join("·")
    } else {
        format!("{}월", month_list(&months))
    }
}

/// 이어진 달은 `1~4·6월`로 줄인다.
fn spans(periods: &[Period]) -> String {
    let mut runs: Vec<(u8, u8)> = vec![];
    for p in periods {
        let Period::Month(m) = *p else { return names(periods) };
        match runs.last_mut() {
            Some((_, end)) if *end + 1 == m => *end = m,
            _ => runs.push((m, m)),
        }
    }
    let one = |(a, b): &(u8, u8)| if a == b { a.to_string() } else { format!("{a}~{b}") };
    format!("{}월", runs.iter().map(one).collect::<Vec<_>>().join("·"))
}

/// 신고기간마다 한 칸. 한 줄에 여섯 칸이고 칸 안의 글자가 줄바꿈으로 갈라지지 않는다.
fn tiles<T>(ui: &mut egui::Ui, id: &str, items: &[T], picked: &[bool], mut add: impl FnMut(&mut egui::Ui, &T)) {
    const GAP: f32 = 8.0;
    let width = ((ui.available_width() - 5.0 * GAP) / 6.0).clamp(96.0, 170.0);
    egui::Grid::new(id).spacing([GAP, GAP]).show(ui, |ui| {
        for (i, item) in items.iter().enumerate() {
            let on = picked.get(i) == Some(&true);
            egui::Frame::new()
                .fill(if on { style::ACCENT_SOFT } else { Color32::WHITE })
                .stroke(egui::Stroke::new(1.0, if on { style::ACCENT } else { style::LINE }))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(width - 18.0);
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        add(ui, item);
                    });
                });
            if i % 6 == 5 {
                ui.end_row();
            }
        }
    });
}

impl PayrollTab {
    pub fn is_busy(&self) -> bool {
        self.fetch.wait.is_some() || self.ask.is_some() || self.return_check.is_busy()
    }

    fn init_db(&mut self) -> Result<(), String> {
        if self.db.is_some() {
            return Ok(());
        }
        let db = Store::open(&paths::database())?;
        self.offices = db.offices()?;
        self.db = Some(db);
        Ok(())
    }

    fn selected(&self) -> Result<&Book, String> {
        self.book.as_ref().ok_or_else(|| "업체 코드·업체명·연도를 확인하고 장부를 먼저 여세요.".into())
    }

    fn open_book(&mut self, office: Office, year: i32) -> Result<(), String> {
        self.init_db()?;
        let db = self.db.as_mut().unwrap();
        let b = db.load(office.clone(), year, self.semiannual, self.deferred)?;
        self.offices = db.offices()?;
        self.code = office.code;
        self.company = office.name;
        self.year = year;
        self.semiannual = b.ledger().semiannual;
        self.fix = None;
        self.deferred = b.ledger().pays_next_month();
        self.employer = self.employers.get(&self.company);
        self.period = b.draft().unwrap_or(Period::All);
        self.book = Some(b);
        self.load_tax();
        self.years_of = None;
        self.view = View::Sources;
        self.invalidate();
        self.status = format!("{} · {}년 장부를 불러왔습니다.", self.company, self.year);
        Ok(())
    }
    fn invalidate(&mut self) {
        self.preview = None;
        self.error.clear();
    }

    fn change(&mut self, cmd: Change<'_>) -> Result<(), String> {
        let db = self.db.as_mut().ok_or("로컬 장부를 여세요.")?;
        let b = self.book.as_mut().ok_or("업체·연도를 먼저 선택하세요.")?;
        // 덮어쓸 새 장부는 다 받은 뒤 한 번만 저장한다. 받는 중의 다른 변경이 저장된 장부를 바꾸면 안 된다.
        if self.fetch.replace.is_some() && self.fetch.wait.is_some() {
            return Err("받기가 끝난 뒤 다시 하세요.".into());
        }
        match &self.fetch.replace {
            Some(old) => db.overwrite(b, old, cmd)?,
            None => db.change(b, cmd)?,
        }
        self.fetch.replace = None;
        if let Some(p) = b.draft() {
            self.period = p;
        } else if !b.allowed(self.period) {
            self.period = Period::All;
        }
        self.invalidate();
        self.status = "로컬 장부에 저장했습니다.".into();
        Ok(())
    }

    /// 신고서와 같다고 확인한 기간을 한번에 마감한다. [PAY-D26]
    fn close_matching(&mut self, periods: &[Period]) -> Result<(), String> {
        if self.fetch.wait.is_some() || self.fetch.replace.is_some() {
            return Err("받기가 끝난 뒤 다시 하세요.".into());
        }
        let b = self.book.as_mut().ok_or("업체·연도를 먼저 선택하세요.")?;
        let (review, _) = b.review(&self.employer)?;
        self.db.as_mut().ok_or("로컬 장부를 여세요.")?.close_all(b, periods, &review)?;
        if !b.allowed(self.period) {
            self.period = Period::All;
        }
        self.invalidate();
        self.status = "로컬 장부에 저장했습니다.".into();
        Ok(())
    }

    fn notify(&mut self, r: Result<(), String>) {
        self.error = r.err().unwrap_or_default();
    }

    fn outputs(&self) -> Result<(Ledger, Ledger), String> {
        self.selected()?.output_pair(&self.employer)
    }

    fn render(&mut self) -> Result<(), String> {
        let book = self.selected()?;
        if self.preview.as_ref().is_some_and(|p| p.version.matches(book)) {
            return Ok(());
        }
        let (version, cells) = book.review(&self.employer)?;
        // 정정 중에는 새 값(정정값)을 원장과 맞춘다.
        let tax = self.tax.as_ref().map(|t| {
            // 전년도 장부를 못 읽어도 올해 대조는 한다. 그때 못 찾은 환급은 `확인할 것`에 남는다.
            let year = book.ledger().year - 1;
            let prior = self.db.as_ref().and_then(|db| db.peek(&book.office().code, year).ok().flatten());
            ledger_check::Checked::new(book.ledger(), prior.as_ref(), t, &cells)
        });
        let l = book.ledger();
        let noted = payroll::output::shift_cells(&cells, &l.shifts());
        let shifts = [false, true].map(|retirement| l.shift_rows(retirement));
        self.preview = Some(Rendered { version, cells, sheet: 0, checked: false, noted, shifts, tax });
        Ok(())
    }

    // 검토용 저장이라 미입력 달은 막지 않는다(결과표에 빈칸·안내 시트 '미입력'으로 남는다). 마감(Change::Close)은 따로 엄격하다.
    fn save_ready(&self) -> Result<(Ledger, Ledger, String), String> {
        let b = self.selected()?;
        self.db.as_ref().ok_or("로컬 장부를 여세요.")?.require_current(b)?;
        if b.ledger().exits.iter().any(|e| e.month.is_none()) {
            return Err(
                "퇴사월 미확정(?) 건이 있습니다. 중도퇴사자 명단과 급여대장을 대조하고 해당 기간을 다시 반영하세요."
                    .into(),
            );
        }
        let (l, o) = self.outputs()?;
        if l.needs_prior_december() {
            return Err(payroll::prior_december_missing(&l));
        }
        let filename = format!(
            "{}_원천_{}{}.xlsx",
            paths::file_name_part(&l.employer),
            l.year,
            if b.draft().is_some() { "_정정초안" } else { "" }
        );
        Ok((l, o, filename))
    }

    fn save(&mut self) -> Result<(), String> {
        let (l, o, filename) = self.save_ready()?;
        let b = self.selected()?;
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("결과 엑셀 저장")
            .add_filter("Excel 통합 문서", &["xlsx"])
            .set_file_name(filename)
            .save_file()
        else {
            return Ok(());
        };
        if path.extension().is_none() {
            path.set_extension("xlsx");
        }
        self.db.as_ref().ok_or("로컬 장부를 여세요.")?.require_current(b)?;
        let sources = b.sources();
        if sources.iter().any(|s| paths::same_file(&path, &s.path)) {
            return Err("원천 파일과 다른 이름으로 저장하세요.".into());
        }
        save_review(&path, &l, &o, &sources, true)?;
        self.status = format!("저장 완료 · {}", path.display());
        if let Err(e) = self.employers.save(&self.company, &l.employer) {
            self.status.push_str(&format!(" · 업체명 저장 실패: {e}"));
        }
        Ok(())
    }

    // 저장과 같은 결과를 임시 폴더에 만들어 기본 프린터로 바로 보낸다. 결과에 사무실 프린터(코니카)의
    // 트레이1 설정이 들어 있어 기본 프린터가 그 프린터면 트레이1에서 나온다.
    fn print(&mut self, ctx: &egui::Context) -> Result<(), String> {
        if !confirm("결과 인쇄", format!("{}을(를) 기본 프린터로 인쇄할까요?", self.company)) {
            return Ok(());
        }
        let dir = std::env::temp_dir().join("Taxass 인쇄");
        let path = self.print_copy(&dir)?;
        self.printing = Some(print::start(ctx, &path));
        self.status = "인쇄를 보내는 중입니다.".into();
        Ok(())
    }

    fn poll_print(&mut self) {
        if let Some(r) = print::poll(&mut self.printing) {
            self.status =
                if r.is_ok() { "모든 탭을 기본 프린터로 보냈습니다.".into() } else { String::new() };
            self.notify(r);
        }
    }

    // 인쇄용 사본. 이전 사본은 지우되, 아직 인쇄 중이라 잠긴 것은 남겨 둔다.
    fn print_copy(&self, dir: &std::path::Path) -> Result<PathBuf, String> {
        let (l, o, filename) = self.save_ready()?;
        let sources = self.selected()?.sources();
        std::fs::create_dir_all(dir).map_err(|e| format!("인쇄 파일을 만들 수 없습니다: {e}"))?;
        if let Ok(old) = std::fs::read_dir(dir) {
            for e in old.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let path = dir.join(format!("{}_{stamp}.xlsx", filename.trim_end_matches(".xlsx")));
        save_review(&path, &l, &o, &sources, false)?;
        Ok(path)
    }

    /// 화면 제목과 같은 줄 오른쪽에 둔다.
    /// 고른 기간의 자료가 다 들어와 다음에 할 일이 결과 저장인지. 이때 파란 단추를 저장으로 옮긴다. [PAY-D17]
    fn ready(&self) -> bool {
        self.fetch.wait.is_none()
            && self.queued.sheets.is_empty()
            && self.book.as_ref().is_some_and(|b| {
                b.missing(self.period).is_ok_and(|m| m.is_empty())
                    && !(1..TYPES.len()).any(|i| b.unfilled(self.period, i))
                    && !b.prior_daily_missing(self.period)
                    && self.retry.as_ref().and_then(|r| r.left(b)).is_none()
            })
    }

    fn zero_pay_text(&self) -> Option<&str> {
        let (version, text) = self.zero_pay.as_ref()?;
        (self.book.as_ref()?.version() == *version).then_some(text)
    }

    fn tell_zero_pay(&mut self, mut months: Vec<u32>) {
        months.sort_unstable();
        self.zero_pay = self.book.as_ref().filter(|_| !months.is_empty()).map(|b| {
            let text = format!(
                "{}월 급여대장은 사원만 있고 금액이 모두 0입니다. 실제로 급여가 없었는지 위하고에서 확인하세요.",
                month_list(&months)
            );
            (b.version(), text)
        });
    }

    fn received_text(&self) -> Option<&str> {
        let (version, text) = self.received.as_ref()?;
        (self.book.as_ref()?.version() == *version).then_some(text)
    }

    pub fn result_buttons(&mut self, ui: &mut egui::Ui) {
        let on = self.book.is_some() && self.fetch.wait.is_none();
        let save = if self.ready() {
            widgets::main_button("결과 엑셀 저장")
        } else {
            egui::Button::new("결과 엑셀 저장")
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_enabled(on, save).clicked() {
                let r = self.save();
                self.notify(r);
            }
            if ui.add_enabled(on && self.printing.is_none(), egui::Button::new("결과 인쇄")).clicked() {
                let r = self.print(ui.ctx());
                self.notify(r);
            }
        });
    }

    fn screen_ui(&mut self, ui: &mut egui::Ui, busy: bool) {
        if self.view != View::Sources || busy {
            return;
        }
        let link = self.wehago().link.clone();
        let received = self.received_text().map(String::from);
        let screen = link.screen(Want::Payroll);
        if let Screen::Open(o) = &screen
            && let Some(year) = o.year
            && self.open_site.as_ref().is_none_or(|(name, y)| *name != o.company || *y != year)
        {
            self.open_site = Some((o.company.clone(), year));
            self.pick_year = None;
            self.typing_year = false;
        }
        match screen {
            // 방금 받은 그 업체면 결과 줄 하나만 보인다.
            Screen::Open(o)
                if received.is_some()
                    && self.book.as_ref().is_some_and(|b| receive::same_name(&b.office().name, &o.company)) => {}
            Screen::Open(o) => {
                widgets::strip(ui, Some(true), &format!("● 위하고에 열린 업체  {}", o.company), None);
            }
            Screen::Blocked(why) => {
                if widgets::strip(ui, Some(false), &why, Some("다시 확인")) {
                    link.look_again();
                }
            }
            Screen::Waiting => {
                widgets::strip(ui, None, link.waiting_text(), None);
            }
        }
        if let Some(text) = received {
            for (_, text) in self.unmet.iter().filter(|(bad, _)| *bad) {
                widgets::strip(ui, Some(false), text, None);
            }
            let open = widgets::strip(ui, Some(true), &text, Some("월별 집계 보기"));
            for (_, text) in self.unmet.iter().filter(|(bad, _)| !*bad) {
                widgets::strip(ui, None, text, None);
            }
            if open {
                self.view = View::Summary;
                let r = self.render();
                self.notify(r);
            }
        }
        ui.add_space(4.0);
    }

    /// 받기와 신고서 조회의 소식 처리. 화면이 보이지 않아도 부른다. [EXT-D14]
    pub fn tick(&mut self) {
        self.poll_fetch();
        if self.return_check.is_busy()
            && let Some(b) = &self.book
            && let Some(w) = &self.wehago
        {
            self.return_check.fetch(w, b, &self.employer);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        if let Err(e) = self.init_db() {
            ui.colored_label(style::ERROR, e);
            return;
        }
        let wehago = self.wehago().clone();
        self.poll_print();
        self.ask_ui(ui.ctx());
        let busy = self.fetch.wait.is_some();
        ui.ctx().request_repaint_after(Duration::from_millis(if busy { 300 } else { 1000 }));
        let drop: Vec<_> = ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(b) = &self.book {
            self.return_check.load_prior(self.db.as_ref(), b);
            self.return_check.show(ui.ctx(), b, &self.employer, self.period, &drop, &wehago);
        } else {
            self.return_check.close(&wehago.link);
        }
        if let Some((company, company_code)) = self.return_check.take_unlinked()
            && let Some(b) = &self.book
        {
            let office = b.office().clone();
            self.ask_tie(office, company, company_code, ask::After::Returns);
        }
        if let Some(periods) = self.return_check.take_asked()
            && confirm(
                "신고분 확정마감",
                format!(
                    "{} · {}년 {} ({}개 {})을 마감할까요?\n신고서와 같음을 확인한 기간입니다. 실제로 신고를 마친 뒤에만 마감하세요. 마감하면 값이 잠깁니다.",
                    self.company,
                    self.year,
                    names(&periods),
                    periods.len(),
                    if self.semiannual { "반기" } else { "달" }
                ),
            )
        {
            let r = self.close_matching(&periods);
            self.return_check.closed(&periods, r);
        }
        if !drop.is_empty() && !self.return_check.open {
            self.import(drop, None);
        }
        if !self.error.is_empty() {
            widgets::strip(ui, Some(false), &self.error, None);
            ui.add_space(6.0);
        }
        if let Some(text) = self.zero_pay_text() {
            widgets::strip(ui, Some(false), text, None);
            ui.add_space(6.0);
        }
        self.screen_ui(ui, busy);
        ui.add_enabled_ui(!busy, |ui| self.identity_ui(ui));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.view, View::Sources, RichText::new("원천 파일").strong());
            if ui
                .add_enabled(
                    self.book.is_some() && !busy,
                    egui::Button::selectable(self.view == View::Summary, RichText::new("월별 집계").strong()),
                )
                .clicked()
            {
                self.view = View::Summary;
                let r = self.render();
                self.notify(r);
            }
            if ui
                .add_enabled(!busy, egui::Button::selectable(self.view == View::Db, RichText::new("DB 관리").strong()))
                .clicked()
            {
                self.view = View::Db;
                self.db_rows = None;
            }
            if self.view != View::Db {
                self.db_unlocked = false;
            }
            if let Some(b) = &self.book {
                let count = b.status()[0][1..].iter().filter(|s| **s == Status::Data).count();
                let missing = b.status()[0][1..].iter().filter(|s| **s == Status::Missing).count();
                ui.label(format!("급여대장 {count}개월 · 미입력 {missing}개월"));
                if b.ledger().deferred {
                    if b.ledger().has_prior_december() {
                        ui.colored_label(style::OK, "+ 전년도 12월");
                    } else {
                        ui.colored_label(style::ERROR, "전년도 12월 급여대장 필요");
                    }
                    if b.ledger().daily_follows {
                        match b.status()[1][0] {
                            Status::Missing => ui.colored_label(style::ERROR, "전년도 12월 일용직 확인 필요"),
                            Status::Empty => ui.colored_label(style::MUTED, "전년도 12월 일용직 없음"),
                            Status::Data => ui.colored_label(style::OK, "+ 전년도 12월 일용직"),
                        };
                    }
                }
                if let Some(p) = b.draft() {
                    ui.colored_label(style::ERROR, format!("{} 정정 초안", p.label()));
                }
            }
            if self.book.is_none() && !self.offices.is_empty() && self.view == View::Sources {
                let mut picked = None;
                egui::ComboBox::from_id_salt("payroll_office").selected_text("저장한 업체 열기").show_ui(ui, |ui| {
                    for o in &self.offices {
                        if ui.selectable_label(o.code == self.code, format!("{} · {}", o.code, o.name)).clicked() {
                            picked = Some(o.clone());
                        }
                    }
                });
                if let Some(o) = picked {
                    self.pick_office(o);
                    self.show_setup = true;
                }
            }
        });
        if let Some(b) = &self.book {
            let held = b.ledger().exits.iter().filter(|e| e.month.is_none()).count();
            if held > 0 {
                ui.colored_label(style::ERROR, format!(
                    "퇴사월 미확정 {held}명(?): 퇴직금 합계에서 제외했습니다. 나머지 급여대장을 추가하거나 퇴사일이 있는 명단으로 해당 기간을 다시 반영하세요."
                ));
            }
        }
        if self.error.is_empty() && !self.status.is_empty() {
            ui.label(RichText::new(&self.status).small().color(style::MUTED));
        }
        ui.separator();
        match self.view {
            View::Sources => {
                egui::ScrollArea::vertical().id_salt("payroll_src").show(ui, |ui| {
                    // 받는 중에는 진행만, 다 들어온 뒤에는 표를 먼저 보인다.
                    let ready = self.ready();
                    if !busy && !ready {
                        card(ui, |ui| self.source_controls(ui));
                        ui.add_space(8.0);
                    }
                    if busy || self.book.is_some() {
                        card(ui, |ui| {
                            if busy {
                                self.receiving_ui(ui);
                            }
                            self.progress_ui(ui, busy);
                        });
                        ui.add_space(8.0);
                    }
                    if ready {
                        card(ui, |ui| self.source_controls(ui));
                        ui.add_space(8.0);
                    }
                    self.extension_ui(ui);
                });
            }
            View::Summary => self.summary(ui),
            View::Db => self.db_ui(ui),
        }
    }

    fn db_ui(&mut self, ui: &mut egui::Ui) {
        if self.db_rows.is_none() {
            match self.db.as_ref().map(|db| db.books().and_then(|rows| Ok((rows, db.linked()?)))) {
                Some(Ok((rows, links))) => (self.db_rows, self.db_links) = (Some(rows), links),
                Some(Err(e)) => {
                    ui.colored_label(style::ERROR, e);
                    return;
                }
                None => return,
            }
        }
        ui.horizontal_wrapped(|ui| {
            if self.db_unlocked {
                ui.colored_label(style::ERROR, "잠금 해제됨 · 장부를 삭제하거나 위하고 업체 연결을 끊을 수 있습니다.");
                if ui.button("잠그기").clicked() {
                    self.db_unlocked = false;
                }
            } else {
                ui.label("잠김 · 삭제하거나 연결을 끊으려면 잠금을 해제하세요.");
                if ui.button("잠금 해제").clicked() {
                    self.db_unlocked = true;
                }
            }
        });
        let rows = self.db_rows.clone().unwrap_or_default();
        if rows.is_empty() {
            ui.label("저장된 장부가 없습니다.");
            return;
        }
        let mut remove = None;
        let mut unlink = None;
        egui::ScrollArea::vertical().id_salt("payroll_db").show(ui, |ui| {
            egui::Grid::new("payroll_books").striped(true).spacing([18., 6.]).show(ui, |ui| {
                for h in ["코드", "업체명", "연도", "마감", "마지막 작업", ""] {
                    ui.strong(h);
                }
                ui.end_row();
                for (i, e) in rows.iter().enumerate() {
                    ui.label(&e.office.code);
                    ui.label(&e.office.name);
                    ui.label(format!("{}년", e.year));
                    let closed = match &e.closed {
                        None => "읽을 수 없음".to_string(),
                        Some(v) if v.is_empty() => "-".to_string(),
                        // 달을 다 적으면 기본 창 폭에서 오른쪽 `연결 끊기`가 잘린다.
                        Some(v) => spans(v),
                    };
                    ui.label(match e.draft {
                        Some(p) => format!("{closed} ({} 정정 중)", p.label()),
                        None => closed,
                    });
                    ui.label(local_time(&e.changed));
                    if ui.add_enabled(self.db_unlocked, egui::Button::new("삭제")).clicked() {
                        remove = Some(e.clone());
                    }
                    // 연결은 연도가 아니라 업체마다 하나라 첫 줄에만 둔다.
                    let first = i == 0 || rows[i - 1].office.code != e.office.code;
                    if let Some(code) = self.db_links.get(&e.office.code).filter(|_| first) {
                        let button = ui.add_enabled(self.db_unlocked, egui::Button::new("연결 끊기"));
                        if button.on_hover_text(format!("위하고 업체코드 {code}")).clicked() {
                            unlink = Some((e.office.clone(), code.clone()));
                        }
                    }
                    ui.end_row();
                }
            });
        });
        if let Some(e) = remove {
            let r = self.delete_book(&e);
            self.notify(r);
        }
        if let Some((office, code)) = unlink {
            let r = self.unlink(&office, &code);
            self.notify(r);
        }
    }

    fn unlink(&mut self, office: &Office, company_code: &str) -> Result<(), String> {
        if self.is_busy() {
            return Err("위하고 받기가 끝난 뒤 연결을 끊으세요.".into());
        }
        let text = format!(
            "[{}] {} 장부와 위하고 업체코드 {company_code}의 연결을 끊습니다.\n장부의 자료는 그대로이고, 다음에 받을 때 다시 묻습니다.\n다른 업체의 자료를 이미 받았다면 그 자료는 남아 있으니 다시 받아야 합니다.\n\n연결을 끊을까요?",
            office.code, office.name
        );
        if !confirm("위하고 업체 연결 끊기", text) {
            return Ok(());
        }
        self.db.as_ref().ok_or("장부를 여세요.")?.unlink(&office.code)?;
        self.db_rows = None;
        self.status = format!("{} 장부의 위하고 업체 연결을 끊었습니다.", office.name);
        Ok(())
    }

    fn delete_book(&mut self, e: &Entry) -> Result<(), String> {
        let closed = e.closed.as_ref().is_none_or(|v| !v.is_empty());
        let text = format!(
            "[{}] {} · {}년 장부를 삭제합니다.\n{}되돌릴 수 없습니다. 삭제할까요?",
            e.office.code,
            e.office.name,
            e.year,
            if closed { "마감·정정 이력까지 모두 지워집니다.\n" } else { "" }
        );
        if !confirm("장부 삭제", text) {
            return Ok(());
        }
        let db = self.db.as_mut().ok_or("장부를 여세요.")?;
        db.delete(&e.office.code, e.year)?;
        self.offices = db.offices()?;
        if self.book.as_ref().is_some_and(|b| b.office().code == e.office.code && b.ledger().year == e.year) {
            self.book = None;
            self.invalidate();
        }
        self.years_of = None;
        self.db_rows = None;
        self.status = format!("{} · {}년 장부를 삭제했습니다.", e.office.name, e.year);
        Ok(())
    }

    fn identity_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(b) = &self.book {
            let l = b.ledger();
            let name = format!("{}  ·  {}  ·  {}년", b.office().code, b.office().name, l.year);
            let cycle = if l.semiannual {
                match (l.deferred, l.daily_follows) {
                    (false, _) => "반기 · 당월지급",
                    (true, true) => "반기 · 익월지급",
                    (true, false) => "반기 · 익월지급 · 일용직은 지급월대로 마감함",
                }
            } else if l.monthly_deferred {
                "월별 · 익월지급 · 귀속월 기준"
            } else {
                "월별 · 당월지급 · 귀속월 기준"
            };
            ui.horizontal_wrapped(|ui| {
                ui.strong(name);
                ui.label(cycle);
                if ui.small_button("업체·연도 변경").clicked() {
                    self.book = None;
                    self.invalidate();
                    self.view = View::Sources;
                    self.show_setup = true;
                    self.status.clear();
                }
                if self.book.is_some() && ui.small_button("다시 불러오기").clicked() {
                    let office = self.book.as_ref().unwrap().office().clone();
                    let r = self.open_book(office, self.year);
                    self.notify(r);
                }
                ui.label(RichText::new("이 PC에만 저장").small().color(style::MUTED));
            });
        }
    }

    fn setup_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("업체 코드");
            ui.add(egui::TextEdit::singleline(&mut self.code).desired_width(90.));
            ui.label("업체명");
            ui.add(egui::TextEdit::singleline(&mut self.company).desired_width(160.));
            self.refresh_years();
            if self.years.is_empty() || self.other_year {
                ui.add(egui::DragValue::new(&mut self.year).range(1900..=9999).suffix("년"));
                if !self.years.is_empty() && ui.small_button("저장된 연도").clicked() {
                    self.other_year = false;
                    if !self.years.contains(&self.year) {
                        self.year = self.years[0];
                    }
                }
            } else {
                egui::ComboBox::from_id_salt("payroll_year").selected_text(format!("{}년", self.year)).show_ui(
                    ui,
                    |ui| {
                        for y in &self.years {
                            ui.selectable_value(&mut self.year, *y, format!("{y}년"));
                        }
                        if ui.selectable_label(false, "다른 연도…").clicked() {
                            self.other_year = true;
                        }
                    },
                );
            }
            ui.selectable_value(&mut self.semiannual, true, "반기");
            ui.selectable_value(&mut self.semiannual, false, "월별");
            ui.checkbox(&mut self.deferred, "익월지급");
            if ui.button("장부 열기").clicked() {
                let r = self.open_typed();
                self.notify(r);
            }
        });
        ui.label(RichText::new("위하고에서 받기나 엑셀 넣기만 해도 업체명과 코드를 채워 장부를 엽니다. 저장한 업체를 고르면 저장된 연도에서 고릅니다. 새 장부는 여기서 고른 신고 주기로 만듭니다.").small().color(style::MUTED));
    }

    /// 받을 범위 한 줄: 장부가 열려 있으면 기간, 없으면 새 장부에 쓸 신고 주기.
    fn scope_label(&self) -> String {
        let Some(b) = &self.book else {
            return self.basis().label().into();
        };
        match b.fetch_months(self.period) {
            Ok(m) if m.is_empty() => format!("{} · 급여대장 제외", self.period.label()),
            Ok(m) => {
                let months: Vec<_> = m.iter().filter(|m| **m > 0).map(|m| Period::Month(*m as u8)).collect();
                let mut parts = vec![self.period.label().to_string()];
                if m.contains(&0) {
                    parts.push("전년도 12월".into());
                }
                if !months.is_empty() {
                    parts.push(format!("{}년 귀속 {}", b.ledger().year, spans(&months)));
                }
                parts.join(" · ")
            }
            Err(_) => self.period.label().to_string(),
        }
    }

    /// 장부가 없을 때 받을 연도를 고르는 줄 [PAY-D31]
    fn year_ui(&mut self, ui: &mut egui::Ui) {
        let now = chrono::Datelike::year(&today());
        let year = self.receive_year();
        let mut years: Vec<i32> = (now - 3..=now).chain(year.filter(|_| !self.typing_year)).collect();
        years.sort_unstable();
        years.dedup();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("받을 연도").color(style::MUTED));
            for y in years {
                let on = !self.typing_year && year == Some(y);
                if ui.add(egui::Button::selectable(on, format!("{y}년"))).clicked() {
                    self.pick_year = Some(y);
                    self.typing_year = false;
                }
            }
            if self.typing_year {
                let mut y = year.unwrap_or(now);
                ui.add(egui::DragValue::new(&mut y).range(2000..=now + 1).suffix("년"));
                self.pick_year = Some(y);
            } else if ui.button("다른 연도…").clicked() {
                self.typing_year = true;
            }
        });
    }

    fn source_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let title = if self.ready() { "다시 받기" } else { "받을 자료" };
            ui.label(RichText::new(title).font(style::bold(16.0)).color(style::INK));
            ui.label(RichText::new(self.scope_label()).color(style::MUTED));
            if ui.small_button(if self.show_setup { "접기" } else { "바꾸기" }).clicked() {
                self.show_setup = !self.show_setup;
            }
        });
        if self.book.is_none() {
            self.year_ui(ui);
        }
        if let Some(b) = self.book.as_ref().filter(|_| self.show_setup) {
            ui.horizontal_wrapped(|ui| {
                ui.label("가져올 기간");
                for p in [Period::First, Period::Second, Period::All] {
                    if ui.add_enabled(b.allowed(p), egui::Button::selectable(self.period == p, p.label())).clicked() {
                        self.period = p;
                    }
                }
                if !b.ledger().semiannual {
                    egui::ComboBox::from_id_salt("individual_month").selected_text(self.period.label()).show_ui(
                        ui,
                        |ui| {
                            for p in b.periods() {
                                if ui
                                    .add_enabled(b.allowed(p), egui::Button::selectable(self.period == p, p.label()))
                                    .clicked()
                                {
                                    self.period = p;
                                }
                            }
                        },
                    );
                }
                if let Ok(months) = b.fetch_months(self.period) {
                    let desc = if months.is_empty() {
                        "급여대장 제외".into()
                    } else {
                        format!("급여 귀속 {}월", month_list(&months))
                    };
                    ui.label(RichText::new(desc).small().color(style::MUTED));
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("결과 업체명");
                if ui.add(egui::TextEdit::singleline(&mut self.employer).desired_width(170.)).changed() {
                    self.preview = None;
                }
                ui.label("마감한 기간은 전체에서도 제외합니다. 연간 자료는 한 번 받고 해당 기간만 반영합니다.");
            });
        }
        if self.book.is_none() && (self.show_setup || !self.queued.sheets.is_empty()) {
            self.setup_ui(ui);
        }
        if let Some(b) = &self.book {
            let periods = b.periods();
            let locked: Vec<_> = periods.into_iter().filter(|&p| b.locked(p)).collect();
            let draft = b.draft();
            let unit = if b.ledger().semiannual { "반기" } else { "달" };
            ui.horizontal_wrapped(|ui| {
                if let Some(p) = draft {
                    ui.colored_label(style::ERROR, format!("{} 정정 중 · 당초 신고값은 유지됩니다.", p.label()));
                    if ui.button("정정 취소").clicked() && confirm("정정 취소", "작성 중인 정정 초안을 버리시겠습니까?")
                    {
                        let r = self.change(Change::Cancel);
                        self.notify(r);
                    }
                } else {
                    if let Some(&last) = locked.last() {
                        ui.label(RichText::new(format!("마감 {}", spans(&locked))).color(style::OK).strong());
                        ui.add_space(10.0);
                        ui.label(RichText::new(format!("마감한 {unit} 고치기")).color(style::MUTED));
                        let mut p = self.fix.filter(|p| locked.contains(p)).unwrap_or(last);
                        egui::ComboBox::from_id_salt("closed_period").width(80.0).selected_text(p.label()).show_ui(
                            ui,
                            |ui| {
                                for &q in &locked {
                                    ui.selectable_value(&mut p, q, q.label());
                                }
                            },
                        );
                        self.fix = Some(p);
                        if ui.button("수정").clicked() {
                            let r = self.change(Change::Correct(p));
                            self.notify(r);
                        }
                        if ui.button("마감 해제").clicked() && confirm_reopen(&self.company, self.year, p) {
                            let r = self.change(Change::Reopen(p));
                            self.notify(r);
                        }
                    }
                }
            });
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let all = !self.chosen.contains(&false) && self.tax_on;
            if ui.button(if all { "전체 해제" } else { "전체 선택" }).clicked() {
                self.chosen.fill(!all);
                self.tax_on = !all;
            }
            for ((key, title), on) in FETCH_KINDS.iter().zip(&mut self.chosen) {
                let check = ui.checkbox(on, *title);
                if *key == "monthly" {
                    check.on_hover_text("중도퇴사자 명단도 함께 받습니다");
                }
            }
            ui.checkbox(&mut self.tax_on, "원장").on_hover_text("위하고에 이 업체의 회계 메인화면도 열어 두세요");
        });
        if let Some(r) = self.retry.as_ref().zip(self.book.as_ref()).and_then(|(r, b)| r.left(b)) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(style::ERROR, format!("받지 못한 자료: {}", r.describe()));
                if ui.add_enabled(self.queued.sheets.is_empty(), egui::Button::new("다시 받기")).clicked() {
                    self.retry_fetch(r);
                }
            });
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let tax_only = self.tax_on && self.book.is_some();
            let on = (self.chosen.contains(&true) || tax_only) && self.queued.sheets.is_empty();
            let name = match self.receive_year() {
                Some(y) => format!("위하고에서 {y}년 받기"),
                None => "위하고에서 받기".into(),
            };
            let receive = if self.ready() { egui::Button::new(name) } else { widgets::main_button(&name) };
            if ui.add_enabled(on, receive).clicked() {
                self.start_fetch();
            }
            if self.queued.sheets.is_empty() {
                ui.label(RichText::new("또는 엑셀을 끌어 놓기").color(style::MUTED));
            }
            if ui.button("엑셀 선택").clicked()
                && let Some(paths) = rfd::FileDialog::new().add_filter("Excel", &["xlsx"]).pick_files()
            {
                self.import(paths, None);
            }
            if !self.queued.sheets.is_empty() {
                ui.strong(format!("연결 대기 {}개", self.queued.sheets.len()));
                if ui.add_enabled(self.book.is_some(), egui::Button::new("이 장부에 넣기")).clicked() {
                    let r = self.manual(true);
                    self.notify(r);
                }
                if ui.small_button("선택 취소").clicked() {
                    self.queued = Default::default();
                }
            }
        });
        if let Some(why) = self.tax_needs_book() {
            ui.label(RichText::new(why).color(style::MUTED));
        }
    }

    /// 원장만 골랐는데 장부가 없어 `받기`를 누를 수 없는 까닭 [PAY-D34]
    fn tax_needs_book(&self) -> Option<&'static str> {
        if !self.tax_on || self.book.is_some() || self.chosen.contains(&true) || !self.queued.sheets.is_empty() {
            return None;
        }
        Some(if self.offices.is_empty() {
            "원장만 받으려면 급여 자료를 먼저 받아 장부를 만드세요."
        } else if self.show_setup && self.offices.iter().any(|o| o.code == self.code.trim()) {
            "원장만 받으려면 연도를 확인하고 위의 ‘장부 열기’를 누르세요."
        } else {
            "원장만 받으려면 위의 ‘저장한 업체 열기’에서 장부를 먼저 여세요."
        })
    }

    fn receiving_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spinner();
            let named = receive::is_step(&self.fetch.status);
            let status = if named { format!("{} 받는 중", self.fetch.status) } else { self.fetch.status.clone() };
            ui.label(RichText::new(status).font(style::bold(15.0)).color(style::INK));
            ui.label(RichText::new("위하고 탭을 건드리지 마세요").color(style::MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("멈추기").clicked() {
                    self.stop_fetch();
                }
            });
        });
        ui.add_space(2.0);
        ui.add(egui::ProgressBar::new(self.fetch.fraction()).fill(style::ACCENT).desired_height(8.0));
        ui.add_space(6.0);
    }

    fn progress_ui(&mut self, ui: &mut egui::Ui, busy: bool) {
        if let Some(b) = &self.book {
            let mut empty_type = None;
            let missing = b.missing(self.period).unwrap_or_default();
            let prior_daily = b.prior_daily_missing(self.period);
            egui::ScrollArea::horizontal().id_salt("payroll_progress").show(ui, |ui| {
                egui::Grid::new("payroll_months").striped(true).min_col_width(46.).spacing([12., 7.]).show(ui, |ui| {
                    ui.strong("원천");
                    for m in 1..=12 {
                        ui.strong(format!("{m}월"));
                    }
                    ui.end_row();
                    for (i, kind) in TYPES.iter().enumerate() {
                        ui.label(*kind);
                        for (m, state) in b.status()[i].iter().enumerate().skip(1) {
                            let (s, c) = match state {
                                _ if busy && let Some(mark) = self.fetch.mark_at(i, m as u32) => match mark {
                                    receive::Mark::Now => ("받는 중", style::ACCENT),
                                    receive::Mark::Got => ("✓", style::OK),
                                    receive::Mark::Empty => ("없음", style::MUTED),
                                    receive::Mark::Check => ("확인", style::ERROR),
                                },
                                _ if matches!(i, 4 | 5) && b.pending_exit_at(m) => ("보류", style::ERROR),
                                Status::Missing => ("·", style::MUTED),
                                Status::Empty => ("없음", style::MUTED),
                                Status::Data => ("반영", style::OK),
                            };
                            ui.label(RichText::new(s).small().color(c));
                        }
                        if !busy && i != 0 && b.unfilled(self.period, i) && ui.small_button("자료 없음 확인").clicked()
                        {
                            empty_type = Some(i);
                        }
                        ui.end_row();
                    }
                    self.tax_row(ui, busy);
                });
            });
            // 줄 오른쪽에 두면 기본 창 폭에서 잘려 표 바로 밑에 둔다.
            if let Some(terms) = self.tax.as_ref().and_then(|b| b.terms(self.year)) {
                ui.label(RichText::new(format!("원장: {terms}")).small().color(style::MUTED));
            }
            let legend = if busy {
                "✓ 받음   /   반영: 전에 장부에 저장됨. 이번에 받은 것은 다 받은 뒤 한꺼번에 넣습니다."
            } else {
                "· 미입력   /   없음: 실제로 자료가 없다고 확인한 달   /   반영: 장부에 저장됨"
            };
            ui.label(RichText::new(legend).small().color(style::MUTED));
            if let Some(k) = empty_type
                && confirm(
                    "자료 없음 확인",
                    format!(
                        "{} · {}년 {}의 {} 자료가 없습니까? 이 범위에 반영한 값이 있으면 지워집니다.",
                        self.company,
                        self.year,
                        self.period.label(),
                        TYPES[k]
                    ),
                )
            {
                let r = self.change(Change::Import(self.period, Batch { empty_types: &[k], ..Default::default() }));
                self.notify(r);
            }
            if !busy
                && prior_daily
                && ui.button("전년도 12월 일용직 없음으로 확인").clicked()
                && confirm(
                    "전년도 12월 일용직 확인",
                    format!("{} · {}년 12월에 일용직이 없었던 것이 맞습니까?", self.company, self.year - 1),
                )
            {
                let r =
                    self.change(Change::Import(self.period, Batch { empty_prior_daily: true, ..Default::default() }));
                self.notify(r);
            }
            if !busy
                && !missing.is_empty()
                && ui.button("빠진 달은 급여 없음으로 확인").clicked()
                && confirm("급여 없음 확인", format!("{}월에 급여가 없는 것이 맞습니까?", month_list(&missing)))
            {
                let r = self.change(Change::Import(self.period, Batch { empty_pay: &missing, ..Default::default() }));
                self.notify(r);
            }
        }
    }

    /// 처음 한 번: 크롬이 Taxass를 급여 연결 도우미로 찾게 등록하고, 확장 프로그램 파일을 풀고, 파이프를 연다.
    fn wehago(&mut self) -> &Wehago {
        self.wehago.get_or_insert_with(payroll_link::shared)
    }

    fn extension_ui(&mut self, ui: &mut egui::Ui) {
        let w = self.wehago();
        let (browser, error, register_error) = (w.link.browser(), w.link.error(), w.register_error.clone());
        let outdated = w.link.outdated();
        let extension = w.extension.clone();
        ui.horizontal_wrapped(|ui| {
            if let Some(e) = error.or(register_error) {
                ui.label(RichText::new(format!("위하고 확장 프로그램 연결 불가: {e}")).color(style::ERROR).small());
            } else if let Some(why) = outdated {
                ui.label(RichText::new(format!("● {why}")).color(Color32::from_rgb(190, 120, 20)).small());
            } else if let Some(b) = browser {
                ui.label(RichText::new(format!("● 위하고 확장 프로그램 연결됨 ({b})")).color(style::OK).small());
            } else {
                widgets::helper_missing(ui, payroll_link::started(), "위하고 확장 프로그램 연결 안 됨");
            }
            let label = if self.show_extension { "설치 방법 접기" } else { "설치 방법" };
            if ui.small_button(label).clicked() {
                self.show_extension = !self.show_extension;
            }
            self.diagnose.ui(ui, crate::diagnose::Target::Payroll);
        });
        widgets::record_lines(ui, "payroll-fetch-log", &self.fetch.log, self.fetch.wait.is_some());
        if !self.show_extension {
            return;
        }
        egui::Frame::new().fill(style::ACCENT_SOFT).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let using = [
                "크롬에서 위하고 T에 로그인해 받을 업체를 열고 메인화면에 둔 채 '위하고에서 받기'를 누릅니다.",
                "원장까지 받으려면 같은 업체의 인사 메인화면과 회계 메인화면을 둘 다 열어 둡니다.",
                "고른 자료(허용한 월의 급여대장(구분 2)과 중도퇴사자, 일용직, 사업·기타·퇴직·이자배당소득)를 차례로 받아 여기에 바로 넣습니다. 받은 엑셀은 다운로드 폴더에 남기지 않습니다. 2분쯤 걸립니다. 크롬 창은 다른 창 뒤에 있어도 되지만 최소화하지 않으며, 끝날 때까지 위하고 탭을 건드리지 않습니다.",
                "빨간 줄(확인 필요)이 있으면 그 자료만 위하고에서 손으로 받아 넣습니다.",
            ];
            for s in using {
                ui.add(egui::Label::new(RichText::new(s).small()).wrap());
            }
            ui.add_space(4.0);
            ui.label(RichText::new("'Taxass 도우미' 확장 프로그램 설치(한 번만, 카드매출과 같은 확장)").strong());
            let steps = [
                "① 크롬은 주소창에 chrome://extensions, 엣지는 edge://extensions 를 넣습니다.",
                "② '개발자 모드'를 켭니다(크롬은 오른쪽 위, 엣지는 왼쪽 메뉴).",
                "③ '압축해제된 확장 프로그램을 로드합니다'(엣지: '압축을 푼 항목 로드')를 누르고 아래 폴더를 고릅니다.",
                "④ 30초쯤 기다리면 위에 '연결됨'이 뜹니다.",
                "Taxass를 새 버전으로 바꾸면 도우미가 스스로 다시 불러옵니다. 예전 버전 안내가 뜰 때만 확장 관리 화면에서 새로고침(↻)을 누릅니다.",
            ];
            for s in steps {
                ui.add(egui::Label::new(RichText::new(s).small()).wrap());
            }
            match extension {
                Ok(dir) => {
                    ui.add(egui::Label::new(RichText::new(dir.display().to_string()).monospace().small()).wrap());
                    ui.horizontal(|ui| {
                        if ui.small_button("폴더 열기").clicked() {
                            let _ = std::process::Command::new("explorer").arg(&dir).spawn();
                        }
                        if ui.small_button("폴더 위치 복사").clicked() {
                            ui.ctx().copy_text(dir.display().to_string());
                        }
                    });
                }
                Err(e) => {
                    ui.label(
                        RichText::new(format!("확장 프로그램 폴더를 만들지 못했습니다: {e}")).color(style::ERROR).small(),
                    );
                }
            }
        });
    }

    fn summary(&mut self, ui: &mut egui::Ui) {
        if self.book.is_none() {
            return;
        }
        if self.preview.is_none()
            && let Err(e) = self.render()
        {
            ui.colored_label(style::ERROR, e);
            return;
        }
        let Some(rendered) = &mut self.preview else { return };
        let b = self.book.as_ref().unwrap();
        let pending = b.pending().clone();
        let mut action = None;
        let token = rendered.version.clone();
        if let Some(tax) = &mut rendered.tax {
            tax.strip_ui(ui);
        } else {
            widgets::strip(ui, None, ledger_check::NOT_RECEIVED, None);
        }
        let red = rendered.cells.iter().any(|(_, rows)| rows.iter().flatten().any(|(_, red)| *red));
        ui.horizontal_wrapped(|ui| {
            // 결과 엑셀처럼 값이 있는 시트만 탭으로 보인다.
            if rendered.cells.len() > 1 {
                for (i, (name, rows)) in rendered.cells.iter().enumerate() {
                    let red = rows.iter().flatten().any(|(_, red)| *red);
                    let label = if red { format!("{name} (정정)") } else { name.clone() };
                    let wrong = rendered.tax.as_ref().map_or(0, |t| t.marks[i].len());
                    ui.selectable_value(&mut rendered.sheet, i, ledger_check::tab_label(ui, &label, wrong));
                }
            }
            ui.add(egui::Slider::new(&mut self.zoom, 0.55..=1.5).show_value(false).text("배율"));
            if red {
                ui.label(RichText::new("빨간색 윗줄: 정정값").color(style::ERROR));
                ui.label("검은색: 당초 신고값");
            }
        });
        let sheet = rendered.sheet.min(rendered.cells.len().saturating_sub(1));
        // 표를 줄이지 않고 끝까지 펼친 뒤 환급과 신고 마감을 잇는다. 아래에 고정하면 표가 잘린다(사용자 2026-12-24). [PAY-D22]
        egui::ScrollArea::vertical().id_salt("payroll_summary").auto_shrink([false; 2]).show(ui, |ui| {
            if let Some((name, rows)) = rendered.cells.get(sheet) {
                let marks = rendered.tax.as_ref().and_then(|t| t.marks.get(sheet));
                let clicked = draw_preview(ui, name, rows, self.zoom, marks, |r, c| rendered.noted.contains(&(sheet, r, c)));
                let kind = if name == payroll::output::OTHER_SHEET { Some(0) } else { name.starts_with("퇴직").then_some(1) };
                if let Some(k) = kind {
                    shift_table(ui, &rendered.shifts[k], self.zoom);
                }
                if let Some(tax) = &mut rendered.tax {
                    tax.window(ui.ctx(), clicked);
                }
            }
            ui.add_space(8.0);
            if let Some(tax) = &rendered.tax {
                card(ui, |ui| tax.refund_ui(ui));
                ui.add_space(8.0);
            }
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("신고 마감").font(style::bold(15.0)).color(style::INK));
                    ui.label(RichText::new("신고를 마친 뒤에만 누릅니다. 마감하면 값이 잠깁니다.").color(style::MUTED));
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("신고서 대조").clicked() {
                        self.return_check.start();
                    }
                    ui.checkbox(&mut rendered.checked, "표를 실제 신고값과 대조했습니다");
                    if !rendered.checked && (b.draft().is_some() || b.periods().iter().any(|p| !b.locked(*p))) {
                        ui.label(RichText::new("← 먼저 표시하면 아래 마감 단추가 켜집니다").small().color(style::MUTED));
                    }
                    if let Some(p) = b.draft()
                        && ui.add_enabled(rendered.checked, egui::Button::new(format!("{} 정정본 확정", p.label()))).clicked()
                            && confirm(
                                "정정본 확정",
                                "당초 신고값은 보존합니다. 정정본을 확정할까요? 실제 신고는 전송하지 않습니다.",
                            )
                        {
                            action = Some(Change::Confirm(&token));
                    }
                });
                if b.draft().is_none() {
                    ui.add_space(4.0);
                    tiles(ui, "close-periods", &b.periods(), &[], |ui, &p| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(p.label()).strong());
                            if b.locked(p) {
                                ui.colored_label(style::OK, "마감");
                            }
                        });
                        if b.locked(p) {
                            if ui.small_button("마감 해제").clicked() && confirm_reopen(&self.company, self.year, p) {
                                action = Some(Change::Reopen(p));
                            }
                        } else if ui.add_enabled(rendered.checked, egui::Button::new("확정마감").small()).clicked()
                            && confirm(
                                "신고분 확정마감",
                                format!(
                                    "{} · {}년 {}의 실제 신고값과 대조했습니까? 마감한 당초값은 다시 덮어쓸 수 없습니다.",
                                    self.company,
                                    self.year,
                                    p.label()
                                ),
                            )
                        {
                            action = Some(Change::Close(p, &token));
                        }
                    });
                }
                if !pending.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for (v, p) in pending {
                            let label = format!("{} 정정본 #{v} · 수정신고 완료 기록", p.label());
                            if ui.small_button(&label).clicked()
                                && confirm(
                                    &label,
                                    "해당 버전으로 실제 수정신고를 완료했습니까? 신고는 전송하지 않고 완료 여부만 기록합니다.",
                                )
                            {
                                action = Some(Change::Filed(v));
                            }
                        }
                    });
                }
            });
        });
        if let Some(cmd) = action {
            let r = self.change(cmd);
            self.notify(r);
        }
    }
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(Color32::WHITE)
        .stroke(egui::Stroke::new(1.0, style::LINE))
        .corner_radius(14.0)
        .inner_margin(egui::Margin::symmetric(20, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// 원장과 다른 칸(`marks`)은 빨갛게 칠하고, 누른 칸의 번호를 돌려준다.
fn draw_preview(
    ui: &mut egui::Ui,
    sheet: &str,
    rows: &Preview,
    zoom: f32,
    marks: Option<&ledger_check::Marks>,
    noted: impl Fn(usize, usize) -> bool,
) -> Option<(usize, egui::Pos2)> {
    let mut clicked = None;
    // Excel 셀 텍스트를 그대로 한 시트로 보여 준다. 숫자를 줄이거나 끝자리를 생략하지 않는다.
    let font = egui::FontId::proportional(13. * zoom);
    let mut widths = vec![42. * zoom; rows.iter().map(Vec::len).max().unwrap_or(0)];
    let mut heights = vec![23. * zoom; rows.len()];
    for (r, row) in rows.iter().enumerate() {
        for (c, (text, _)) in row.iter().enumerate() {
            if text.is_empty() {
                continue;
            }
            let size = ui.painter().layout_no_wrap(text.clone(), font.clone(), style::INK).size();
            widths[c] = widths[c].max(size.x + 12.);
            heights[r] = heights[r].max(size.y + 5.);
        }
    }
    let width: f32 = widths.iter().sum();
    egui::ScrollArea::horizontal().id_salt(("payroll_excel", sheet)).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let lines: Vec<_> =
            heights.iter().map(|h| ui.allocate_exact_size(egui::vec2(width, *h), egui::Sense::hover()).0).collect();
        // 배경을 모두 칠한 뒤 선과 글자를 그린다. 다음 행 배경의 가장자리 안티앨리어싱이 앞 행의 가로줄을 덮었다.
        for (r, row) in rows.iter().enumerate() {
            let line = lines[r];
            if !ui.is_rect_visible(line) {
                continue;
            }
            let is_old = row.iter().any(|(_, red)| *red);
            let is_lower = r > 0 && rows[r - 1].iter().any(|(_, red)| *red);
            let fill = if r < 3 {
                style::ACCENT_SOFT
            } else if is_old || is_lower {
                Color32::from_rgb(255, 248, 238)
            } else if row.first().is_some_and(|cell| cell.0.contains('계')) {
                Color32::from_rgb(225, 241, 234)
            } else {
                Color32::WHITE
            };
            ui.painter().rect_filled(line, 0., fill);
        }
        for (r, row) in rows.iter().enumerate() {
            let line = lines[r];
            if !ui.is_rect_visible(line) {
                continue;
            }
            let is_old = row.iter().any(|(_, red)| *red);
            let stroke = egui::Stroke::new(1., style::LINE);
            let mut x = line.left();
            for (c, (text, red)) in row.iter().enumerate() {
                let cell = egui::Rect::from_min_size(egui::pos2(x, line.top()), egui::vec2(widths[c], heights[r]));
                if ui.is_rect_visible(cell) {
                    if noted(r, c) {
                        ui.painter().rect_filled(cell, 0., NOTED);
                    }
                    let differs = marks.and_then(|m| m.get(&(r, c))).copied();
                    if let Some(i) = differs {
                        ui.painter().rect(
                            cell,
                            0.,
                            style::ERROR_SOFT,
                            egui::Stroke::new(1.5, style::ERROR),
                            egui::StrokeKind::Inside,
                        );
                        let hit = ui.interact(cell, ui.scope_id().with(("tax", r, c)), egui::Sense::click());
                        if hit.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            clicked = Some((i, cell.right_bottom() + egui::vec2(8., 4.)));
                        }
                    }
                    ui.painter().vline(x, line.y_range(), stroke);
                    let color = if *red { Color32::from_rgb(185, 28, 28) } else { Color32::BLACK };
                    let right =
                        c != 0 && text.chars().all(|v| v.is_ascii_digit() || matches!(v, ',' | '-' | '.' | '(' | ')'));
                    let (at, align) = if right {
                        (cell.right_center() - egui::vec2(5., 0.), egui::Align2::RIGHT_CENTER)
                    } else {
                        (cell.center(), egui::Align2::CENTER_CENTER)
                    };
                    let font = if differs.is_some() { style::bold(font.size) } else { font.clone() };
                    ui.painter().text(at, align, text, font, color);
                }
                x += widths[c];
            }
            if !is_old {
                ui.painter().hline(line.x_range(), line.bottom(), stroke);
            }
        }
    });
    clicked
}

const NOTED: Color32 = Color32::from_rgb(255, 242, 204);

/// 귀속과 다른 반기에 지급한 건과 신고서에 적을 금액. 엑셀의 작은 표와 같은 줄이다. [PAY-D23]
fn shift_table(ui: &mut egui::Ui, rows: &[payroll::shift::Row], zoom: f32) {
    use payroll::shift::{HEADERS, TITLE};
    if rows.is_empty() {
        return;
    }
    let mut lines = vec![(HEADERS.map(String::from), style::ACCENT_SOFT)];
    for r in rows {
        let [pay, tax, local] = r.amounts.map(|v| match v {
            None => "모름".to_string(),
            Some(0) => "-".into(),
            Some(n) => payroll::num(n),
        });
        lines.push((
            [r.name.clone(), r.text.clone(), pay, tax, local],
            if r.filing { Color32::from_rgb(225, 241, 234) } else { NOTED },
        ));
    }
    ui.add_space(10.0);
    ui.label(RichText::new(TITLE).font(style::bold(13. * zoom)));
    let font = egui::FontId::proportional(13. * zoom);
    let mut widths = [0f32; 5];
    for (line, _) in &lines {
        for (w, text) in widths.iter_mut().zip(line) {
            *w = w.max(ui.painter().layout_no_wrap(text.clone(), font.clone(), style::INK).size().x + 24.);
        }
    }
    let height = 25. * zoom;
    egui::ScrollArea::horizontal().id_salt("payroll_shifts").auto_shrink([false, true]).show(ui, |ui| {
        let size = egui::vec2(widths.iter().sum(), height * lines.len() as f32);
        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        for (r, (line, fill)) in lines.iter().enumerate() {
            let mut x = area.left();
            for (c, (text, width)) in line.iter().zip(widths).enumerate() {
                let at = egui::pos2(x, area.top() + height * r as f32);
                let cell = egui::Rect::from_min_size(at, egui::vec2(width, height));
                ui.painter().rect(cell, 0., *fill, egui::Stroke::new(1., style::LINE), egui::StrokeKind::Middle);
                let (at, align) = if r > 0 && c >= 2 {
                    (cell.right_center() - egui::vec2(8., 0.), egui::Align2::RIGHT_CENTER)
                } else {
                    (cell.center(), egui::Align2::CENTER_CENTER)
                };
                ui.painter().text(at, align, text, font.clone(), style::INK);
                x += width;
            }
        }
    });
}

#[cfg(test)]
mod tests;
