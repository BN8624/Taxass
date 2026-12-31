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

pub(super) fn read(db: &Path, id: &str, month: NaiveDate, files: &[PathBuf]) -> Result<(Summary, Option<Span>)> {
    let (first, last) = bounds(month, chrono::Local::now().date_naive())?;
    let mut archive = Archive::open(db)?;
    let stored = if files.is_empty() { None } else { archive.import(id, files, (first, last), None)? };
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

/// 빠진 날을 따로 적을 때는 겹치므로 화면에서 뺀다.
pub(super) const CHECK_RANGE: &str =
    "매입내역 조회 범위를 확인하세요. 거래가 없는 날과 누락된 날은 엑셀만으로 구분할 수 없습니다.";

fn compare(
    month: NaiveDate,
    balances: Option<&[(String, i64)]>,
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
        Some(CHECK_RANGE)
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
use eframe::egui::{self, RichText, Ui};
use std::sync::Arc;
use std::thread::JoinHandle;

type Work = JoinHandle<Result<(String, Summary, Option<Span>)>>;

/// 지급예정액과 비교할 원장. 고르지 않아도 지급예정일 표는 나온다.
#[derive(Clone)]
pub(super) struct Basis {
    pub label: String,
    pub balances: Balances,
    /// 위하고 원장이면 (업체코드, 업체명). 저장한 업체 연결이 있어야 비교한다.
    pub company: Option<(String, String)>,
    pub owner: Option<String>,
    pub groups: super::Groups,
    pub source: ledger::Sources,
    pub unassigned: Arc<Vec<ledger::model::Unassigned>>,
    pub path: Option<PathBuf>,
}

pub(super) struct Panel {
    pub(super) groups: super::Groups,
    db: PathBuf,
    pub result: Option<super::Report>,
    pub selected: Option<usize>,
    pub(super) basis: Option<Basis>,
    /// 카드매출 업체와 같은 곳인지 아직 묻고 있는 위하고 원장.
    asking: Option<Basis>,
    pub(super) month: NaiveDate,
    accounts: Vec<(String, String)>,
    id: String,
    /// `엑셀로만 쓸 업체 추가`의 이름 칸. 열려 있을 때만 있다.
    label: Option<String>,
    task: Option<Work>,
    /// 지금 도는 작업이 받기나 엑셀 넣기인지. 실패하면 저장된 자료를 다시 읽는다.
    adding: bool,
    data: Option<Summary>,
    /// 이번에 넣은 엑셀이 대조 기간 밖까지 저장됐으면 그 매입일 범위.
    stored: Option<Span>,
    error: String,
    confirmed: bool,
    full: bool,
    online: bool,
    preview: crate::card_tab::Preview,
    /// 다시 읽기 전의 결과. 다시 읽은 자료가 같으면 되돌린다.
    kept: Option<Kept>,
}

struct Kept {
    data: Summary,
    confirmed: bool,
    result: super::Report,
    selected: Option<usize>,
}

impl Panel {
    /// company는 이미 위하고에서 받은 업체. 연결된 카드매출 업체가 있으면 골라 둔다.
    pub fn new(month: NaiveDate, company: Option<&(String, String)>) -> Self {
        Self::with_database(database(), month, company)
    }

    fn with_database(db: PathBuf, month: NaiveDate, company: Option<&(String, String)>) -> Self {
        let mut p = Self {
            groups: Default::default(),
            db,
            result: None,
            selected: None,
            basis: None,
            asking: None,
            month: month.with_day(1).unwrap(),
            accounts: vec![],
            id: String::new(),
            label: None,
            task: None,
            adding: false,
            data: None,
            stored: None,
            error: String::new(),
            confirmed: false,
            full: false,
            online: false,
            preview: Default::default(),
            kept: None,
        };
        match p.refresh().and_then(|_| p.linked(company)) {
            Ok(Some(id)) => {
                p.id = id;
                p.load(vec![], false);
            }
            Ok(None) => (),
            Err(e) => p.error = format!("{e:#}"),
        }
        p
    }

    fn refresh(&mut self) -> Result<()> {
        self.preview = Default::default();
        self.accounts = Archive::open(&self.db)?.accounts()?;
        Ok(())
    }

    fn linked(&self, company: Option<&(String, String)>) -> Result<Option<String>> {
        let Some((code, name)) = company else { return Ok(None) };
        Archive::open(&self.db)?.linked(code, name)
    }

    /// 고른 카드매출 업체의 이름.
    pub(super) fn account_name(&self) -> Option<&str> {
        let (id, label) = self.accounts.iter().find(|(id, _)| id == &self.id)?;
        // 계정 표시는 `이름 · 회원 ID · 그룹 코드`(cardsales `Account::display`)이거나 `이름 · 엑셀`이다.
        let tail = if id.starts_with("manual:") { 1 } else { 2 };
        Some(label.rsplitn(tail + 1, " · ").nth(tail).unwrap_or(label))
    }

    pub(super) fn owner(&self) -> Option<&str> {
        self.basis.as_ref().and_then(|b| b.owner.as_deref()).or(self.account_name())
    }

    fn stored_note(&self) -> Option<String> {
        let (from, to) = self.stored?;
        Some(format!("넣은 엑셀의 매입일자 {from} ~ {to} 자료를 모두 저장했습니다. 이 표에는 위 기간만 씁니다."))
    }

    /// 결과 위에 보일 매입내역 누락 안내.
    pub(super) fn missing_note(&self) -> Option<String> {
        let data = self.data.as_ref().filter(|d| !d.missing.is_empty() && !(d.manual && self.confirmed))?;
        Some(format!("{} 매입내역이 없습니다. 사이트에서 받거나 엑셀을 더 넣으세요.", day_ranges(&data.missing)))
    }

    /// 엑셀 원장의 업체명과 고른 업체의 이름이 다르면 (원장, 업체). 위하고에서 받은 원장은 업체 연결로 확인한다.
    /// 원장에 업체명이 없으면 견줄 수 없어 None이다.
    pub(super) fn other_account(&self) -> Option<(String, String)> {
        let basis = self.basis.as_ref().filter(|b| b.company.is_none())?;
        let (owner, name) = (basis.owner.as_ref()?, self.account_name()?);
        let plain = |s: &str| {
            let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
            s.replace("주식회사", "").replace("(주)", "").replace('㈜', "")
        };
        (plain(owner) != plain(name)).then(|| (owner.clone(), name.to_string()))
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

    /// 업체나 마감월을 바꾸면 앞서 고른 원장은 맞지 않으므로 함께 버린다.
    fn change(&mut self, id: String, month: NaiveDate) {
        self.invalidate();
        self.online = false;
        self.id = id;
        self.month = month;
        self.basis = None;
        self.asking = None;
        self.groups = Default::default();
        if !self.id.is_empty() {
            self.load(vec![], false);
        }
    }

    pub(super) fn resume(&mut self) {
        if self.busy() {
            return;
        }
        let company = self.basis.as_ref().and_then(|b| b.company.clone());
        let linked = match self.refresh().and_then(|_| self.linked(company.as_ref())) {
            Ok(linked) => linked,
            Err(e) => {
                self.invalidate();
                self.error = format!("{e:#}");
                return;
            }
        };
        if company.is_some() && linked.as_ref() != Some(&self.id) {
            self.stop_comparing();
        }
        if let Some(data) = self.data.take() {
            let kept = self.result.take().map(|result| Kept {
                data,
                confirmed: self.confirmed,
                result,
                selected: self.selected,
            });
            self.load(vec![], false);
            self.kept = kept;
        }
    }

    /// 원장을 골랐으면 비교하고, 아니면 지급예정액만 모은다.
    fn recompute(&mut self) {
        self.selected = None;
        self.result = match (&self.data, &self.basis) {
            (Some(data), _) if data.records.is_empty() => None,
            (None, _) => None,
            (Some(data), None) => Some(
                compare(self.month, None, data, self.confirmed, false, false, &self.groups)
                    .map(|(cards, _)| cards)
                    .map_err(|e| format!("{e:#}")),
            ),
            (Some(_), Some(_)) => Some(self.compare_current().map_err(|e| format!("{e:#}"))),
        };
    }

    fn compare_current(&mut self) -> Result<Vec<Card>> {
        let period = bounds(self.month, chrono::Local::now().date_naive())?;
        let basis = self.basis.as_ref().ok_or_else(|| anyhow::anyhow!("비교할 원장을 고르세요."))?;
        // 거래처 미지정 전표·이월 차액의 합계가 0원이면 잔액에 영향이 없어 판정을 낮추지 않는다.
        let net = basis.unassigned.iter().map(|r| r.transaction.debit - r.transaction.credit).sum::<i64>();
        let ((cards, confirmed), latest) =
            Archive::open(&self.db)?.save_check(&self.id, period, basis.company.as_ref(), |fresh| {
                let confirmed = self.confirmed && self.data.as_ref() == Some(fresh);
                let (cards, details) = compare(
                    self.month,
                    Some(&basis.balances),
                    fresh,
                    confirmed,
                    basis.company.is_none(),
                    net != 0,
                    &self.groups,
                )?;
                // 바뀐 원장의 이전 잔액으로 대조한 결과를 기록에 남기지 않는다.
                basis.source.check()?;
                Ok(((cards, confirmed), details))
            })?;
        self.data = Some(latest);
        self.confirmed = confirmed;
        Ok(cards)
    }

    fn load(&mut self, files: Vec<PathBuf>, auto: bool) {
        self.invalidate();
        self.adding = auto || !files.is_empty();
        let path = self.db.clone();
        let mut id = self.id.clone();
        let month = self.month;
        let full = self.full;
        self.task = Some(std::thread::spawn(move || {
            if auto {
                let account = collect(&path, (!id.is_empty()).then_some(id.as_str()), month, full)?;
                id = account;
            }
            let (summary, stored) = read(&path, &id, month, &files)?;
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
                    self.id = id;
                    self.stored = stored;
                    let kept = self.kept.take().filter(|k| k.data == data);
                    self.data = Some(data);
                    if let Some(kept) = kept {
                        self.confirmed = kept.confirmed;
                        self.result = Some(kept.result);
                        self.selected = kept.selected;
                    } else {
                        self.recompute();
                    }
                }
                Err(e) => {
                    if self.adding && !self.id.is_empty() {
                        self.load(vec![], false);
                    }
                    self.error = format!("{e:#}");
                }
            }
        }
    }

    pub fn inputs(&mut self, ui: &mut Ui) {
        self.settle();
        if self.busy() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("매입내역을 확인하고 있습니다.");
            });
        }
        ui.add_enabled_ui(!self.busy(), |ui| {
            self.choices(ui);
            self.receive_ui(ui);
            let period = bounds(self.month, chrono::Local::now().date_naive());
            let help = period.map_or_else(
                |e| format!("{e:#}"),
                |(start, end)| format!("카드매출 사이트의 매입내역 상세 엑셀 · 매입일자 {start} ~ {end}"),
            );
            super::drop_zone(ui, "엑셀로 넣으려면 여기에 끌어다 놓으세요", &[("매입내역", &help, None)]);
        });
        if !self.error.is_empty() {
            ui.colored_label(style::ERROR, &self.error);
        }
        if let Some(note) = self.stored_note() {
            ui.label(note);
        }
        ui.add_enabled_ui(!self.busy(), |ui| self.data_ui(ui));
    }

    fn choices(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let (mut id, mut month) = (self.id.clone(), self.month);
            let text = self
                .accounts
                .iter()
                .find(|(id, _)| id == &self.id)
                .map_or("카드매출에 로그인한 업체", |(_, s)| s.as_str());
            egui::ComboBox::from_id_salt("payout-account").width(235.).selected_text(text).show_ui(ui, |ui| {
                ui.selectable_value(&mut id, String::new(), "카드매출에 로그인한 업체");
                for (account, label) in &self.accounts {
                    ui.selectable_value(&mut id, account.clone(), label);
                }
                ui.separator();
                if ui.selectable_label(false, "엑셀로만 쓸 업체 추가").clicked() {
                    self.label = Some(String::new());
                }
            });
            super::month_boxes(ui, "payout", &mut month);
            if (&id, month) != (&self.id, self.month) {
                self.change(id, month);
            }
            if !self.id.starts_with("manual:")
                && !self.online
                && ui.add(widgets::main_button("사이트에서 받기")).clicked()
            {
                self.online = true;
            }
        });
        let Some(mut label) = self.label.take() else { return };
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut label).desired_width(200.).hint_text("업체명"));
            if ui.add_enabled(!label.trim().is_empty(), egui::Button::new("추가")).clicked() {
                close = self.add_manual(label.trim());
            }
            close |= ui.button("취소").clicked();
            ui.small("카드매출 사이트에 접속하지 않고 엑셀만 넣을 때 씁니다.");
        });
        self.label = (!close).then_some(label);
    }

    fn add_manual(&mut self, name: &str) -> bool {
        let id = format!("manual:{name}");
        let added = Archive::open(&self.db)
            .and_then(|db| db.register(&id, &format!("{name} · 엑셀")))
            .and_then(|_| self.refresh());
        match added {
            Ok(()) => self.change(id, self.month),
            Err(e) => self.error = format!("{e:#}"),
        }
        self.error.is_empty()
    }

    fn receive_ui(&mut self, ui: &mut Ui) {
        if !self.online || self.busy() {
            return;
        }
        let from = Month { year: self.month.year(), month: self.month.month() };
        let ready = self.preview.show(ui, &self.db, &self.id, from, from.next(), self.full);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    ready && bounds(self.month, chrono::Local::now().date_naive()).is_ok(),
                    widgets::main_button("받기 시작"),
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
            if ui.button("취소").clicked() {
                self.online = false;
            }
            ui.checkbox(&mut self.full, "저장된 날도 전부 다시 받기");
        });
    }

    fn data_ui(&mut self, ui: &mut Ui) {
        let Some(data) = &self.data else { return };
        if data.last.is_empty() {
            ui.label("이 기간에 저장된 자료가 없습니다. 사이트에서 받거나 엑셀을 넣으세요.");
            return;
        }
        ui.small(format!("마지막 수집 {}  ·  {}건  ·  변경 기록 {}건", data.last, data.records.len(), data.changed));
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
        if !data.missing.is_empty() {
            ui.collapsing(
                format!("자료가 없거나 조회가 확인되지 않은 날짜 · {}일", data.missing.len()),
                |ui| {
                    ui.label(data.missing.iter().map(|d| d.format("%m/%d").to_string()).collect::<Vec<_>>().join(", "));
                },
            );
        }
        if data.manual
            && ui.checkbox(&mut self.confirmed, "거래가 없는 날을 포함해 엑셀 조회 기간 전체를 확인했습니다").changed()
        {
            self.recompute();
        }
        if let Some((day, run)) = acknowledge {
            match Archive::open(&self.db).and_then(|db| db.acknowledge(&self.id, day, run)) {
                Ok(()) => self.load(vec![], false),
                Err(e) => self.error = format!("{e:#}"),
            }
        }
    }

    /// 고른 업체에 매입내역을 넣는다. partner가 있으면 넣은 뒤 그 거래처원장과 비교한다.
    pub(super) fn upload(&mut self, files: Vec<PathBuf>, partner: Option<PathBuf>) -> Result<()> {
        ensure!(
            !self.id.is_empty(),
            "어느 업체의 엑셀인지 먼저 고르세요. 목록에 없으면 ‘엑셀로만 쓸 업체 추가’를 고르세요."
        );
        let has_data = self.data.as_ref().is_some_and(|d| !d.records.is_empty());
        ensure!(!files.is_empty() || has_data, "거래처원장은 비교할 때만 씁니다. 매입내역을 먼저 넣으세요.");
        let basis = partner.map(|path| self.partner_basis(path)).transpose()?;
        if let Some(basis) = basis {
            self.use_basis(basis);
        }
        if files.is_empty() {
            self.recompute();
        } else {
            self.online = false;
            self.load(files, false);
        }
        Ok(())
    }

    fn partner_basis(&self, path: PathBuf) -> Result<Basis> {
        let rows = receivables::partner_ledger(&path, self.month)?;
        Ok(Basis {
            label: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            balances: rows.balances,
            company: None,
            owner: rows.company,
            groups: Default::default(),
            source: rows.source,
            unassigned: Default::default(),
            path: Some(path),
        })
    }

    fn use_basis(&mut self, basis: Basis) {
        self.asking = None;
        self.error.clear();
        self.groups = basis.groups.clone();
        self.basis = Some(basis);
    }

    fn stop_comparing(&mut self) {
        self.basis = None;
        self.asking = None;
        self.groups = Default::default();
        self.recompute();
    }

    /// 원장과 비교한다. 위하고 원장인데 업체 연결이 없으면 같은 업체인지 먼저 묻는다.
    pub(super) fn compare_with(&mut self, basis: Basis) {
        match self.linked(basis.company.as_ref()) {
            Ok(linked) if basis.company.is_some() && linked.as_ref() != Some(&self.id) => self.asking = Some(basis),
            Ok(_) => {
                self.use_basis(basis);
                self.recompute();
            }
            Err(e) => self.error = format!("{e:#}"),
        }
    }

    fn link_asked(&mut self) {
        let Some(basis) = self.asking.take() else { return };
        let Some((code, name)) = &basis.company else { return };
        match Archive::open(&self.db).and_then(|db| db.link(code, name, &self.id)) {
            Ok(()) => self.compare_with(basis),
            Err(e) => self.error = format!("{e:#}"),
        }
    }

    /// 표 아래의 원장 비교. offers는 다른 두 방법에서 이미 대조한 (원장 이름, 마감월)이고, 누른 것의 순서를 돌려준다.
    pub(super) fn compare_ui(&mut self, ui: &mut Ui, offers: &[(String, NaiveDate)]) -> Option<usize> {
        if self.busy() || self.data.as_ref().is_none_or(|d| d.records.is_empty()) {
            return None;
        }
        let mut picked = None;
        ui.add_space(12.);
        widgets::section(ui, "원장 잔액과 비교 (선택)", |ui| {
            if let Some(basis) = &self.basis {
                let mut stop = false;
                ui.horizontal_wrapped(|ui| {
                    ui.label(&basis.label);
                    stop = ui.button("비교 끄기").clicked();
                });
                if let Some((owner, account)) = self.other_account() {
                    ui.colored_label(
                        style::ERROR,
                        format!("원장은 {owner}, 매입내역은 {account}입니다. 같은 업체인지 확인하세요."),
                    );
                }
                if stop {
                    self.stop_comparing();
                }
                return;
            }
            if let Some((_, name)) = self.asking.as_ref().and_then(|b| b.company.as_ref()) {
                let account = self.account_name().unwrap_or_default();
                ui.label(RichText::new(format!("위하고의 {name}, 카드매출의 {account} · 같은 업체인가요?")).strong());
                let (mut yes, mut no) = (false, false);
                ui.horizontal_wrapped(|ui| {
                    yes = ui.add(widgets::main_button("같은 업체입니다")).clicked();
                    no = ui.button("취소").clicked();
                    ui.small("한 번 답하면 다음부터 묻지 않습니다.");
                });
                if yes {
                    self.link_asked();
                } else if no {
                    self.asking = None;
                }
                return;
            }
            ui.horizontal_wrapped(|ui| {
                for (i, (label, month)) in offers.iter().enumerate() {
                    if (month.year(), month.month()) != (self.month.year(), self.month.month()) {
                        ui.small(format!("{label}은 {} 기준이라 비교할 수 없습니다.", month.format("%Y년 %m월")));
                    } else if ui.button(format!("{label}과 비교")).clicked() {
                        picked = Some(i);
                    }
                }
            });
            ui.small("거래처원장 엑셀을 끌어다 놓아도 비교합니다.");
        });
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger(label: &str, balances: Balances, company: Option<(String, String)>) -> Basis {
        Basis {
            label: label.into(),
            balances,
            owner: company.as_ref().map(|(_, name)| name.clone()),
            company,
            groups: Default::default(),
            source: Default::default(),
            unassigned: Default::default(),
            path: None,
        }
    }

    fn wait(panel: &mut Panel) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while panel.busy() {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(5));
            panel.settle();
        }
    }

    #[test]
    fn stored_details_compare_with_carryover_and_warn_on_partial_upload() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("payout.sqlite3");
        let db = Archive::open(&path)?;
        db.register("A", "테스트")?;
        drop(db);
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cardsales/tests/fixtures/synthetic-dates.xls");
        let month = "2026-01-01".parse()?;
        let summary = read(&path, "A", month, &[file])?.0;
        let rows = summary
            .records
            .iter()
            .filter(|r| r.trade_date.starts_with("2026-01"))
            .map(|r| (r.card_company.clone(), 0))
            .collect::<std::collections::BTreeMap<_, _>>()
            .into_iter()
            .collect::<Vec<_>>();
        let (cards, _) = compare(month, Some(&rows), &summary, false, true, false, &Default::default())?;
        assert!(cards.iter().all(|c| !c.issues.is_empty()));
        let (excluded, stored) = compare(month, Some(&rows), &summary, true, false, true, &Default::default())?;
        assert!(stored.contains("거래처 미지정"));
        assert!(excluded.iter().all(|c| c.status != receivables::Status::Matched));
        assert_eq!(read(&path, "A", month, &[])?.0.records, summary.records);
        let mut panel = Panel::with_database(path, month, None);
        panel.id = "A".into();
        panel.basis = Some(ledger("엑셀 원장", rows, None));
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
        panel.basis.as_mut().unwrap().source = receivables::partner_ledger(&ledger, month)?.source;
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
        let mut panel = Panel::with_database(path, "2026-11-01".parse()?, None);
        panel.basis = Some(ledger("원장", vec![], None));
        panel.basis.as_mut().unwrap().owner = Some("주식회사가상상사".into());
        for (id, other) in [("", None), ("a", None), ("manual:c", None), ("b", Some("가상물산"))] {
            panel.id = id.into();
            assert_eq!(panel.other_account().map(|(_, name)| name).as_deref(), other, "{id}");
        }
        panel.basis = Some(ledger("원장", vec![], Some(("0001".into(), "가상상사".into()))));
        assert!(panel.other_account().is_none(), "위하고에서 받은 원장은 업체 연결로 확인한다");
        panel.basis = Some(ledger("원장", vec![], None));
        assert!(panel.other_account().is_none());
        Ok(())
    }

    #[test]
    fn purchases_alone_make_a_table_and_a_ledger_is_an_optional_comparison() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("cards.sqlite3");
        Archive::open(&path)?.register("acct", "카드계정 · user1 · G1")?;
        let file = folder.path().join("매입.xlsx");
        let mut book = rust_xlsxwriter::Workbook::new();
        let sheet = book.add_worksheet();
        let headers = [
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
        ];
        sheet.write_row(0, 0, headers)?;
        for (i, (card, pay)) in [("비씨카드", "700"), ("국민카드", "500")].into_iter().enumerate() {
            let row = ["2026-01-30", "2026-01-31", "11", card, "1111", "신용", pay, "0", pay, "2026-02-03"];
            sheet.write_row(i as u32 + 1, 0, row)?;
        }
        book.save(&file)?;
        let month = "2026-01-01".parse()?;
        let company = ("0001".to_owned(), "업체".to_owned());
        let mut panel = Panel::with_database(path.clone(), month, Some(&company));
        assert!(!panel.busy() && panel.upload(vec![file.clone()], None).is_err(), "업체를 고르지 않으면 받지 않는다");
        panel.change("acct".into(), month);
        wait(&mut panel);
        assert!(panel.result.is_none() && panel.upload(vec![], Some(file.clone())).is_err());
        panel.upload(vec![file], None)?;
        wait(&mut panel);
        let plain = |panel: &Panel| -> Vec<(String, Option<i64>, i64)> {
            let cards = panel.result.as_ref().unwrap().as_ref().unwrap();
            let sum = |c: &Card| c.scheduled.as_ref().unwrap().values().sum();
            cards.iter().map(|c| (c.name.clone(), c.balance, sum(c))).collect()
        };
        let alone = plain(&panel);
        assert!(!alone.is_empty() && alone.iter().all(|(_, balance, _)| balance.is_none()));
        egui::__run_test_ui(|ui| {
            panel.inputs(ui);
            panel.compare_ui(ui, &[("엑셀로 넣은 원장".into(), month)]);
        });

        // 위하고 원장은 같은 업체인지 한 번 물은 뒤에만 비교한다.
        let balances = alone.iter().map(|(name, _, sum)| (name.clone(), *sum)).collect::<Vec<_>>();
        panel.compare_with(ledger("위하고", balances.clone(), Some(company.clone())));
        assert!(panel.asking.is_some() && panel.basis.is_none());
        assert_eq!(plain(&panel), alone, "묻는 동안 표는 그대로다");
        egui::__run_test_ui(|ui| assert!(panel.compare_ui(ui, &[]).is_none()));
        panel.link_asked();
        assert!(panel.asking.is_none() && panel.basis.is_some());
        assert!(plain(&panel).iter().all(|(_, balance, sum)| *balance == Some(*sum)));
        panel.stop_comparing();
        assert_eq!(plain(&panel), alone);
        panel.compare_with(ledger("위하고", balances, Some(company.clone())));
        assert!(panel.asking.is_none() && panel.basis.is_some(), "연결한 뒤로는 묻지 않는다");

        // 다시 읽은 자료가 같으면 결과가 돌아오고, 다르면 다시 셈한다.
        panel.selected = Some(0);
        panel.resume();
        assert!(panel.busy() && panel.result.is_none());
        wait(&mut panel);
        assert_eq!(panel.selected, Some(0));
        panel.data.as_mut().unwrap().records.pop();
        panel.resume();
        wait(&mut panel);
        assert!(panel.selected.is_none() && panel.data.as_ref().unwrap().records.len() == 2);

        // 연결이 바뀌었으면 비교만 끄고 표는 남긴다.
        Archive::open(&path)?.link("0001", "새 업체", "acct")?;
        panel.resume();
        wait(&mut panel);
        assert!(panel.basis.is_none());
        assert_eq!(plain(&panel), alone);

        // 넣지 못한 엑셀은 까닭을 알리고 저장된 자료를 다시 보인다.
        let broken = folder.path().join("깨진.xls");
        std::fs::write(&broken, "엑셀 아님")?;
        panel.upload(vec![broken], None)?;
        wait(&mut panel);
        assert!(!panel.error.is_empty());
        assert_eq!(plain(&panel), alone);

        panel.compare_with(ledger("엑셀", vec![("비씨카드".into(), 1)], None));
        panel.change("acct".into(), "2025-10-01".parse()?);
        wait(&mut panel);
        assert!(panel.basis.is_none() && panel.result.is_none(), "달을 바꾸면 원장도 버린다");

        let company = ("0001".to_owned(), "새 업체".to_owned());
        assert_eq!(Panel::with_database(path.clone(), month, Some(&company)).id, "acct");
        let other = ("0002".to_owned(), "다른 업체".to_owned());
        assert!(Panel::with_database(path, month, Some(&other)).id.is_empty());
        Ok(())
    }

    #[test]
    fn a_dropped_partner_ledger_is_compared_with_the_purchases_dropped_together() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("cards.sqlite3");
        let mut panel = Panel::with_database(path, "2026-01-01".parse()?, None);
        assert!(panel.add_manual("가상상사"));
        wait(&mut panel);
        let partner = folder.path().join("원장.xlsx");
        let mut book = rust_xlsxwriter::Workbook::new();
        let sheet = book.add_worksheet();
        sheet.write_row(0, 0, ["거래처", "전기(월)이월", "차변", "대변", "잔액"])?;
        sheet.write_string(1, 0, "비씨카드")?;
        sheet.write_row(1, 1, [0, 100, 0, 100])?;
        book.save(&partner)?;
        let bought = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cardsales/tests/fixtures/synthetic-dates.xls");
        panel.upload(vec![bought], Some(partner))?;
        wait(&mut panel);
        assert_eq!(panel.basis.as_ref().unwrap().label, "원장.xlsx");
        let cards = panel.result.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(cards.iter().find(|c| c.name == "비씨카드").unwrap().balance, Some(100));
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
            Ok(compare(month, Some(&balances), data, false, false, false, &Default::default())?.0.remove(0))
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
            let data = read(&db, "manual:a", month, &[file])?.0;
            let balances = receivables::partner_ledger(&partners, month)?.balances;
            let stored = compare(month, Some(&balances), &data, true, false, false, &Default::default())?.0.remove(0);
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
        let mut panel = Panel::with_database(path.clone(), month, None);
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
