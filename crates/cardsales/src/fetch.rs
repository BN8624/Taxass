// 브라우저(에고라이트 또는 크롬·엣지)에 로그인돼 있는 계정의 매입내역을 기간별로 받아 양식 xlsx로 저장하는 받기 흐름 (진행 상황은 log 콜백으로 알림)
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::browser::{Browser, BrowserKind, FetchRequest, FetchResult};
use crate::credentials::Company;
use crate::period::{DaySummary, MAX_ROWS_PER_REQUEST, Month, MonthRange, chunk_days, month_ranges};
use crate::sheet;
use crate::site::{self, MerchantGroup};

/// 받기에 필요한 값.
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
    pub id: Option<String>,
    /// 가맹점그룹 이름 (사이트가 알려 주는 이름).
    pub group: String,
    /// 상호 목록에 같은 아이디가 있으면 그 상호 이름.
    pub company: Option<String>,
}

impl Account {
    /// 화면과 파일 이름에 쓸 이름: 등록된 상호 이름, 없으면 가맹점그룹 이름.
    pub fn label(&self) -> &str {
        self.company.as_deref().unwrap_or(&self.group)
    }
}

/// 받기 결과.
#[derive(Debug, Clone)]
pub struct FetchOutput {
    pub account: Account,
    pub path: PathBuf,
    pub rows: usize,
}

/// 아이디에 맞는 상호 이름 (대소문자 무시).
fn company_for<'a>(companies: &'a [Company], id: Option<&str>) -> Option<&'a Company> {
    let id = id?;
    companies.iter().find(|c| c.id.eq_ignore_ascii_case(id))
}

/// 브라우저에 지금 로그인된 계정을 확인한다.
pub async fn check_login(kind: BrowserKind, site_url: &str, companies: &[Company]) -> Result<Account> {
    let probe = Browser::new(kind, site_url).run(&[], true).await?;
    let group = pick_group(&probe.groups)?;
    let company = company_for(companies, probe.member_id.as_deref()).map(|c| c.name.clone());
    Ok(Account { id: probe.member_id, group: group.name.clone(), company })
}

/// 이번 받기 동안 받은 파일을 두는 임시 폴더 (끝나면 지움).
struct WorkDir(PathBuf);

impl WorkDir {
    fn new() -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("card_sales_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub async fn fetch(job: &FetchJob, log: &(dyn Fn(String) + Sync)) -> Result<FetchOutput> {
    let yesterday = chrono::Local::now().date_naive().pred_opt().context("날짜 계산 실패")?;
    let ranges = month_ranges(job.from, job.to, yesterday)?;
    std::fs::create_dir_all(&job.out).with_context(|| format!("{} 폴더를 만들 수 없습니다", job.out.display()))?;

    let browser = Browser::new(job.browser, &job.site_url);
    let work = WorkDir::new()?;

    // 1) 브라우저에 로그인돼 있는 계정 확인 (로그인은 사용자가 미리 해 둔다)
    log(format!("{}에 로그인된 계정을 확인합니다...", job.browser.label()));
    let probe = browser.run(&[], false).await?;
    let group = pick_group(&probe.groups)?.clone();
    let company = company_for(&job.companies, probe.member_id.as_deref()).map(|c| c.name.clone());
    let account = Account { id: probe.member_id, group: group.name.clone(), company };
    log(format!("로그인 계정: {} / 가맹점그룹: {}", account.id.as_deref().unwrap_or("?"), group.name));

    // 2) 달마다 [조회]
    let term_reqs: Vec<FetchRequest> = ranges
        .iter()
        .enumerate()
        .map(|(i, r)| {
            FetchRequest::new(site::term_url(&group.code, r.start, r.end), &work.file(&format!("term_{i}.html")))
        })
        .collect();
    let term_results = browser.run(&term_reqs, false).await?.results;
    let mut month_days: Vec<(MonthRange, Vec<DaySummary>)> = Vec::new();
    for ((r, req), res) in ranges.iter().zip(&term_reqs).zip(&term_results) {
        ensure_ok(res, &format!("{} 조회", r.month.label()))?;
        let html = std::fs::read_to_string(&req.save_as).context("조회 결과 파일을 읽을 수 없습니다")?;
        let days = site::parse_term_page(&html, &r.start.format("%Y-%m-%d").to_string())?;
        month_days.push((*r, days));
    }

    // 3) 달마다 매입일 전체 선택 → [상세조회] → [엑셀]
    let mut excel_reqs = Vec::new();
    let mut excel_month = Vec::new(); // 각 엑셀 요청이 몇 번째 달 것인지
    for (mi, (_, days)) in month_days.iter().enumerate() {
        for chunk in chunk_days(days, MAX_ROWS_PER_REQUEST)? {
            let path = work.file(&format!("detail_{}.xls", excel_reqs.len()));
            excel_reqs.push(FetchRequest::new(site::detail_excel_url(&group.code, &chunk), &path));
            excel_month.push(mi);
        }
    }
    let excel_results = browser.run(&excel_reqs, true).await?.results;

    // 4) 읽어서 한 파일로 합치기
    let mut per_month: Vec<Vec<sheet::Record>> = vec![Vec::new(); month_days.len()];
    for ((req, res), &mi) in excel_reqs.iter().zip(&excel_results).zip(&excel_month) {
        ensure_ok(res, &format!("{} 엑셀", month_days[mi].0.month.label()))?;
        let bytes = std::fs::read(&req.save_as).context("엑셀 파일을 읽을 수 없습니다")?;
        site::check_xls(&bytes)?;
        per_month[mi].extend(sheet::parse_site_xls(&bytes)?);
    }
    let mut all = Vec::new();
    for ((r, days), records) in month_days.iter().zip(per_month) {
        let expected: u64 = days.iter().map(|d| d.count).sum();
        if records.len() as u64 != expected {
            bail!("{}: 조회 건수 {expected}건과 엑셀 건수 {}건이 다릅니다", r.month.label(), records.len());
        }
        if records.is_empty() {
            log(format!("{}: 매입내역 없음", r.month.label()));
        } else {
            log(format!("{}: {}건", r.month.label(), records.len()));
        }
        all.extend(records);
    }

    let path = output_path(&job.out, account.label(), &ranges);
    sheet::write_xlsx(&path, &all)?;
    Ok(FetchOutput { account, path, rows: all.len() })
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

fn output_path(dir: &Path, label: &str, ranges: &[MonthRange]) -> PathBuf {
    let first = ranges.first().map(|r| r.month.label()).unwrap_or_default();
    let last = ranges.last().map(|r| r.month.label()).unwrap_or_default();
    let period = if first == last { first } else { format!("{first}_{last}") };
    dir.join(format!("카드매입내역_{}_{period}.xlsx", safe_file_part(label)))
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
    fn output_name_includes_company_and_period() {
        let m = |y, mo| Month { year: y, month: mo };
        let rs = month_ranges(m(2026, 1), m(2026, 3), chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap()).unwrap();
        assert_eq!(
            output_path(Path::new("out"), "행복상회", &rs),
            Path::new("out").join("카드매입내역_행복상회_2026-01_2026-03.xlsx")
        );
        assert_eq!(
            output_path(Path::new("out"), "A/B:C", &rs[..1]),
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
        let a = Account { id: Some("x".into()), group: "그룹".into(), company: None };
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
