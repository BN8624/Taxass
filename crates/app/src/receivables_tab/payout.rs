use anyhow::{Result, ensure};
use cardsales::{
    Approval, Record,
    archive::{Archive, Summary},
    credentials,
    fetch::{self, FetchJob, SyncOptions},
    period::Month,
    settings,
};
use chrono::{Datelike, Months, NaiveDate};
use ledger::receivables::{self, Cancel, Card, Purchase, Status};
use std::path::{Path, PathBuf};

pub(super) type Balances = Vec<(String, i64)>;
type Span = (NaiveDate, NaiveDate);

pub(super) fn bounds(month: NaiveDate, today: NaiveDate) -> Result<(NaiveDate, NaiveDate)> {
    let first = month.with_day(1).unwrap();
    let next = first + Months::new(1);
    ensure!(next <= today, "마감된 달을 선택하세요.");
    Ok((first, (first + Months::new(2)).min(today).pred_opt().unwrap()))
}

pub(super) fn read(
    db: &Path,
    id: &str,
    month: NaiveDate,
    files: &[PathBuf],
    company: Option<&(String, String)>,
) -> Result<(Summary, Option<Span>)> {
    let (first, last) = bounds(month, chrono::Local::now().date_naive())?;
    let mut archive = Archive::open(db)?;
    let stored = if files.is_empty() { None } else { archive.import(id, files, (first, last), company)? };
    Ok((archive.summary(id, first, last)?, stored.filter(|&(from, to)| from < first || last < to)))
}

pub(super) fn collect(db: &Path, id: Option<&str>, date: NaiveDate, full: bool) -> Result<String> {
    let from = Month { year: date.year(), month: date.month() };
    let job = FetchJob {
        from,
        to: from.next(),
        out: PathBuf::new(),
        site_url: cardsales::BASE_URL.into(),
        browser: settings::load().browser,
        companies: credentials::load(&credentials::DOC)?.companies,
    };
    if job.browser == cardsales::browser::BrowserKind::Extension {
        let bridge = cardsales::bridge::start();
        let started = std::time::Instant::now();
        while bridge.browsers().is_empty() && started.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    let opts = SyncOptions { database: db, expected: id, full, seen: &Default::default() };
    let account = tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(fetch::collect_only(
        &job,
        opts,
        &|_| {},
    ))?;
    account.storage_key()
}

fn purchase(row: &Record) -> Result<Purchase> {
    Ok(Purchase {
        company: receivables::company(&row.card_company)?,
        trade: row.trade_date.parse()?,
        bought: Some(row.purchase_date),
        due: row.pay_date.parse()?,
        approval: match &row.approval_no {
            Approval::Known(number) => Some(number.clone()),
            Approval::Held { .. } => None,
        },
        card: Some(row.card_no.clone()),
        amount: row.payout as i64,
    })
}

/// 이어진 날은 묶어서 적는다. 예: 12/1~12/28, 12/30
fn day_ranges(days: &[NaiveDate]) -> String {
    let mut ranges: Vec<(NaiveDate, NaiveDate)> = vec![];
    for &day in days {
        match ranges.last_mut() {
            Some((_, last)) if last.succ_opt() == Some(day) => *last = day,
            _ => ranges.push((day, day)),
        }
    }
    let text = |d: NaiveDate| format!("{}/{}", d.month(), d.day());
    let shown = ranges.iter().take(3).map(|&(a, b)| if a == b { text(a) } else { format!("{}~{}", text(a), text(b)) });
    let mut out = shown.collect::<Vec<_>>().join(", ");
    if ranges.len() > 3 {
        out += &format!(" 등 {}일", days.len());
    }
    out
}

fn compare(
    month: NaiveDate,
    balances: &[(String, i64)],
    data: &Summary,
    manual_confirmed: bool,
    manual_ledger: bool,
    has_unassigned: bool,
    groups: &super::Groups,
) -> Result<(Vec<Card>, String)> {
    let first = month.with_day(1).unwrap();
    let end = (first + Months::new(1)).pred_opt().unwrap();
    let (mut rows, mut late) = (vec![], vec![]);
    let bought = data.records.iter().map(purchase).collect::<Result<Vec<_>>>()?;
    let mut unsure = std::collections::BTreeSet::new();
    for r in &bought {
        let name = r.company.as_str();
        match receivables::late_cancel(r, &bought, end) {
            Cancel::Late(cancel) if (first..=end).contains(&r.trade) => late.push((name, cancel)),
            cancel => {
                if cancel == Cancel::Unsure && r.due > end && (first..=end).contains(&r.trade) {
                    unsure.insert(name);
                }
                rows.push((name, r.trade, r.due, r.amount));
            }
        }
    }
    let warning = if !data.unresolved.is_empty() {
        Some("재수집 시 사라진 거래가 있습니다. 변경 기록을 확인하세요.")
    } else if (data.manual || !data.missing.is_empty()) && !manual_confirmed {
        Some("매입내역 조회 범위를 확인하세요. 거래가 없는 날과 누락된 날은 엑셀만으로 구분할 수 없습니다.")
    } else if month.with_day(1).unwrap() + Months::new(1) >= chrono::Local::now().date_naive() {
        Some("다음 달 매입자료가 아직 조회되지 않습니다.")
    } else {
        None
    };
    let mut cards = receivables::compare_payouts(balances, month, rows, late, warning)?;
    for card in cards.iter_mut().filter(|c| unsure.contains(c.name.as_str())) {
        card.issues.push(receivables::UNSURE_CANCEL.into());
        if card.status != Status::NoLedger {
            card.status = Status::Check;
        }
    }
    if !data.missing.is_empty() && !manual_confirmed {
        for card in cards.iter_mut().filter(|c| c.status == Status::Difference) {
            card.status = Status::MissingPurchases;
        }
    }
    if manual_ledger || has_unassigned {
        for card in &mut cards {
            card.issues.push(if has_unassigned {
                "거래처 미지정 전표 또는 이월 차액을 제외한 금액입니다.".into()
            } else {
                "엑셀 원장의 업체와 마감월이 선택한 매입내역과 같은지 확인하세요.".into()
            });
            if card.status == receivables::Status::Matched {
                card.status = receivables::Status::Check;
            }
        }
    }
    let details: Vec<_> = cards
        .iter()
        .filter(|c| groups.issuer(c))
        .map(|c| {
            let amounts = c.scheduled.as_ref().unwrap().iter().map(|(d, v)| (d.to_string(), *v)).collect::<Vec<_>>();
            let late = c.late_cancels.iter().map(|l| (l.trade.to_string(), l.bought.to_string(), l.amount));
            let late = late.collect::<Vec<_>>();
            serde_json::json!({"name":c.name,"balance":c.balance,"payouts":amounts,"late_cancels":late,"issues":c.issues})
        })
        .collect();
    Ok((cards, serde_json::to_string(&details)?))
}

use crate::{paths::database, style, widgets};
use eframe::egui::{self, Ui};
use std::thread::JoinHandle;

type Work = JoinHandle<Result<(String, Summary, Option<Span>)>>;

pub(super) struct Panel {
    pub(super) groups: super::Groups,
    db: PathBuf,
    pub result: Option<super::Report>,
    /// 거래처 미지정 전표·이월 차액의 합계. 없으면 None. 합계가 0원이면 잔액에 영향이 없어 판정을 낮추지 않는다.
    pub(super) unassigned: Option<i64>,
    pub selected: Option<usize>,
    balances: Option<Balances>,
    partner: Option<PathBuf>,
    pub(super) source: ledger::Sources,
    pub(super) partner_name: Option<String>,
    company: Option<(String, String)>,
    month: NaiveDate,
    accounts: Vec<(String, String)>,
    id: String,
    linked: Option<String>,
    label: String,
    task: Option<Work>,
    data: Option<Summary>,
    /// 이번에 넣은 엑셀이 대조 기간 밖까지 저장됐으면 그 매입일 범위.
    stored: Option<Span>,
    error: String,
    confirmed: bool,
    full: bool,
    online: bool,
    preview: crate::card_tab::Preview,
    /// 다른 메뉴에 다녀오기 전의 결과. 다시 읽은 자료가 같으면 되돌린다.
    kept: Option<Kept>,
}

struct Kept {
    id: String,
    data: Summary,
    confirmed: bool,
    result: super::Report,
    selected: Option<usize>,
}

impl Panel {
    pub fn new(balances: Option<Balances>, month: NaiveDate, company: Option<(String, String)>) -> Self {
        Self::with_database(database(), balances, month, company)
    }

    fn with_database(
        db: PathBuf,
        balances: Option<Balances>,
        month: NaiveDate,
        company: Option<(String, String)>,
    ) -> Self {
        let mut p = Self {
            groups: Default::default(),
            db,
            balances,
            partner: None,
            source: Default::default(),
            partner_name: None,
            company,
            month: month.with_day(1).unwrap(),
            accounts: vec![],
            id: String::new(),
            label: String::new(),
            linked: None,
            task: None,
            data: None,
            stored: None,
            error: String::new(),
            confirmed: false,
            full: false,
            online: false,
            preview: Default::default(),
            kept: None,
            result: None,
            unassigned: None,
            selected: None,
        };
        if let Err(e) = p.refresh() {
            p.error = format!("{e:#}");
        }
        if let Some(id) = p.linked.clone() {
            p.id = id;
            p.load(vec![], false);
        }
        p
    }

    fn refresh(&mut self) -> Result<()> {
        let db = Archive::open(&self.db)?;
        self.preview = Default::default();
        self.accounts = db.accounts()?;
        self.linked = if let Some((code, name)) = &self.company { db.linked(code, name)? } else { None };
        Ok(())
    }

    pub(super) fn output_info(&self) -> (Option<&str>, NaiveDate, Option<&Path>) {
        (
            self.company.as_ref().map(|(_, name)| name.as_str()).or(self.partner_name.as_deref()),
            self.month,
            self.partner.as_deref(),
        )
    }

    fn stored_note(&self) -> Option<String> {
        let (from, to) = self.stored?;
        Some(format!("넣은 엑셀의 매입일자 {from} ~ {to} 자료를 모두 저장했습니다. 이번 대조에는 위 기간만 씁니다."))
    }

    /// 대조 결과 위에 보일 매입내역 누락 안내.
    pub(super) fn missing_note(&self) -> Option<String> {
        let data = self.data.as_ref().filter(|d| !d.missing.is_empty() && !(d.manual && self.confirmed))?;
        Some(format!("{} 매입내역이 없습니다. 자동 수집을 먼저 하세요.", day_ranges(&data.missing)))
    }

    /// 엑셀 원장의 업체명과 고른 계정의 이름이 다르면 (원장, 계정). 위하고에서 받은 원장은 `연결 저장`으로 확인한다.
    /// 원장에 업체명이 없으면 견줄 수 없어 None이다.
    pub(super) fn other_account(&self) -> Option<(String, String)> {
        let owner = self.partner_name.as_ref().filter(|_| self.company.is_none())?;
        let (id, label) = self.accounts.iter().find(|(id, _)| id == &self.id)?;
        // 계정 표시는 `이름 · 회원 ID · 그룹 코드`(cardsales `Account::display`)이거나 `이름 · 엑셀`이다.
        let tail = if id.starts_with("manual:") { 1 } else { 2 };
        let name = label.rsplitn(tail + 1, " · ").nth(tail).unwrap_or(label);
        let plain = |s: &str| {
            let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
            s.replace("주식회사", "").replace("(주)", "").replace('㈜', "")
        };
        (plain(owner) != plain(name)).then(|| (owner.clone(), name.to_string()))
    }

    pub(super) fn uses_original(&self) -> bool {
        self.partner.is_none() && self.balances.is_some()
    }

    pub fn busy(&self) -> bool {
        self.task.is_some()
    }

    fn invalidate(&mut self) {
        self.result = None;
        self.selected = None;
        self.data = None;
        self.stored = None;
        self.error.clear();
        self.confirmed = false;
        self.kept = None;
    }

    pub(super) fn resume(&mut self) {
        if self.busy() {
            return;
        }
        if let Err(e) = self.refresh() {
            self.invalidate();
            self.linked = None;
            self.error = format!("{e:#}");
        } else if self.company.is_some() && self.linked.as_ref() != Some(&self.id) {
            self.invalidate();
            self.id.clear();
        } else if let Some(data) = self.data.take() {
            let kept = self.result.take().map(|result| Kept {
                id: self.id.clone(),
                data,
                confirmed: self.confirmed,
                result,
                selected: self.selected,
            });
            self.load(vec![], false);
            self.kept = kept;
        }
    }

    fn compare_current(&mut self) -> Result<Vec<Card>> {
        let period = bounds(self.month, chrono::Local::now().date_naive())?;
        let balances = self.balances.as_ref().ok_or_else(|| anyhow::anyhow!("원장을 선택하세요."))?;
        let ((cards, confirmed), latest) =
            Archive::open(&self.db)?.save_check(&self.id, period, self.company.as_ref(), |fresh| {
                let confirmed = self.confirmed && self.data.as_ref() == Some(fresh);
                let (cards, details) = compare(
                    self.month,
                    balances,
                    fresh,
                    confirmed,
                    self.company.is_none(),
                    self.unassigned.is_some_and(|net| net != 0),
                    &self.groups,
                )?;
                // 바뀐 원장의 이전 잔액으로 대조한 결과를 기록에 남기지 않는다.
                self.source.check()?;
                Ok(((cards, confirmed), details))
            })?;
        self.data = Some(latest);
        self.confirmed = confirmed;
        Ok(cards)
    }

    fn load(&mut self, files: Vec<PathBuf>, auto: bool) {
        self.invalidate();
        let path = self.db.clone();
        let mut id = self.id.clone();
        let month = self.month;
        let full = self.full;
        let company = self.company.clone();
        self.task = Some(std::thread::spawn(move || {
            if auto {
                let account = collect(&path, (!id.is_empty()).then_some(id.as_str()), month, full)?;
                id = account;
            }
            let (summary, stored) = read(&path, &id, month, &files, company.as_ref())?;
            Ok((id, summary, stored))
        }));
    }

    pub(super) fn settle(&mut self) {
        if self.task.as_ref().is_some_and(JoinHandle::is_finished) {
            let result =
                self.task.take().unwrap().join().unwrap_or_else(|_| Err(anyhow::anyhow!("수집 작업이 중단됐습니다.")));
            if let Err(e) = self.refresh() {
                self.error = format!("{e:#}");
            }
            match result {
                Ok((id, data, stored)) => {
                    if let Some(kept) = self.kept.take().filter(|k| k.id == id && k.data == data) {
                        self.confirmed = kept.confirmed;
                        self.result = Some(kept.result);
                        self.selected = kept.selected;
                    }
                    self.id = id;
                    self.data = Some(data);
                    self.stored = stored;
                }
                Err(e) => self.error = format!("{e:#} · 저장 자료를 다시 불러오거나 엑셀로 보충하세요."),
            }
        }
    }

    pub fn inputs(&mut self, ui: &mut Ui, previous: &[PathBuf]) -> bool {
        self.settle();
        if self.busy() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("매입내역을 확인하고 있습니다.");
            });
        }
        let mut receive = false;
        ui.add_enabled_ui(!self.busy(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("원장");
                if let Some(path) = &self.partner {
                    ui.label(path.file_name().unwrap_or_default().to_string_lossy());
                } else if let Some((_, name)) = &self.company {
                    ui.label(format!("{name} · 위하고 원장"));
                } else if self.balances.is_some() {
                    ui.label("기존 엑셀 대조 결과");
                } else {
                    ui.label("원장을 선택하세요");
                }
                if self.partner.is_some() || self.balances.is_none() {
                    let mut month = self.month;
                    let latest = super::latest();
                    egui::ComboBox::from_id_salt("payout-year")
                        .width(84.)
                        .selected_text(format!("{}년", month.year()))
                        .show_ui(ui, |ui| {
                            for year in (1900..=latest.year()).rev() {
                                if ui.selectable_label(year == month.year(), format!("{year}년")).clicked() {
                                    month = month.with_year(year).unwrap().min(latest);
                                }
                            }
                        });
                    egui::ComboBox::from_id_salt("payout-m")
                        .width(65.)
                        .selected_text(format!("{}월", month.month()))
                        .show_ui(ui, |ui| {
                            for m in 1..=12 {
                                let d = month.with_month(m).unwrap();
                                if d <= latest {
                                    ui.selectable_value(&mut month, d, format!("{m}월"));
                                }
                            }
                        });
                    if month != self.month {
                        self.month = month;
                        if self.partner.take().is_some() {
                            self.balances = None;
                        }
                        self.invalidate();
                    }
                } else {
                    ui.label(self.month.format("%Y년 %m월").to_string());
                }
                receive = ui.button("위하고에서 받기").clicked();
                if ui.button("거래처원장 선택").clicked()
                    && let Some(file) = super::dialog().pick_file()
                {
                    self.choose_partner(file);
                }
            });
            if !receive {
                self.accounts_ui(ui);
                self.actions(ui, previous);
            }
        });
        if self.busy() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }
        if !self.error.is_empty() {
            ui.colored_label(style::ERROR, &self.error);
        }
        receive
    }

    pub(super) fn choose_partner(&mut self, file: PathBuf) {
        self.invalidate();
        self.company = None;
        self.groups = Default::default();
        self.unassigned = None;
        self.linked = None;
        self.id.clear();
        self.balances = None;
        self.partner = None;
        match receivables::partner_ledger(&file, self.month) {
            Ok(rows) => {
                self.partner_name = rows.company;
                self.balances = Some(rows.balances);
                self.partner = Some(file);
                self.source = rows.source;
            }
            Err(e) => self.error = format!("{e:#}"),
        }
    }

    /// 고른 계정에 매입내역을 넣는다. 단추를 누를 수 없는 때는 끌어다 놓아도 받지 않는다.
    pub(super) fn upload(&mut self, files: Vec<PathBuf>) -> Result<()> {
        ensure!(!self.id.is_empty(), "매입내역을 넣을 계정을 먼저 고르세요.");
        ensure!(self.is_linked(), "‘연결 저장’을 누른 뒤 매입내역을 놓으세요.");
        self.load(files, false);
        Ok(())
    }

    fn is_linked(&self) -> bool {
        self.company.is_none() || self.linked.as_ref() == Some(&self.id)
    }

    fn accounts_ui(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.strong("매입내역");
            let old = self.id.clone();
            let text = self.accounts.iter().find(|(id, _)| id == &self.id).map_or("계정 선택", |(_, s)| s.as_str());
            egui::ComboBox::from_id_salt("payout-account").width(235.).selected_text(text).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.id, String::new(), "로그인한 카드매출 계정");
                for (id, label) in &self.accounts {
                    ui.selectable_value(&mut self.id, id.clone(), label);
                }
            });
            if old != self.id {
                self.invalidate();
            }
            if let Some((code, name)) = &self.company
                && !self.id.is_empty()
            {
                if self.linked.as_ref() == Some(&self.id) {
                    ui.colored_label(style::OK, "업체 연결됨");
                } else if ui.button("연결 저장").clicked() {
                    match Archive::open(&self.db).and_then(|db| db.link(code, name, &self.id)) {
                        Ok(()) => {
                            self.linked = Some(self.id.clone());
                            self.error.clear();
                        }
                        Err(e) => self.error = format!("{e:#}"),
                    }
                }
            }
        });
        if let Some((owner, account)) = self.other_account() {
            ui.colored_label(
                style::ERROR,
                format!("원장은 {owner}, 매입내역 계정은 {account}입니다. 같은 업체인지 확인하세요."),
            );
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.label).desired_width(170.).hint_text("엑셀 전용 업체명"));
            if ui.add_enabled(!self.label.trim().is_empty(), egui::Button::new("엑셀 전용 업체 등록")).clicked()
            {
                let name = self.label.trim();
                let id = format!("manual:{name}");
                match Archive::open(&self.db)
                    .and_then(|db| db.register(&id, &format!("{name} · 엑셀")))
                    .and_then(|_| self.refresh())
                {
                    Ok(()) => {
                        self.id = id;
                        self.label.clear();
                        self.invalidate();
                    }
                    Err(e) => self.error = format!("{e:#}"),
                }
            }
            ui.small("사이트에 접속할 수 없고 저장된 계정도 없을 때 사용하세요.");
        });
    }

    fn actions(&mut self, ui: &mut Ui, previous: &[PathBuf]) {
        let linked = self.is_linked();
        ui.horizontal_wrapped(|ui| {
            let known = !self.id.is_empty();
            if ui.add_enabled(known && linked, egui::Button::new("엑셀 업로드")).clicked()
                && let Some(files) = super::dialog().pick_files()
            {
                self.load(files, false);
            }
            if !previous.is_empty()
                && self.partner.is_none()
                && ui.add_enabled(known && linked, egui::Button::new("앞서 선택한 매입내역 저장")).clicked()
            {
                self.load(previous.to_vec(), false);
            }
            if ui.add_enabled(known, egui::Button::new("저장 자료 사용")).clicked() {
                self.load(vec![], false);
            }
            if self.id.starts_with("manual:") {
                self.online = false;
            }
            ui.add_enabled_ui(!self.id.starts_with("manual:"), |ui| {
                ui.toggle_value(&mut self.online, "자동 수집 선택");
            });
        });
        if self.online && !self.busy() {
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut self.full, false, "최근 7일 중복");
                ui.radio_value(&mut self.full, true, "전체 재수집");
            });
            let from = Month { year: self.month.year(), month: self.month.month() };
            let ready = self.preview.show(ui, &self.db, &self.id, from, from.next(), self.full);
            if ui
                .add_enabled(
                    ready && bounds(self.month, chrono::Local::now().date_naive()).is_ok(),
                    egui::Button::new("수집 시작"),
                )
                .clicked()
            {
                cardsales::bridge::start();
                match cardsales::native_host::register(crate::payroll_link::EXTENSION_ID) {
                    Ok(_) => {
                        crate::payroll_link::shared();
                        self.load(vec![], true);
                        self.online = false;
                    }
                    Err(e) => self.error = format!("{e:#}"),
                }
            }
        }
        if let Ok((start, end)) = bounds(self.month, chrono::Local::now().date_naive()) {
            ui.small(format!("매입일자 {start} ~ {end} · 해당 월 거래 중 월말 이후 지급예정분만 집계합니다."));
        }
        if let Some(note) = self.stored_note() {
            ui.label(note);
        }
        if self.id.is_empty() {
            ui.small("자동 수집은 카드매출에 로그인된 계정으로 진행합니다. 엑셀을 올리려면 계정을 선택하거나 엑셀 전용 업체를 등록하세요.");
        }
        if !linked && !self.id.is_empty() {
            ui.colored_label(style::ACCENT, "선택한 카드매출 계정과 위하고 업체가 같은지 확인한 뒤 연결을 저장하세요.");
        }
        let Some(data) = &self.data else { return };
        if data.last.is_empty() {
            ui.label("이 기간에 저장된 자료가 없습니다. 자동 수집 또는 엑셀 업로드를 선택하세요.");
            return;
        }
        ui.label(format!("마지막 수집 {}  ·  {}건  ·  변경 기록 {}건", data.last, data.records.len(), data.changed));
        let mut acknowledge = None;
        if !data.unresolved.is_empty() {
            ui.colored_label(style::ERROR, "재수집 때 사라진 거래가 있습니다. 이전 자료와 대조한 후 확인하세요.");
            for &(day, run) in &data.unresolved {
                ui.horizontal(|ui| {
                    ui.label(day.to_string());
                    if ui.button("변경 확인 완료").clicked() {
                        acknowledge = Some((day, run));
                    }
                });
            }
        }
        if !data.history.is_empty() {
            ui.collapsing("최근 변경 내역", |ui| {
                for item in &data.history {
                    ui.label(item);
                }
            });
        }
        if data.manual || !data.missing.is_empty() {
            if !data.missing.is_empty() {
                ui.collapsing(
                    format!("자료가 없거나 조회가 확인되지 않은 날짜 · {}일", data.missing.len()),
                    |ui| {
                        ui.label(
                            data.missing.iter().map(|d| d.format("%m/%d").to_string()).collect::<Vec<_>>().join(", "),
                        );
                    },
                );
            }
            if data.manual
                && ui
                    .checkbox(&mut self.confirmed, "거래가 없는 날을 포함해 엑셀 조회 기간 전체를 확인했습니다")
                    .changed()
            {
                self.result = None;
                self.selected = None;
            }
        }
        if let Some((day, run)) = acknowledge {
            match Archive::open(&self.db).and_then(|db| db.acknowledge(&self.id, day, run)) {
                Ok(()) => self.load(vec![], false),
                Err(e) => self.error = format!("{e:#}"),
            }
            return;
        }
        if ui
            .add_enabled(
                linked && self.balances.is_some() && !data.records.is_empty(),
                widgets::main_button("대조하기"),
            )
            .clicked()
        {
            self.selected = None;
            self.result = Some(self.compare_current().map_err(|e| format!("{e:#}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stored_details_compare_with_carryover_and_warn_on_partial_upload() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("payout.sqlite3");
        let db = Archive::open(&path)?;
        db.register("A", "테스트")?;
        drop(db);
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cardsales/tests/fixtures/synthetic-dates.xls");
        let month = "2026-01-01".parse()?;
        let summary = read(&path, "A", month, &[file], None)?.0;
        let rows = summary
            .records
            .iter()
            .filter(|r| r.trade_date.starts_with("2026-01"))
            .map(|r| (r.card_company.clone(), 0))
            .collect::<std::collections::BTreeMap<_, _>>()
            .into_iter()
            .collect::<Vec<_>>();
        let (cards, _) = compare(month, &rows, &summary, false, true, false, &Default::default())?;
        assert!(cards.iter().all(|c| !c.issues.is_empty()));
        let (excluded, stored) = compare(month, &rows, &summary, true, false, true, &Default::default())?;
        assert!(stored.contains("거래처 미지정"));
        assert!(excluded.iter().all(|c| c.status != receivables::Status::Matched));
        assert_eq!(read(&path, "A", month, &[], None)?.0.records, summary.records);
        let mut panel = Panel::with_database(path, Some(rows), month, None);
        panel.id = "A".into();
        panel.data = Some(summary.clone());
        panel.data.as_mut().unwrap().records[0].payout += 200.;
        panel.confirmed = true;
        let updated = panel.compare_current()?;
        assert!(!panel.confirmed);
        assert_eq!(panel.data, Some(summary));
        assert_eq!(updated[0].scheduled, cards[0].scheduled);
        let ledger = temp.path().join("원장.xlsx");
        let mut book = rust_xlsxwriter::Workbook::new();
        let sheet = book.add_worksheet();
        sheet.write_row(0, 0, ["거래처", "전기(월)이월", "차변", "대변", "잔액"])?;
        sheet.write_string(1, 0, "가상카드")?;
        sheet.write_row(1, 1, [0, 100, 0, 100])?;
        book.save(&ledger)?;
        panel.source = receivables::partner_ledger(&ledger, month)?.source;
        panel.compare_current()?;
        std::fs::write(&ledger, "바뀐 원장")?;
        assert!(panel.compare_current().unwrap_err().to_string().contains("바뀌었거나"));
        Ok(())
    }
    #[test]
    fn an_excel_ledger_names_a_differently_named_account() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("cards.sqlite3");
        let db = Archive::open(&path)?;
        db.register("a", "가상 상사 · user1 · G1")?;
        db.register("b", "가상물산 · user2 · G2")?;
        db.register("manual:c", "(주)가상상사 · 엑셀")?;
        let mut panel = Panel::with_database(path, Some(vec![]), "2026-11-01".parse()?, None);
        panel.partner_name = Some("주식회사가상상사".into());
        for (id, other) in [("", None), ("a", None), ("manual:c", None), ("b", Some("가상물산"))] {
            panel.id = id.into();
            assert_eq!(panel.other_account().map(|(_, name)| name).as_deref(), other, "{id}");
        }
        panel.company = Some(("0001".into(), "가상상사".into()));
        assert!(panel.other_account().is_none(), "위하고에서 받은 원장은 연결 저장으로 확인한다");
        (panel.company, panel.partner_name) = (None, None);
        assert!(panel.other_account().is_none());
        Ok(())
    }

    #[test]
    fn linked_company_reopens_purchases_without_network_and_new_selection_clears_result() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("cards.sqlite3");
        let db = Archive::open(&path)?;
        db.register("acct", "카드계정")?;
        db.link("0001", "업체", "acct")?;
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cardsales/tests/fixtures/synthetic-dates.xls");
        let month = "2026-01-01".parse()?;
        read(&path, "acct", month, &[file], Some(&("0001".into(), "업체".into())))?;
        let mut panel = Panel::with_database(
            path.clone(),
            Some(vec![("가".into(), 0)]),
            month,
            Some(("0001".into(), "업체".into())),
        );
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while panel.busy() {
            egui::__run_test_ui(|ui| {
                panel.inputs(ui, &[]);
            });
            assert!(std::time::Instant::now() < until);
        }
        assert_eq!(panel.id, "acct");
        assert_eq!(panel.data.as_ref().unwrap().records.len(), 2);
        panel.result = Some(Ok(vec![]));
        panel.resume();
        assert!(panel.busy() && panel.data.is_none() && panel.result.is_none());
        // 다시 읽은 자료가 같으면 결과가 돌아오고, 다르면 버린다.
        let wait = |panel: &mut Panel| {
            while panel.busy() {
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(std::time::Duration::from_millis(5));
                panel.settle();
            }
        };
        wait(&mut panel);
        assert!(matches!(&panel.result, Some(Ok(cards)) if cards.is_empty()));
        panel.data.as_mut().unwrap().records.pop();
        panel.resume();
        wait(&mut panel);
        assert!(panel.result.is_none() && panel.data.as_ref().unwrap().records.len() == 2);
        assert!(panel.upload(vec![]).is_ok());
        wait(&mut panel);
        panel.id.clear();
        assert!(panel.upload(vec![]).is_err(), "계정을 고르지 않으면 받지 않는다");
        let renamed = Panel::with_database(path.clone(), None, month, Some(("0001".into(), "새 업체".into())));
        assert!(renamed.id.is_empty() && !renamed.busy());
        let other = Panel::with_database(path, None, month, Some(("0002".into(), "다른 업체".into())));
        assert!(other.id.is_empty() && !other.busy());
        Ok(())
    }

    #[test]
    fn late_cancels_and_missing_days_do_not_look_like_ledger_errors() -> Result<()> {
        let date = |s: &str| s.parse::<NaiveDate>().unwrap();
        let row = |approval: &str, trade: &str, bought: &str, due: &str, payout: f64| Record {
            trade_date: trade.into(),
            purchase_date: date(bought),
            approval_no: approval.into(),
            card_company: "비씨카드".into(),
            card_no: "0000".into(),
            card_type: String::new(),
            sales_amount: payout,
            fee: 0.,
            payout,
            pay_date: due.into(),
        };
        let sale = row("1", "2026-01-10", "2026-01-11", "2026-01-13", 500.);
        let cancel = row("1", "2026-01-10", "2026-02-05", "2026-02-07", -500.);
        let unpaid = row("2", "2026-01-31", "2026-02-01", "2026-02-03", 900.);
        let mut data = Summary { records: vec![sale, cancel, unpaid], ..Default::default() };
        let month = date("2026-01-01");
        let run = |data: &Summary, balance| -> Result<Card> {
            let balances = [("비씨카드".to_owned(), balance)];
            Ok(compare(month, &balances, data, false, false, false, &Default::default())?.0.remove(0))
        };
        let card = run(&data, 900)?;
        assert_eq!(card.status, Status::Matched);
        let expected = receivables::LateCancel { trade: date("2026-01-10"), bought: date("2026-02-05"), amount: -500 };
        assert_eq!(card.late_cancels, [expected]);
        assert_eq!(run(&data, 800)?.status, Status::Difference);

        data.missing = vec![date("2026-02-01"), date("2026-02-02"), date("2026-02-04")];
        assert_eq!(run(&data, 800)?.status, Status::MissingPurchases);
        assert_eq!(run(&data, 900)?.status, Status::Check);
        assert_eq!(day_ranges(&data.missing), "2/1~2/2, 2/4");
        data.missing.clear();

        // 원래 매출이 월말 뒤에 지급되거나 승인번호가 다르거나 월말 전에 매입된 취소는 합계에 남는다.
        for change in [
            |d: &mut Summary| d.records[0].pay_date = "2026-02-02".into(),
            |d: &mut Summary| d.records[1].approval_no = "9".into(),
            |d: &mut Summary| d.records[1].purchase_date = "2026-01-31".parse().unwrap(),
        ] {
            let mut data = data.clone();
            change(&mut data);
            let card = run(&data, 900)?;
            assert!(card.late_cancels.is_empty());
            assert_eq!(
                card.scheduled.unwrap()[&date("2026-01-10")],
                if data.records[0].pay_date == "2026-02-02" { 0 } else { -500 }
            );
        }
        Ok(())
    }

    #[test]
    fn an_excel_check_and_a_stored_check_of_the_same_file_agree() -> Result<()> {
        type Row = [&'static str; 6];
        let folder = tempfile::tempdir()?;
        let at = |name: &str| folder.path().join(name);
        let month: NaiveDate = "2026-01-01".parse()?;
        let span = "2026-01-01 ~ 2026-01-31";
        let book = |path: &Path, rows: &[Vec<&str>]| -> Result<()> {
            let mut book = rust_xlsxwriter::Workbook::new();
            let sheet = book.add_worksheet();
            for (i, row) in rows.iter().enumerate() {
                sheet.write_row(i as u32, 0, row.iter().copied())?;
            }
            Ok(book.save(path)?)
        };
        let (account, partners) = (at("계정.xlsx"), at("거래처.xlsx"));
        book(
            &account,
            &[
                vec!["회사명: 가상상사", span],
                vec!["일자", "적요", "거래처", "차변", "대변"],
                vec!["01-10", "", "비씨카드", "500", ""],
                vec!["01-13", "", "비씨카드", "", "500"],
                vec!["01-31", "", "비씨카드", "900", ""],
            ],
        )?;
        book(
            &partners,
            &[
                vec!["회사명: 가상상사", span],
                vec!["거래처", "전기(월)이월", "차변", "대변", "잔액"],
                vec!["비씨카드", "0", "1400", "500", "900"],
            ],
        )?;
        // 거래일, 매입일, 승인번호, 카드번호, 지급금액, 지급예정일
        let sale = ["2026-01-10", "2026-01-11", "11", "1111", "500", "2026-01-13"];
        let cancel = ["2026-01-10", "2026-02-05", "11", "1111", "-500", "2026-02-07"];
        let unpaid = ["2026-01-31", "2026-02-01", "12", "2222", "900", "2026-02-03"];
        let with = |row: Row, at: usize, value: &'static str| {
            let mut row = row;
            row[at] = value;
            row
        };
        let run = |name: &str, rows: &[Row]| -> Result<[Card; 2]> {
            let file = at(&format!("{name}.xlsx"));
            let mut lines = vec![vec![
                "거래일자",
                "매입일자",
                "승인번호",
                "카드사",
                "카드번호",
                "카드종류",
                "매입금액",
                "수수료합계(B)",
                "지급금액(A-B-C)",
                "지급예정일",
            ]];
            lines.extend(rows.iter().map(|[trade, bought, number, card, amount, due]| {
                vec![*trade, *bought, *number, "비씨카드", *card, "신용", *amount, "0", *amount, *due]
            }));
            book(&file, &lines)?;
            let direct = receivables::review(&account, &partners, std::slice::from_ref(&file), month)?.remove(0);
            let db = at(&format!("{name}.sqlite3"));
            Archive::open(&db)?.register("manual:a", "가상상사 · 엑셀")?;
            let data = read(&db, "manual:a", month, &[file], None)?.0;
            let balances = receivables::partner_ledger(&partners, month)?.balances;
            let stored = compare(month, &balances, &data, true, false, false, &Default::default())?.0.remove(0);
            Ok([direct, stored])
        };
        for (name, rows, status, late) in [
            ("마감뒤취소", [sale, cancel, unpaid], Status::Matched, 1),
            ("다른카드", [sale, with(cancel, 3, "3333"), unpaid], Status::Difference, 0),
            ("월말전매입", [sale, with(cancel, 1, "2026-01-31"), unpaid], Status::Difference, 0),
            ("카드번호없음", [sale, with(cancel, 3, ""), unpaid], Status::Check, 0),
        ] {
            let [direct, stored] = run(name, &rows)?;
            assert_eq!((&direct.status, direct.late_cancels.len()), (&status, late), "{name}");
            assert_eq!((&stored.status, &stored.late_cancels), (&status, &direct.late_cancels), "{name}");
            let filled =
                |c: &Card| c.scheduled.clone().unwrap().into_iter().filter(|(_, v)| *v != 0).collect::<Vec<_>>();
            assert_eq!(filled(&direct), filled(&stored), "{name}");
            let unsure = |c: &Card| c.issues.iter().any(|i| i == receivables::UNSURE_CANCEL);
            assert_eq!(
                (unsure(&direct), unsure(&stored)),
                (status == Status::Check, status == Status::Check),
                "{name}"
            );
        }

        // 매입일자 열이 없는 엑셀은 마감 뒤 취소로 단정하지 않는다. 취소가 없으면 그 열이 없어도 대조된다.
        let bare = |rows: &[Row]| -> Result<Card> {
            let file = at("매입일없음.xlsx");
            let mut lines = vec![vec!["거래일자", "승인번호", "카드사", "카드번호", "지급금액(A-B-C)", "지급예정일"]];
            lines.extend(rows.iter().map(|r| vec![r[0], r[2], "비씨카드", r[3], r[4], r[5]]));
            book(&file, &lines)?;
            Ok(receivables::review(&account, &partners, &[file], month)?.remove(0))
        };
        let card = bare(&[sale, cancel, unpaid])?;
        assert_eq!((card.status, card.late_cancels.len()), (Status::Check, 0));
        assert_eq!(bare(&[sale, unpaid])?.status, Status::Matched);
        Ok(())
    }

    #[test]
    fn a_wider_file_is_stored_whole_and_says_so_once() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("cards.sqlite3");
        Archive::open(&path)?.register("manual:a", "가상상사 · 엑셀")?;
        let month: NaiveDate = "2026-01-01".parse()?;
        let save = |days: &[&str]| -> Result<PathBuf> {
            let file = folder.path().join("매입.xlsx");
            let mut book = rust_xlsxwriter::Workbook::new();
            let sheet = book.add_worksheet();
            sheet.write_row(
                0,
                0,
                [
                    "거래일자",
                    "매입일자",
                    "승인번호",
                    "카드사",
                    "카드번호",
                    "카드종류",
                    "매입금액",
                    "수수료합계(B)",
                    "지급금액(A-B-C)",
                    "지급예정일",
                ],
            )?;
            for (i, day) in days.iter().enumerate() {
                let row = [day, day, &"1", &"비씨카드", &"1111", &"신용", &"100", &"0", &"100", day];
                sheet.write_row(i as u32 + 1, 0, row.map(|v| *v))?;
            }
            book.save(&file)?;
            Ok(file)
        };
        let mut panel = Panel::with_database(path.clone(), None, month, None);
        panel.id = "manual:a".into();
        let mut load = |files: Vec<PathBuf>| {
            panel.load(files, false);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while panel.busy() {
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(std::time::Duration::from_millis(5));
                panel.settle();
            }
            assert_eq!(panel.error, "");
            (panel.stored_note(), panel.data.as_ref().unwrap().records.len())
        };
        assert_eq!(load(vec![save(&["2026-01-01", "2026-02-28"])?]), (None, 2), "기간 안이면 알리지 않는다");
        let (note, used) = load(vec![save(&["2025-12-15", "2026-01-05", "2026-03-02"])?]);
        assert!(note.unwrap().contains("2025-12-15 ~ 2026-03-02"));
        assert_eq!(used, 3);
        assert_eq!(load(vec![]), (None, 3), "저장 자료를 다시 쓸 때는 알리지 않는다");
        let march = Archive::open(&path)?.summary("manual:a", "2026-03-01".parse()?, "2026-03-31".parse()?)?;
        assert_eq!(march.records.len(), 1);
        Ok(())
    }

    #[test]
    fn purchase_bounds_include_the_next_month_only_through_yesterday() -> Result<()> {
        let date = |s: &str| s.parse::<NaiveDate>().unwrap();
        assert_eq!(bounds(date("2026-12-31"), date("2027-01-12"))?, (date("2026-12-01"), date("2027-01-11")));
        assert_eq!(bounds(date("2026-11-01"), date("2027-01-12"))?.1, date("2026-12-31"));
        assert!(bounds(date("2027-01-01"), date("2027-01-12")).is_err());
        Ok(())
    }
}
