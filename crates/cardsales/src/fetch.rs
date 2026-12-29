// 브라우저(에고라이트 또는 크롬·엣지)에 로그인돼 있는 계정의 매입내역을 기간별로 받아 양식 xlsx로 저장하는 받기 흐름 (진행 상황은 log 콜백으로 알림)
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail};

use crate::archive::{Archive, Summary};
use crate::browser::{Browser, BrowserKind, FetchRequest, FetchResult, REQUEST_GAP};
use crate::credentials::Company;
use crate::deposit::{self, Deposit};
use crate::period::{DaySummary, MAX_ROWS_PER_REQUEST, Month, MonthRange, chunk_days, month_ranges};
use crate::sheet;
use crate::site::{self, MerchantGroup};

#[derive(Clone)]
pub struct FetchJob {
    pub from: Month,
    pub to: Month,
    pub out: PathBuf,
    pub site_url: String,
    pub browser: BrowserKind,
    /// 등록된 상호 목록. 로그인된 아이디의 상호 이름을 찾아 파일 이름에 쓴다.
    pub companies: Vec<Company>,
}

/// 브라우저에 로그인돼 있는 계정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub group_code: String,
    pub id: Option<String>,
    /// 가맹점그룹 이름 (사이트가 알려 주는 이름).
    pub group: String,
    /// 상호 목록에 같은 아이디가 있으면 그 상호 이름.
    pub company: Option<String>,
}

impl Account {
    pub fn storage_key(&self) -> Result<String> {
        let id =
            self.id.as_deref().filter(|id| !id.trim().is_empty()).context("카드매출 회원 ID를 확인할 수 없습니다.")?;
        Ok(serde_json::to_string(&(id, &self.group_code))?)
    }
    pub fn display(&self) -> String {
        format!("{} · {} · {}", self.label(), self.id.as_deref().unwrap_or("?"), self.group_code)
    }

    /// 화면과 파일 이름에 쓸 이름: 등록된 상호 이름, 없으면 가맹점그룹 이름.
    pub fn label(&self) -> &str {
        self.company.as_deref().unwrap_or(&self.group)
    }
}

#[derive(Debug, Clone)]
pub struct FetchOutput {
    pub account: Account,
    pub path: PathBuf,
    pub rows: usize,
    /// 재수집 때 사라진 거래가 남은 날짜가 있으면 화면에 보일 안내
    pub attention: Option<String>,
}

/// 아이디에 맞는 상호 이름 (대소문자 무시).
fn company_for<'a>(companies: &'a [Company], id: Option<&str>) -> Option<&'a Company> {
    let id = id?;
    companies.iter().find(|c| c.id.eq_ignore_ascii_case(id))
}

pub fn export_saved(job: &FetchJob, database: &Path, id: &str, log: &dyn Fn(String)) -> Result<FetchOutput> {
    let ranges = month_ranges(job.from, job.to, yesterday()?)?;
    let db = Archive::open(database)?;
    let (_, label) = db.accounts()?.into_iter().find(|(key, _)| key == id).context("저장 업체를 선택하세요.")?;
    let saved = db.summary(id, ranges[0].start, ranges.last().unwrap().end)?;
    if saved.records.is_empty() && !saved.missing.is_empty() {
        bail!("선택 기간에 내보낼 저장 자료가 없습니다.");
    }
    let mut note = None;
    let suffix = if saved.manual || !saved.missing.is_empty() || !saved.unresolved.is_empty() {
        let text = format!(
            "확인 필요 · 미확인 날짜 {}일 · 변경 미확인 {}일 · 직접 올린 엑셀은 조회 범위를 확인하세요.",
            saved.missing.len(),
            saved.unresolved.len()
        );
        log(text.clone());
        note = Some(text);
        "저장분_확인필요"
    } else {
        "저장분"
    };
    let account = Account { group: format!("{label}_{suffix}"), group_code: String::new(), id: None, company: None };
    let mut out = export(job, account, &saved.records, &ranges, &[], log)?;
    out.attention = lost_note(&lost_days(&saved)).or(note);
    Ok(out)
}

fn lost_days(saved: &Summary) -> Vec<chrono::NaiveDate> {
    saved.unresolved.iter().map(|(day, _)| *day).collect()
}

fn lost_note(days: &[chrono::NaiveDate]) -> Option<String> {
    let mut list = days.iter().take(5).map(|d| d.format("%-m/%-d").to_string()).collect::<Vec<_>>().join(", ");
    if days.len() > 5 {
        list += " 등";
    }
    (!days.is_empty()).then(|| {
        format!(
            "확인 필요 · 전에 받은 거래가 사라진 날짜가 {}일 있습니다({list}). 이전 자료와 비교한 뒤 카드미수금의 지급예정일 대조에서 확인 완료를 누르세요.",
            days.len()
        )
    })
}

pub struct SyncOptions<'a> {
    pub database: &'a Path,
    pub expected: Option<&'a str>,
    pub full: bool,
    /// 확인한 로그인 계정의 저장 키. 중간에 실패해도 받은 데까지 내보낼 수 있게 알린다.
    pub seen: &'a OnceLock<String>,
}

/// from부터 빠진 날 없이 이어서 저장된 마지막 달(to까지만 본다). 첫 달부터 빠졌으면 None.
pub fn received_through(database: &Path, id: &str, from: Month, to: Month) -> Result<Option<Month>> {
    saved_through(&Archive::open(database)?, id, &month_ranges(from, to, yesterday()?)?)
}

fn saved_through(db: &Archive, id: &str, ranges: &[MonthRange]) -> Result<Option<Month>> {
    let mut last = None;
    for range in ranges {
        if !db.summary(id, range.start, range.end)?.missing.is_empty() {
            break;
        }
        last = Some(range.month);
    }
    Ok(last)
}

pub async fn fetch(job: &FetchJob, options: SyncOptions<'_>, log: &(dyn Fn(String) + Sync)) -> Result<FetchOutput> {
    let (account, saved, ranges) =
        collect(Browser::new(job.browser, &job.site_url), job, options, log, yesterday()?).await?;
    export(job, account, &saved.records, &ranges, &lost_days(&saved), log)
}

pub async fn collect_only(job: &FetchJob, options: SyncOptions<'_>, log: &(dyn Fn(String) + Sync)) -> Result<Account> {
    Ok(collect(Browser::new(job.browser, &job.site_url), job, options, log, yesterday()?).await?.0)
}

fn yesterday() -> Result<chrono::NaiveDate> {
    chrono::Local::now().date_naive().pred_opt().context("날짜 계산 실패")
}

#[cfg(test)]
pub(crate) async fn fetch_using(
    browser: Browser,
    job: &FetchJob,
    log: &(dyn Fn(String) + Sync),
    yesterday: chrono::NaiveDate,
) -> Result<FetchOutput> {
    let path = job.out.join("test.sqlite3");
    let options = SyncOptions { database: &path, expected: None, full: false, seen: &OnceLock::new() };
    let (account, saved, ranges) = collect(browser, job, options, log, yesterday).await?;
    export(job, account, &saved.records, &ranges, &lost_days(&saved), log)
}

async fn collect(
    mut browser: Browser,
    job: &FetchJob,
    options: SyncOptions<'_>,
    log: &(dyn Fn(String) + Sync),
    yesterday: chrono::NaiveDate,
) -> Result<(Account, Summary, Vec<MonthRange>)> {
    let ranges = month_ranges(job.from, job.to, yesterday)?;
    let work = tempfile::tempdir()?;
    let (account, group) = sign_in(&mut browser, job, options.expected, log).await?;
    let id = account.storage_key()?;
    let mut db = Archive::open(options.database)?;
    db.register(&id, &account.display())?;
    let _ = options.seen.set(id.clone());
    let plan = db.plan(&id, &ranges, options.full)?;
    if !plan.is_empty() {
        log(gap_note());
    }
    let mut held = vec![];
    for (i, range) in plan.iter().enumerate() {
        log(format!("{} ~ {} 매입내역 수집 중", range.start, range.end));
        let rows =
            download(&mut browser, work.path(), &group, *range, i + 1 == plan.len(), log).await.inspect_err(|_| {
                log(format!("{} ~ {} 수집 중단. 저장된 이전 구간은 유지됩니다.", range.start, range.end))
            })?;
        held.push((*range, rows));
        if !db.commit_ranges(&id, &mut held, &plan[i + 1..])? {
            log(format!("{} ~ {} 매입일이 바뀐 거래가 있어 다음 구간과 함께 저장합니다.", range.start, range.end));
        }
    }
    let saved = db.summary(&id, ranges[0].start, ranges.last().unwrap().end)?;
    if !saved.missing.is_empty() || saved.manual {
        bail!("자동 수집이 완료되지 않았습니다.");
    }
    if !saved.unresolved.is_empty() {
        log(format!("기존 거래가 사라진 날짜가 있습니다. 확인 필요 {:?}", lost_days(&saved)));
    }
    Ok((account, saved, ranges))
}

/// 브라우저에 로그인돼 있는 계정을 확인하고 고정한다 (로그인은 사용자가 미리 해 둔다).
async fn sign_in(
    browser: &mut Browser,
    job: &FetchJob,
    expected: Option<&str>,
    log: &(dyn Fn(String) + Sync),
) -> Result<(Account, MerchantGroup)> {
    log(format!("{}에 로그인된 계정을 확인합니다...", job.browser.label()));
    let probe = browser.run(&[], true, false).await?;
    let group = pick_group(&probe.groups)?.clone();
    let company = company_for(&job.companies, probe.member_id.as_deref()).map(|c| c.name.clone());
    let account = Account { group_code: group.code.clone(), id: probe.member_id, group: group.name.clone(), company };
    log(format!("로그인 계정: {} / 가맹점그룹: {}", account.id.as_deref().unwrap_or("?"), group.name));

    let id = account.storage_key()?;
    if expected.is_some_and(|wanted| wanted != id) {
        bail!("로그인된 카드매출 계정과 선택한 업체가 다릅니다.");
    }
    Ok((account, group))
}

fn gap_note() -> String {
    format!("사이트에 부담을 주지 않게 요청 사이에 {}초씩 쉬며 받습니다.", REQUEST_GAP.as_secs())
}

/// 사이트에서 받은 입금내역. 앱에 쌓지 않고, 중간에 멈추면 받은 달까지 내보내는 데만 쓴다.
#[derive(Debug, Clone, PartialEq)]
pub struct Deposits {
    account: Account,
    months: Vec<(MonthRange, Vec<Deposit>)>,
}

impl Deposits {
    /// 받은 첫 달과 마지막 달.
    pub fn period(&self) -> Option<(Month, Month)> {
        Some((self.months.first()?.0.month, self.months.last()?.0.month))
    }

    pub fn export(&self, out: &Path) -> Result<FetchOutput> {
        let ranges: Vec<_> = self.months.iter().map(|(range, _)| *range).collect();
        let mut rows: Vec<_> = self.months.iter().flat_map(|(_, rows)| rows).cloned().collect();
        rows.sort_by_key(|d| d.date);
        std::fs::create_dir_all(out)?;
        let path = deposit::write(&output_path(out, "입금", self.account.label(), &ranges), &rows)?;
        Ok(FetchOutput { account: self.account.clone(), path, rows: rows.len(), attention: None })
    }
}

/// 기간별 입금내역을 달마다 받아 통장 양식으로 저장한다. 멈춰도 다 받은 달은 got에 남는다.
pub async fn fetch_deposits(
    job: &FetchJob,
    expected: Option<&str>,
    got: &Mutex<Option<Deposits>>,
    log: &(dyn Fn(String) + Sync),
) -> Result<FetchOutput> {
    let browser = Browser::new(job.browser, &job.site_url);
    collect_deposits(browser, job, expected, got, log, yesterday()?).await?;
    let got = got.lock().unwrap().clone().context("받은 입금내역이 없습니다")?;
    got.export(&job.out)
}

pub(crate) async fn collect_deposits(
    mut browser: Browser,
    job: &FetchJob,
    expected: Option<&str>,
    got: &Mutex<Option<Deposits>>,
    log: &(dyn Fn(String) + Sync),
    yesterday: chrono::NaiveDate,
) -> Result<()> {
    let ranges = month_ranges(job.from, job.to, yesterday)?;
    let (account, group) = sign_in(&mut browser, job, expected, log).await?;
    let member = account.id.clone().unwrap_or_default();
    *got.lock().unwrap() = Some(Deposits { account, months: vec![] });
    log(gap_note());
    for (i, range) in ranges.iter().enumerate() {
        log(format!("{} ~ {} 입금내역 수집 중", range.start, range.end));
        let work = tempfile::tempdir()?;
        let last = i + 1 == ranges.len();
        let rows = match download_deposits(&mut browser, work.path(), &member, &group, *range, last).await {
            Ok(rows) => rows,
            Err(e) => {
                log(format!("{} ~ {} 수집 중단.", range.start, range.end));
                return Err(e);
            }
        };
        log(format!("{}: 입금 {}건", range.month.label(), rows.len()));
        got.lock().unwrap().as_mut().unwrap().months.push((*range, rows));
    }
    Ok(())
}

async fn download_deposits(
    browser: &mut Browser,
    work: &Path,
    member: &str,
    group: &MerchantGroup,
    range: MonthRange,
    finish: bool,
) -> Result<Vec<Deposit>> {
    let month = range.month.label();
    let mut list =
        FetchRequest::new(site::payment_list_url(&group.code, range.start, range.end), &work.join("list.json"));
    list.headers.insert("AJAX".into(), "true".into());
    let results = browser.run(std::slice::from_ref(&list), false, false).await?.results;
    let [res] = &results[..] else { bail!("{month} 입금내역 목록이 도착하지 않았습니다") };
    ensure_ok(res, &format!("{month} 입금내역 목록"))?;
    let json = std::fs::read_to_string(&list.save_as).context("입금내역 목록 파일을 읽을 수 없습니다")?;
    let days = site::parse_payment_list(&json, range.start, range.end).with_context(|| month.clone())?;
    let excel: Vec<_> = (!days.is_empty())
        .then(|| site::payment_excel_url(member, group, range.start, range.end, &days))
        .map(|url| FetchRequest::new(url, &work.join("detail.xls")))
        .into_iter()
        .collect();
    // 달 자료를 돌려주기 전에 계정이 그대로인지 확인한다. 입금이 없는 달도 확인한다.
    let results = browser.run(&excel, true, finish).await.with_context(|| format!("{month} 입금내역 엑셀"))?.results;
    if results.len() != excel.len() {
        bail!("요청한 상세 엑셀이 도착하지 않았습니다");
    }
    let mut rows = Vec::new();
    for (req, res) in excel.iter().zip(&results) {
        ensure_ok(res, &format!("{month} 입금내역 엑셀"))?;
        let bytes = std::fs::read(&req.save_as).context("엑셀 파일을 읽을 수 없습니다")?;
        if !bytes.starts_with(b"PK") {
            site::check_xls(&bytes)?;
        }
        rows = deposit::parse(&bytes)?;
    }
    reconcile_deposits(&days, &rows).with_context(|| format!("{month}: 입금 상세 대조 실패"))?;
    Ok(rows)
}

/// 화면의 날짜별 매출건수·입금합계와 엑셀 내역이 날마다 같은지 본다.
fn reconcile_deposits(days: &[site::PaymentDay], rows: &[Deposit]) -> Result<()> {
    let mut actual = BTreeMap::<chrono::NaiveDate, (i64, i64)>::new();
    for row in rows {
        let day = actual.entry(row.date).or_default();
        day.0 += row.sales.context("엑셀에 매출건수 열이 없습니다")?;
        day.1 += row.amount;
    }
    let shown: BTreeMap<_, _> = days.iter().map(|d| (d.date, (d.count, d.paid))).collect();
    for date in shown.keys().chain(actual.keys()) {
        let (a, b) = (shown.get(date), actual.get(date));
        if a != b {
            bail!("{date} 화면의 매출건수·입금합계 {a:?}와 엑셀 {b:?}이 다릅니다");
        }
    }
    Ok(())
}

async fn download(
    browser: &mut Browser,
    work: &Path,
    group: &MerchantGroup,
    range: MonthRange,
    finish: bool,
    log: &dyn Fn(String),
) -> Result<Vec<sheet::Record>> {
    let ranges = [range];
    // 일별 요약은 1일 1행이다. 한 요청이 한 페이지를 넘지 않게 기간을 나눈다.
    let windows = term_windows(&ranges);
    let term_reqs: Vec<_> = windows
        .iter()
        .enumerate()
        .map(|(i, (_, from, to))| {
            FetchRequest::new(site::term_url(&group.code, *from, *to), &work.join(format!("term_{i}.html")))
        })
        .collect();
    let term_results = browser.run(&term_reqs, false, false).await?.results;
    if term_results.len() != term_reqs.len() {
        bail!("조회 기간 중 응답하지 않은 구간이 있습니다");
    }
    let mut month_days: Vec<(MonthRange, Vec<DaySummary>)> = ranges.iter().map(|r| (*r, Vec::new())).collect();
    for (((mi, from, to), req), res) in windows.iter().zip(&term_reqs).zip(&term_results) {
        ensure_ok(res, &format!("{from} ~ {to} 조회"))?;
        let html = std::fs::read_to_string(&req.save_as).context("조회 결과 파일을 읽을 수 없습니다")?;
        let days = site::parse_term_page(&html, &from.to_string(), &to.to_string())
            .with_context(|| format!("{from} ~ {to} 일별 조회"))?;
        month_days[*mi].1.extend(days);
    }

    // 3) 달마다 매입일 전체 선택 → [상세조회] → [엑셀]
    let mut excel_reqs = Vec::new();
    let mut excel_month = Vec::new(); // 각 엑셀 요청이 몇 번째 달 것인지
    for (mi, (_, days)) in month_days.iter().enumerate() {
        for chunk in chunk_days(days, MAX_ROWS_PER_REQUEST)? {
            let path = work.join(format!("detail_{}.xls", excel_reqs.len()));
            excel_reqs.push(FetchRequest::new(site::detail_excel_url(&group.code, &chunk), &path));
            excel_month.push(mi);
        }
    }
    // 구간 자료를 돌려주기 전에 계정이 그대로인지 확인한다. 엑셀 요청이 없는 빈 구간도 확인한다.
    let excel_results = browser.run(&excel_reqs, true, finish).await?.results;

    read_reconciled_details(&month_days, &excel_reqs, &excel_results, &excel_month, log)
}

fn read_reconciled_details(
    month_days: &[(MonthRange, Vec<DaySummary>)],
    excel_reqs: &[FetchRequest],
    excel_results: &[FetchResult],
    excel_month: &[usize],
    log: &dyn Fn(String),
) -> Result<Vec<sheet::Record>> {
    if excel_results.len() != excel_reqs.len() {
        bail!("요청한 상세 엑셀 중 일부가 도착하지 않았습니다");
    }

    // 4) 읽어서 한 파일로 합치기
    let mut per_month: Vec<Vec<sheet::Record>> = vec![Vec::new(); month_days.len()];
    for ((req, res), &mi) in excel_reqs.iter().zip(excel_results).zip(excel_month) {
        ensure_ok(res, &format!("{} 엑셀", month_days[mi].0.month.label()))?;
        let bytes = std::fs::read(&req.save_as).context("엑셀 파일을 읽을 수 없습니다")?;
        site::check_xls(&bytes)?;
        per_month[mi].extend(sheet::parse_site_xls(&bytes)?);
    }
    let mut all = Vec::new();
    for ((r, days), records) in month_days.iter().zip(per_month) {
        reconcile_days(days, &records).with_context(|| format!("{}: 매입 상세 대조 실패", r.month.label()))?;
        if records.is_empty() {
            log(format!("{}: 매입내역 없음", r.month.label()));
        } else {
            log(format!("{}: {}건", r.month.label(), records.len()));
        }
        all.extend(records);
    }

    Ok(all)
}

fn export(
    job: &FetchJob,
    account: Account,
    all: &[sheet::Record],
    ranges: &[MonthRange],
    lost: &[chrono::NaiveDate],
    log: &dyn Fn(String),
) -> Result<FetchOutput> {
    std::fs::create_dir_all(&job.out)?;
    // 업로드 양식은 바꾸지 않고 파일 이름과 화면에만 알린다.
    let label = if lost.is_empty() { account.label().to_string() } else { format!("{}_확인필요", account.label()) };
    let path = output_path(&job.out, "매입", &label, ranges);
    let path = sheet::write_xlsx(&path, all)?;
    let held = all.iter().filter(|r| matches!(r.approval_no, sheet::Approval::Held { .. })).count();
    if held != 0 {
        log(format!(
            "승인번호 {held}건은 표시 서식을 확인할 수 없어 비워 두었습니다. '승인번호 확인' 시트를 확인하세요."
        ));
    }
    Ok(FetchOutput { account, path, rows: all.len(), attention: lost_note(lost) })
}

fn term_windows(ranges: &[MonthRange]) -> Vec<(usize, chrono::NaiveDate, chrono::NaiveDate)> {
    let mut windows = Vec::new();
    for (month, range) in ranges.iter().enumerate() {
        let mut from = range.start;
        loop {
            let end =
                from.checked_add_days(chrono::Days::new(site::DAILY_PAGE_SIZE - 1)).unwrap_or(range.end).min(range.end);
            windows.push((month, from, end));
            if end == range.end {
                break;
            }
            from = end.succ_opt().expect("end before range.end");
        }
    }
    windows
}

// 월 합이 우연히 맞는 경우도 있어 일별 매입일·건수·금액을 한꺼번에 맞춘다.
// 전월 거래의 당월 매입, 같은 날의 같은 금액 및 음수 취소는 정상이다.
fn reconcile_days(days: &[DaySummary], records: &[sheet::Record]) -> Result<()> {
    let mut actual = BTreeMap::new();
    for record in records {
        let (n, amount) = actual.entry(record.purchase_date).or_insert((0u64, 0i128));
        *n += 1;
        *amount += record.sales_amount as i128;
    }
    for day in days {
        let date = chrono::NaiveDate::parse_from_str(&day.date, "%Y%m%d")?;
        let (n, amount) = actual.remove(&date).unwrap_or_default();
        if (n, amount) != (day.count, i128::from(day.amount)) {
            bail!("{date}: 요약 {}건 {}원과 상세 {n}건 {amount}원이 다릅니다", day.count, day.amount);
        }
    }
    if let Some((date, _)) = actual.first_key_value() {
        bail!("조회 요약에 없는 매입일 {date}가 상세 엑셀에 있습니다");
    }
    Ok(())
}

fn ensure_ok(res: &FetchResult, what: &str) -> Result<()> {
    if res.status != 200 {
        bail!("{what} 요청 실패 (HTTP {}, {})", res.status, res.content_type);
    }
    Ok(())
}

fn pick_group(groups: &[MerchantGroup]) -> Result<&MerchantGroup> {
    match groups {
        [only] => Ok(only),
        [] => bail!("이 계정에 가맹점그룹이 없습니다"),
        many => {
            let list: Vec<&str> = many.iter().map(|g| g.name.as_str()).collect();
            bail!("가맹점그룹이 여러 개라 아직 처리할 수 없습니다: {}", list.join(", "))
        }
    }
}

fn output_path(dir: &Path, what: &str, label: &str, ranges: &[MonthRange]) -> PathBuf {
    let first = ranges.first().map(|r| r.month.label()).unwrap_or_default();
    let last = ranges.last().map(|r| r.month.label()).unwrap_or_default();
    let period = if first == last { first } else { format!("{first}_{last}") };
    dir.join(format!("카드{what}내역_{}_{period}.xlsx", safe_file_part(label)))
}

/// 파일 이름에 쓸 수 없는 문자를 '_'로 바꾼다.
fn safe_file_part(s: &str) -> String {
    let t: String =
        s.trim().chars().map(|c| if r#"\/:*?"<>|"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    if t.is_empty() { "상호없음".to_string() } else { t }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collection_that_lost_trades_is_marked_in_the_file_name_and_the_note_only() {
        let dir = tempfile::tempdir().unwrap();
        let rows = sheet::parse_upload(include_bytes!("../tests/fixtures/synthetic-dates.xls")).unwrap();
        let month = Month { year: 2026, month: 1 };
        let job = FetchJob {
            from: month,
            to: month,
            out: dir.path().into(),
            site_url: String::new(),
            browser: crate::browser::BrowserKind::Extension,
            companies: vec![],
        };
        let ranges = month_ranges(month, month, "2026-12-01".parse().unwrap()).unwrap();
        let run = |lost: &[chrono::NaiveDate]| {
            let account =
                Account { group: "가상상사".into(), group_code: "1".into(), id: Some("a".into()), company: None };
            export(&job, account, &rows, &ranges, lost, &|_| {}).unwrap()
        };
        let clean = run(&[]);
        let marked = run(&["2026-01-10".parse().unwrap()]);
        let name = |o: &FetchOutput| o.path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(clean.attention.is_none() && !name(&clean).contains("확인필요"));
        assert!(name(&marked).contains("가상상사_확인필요_"));
        assert!(marked.attention.as_ref().unwrap().contains("1일 있습니다(1/10)"));
        assert_eq!(marked.account.label(), "가상상사");
        let read = |o: &FetchOutput| {
            let mut book: calamine::Xlsx<_> = calamine::open_workbook(&o.path).unwrap();
            calamine::Reader::worksheets(&mut book)
        };
        assert_eq!(read(&clean), read(&marked));
    }

    #[test]
    fn saved_only_export_marks_partial_data_and_never_uses_a_browser() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("db.sqlite");
        let mut archive = Archive::open(&db).unwrap();
        archive.register("manual:A", "A").unwrap();
        let file = dir.path().join("input.xls");
        std::fs::write(&file, include_bytes!("../tests/fixtures/synthetic-guides-and-detail.xls")).unwrap();
        let day = sheet::parse_upload(&std::fs::read(&file).unwrap()).unwrap()[0].purchase_date;
        use chrono::Datelike;
        let m = Month { year: day.year(), month: day.month() };
        let job = FetchJob {
            from: m,
            to: m,
            out: dir.path().into(),
            site_url: String::new(),
            browser: BrowserKind::Extension,
            companies: vec![],
        };
        assert!(export_saved(&job, &db, "manual:A", &|_| {}).is_err());
        archive.import("manual:A", &[file], (day, day), None).unwrap();
        let out = export_saved(&job, &db, "manual:A", &|_| {}).unwrap();
        assert_eq!(out.rows, 1);
        assert!(out.path.to_string_lossy().contains("저장분_확인필요"));
        assert!(out.attention.as_ref().unwrap().contains("미확인 날짜"), "이름과 화면이 같이 알린다");
        let first = std::fs::read(&out.path).unwrap();
        assert!(first.starts_with(b"PK"));
        archive.register("manual:B", "A").unwrap();
        let mut rows = archive.summary("manual:A", day, day).unwrap().records;
        rows[0].payout += 25.;
        archive.commit_range("manual:B", MonthRange { month: m, start: day, end: day }, rows).unwrap();
        let second = export_saved(&job, &db, "manual:B", &|_| {}).unwrap();
        assert_ne!(out.path, second.path);
        assert_ne!(first, std::fs::read(&second.path).unwrap());
        assert_eq!(first, std::fs::read(&out.path).unwrap());
    }

    #[test]
    fn invalid_detail_amount_preserves_previous_monthly_export() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out.xlsx");
        let input = dir.path().join("detail.xls");
        let m = Month { year: 2026, month: 1 };
        let range = month_ranges(m, m, m.last_day()).unwrap()[0];
        let days = [(range, vec![DaySummary { date: "20260102".into(), count: 1, amount: 1000 }])];
        let requests = [FetchRequest::new(String::new(), &input)];
        let results = [FetchResult { status: 200, content_type: String::new() }];
        let save = || -> Result<usize> {
            let rows = read_reconciled_details(&days, &requests, &results, &[0], &|_| {})?;
            sheet::write_xlsx(&out, &rows)?;
            Ok(rows.len())
        };
        std::fs::write(&out, b"previous").unwrap();
        std::fs::write(&input, include_bytes!("../tests/fixtures/synthetic-missing-fee.xls")).unwrap();
        let err = save().unwrap_err().to_string();
        assert!(err.contains("수수료합계(B)") && err.contains("5행"), "{err}");
        assert_eq!(std::fs::read(&out).unwrap(), b"previous");
        std::fs::write(&input, include_bytes!("../tests/fixtures/synthetic-guides-and-detail.xls")).unwrap();
        assert_eq!(save().unwrap(), 1);
        assert_eq!(std::fs::read(&out).unwrap(), b"previous");
        assert!(std::fs::read(dir.path().join("out (2).xlsx")).unwrap().starts_with(b"PK"));
    }

    #[test]
    fn month_with_31_purchase_days_has_no_unqueried_or_repeated_date() {
        use chrono::Datelike;
        let m = Month { year: 2026, month: 1 };
        let ranges = month_ranges(m, m, m.last_day()).unwrap();
        let windows = term_windows(&ranges);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows.iter().map(|(_, a, b)| (a.day(), b.day())).collect::<Vec<_>>(), [(1, 20), (21, 31)]);
        assert!(windows.iter().all(|(_, a, b)| (*b - *a).num_days() < site::DAILY_PAGE_SIZE as i64));
    }

    #[test]
    fn monthly_total_does_not_hide_wrong_purchase_days_or_daily_amounts() {
        let d = |s: &str| s.parse().unwrap();
        let rec = |date: &str, amount| sheet::Record {
            purchase_date: d(date),
            sales_amount: amount,
            trade_date: "2025-12-30".into(),
            approval_no: "0001".into(),
            card_company: "C".into(),
            card_no: "0000".into(),
            card_type: "신용".into(),
            fee: 0.,
            payout: amount,
            pay_date: "".into(),
        };
        let days = [
            DaySummary { date: "20260101".into(), count: 3, amount: 10000 },
            DaySummary { date: "20260102".into(), count: 1, amount: 9000 },
        ];
        let mut rows = vec![
            rec("2026-01-01", 10000.),
            rec("2026-01-01", 10000.),
            rec("2026-01-01", -10000.),
            rec("2026-01-02", 9000.),
        ];
        assert!(reconcile_days(&days, &rows).is_ok());
        rows[0].sales_amount = 9000.;
        rows[3].sales_amount = 10000.;
        assert!(reconcile_days(&days, &rows).is_err());
        rows[0].sales_amount = 10000.;
        rows[3] = rec("2026-02-02", 9000.);
        assert!(reconcile_days(&days, &rows).is_err());
    }

    #[test]
    fn output_name_includes_company_and_period() {
        let m = |y, mo| Month { year: y, month: mo };
        let rs = month_ranges(m(2026, 1), m(2026, 3), chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap()).unwrap();
        assert_eq!(
            output_path(Path::new("out"), "매입", "행복상회", &rs),
            Path::new("out").join("카드매입내역_행복상회_2026-01_2026-03.xlsx")
        );
        assert_eq!(
            output_path(Path::new("out"), "매입", "A/B:C", &rs[..1]),
            Path::new("out").join("카드매입내역_A_B_C_2026-01.xlsx")
        );
        assert_eq!(safe_file_part("  "), "상호없음");
    }

    #[test]
    fn label_prefers_registered_company() {
        let cs = vec![Company::new("행복상회", "Happy01").unwrap()];
        assert_eq!(company_for(&cs, Some("happy01")).unwrap().name, "행복상회");
        assert!(company_for(&cs, Some("other")).is_none());
        assert!(company_for(&cs, None).is_none());
        let a = Account { group_code: "1".into(), id: Some("x".into()), group: "그룹".into(), company: None };
        assert_eq!(a.label(), "그룹");
        assert_eq!(Account { company: Some("상회".into()), ..a }.label(), "상회");
    }

    #[test]
    fn picks_single_group_only() {
        let g = |c: &str| MerchantGroup { code: c.into(), name: format!("그룹{c}") };
        assert_eq!(pick_group(&[g("1")]).unwrap().code, "1");
        assert!(pick_group(&[]).is_err());
        assert!(pick_group(&[g("1"), g("2")]).is_err());
    }
}
