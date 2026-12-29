// 급여 화면과 크롬 '위하고 급여 받기' 확장 프로그램을 잇는 통로: 이름 있는 파이프로 받기를 시키고 진행 소식을 받는다
//! 카드매출과 같은 방식이다. 앱이 파이프를 열어 두고, 크롬이 띄운 연결 도우미(Taxass 복사본)가 여기에 붙는다.
//! 위하고의 업체·연도·탭을 먼저 읽고(probe → site), 앱이 마감 월을 제외한 뒤에만 받는다(runScoped).
//! 확장 → 앱: hello, 요청에 대한 답(started / refused), 받는 동안의 status / log, 끝의 done / failed.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{Datelike, NaiveDate};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// 확장 프로그램이 찾는 연결 도우미 이름 (crates/payroll/extension/background.js 의 HOST와 같아야 함).
pub const HOST_NAME: &str = "com.taxass.payroll";
/// crates/payroll/extension/manifest.json 의 key로 정해지는 확장 프로그램 ID.
pub const EXTENSION_ID: &str = "pknlnicbpdkjbbfcnhpigibnmngjbdod";

/// 앱과 연결 도우미가 같이 쓰는 파이프 이름 (Windows 사용자마다 따로, 카드매출 파이프와 다름).
pub fn pipe_name() -> String {
    let user: String =
        std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!(r"\\.\pipe\taxass_payroll_bridge_{user}")
}

/// 연결 도우미가 붙을 파이프. 'Taxass 도우미'는 급여·카드매출 두 부분이 각자 이어지며 인사말에 부분을 적는다.
/// 인사말에 부분이 없으면(예전 확장) 띄운 확장의 ID로 가린다: 예전 카드매출 도우미면 카드매출, 아니면 급여.
pub fn pipe_for(extension_id: &str, first: &[u8]) -> String {
    match cardsales::native_host::hello_part(first).as_deref() {
        Some("card") => cardsales::bridge::pipe_name(),
        Some(_) => pipe_name(),
        None if extension_id == cardsales::native_host::EXTENSION_ID => cardsales::bridge::pipe_name(),
        None => pipe_name(),
    }
}

/// 이 실행 파일을 크롬·엣지의 급여 연결 도우미로 등록한다 (켤 때마다 다시 써서 실행 파일을 옮겨도 맞춘다).
pub fn register() -> anyhow::Result<PathBuf> {
    cardsales::native_host::register_host(
        HOST_NAME,
        "Taxass 급여(위하고) 연결 도우미",
        &[EXTENSION_ID],
        &crate::paths::payroll_host_dir(),
    )
}

#[derive(Clone, Debug, PartialEq)]
pub struct LedgerAccount {
    pub code: String,
    pub name: String,
    /// 거래처별 초기이월 합계(위하고 bsflist_01 tot). 이월이 없는 계정은 0.
    pub amount: i64,
    /// 거래처별 이월 합계가 원장 전기이월과 같은 일반 계정만 고를 수 있다. 아니면 note에 이유가 있다.
    pub selectable: bool,
    pub note: String,
}

#[cfg(test)]
impl LedgerAccount {
    pub fn fit(code: &str, name: &str, amount: i64) -> Self {
        Self { code: code.into(), name: name.into(), amount, selectable: true, note: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LedgerSite {
    pub company: String,
    pub company_code: String,
    pub gisu: u32,
    pub tab_id: i64,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub accounts: Vec<LedgerAccount>,
}

#[cfg(any(windows, test))]
fn ledger_site(v: &Value) -> Option<LedgerSite> {
    let company = v["company"].as_str()?.trim().to_owned();
    let company_code = v["companyCode"].as_str()?.to_owned();
    if company_code.is_empty() || !company_code.bytes().all(|x| x.is_ascii_digit()) {
        return None;
    }
    let tab_id = v["tabId"].as_i64()?;
    let gisu = u32::try_from(v["gisu"].as_u64()?).ok()?;
    let from = NaiveDate::parse_from_str(v["from"].as_str()?, "%Y%m%d").ok()?;
    let to = NaiveDate::parse_from_str(v["to"].as_str()?, "%Y%m%d").ok()?;
    if company.is_empty()
        || gisu == 0
        || tab_id < 0
        || from > to
        || (to - from).num_days() >= 366
        || v["year"] != from.year()
    {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut accounts = Vec::new();
    for row in v["accounts"].as_array()? {
        let code = row["code"].as_str()?;
        let name = row["name"].as_str()?.trim();
        if code.len() != 5 || !code.bytes().all(|n| n.is_ascii_digit()) || !seen.insert(code) || name.is_empty() {
            return None;
        }
        let selectable = row["selectable"].as_bool()?;
        let note = row["note"].as_str()?.trim();
        if selectable == note.is_empty() {
            accounts.push(LedgerAccount {
                code: code.into(),
                name: name.into(),
                amount: row["amount"].as_i64()?,
                selectable,
                note: note.into(),
            });
        } else {
            return None;
        }
    }
    (!accounts.is_empty()).then_some(LedgerSite { company, company_code, gisu, tab_id, from, to, accounts })
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaxBook {
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// 합계잔액시산표와 잔액이 같은지
    pub verified: bool,
    /// 화면에 열린 기수와 그 첫날
    pub gisu: i32,
    pub start: NaiveDate,
    /// 가지급금·미수금 기초잔액의 합
    pub opening: i64,
    pub lines: Vec<payroll::tax::Line>,
}

#[cfg(any(windows, test))]
fn tax_book(v: &Value) -> Option<TaxBook> {
    let day = |v: &Value| NaiveDate::parse_from_str(v.as_str()?, "%Y%m%d").ok();
    let lines = v["lines"].as_array()?.iter().map(|r| {
        Some(payroll::tax::Line {
            account: r[0].as_str()?.into(),
            date: day(&r[1])?,
            memo: r[2].as_str()?.into(),
            debit: r[3].as_i64()?,
            credit: r[4].as_i64()?,
        })
    });
    Some(TaxBook {
        from: day(&v["from"])?,
        to: day(&v["to"])?,
        verified: v["verified"] == true,
        gisu: v["gisu"].as_i64()?.try_into().ok()?,
        start: day(&v["start"])?,
        opening: v["opening"].as_i64()?,
        lines: lines.collect::<Option<_>>()?,
    })
}

/// 위하고에 저장된 신고서. 대조 창에만 보이고 장부에는 넣지 않는다. [PAY-D25]
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub enum Returns {
    Pay(Vec<PayReturn>),
    Vat(Vec<VatReturn>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PayReturn {
    /// (연, 월)
    pub earned: (i32, u32),
    pub paid: (i32, u32),
    pub semiannual: bool,
    /// 0 정기, 1 수정, 2 기한후, 3 기한후 수정
    pub report: u8,
    pub count: u32,
    /// 코드, 인원·총지급액·소득세
    pub rows: Vec<(String, [i64; 3])>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VatReturn {
    /// 0 정기, 그 밖은 수정 차수
    pub count: u32,
    pub late: bool,
    /// 위하고 칸 번호 → 적힌 글자
    pub cells: BTreeMap<String, String>,
}

#[cfg(any(windows, test))]
fn returns(v: &Value) -> Option<Returns> {
    let list = v["returns"].as_array()?;
    let whole = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok());
    if v["kind"] == "vat" {
        let one = |r: &Value| {
            let cells = r["cells"].as_object()?.iter().map(|(k, s)| Some((k.clone(), s.as_str()?.to_string())));
            Some(VatReturn {
                count: whole(&r["count"])?,
                late: r["late"].as_bool()?,
                cells: cells.collect::<Option<_>>()?,
            })
        };
        return list.iter().map(one).collect::<Option<_>>().map(Returns::Vat);
    }
    let month = |v: &Value| {
        let n: u32 = v.as_str().filter(|s| s.len() == 6)?.parse().ok()?;
        (1..=12).contains(&(n % 100)).then_some(((n / 100) as i32, n % 100))
    };
    let one = |r: &Value| {
        let row = |x: &Value| Some((x[0].as_str()?.to_string(), [x[1].as_i64()?, x[2].as_i64()?, x[3].as_i64()?]));
        Some(PayReturn {
            earned: month(&r["earned"])?,
            paid: month(&r["paid"])?,
            semiannual: r["half"].as_bool()?,
            report: whole(&r["report"]).filter(|n| *n <= 3)? as u8,
            count: whole(&r["count"])?,
            rows: r["rows"].as_array()?.iter().map(row).collect::<Option<_>>()?,
        })
    };
    (v["kind"] == "pay").then(|| list.iter().map(one).collect::<Option<_>>().map(Returns::Pay))?
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub enum Event {
    /// 신고서 대조에 쓸 신고서. Done보다 먼저 온다.
    Returns(Returns),
    LedgerAccounts(LedgerSite),
    /// 위하고 메인화면에서 읽은 정보. 파일명 변환 전의 업체명이다.
    Site {
        company: String,
        /// 위하고 업체코드(주소의 `cNum`). 읽지 못하면 빈 글자
        company_code: String,
        year: i32,
        tab_id: i64,
    },
    /// 위하고 탭이 받기를 시작했다.
    Started,
    /// 받기를 시작하지 못했다(위하고 탭 없음, 메인화면이 아님 등).
    Refused(String),
    /// 지금 받는 자료(예: "월별 급여대장 3월").
    Status(String),
    /// 급여 자료 하나의 진행. month 0은 연간 자료, state는 now·got·none·check.
    Progress {
        kind: String,
        month: u32,
        state: String,
    },
    /// 급여 표와 맞춰 볼 원장. Done보다 먼저 온다. [PAY-D22]
    TaxBook(TaxBook),
    /// 진행 기록 한 줄. bad면 손으로 확인할 줄.
    Log {
        text: String,
        bad: bool,
    },
    /// 다 받았다: 받은 파일 전체 경로와 손으로 확인할 자료 이름.
    /// `empty`: 위하고에서 급여가 없는 달로 확인한 월(복사할지 묻는 창이 뜬 달)
    /// results: 자료 키 → 도우미가 알린 상태(got·none·check·failed). 뜻은 받는 쪽이 정하고, 모르는 값은 정상으로 보지 않는다.
    Done {
        files: Vec<PathBuf>,
        todo: Vec<String>,
        empty: Vec<u32>,
        results: BTreeMap<String, String>,
        /// 거래처원장 받기에서 위하고 합계잔액시산표와 맞춰 본 결과 문장. 결과 화면 안내에 붙인다.
        notes: Vec<String>,
        trial: Trial,
        /// 매입매출장을 실제로 물은 첫날과 끝날. 다른 받기에는 없다. [CPC-D02]
        range: Option<(NaiveDate, NaiveDate)>,
    },
    /// 받는 중에 멈췄다(탭이 닫힘 등).
    Failed(String),
}

/// 위하고 합계(원장은 합계잔액시산표, 매입매출장은 월계)와 맞춰 본 결과. 문구로 판단하지 않는다. [EXT-D10]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Trial {
    /// 이 수만큼의 계정(매입매출장은 월계 줄)이 모두 같다.
    Match(usize),
    /// 다른 것이 확인됐고, 까닭이 notes나 기록에 있다.
    Differs,
    /// 대조하지 못했고, 까닭이 notes나 기록에 있다.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    Noted,
    /// 도우미가 알리지 않았거나 모르는 값. 같다고 보지 않는다.
    #[default]
    Unknown,
}

/// 확장 프로그램의 인사말: 브라우저 이름과 확장 버전(버전을 적지 않던 예전 확장은 빈 글자).
#[derive(Debug, PartialEq)]
#[cfg(any(windows, test))]
struct Hello {
    browser: String,
    version: String,
}

/// 확장 프로그램이 보낸 한 줄을 읽는다. hello는 따로 돌려준다.
#[cfg(any(windows, test))]
fn parse(v: &Value) -> Option<Result<Event, Hello>> {
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let list = |k: &str| -> Vec<String> {
        v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
    };
    Some(Ok(match v["type"].as_str()? {
        "hello" => {
            return Some(Err(Hello {
                browser: v["browser"].as_str().unwrap_or("브라우저").to_string(),
                version: text("version"),
            }));
        }
        "site" => {
            let company = text("company");
            match (v["year"].as_i64(), v["tabId"].as_i64()) {
                (Some(year @ 1000..=9999), Some(tab_id @ 0..)) if !company.trim().is_empty() => {
                    Event::Site { company, company_code: text("companyCode"), year: year as i32, tab_id }
                }
                _ => Event::Refused("위하고 업체·연도 또는 탭을 확인하지 못했습니다.".into()),
            }
        }
        "ledgerAccounts" => ledger_site(v)
            .map(Event::LedgerAccounts)
            .unwrap_or_else(|| Event::Refused("위하고 기수와 초기이월 계정 목록을 확인하지 못했습니다.".into())),
        "taxBook" => {
            tax_book(v).map(Event::TaxBook).unwrap_or_else(|| Event::Failed("받은 원장을 읽지 못했습니다.".into()))
        }
        "returns" => {
            returns(v).map(Event::Returns).unwrap_or_else(|| Event::Failed("가져온 신고서를 읽지 못했습니다.".into()))
        }
        "started" => Event::Started,
        "refused" if text("message").starts_with("알 수 없는 요청:") => Event::Refused(format!(
            "Taxass 도우미 {} 이상이 필요합니다. 크롬은 chrome://extensions, 엣지는 edge://extensions에서 도우미를 새로고침해 주세요.",
            payroll::extension::version()
        )),
        "refused" => Event::Refused(text("message")),
        "status" => Event::Status(text("text")),
        "log" => Event::Log { text: text("text"), bad: v["bad"].as_bool().unwrap_or(false) },
        "progress" => Event::Progress {
            kind: text("kind"),
            month: v["month"].as_u64().filter(|m| *m <= 12)? as u32,
            state: text("state"),
        },
        "done" => Event::Done {
            files: list("files").into_iter().map(PathBuf::from).collect(),
            todo: list("todo"),
            results: v["results"]
                .as_object()
                .map(|m| m.iter().map(|(k, s)| (k.clone(), s.as_str().unwrap_or_default().into())).collect())
                .unwrap_or_default(),
            notes: list("notes"),
            trial: match (v["trial"]["state"].as_str(), v["trial"]["accounts"].as_u64()) {
                (Some("match"), Some(n)) if n > 0 => Trial::Match(n as usize),
                (Some("differs"), _) => Trial::Differs,
                (Some("unchecked"), _) => Trial::Noted,
                _ => Trial::Unknown,
            },
            range: {
                let day = |k: &str| NaiveDate::parse_from_str(v["range"][k].as_str()?, "%Y%m%d").ok();
                day("from").zip(day("to")).filter(|(from, to)| from <= to)
            },
            empty: v["empty"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_u64()).filter(|m| *m <= 12).map(|m| m as u32).collect())
                .unwrap_or_default(),
        },
        "failed" => Event::Failed(text("message")),
        _ => return None,
    }))
}

/// 전년도 12월도 필요한지: 익월지급 급여, 급여 귀속월에 맞춰 신고하는 일용직
#[derive(Clone, Copy, Default)]
pub struct Prior {
    pub pay: bool,
    pub daily: bool,
    /// 전년도 연말정산현황 [PAY-D21]
    pub settlement: bool,
    /// 월별 신고의 익월지급: 중도퇴사자만 다음 해 1월 정산분까지 받는다 [PAY-D27]
    pub next_month: bool,
}

#[derive(Clone, Copy)]
enum Request {
    Probe,
    LedgerAccounts,
    Run,
}

/// 붙어 있는 브라우저 하나.
struct Client {
    id: u64,
    browser: String,
    tx: tokio::sync::mpsc::UnboundedSender<String>,
    /// 인사말에 적은 확장 버전. 인사말 전에는 None.
    version: Option<String>,
    /// 진단을 물은 차례와 그 답.
    asked: u64,
    answer: Option<Value>,
    looked: Option<Instant>,
    screen: Option<(Instant, Value)>,
}

/// 위하고에 지금 열린 메인화면. 확장이 탭 제목·주소에서 읽은 값이라 받기 전 확인(probe)을 대신하지 않는다.
#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub company: String,
    /// 인사 메인화면일 때만 있다.
    pub year: Option<i32>,
    pub gisu: Option<u32>,
    pub company_code: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    /// 도우미가 아직 이어지지 않았거나 답하지 않음.
    Waiting,
    Open(Open),
    /// 받을 수 없는 이유와 할 일.
    Blocked(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Want {
    Payroll,
    Ledger,
}

impl Want {
    pub fn select(self, value: &Value) -> &Value {
        let key = if self == Self::Payroll { "payroll" } else { "accounting" };
        value.get(key).unwrap_or(value)
    }
}

const LOOK_EVERY: Duration = Duration::from_secs(3);
const LOOK_STALE: Duration = Duration::from_secs(12);

/// 확장의 답 하나를 판정한다. 숫자는 받을 준비가 된 정도로, 여러 브라우저 중 가장 큰 쪽을 보여 준다.
fn judge(browser: &str, v: &Value, want: Want) -> (u8, Screen) {
    let v = want.select(v);
    let blocked = |rank, why: String| (rank, Screen::Blocked(why));
    if v["access"] != true {
        return blocked(
            2,
            format!(
                "위하고 사이트 접근 권한이 꺼져 있습니다. {browser} 확장 프로그램 목록에서 Taxass 도우미의 ‘세부정보’를 열고 위하고 사이트를 허용하세요."
            ),
        );
    }
    match (v["tabs"].as_u64().unwrap_or(0), v["mains"].as_u64().unwrap_or(0)) {
        (0, _) => {
            return blocked(1, "열린 위하고 화면이 없습니다. 위하고 T에서 받을 업체를 열어 메인화면에 두세요.".into());
        }
        (_, 0) => return blocked(3, "위하고가 메인화면이 아닙니다. 위하고 탭을 업체 메인화면으로 돌려 두세요.".into()),
        (_, 1) => {}
        _ => {
            let kind = if want == Want::Payroll { "인사" } else { "회계" };
            return blocked(4, format!("위하고 메인화면이 여러 개입니다. 받을 {kind} 메인화면 하나만 남기세요."));
        }
    }
    if v["asleep"] == true {
        return blocked(4, "브라우저가 위하고 탭을 재워 두었습니다. 위하고 탭을 한 번 눌러 주세요.".into());
    }
    let open = Open {
        company: v["company"].as_str().unwrap_or_default().trim().to_string(),
        year: v["year"].as_i64().filter(|y| (1000..=9999).contains(y)).map(|y| y as i32),
        gisu: v["gisu"].as_u64().and_then(|g| u32::try_from(g).ok()).filter(|g| *g > 0),
        company_code: v["companyCode"].as_str().unwrap_or_default().to_string(),
    };
    if open.company.is_empty() {
        return blocked(
            4,
            "위하고 메인화면에서 업체를 읽지 못했습니다. 업체와 연도·기수가 표시되는지 보고, 안 되면 새로고침(F5)하세요."
                .into(),
        );
    }
    if want == Want::Payroll && open.year.is_none() {
        return blocked(4, "지금 열린 화면은 회계입니다. 급여는 위하고에서 인사 메인화면을 열어야 받습니다.".into());
    }
    if want == Want::Ledger && open.gisu.is_none() {
        return blocked(4, "위하고 화면에서 기수를 읽지 못했습니다. 위하고에서 회계 메인화면을 여세요.".into());
    }
    (9, Screen::Open(open))
}

/// 진단에 쓰는 브라우저 하나의 상태.
pub struct Seen {
    pub browser: String,
    pub version: Option<String>,
    pub answer: Option<Value>,
}

/// 답을 기다리는 확인 요청. 받을 화면이 없다고 하면 아직 묻지 않은 브라우저에 같은 요청을 보낸다.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
struct Asking {
    msg: String,
    tried: BTreeSet<u64>,
    /// 모두 없다고 했을 때 알릴 이유. 권한이 꺼졌다는 답을 화면이 없다는 답보다 앞세운다.
    why: Option<String>,
}

#[derive(Default)]
struct State {
    /// 붙어 있는 브라우저들. 도우미를 여러 브라우저·프로필에 설치하면 둘 이상이다.
    /// 하나만 남기고 끊으면 끊긴 쪽이 곧바로 다시 붙어 서로 밀어내므로 모두 둔다.
    clients: Vec<Client>,
    /// 요청을 보낼 브라우저. 확인에 답한 쪽에서 이어서 받는다.
    active: Option<u64>,
    asking: Option<Asking>,
    diagnosis: u64,
    events: Vec<Event>,
    /// 파이프를 열지 못한 이유 (예: Taxass가 이미 하나 더 켜져 있음).
    error: Option<String>,
    next_id: u64,
    waiting: Option<Request>,
    /// 이 Taxass가 폴더에 푼 확장의 버전. 풀기 전에는 None이라 버전을 따지지 않는다.
    expected: Option<String>,
    /// 브라우저별로 확장에게 다시 불러오라고 보낸 때. 한 번만 보낸다(같은 예전 버전이 다시 붙어도 되풀이하지 않는다).
    reload_at: HashMap<String, Instant>,
}

/// 다시 불러오라고 보낸 뒤 새 버전이 붙기를 기다리는 시간. 지나면 손으로 새로고침하라고 안내한다.
const RELOAD_WAIT: Duration = Duration::from_secs(20);

#[cfg(any(windows, test))]
impl State {
    fn connect(&mut self, id: u64, tx: tokio::sync::mpsc::UnboundedSender<String>) {
        self.clients.push(Client {
            id,
            browser: "브라우저".into(),
            tx,
            version: None,
            asked: 0,
            answer: None,
            looked: None,
            screen: None,
        });
        self.active.get_or_insert(id);
    }

    fn disconnect(&mut self, id: u64) {
        self.clients.retain(|c| c.id != id);
        if self.active != Some(id) {
            return;
        }
        self.active = self.clients.first().map(|c| c.id);
        self.asking = None;
        if self.waiting.take().is_some() {
            self.events.push(Event::Failed("크롬 연결이 끊겨 받기를 중단했습니다. 연결되면 다시 눌러 주세요.".into()));
        }
    }

    /// 이 브라우저에는 받을 화면이 없다. 다음 브라우저에 물었으면 None, 더 없으면 알릴 이유.
    fn ask_next(&mut self, why: String, no_access: bool) -> Option<String> {
        let Some(asking) = &mut self.asking else { return Some(why) };
        asking.tried.extend(self.active);
        if no_access || asking.why.is_none() {
            asking.why = Some(why);
        }
        for c in &self.clients {
            let usable = self.expected.is_none() || c.version == self.expected;
            if usable && asking.tried.insert(c.id) && c.tx.send(asking.msg.clone()).is_ok() {
                self.active = Some(c.id);
                return None;
            }
        }
        self.asking.take().and_then(|a| a.why)
    }
}

impl State {
    fn client(&self) -> Option<&Client> {
        self.clients.iter().find(|c| Some(c.id) == self.active)
    }

    /// 요청을 보낼 확장이 폴더의 확장과 버전이 다르면 그 이유. 버전을 아직 모르면 따지지 않는다.
    fn outdated(&self) -> Option<String> {
        let client = self.client()?;
        let (expected, version) = (self.expected.as_deref()?, client.version.as_deref()?);
        if version == expected {
            return None;
        }
        Some(match self.reload_at.get(&client.browser) {
            Some(at) if at.elapsed() < RELOAD_WAIT => {
                format!("위하고 확장 프로그램을 새 버전({expected})으로 바꾸는 중입니다. 몇 초 뒤 다시 눌러 주세요.")
            }
            _ => format!(
                "Taxass 도우미가 예전 버전({})입니다. 크롬은 chrome://extensions, 엣지는 edge://extensions 를 주소창에 열고 Taxass 도우미의 새로고침(↻)을 눌러 주세요.",
                if version.is_empty() { "0.6 이전" } else { version }
            ),
        })
    }

    /// 버전이 다르면 확장에게 한 번 다시 불러오라고 한다. 받는 중에는 보내지 않는다.
    fn reload_if_outdated(&mut self) {
        if self.waiting.is_some() || self.expected.is_none() {
            return;
        }
        for c in &self.clients {
            if c.version.is_some()
                && c.version != self.expected
                && !self.reload_at.contains_key(&c.browser)
                && c.tx.send(json!({"type": "reload"}).to_string()).is_ok()
            {
                self.reload_at.insert(c.browser.clone(), Instant::now());
            }
        }
    }
}

#[derive(Default)]
pub struct Link {
    state: Mutex<State>,
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    received: PathBuf,
}

static LINK: OnceLock<Arc<Link>> = OnceLock::new();

/// 도우미는 파이프가 열린 뒤 길게는 40초쯤 지나 붙는다. 그동안은 문제가 아니라 연결하는 중으로 보인다.
pub fn connecting(since: Instant) -> bool {
    since.elapsed() < Duration::from_secs(60)
}

pub const CONNECTING: &str = "크롬 도우미와 연결하는 중입니다. 보통 40초 안에 이어집니다.";

static STARTED: OnceLock<Instant> = OnceLock::new();

/// 급여·부가세·원장이 쓰는 연결을 연 때.
pub fn started() -> Instant {
    *STARTED.get_or_init(Instant::now)
}

/// 앱이 켜질 때(`update_extension`)나 위하고 화면을 처음 열 때 한 번 파이프를 연다.
pub fn start() -> Arc<Link> {
    LINK.get_or_init(|| {
        started();
        let link = Arc::new(Link { received: crate::paths::received_dir(), ..Default::default() });
        let l = link.clone();
        std::thread::spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    l.state.lock().unwrap().error = Some(format!("연결 준비 실패: {e}"));
                    return;
                }
            };
            if let Err(e) = rt.block_on(serve(l.clone())) {
                l.state.lock().unwrap().error = Some(e);
            }
        });
        link
    })
    .clone()
}

/// 도우미를 이미 쓰는 PC면 앱이 켜질 때 새 확장 파일을 풀고 연결을 열어, 업데이트 뒤 위하고 화면에 들어가지 않아도
/// 브라우저의 도우미가 새 버전으로 바뀌게 한다. 쓴 적 없는 PC에는 파일도 등록도 만들지 않는다. [EXT-D16]
pub fn update_extension() {
    if in_use(&crate::paths::extension_dir()) {
        std::thread::spawn(shared);
    }
}

fn in_use(extension: &std::path::Path) -> bool {
    extension.join("manifest.json").is_file()
}

/// 급여·부가세 화면이 같이 쓰는 확장 연결. 처음 부른 화면이 확장 파일을 풀고 파이프를 연다.
#[derive(Clone)]
pub struct Wehago {
    pub link: Arc<Link>,
    pub extension: Result<PathBuf, String>,
    pub register_error: Option<String>,
}

pub fn shared() -> Wehago {
    static SHARED: OnceLock<Wehago> = OnceLock::new();
    SHARED
        .get_or_init(|| {
            let dir = crate::paths::extension_dir();
            // 시험이 사용자 PC의 확장 파일·도우미 등록·파이프를 건드리지 않게, 아무것도 붙지 않은 연결을 준다.
            if cfg!(test) {
                return Wehago { link: Arc::default(), extension: Ok(dir), register_error: None };
            }
            // 파일을 먼저 푼 뒤에만 버전을 맞추게 한다. 다시 불러온 확장이 예전 파일을 읽지 않도록.
            let extension = payroll::extension::write_extension(&dir).map(|()| dir).map_err(|e| e.to_string());
            let link = start();
            if extension.is_ok() {
                link.expect_version(payroll::extension::version());
            }
            Wehago { link, extension, register_error: register().err().map(|e| format!("{e:#}")) }
        })
        .clone()
}

impl Link {
    #[cfg(test)]
    pub fn with_events(events: Vec<Event>) -> Self {
        Self { state: Mutex::new(State { events, ..State::default() }), ..Self::default() }
    }

    #[cfg(test)]
    pub fn connected() -> (Self, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut state = State::default();
        state.connect(1, tx);
        state.clients[0].browser = "Chrome".into();
        (Self { state: Mutex::new(state), ..Self::default() }, rx)
    }

    /// 연결된 첫 브라우저가 이 화면을 보고 있는 것으로 한다. 인사말이 없는 가짜 연결이라 버전도 채운다.
    #[cfg(test)]
    pub fn show_for_test(&self, v: Value) {
        let c = &mut self.state.lock().unwrap().clients[0];
        c.version = Some(String::new());
        c.looked = Some(Instant::now());
        c.screen = Some((Instant::now(), v));
    }

    #[cfg(test)]
    pub fn push_for_test(&self, e: Event) {
        let mut s = self.state.lock().unwrap();
        s.waiting = None;
        s.events.push(e);
    }

    /// 붙어 있는 브라우저 이름들(없으면 None).
    pub fn browser(&self) -> Option<String> {
        let s = self.state.lock().unwrap();
        let names: Vec<_> = s.clients.iter().map(|c| c.browser.as_str()).collect();
        (!names.is_empty()).then(|| names.join(", "))
    }

    /// 새 진단을 시작하고 차례 번호를 돌려준다.
    pub fn begin_diagnosis(&self) -> u64 {
        let mut s = self.state.lock().unwrap();
        s.diagnosis += 1;
        s.diagnosis
    }

    /// 아직 묻지 않은 브라우저(그 사이 붙은 것도)에 상태를 묻고 지금까지의 답을 돌려준다. 받는 중에도 된다.
    pub fn diagnose(&self, round: u64) -> Vec<Seen> {
        let mut s = self.state.lock().unwrap();
        s.clients
            .iter_mut()
            .map(|c| {
                if c.asked != round {
                    c.asked = round;
                    c.answer = None;
                    let _ = c.tx.send(json!({"type": "diagnose", "round": round}).to_string());
                }
                Seen { browser: c.browser.clone(), version: c.version.clone(), answer: c.answer.clone() }
            })
            .collect()
    }

    /// 위하고에 지금 열린 화면. 화면을 그릴 때마다 불러도 확장에는 몇 초에 한 번만 묻는다.
    /// 받을 화면이 있는 브라우저를 다음 요청을 보낼 곳으로 정해, 화면에 보인 업체와 실제로 받는 곳을 맞춘다.
    pub fn screen(&self, want: Want) -> Screen {
        let mut guard = self.state.lock().unwrap();
        let s = &mut *guard;
        let mut best: Option<(u8, u64, Screen)> = None;
        for c in &mut s.clients {
            if c.version.is_none() || (s.expected.is_some() && c.version != s.expected) {
                continue;
            }
            if c.looked.is_none_or(|at| at.elapsed() >= LOOK_EVERY) {
                c.looked = Some(Instant::now());
                let _ = c.tx.send(json!({"type": "look"}).to_string());
            }
            if let Some((_, v)) = c.screen.as_ref().filter(|(at, _)| at.elapsed() < LOOK_STALE) {
                let (rank, screen) = judge(&c.browser, v, want);
                if best
                    .as_ref()
                    .is_none_or(|(r, id, _)| rank > *r || (rank == *r && s.active == Some(c.id) && *id != c.id))
                {
                    best = Some((rank, c.id, screen));
                }
            }
        }
        let Some((_, id, screen)) = best else { return Screen::Waiting };
        if matches!(screen, Screen::Open(_)) && s.waiting.is_none() {
            s.active = Some(id);
        }
        screen
    }

    /// 열린 화면을 아직 모를 때(Screen::Waiting) 보일 말.
    pub fn waiting_text(&self) -> &'static str {
        if self.browser().is_some() {
            "위하고에 열린 화면을 확인하는 중입니다."
        } else if connecting(started()) {
            CONNECTING
        } else {
            "크롬의 Taxass 도우미와 이어지면 위하고에 열린 업체가 여기에 나옵니다."
        }
    }

    /// 지금까지의 답을 버리고 바로 다시 묻게 한다.
    pub fn look_again(&self) {
        for c in &mut self.state.lock().unwrap().clients {
            c.looked = None;
            c.screen = None;
        }
    }

    pub fn error(&self) -> Option<String> {
        self.state.lock().unwrap().error.clone()
    }

    /// 확장 파일을 폴더에 푼 뒤 부른다. 크롬이 읽어 둔 확장이 이 버전과 다르면 다시 불러오게 한다.
    pub fn expect_version(&self, version: &str) {
        let mut s = self.state.lock().unwrap();
        s.expected = Some(version.to_string());
        s.reload_if_outdated();
    }

    /// 붙어 있는 확장이 예전 버전이면 안내 문구. 이때는 받기를 시키지 않는다.
    pub fn outdated(&self) -> Option<String> {
        self.state.lock().unwrap().outdated()
    }

    /// 화면을 옮기거나 파일을 받지 않고 메인화면을 확인한다. 답은 Site 또는 Refused.
    pub fn probe(&self) -> Result<(), String> {
        self.request(Request::Probe, json!({"type": "probe"}))
    }

    /// prior.daily면 일용직을 받을 때 전년도 12월분도 따로 받는다. 결과는 results의 dailyPrior다. [PAY-D19]
    /// prior.settlement면 중도퇴사자를 받을 때 전년도 연말정산현황도 받는다. 결과는 results의 settlement다. [PAY-D21]
    /// months는 급여대장을 받을 귀속월만 담는다. 빈 목록은 전체가 아니라 급여 받기 생략이다.
    /// 0은 전년도 12월이며 익월지급(prior.pay)일 때만 넣는다.
    /// year는 확인한 위하고 화면의 연도, target은 받을 연도다. 둘이 달라도 된다. [PAY-D31]
    /// 옛 확장은 run을 12개월 전체 받기로 해석하므로 다른 이름을 써서 구버전에서 안전하게 거절되도록 한다.
    #[allow(clippy::too_many_arguments)]
    pub fn run_scoped(
        &self,
        prior: Prior,
        kinds: Vec<&'static str>,
        company: String,
        year: i32,
        target: i32,
        tab_id: i64,
        months: Vec<u32>,
    ) -> Result<(), String> {
        let valid = |y| (1000..=9999).contains(&y);
        if company.trim().is_empty() || !valid(year) || !valid(target) || tab_id < 0 {
            return Err("위하고 업체·연도와 탭을 다시 확인해 주세요.".into());
        }
        if kinds.is_empty()
            || kinds.iter().enumerate().any(|(i, k)| {
                !matches!(*k, "monthly" | "exits" | "daily" | "business" | "other" | "retirement" | "interest")
                    || kinds[..i].contains(k)
            })
            || months
                .iter()
                .enumerate()
                .any(|(i, m)| !(u32::from(!prior.pay)..=12).contains(m) || months[..i].contains(m))
            || (months.is_empty() && kinds == ["monthly"])
        {
            return Err("받을 자료와 귀속월을 다시 선택해 주세요.".into());
        }
        self.request(
            Request::Run,
            json!({"type":"runScoped", "company":company, "year":year, "target":target, "tabId":tab_id,
                "prior":prior.pay, "priorDaily":prior.daily, "settlement":prior.settlement, "nextMonth":prior.next_month, "kinds":kinds, "months":months}),
        )
    }

    /// 부가세: 제목에 기수가 표시된 회계 메인화면을 확인한다. 답은 Site 또는 Refused.
    /// year는 메인화면 주소의 기수 시작 연도다.
    pub fn probe_vat(&self) -> Result<(), String> {
        self.request(Request::Probe, json!({"type": "probeVat"}))
    }

    /// 부가세: 확인한 업체의 기수 전체 매입매출장을 받는다. 답은 Started 뒤 Done(파일 하나) 또는 Failed.
    pub fn run_vat(&self, company: String, year: i32, tab_id: i64) -> Result<(), String> {
        if company.trim().is_empty() || !(1000..=9999).contains(&year) || tab_id < 0 {
            return Err("위하고 업체·연도와 탭을 다시 확인해 주세요.".into());
        }
        self.request(Request::Run, json!({"type":"runVat", "company":company, "year":year, "tabId":tab_id}))
    }

    /// 급여 표와 맞춰 볼 원장: 회계 메인화면을 확인한다. 답은 Site(연도는 기수 시작 연도) 또는 Refused.
    pub fn probe_tax(&self) -> Result<(), String> {
        self.request(Request::Probe, json!({"type": "probeTax"}))
    }

    /// calendar는 급여 장부의 연도다. 답은 Started 뒤 TaxBook과 Done, 또는 Failed.
    pub fn run_tax(&self, company: &str, year: i32, tab_id: i64, calendar: i32) -> Result<(), String> {
        self.request(
            Request::Run,
            json!({"type": "runTax", "company": company, "year": year, "tabId": tab_id, "calendar": calendar}),
        )
    }

    /// 급여: probe로 확인한 인사 화면에서 calendar 연도의 저장된 신고서를 읽는다. 답은 Returns와 Done, 또는 Failed.
    pub fn run_pay_returns(&self, company: &str, year: i32, tab_id: i64, calendar: i32) -> Result<(), String> {
        self.request(
            Request::Run,
            json!({"type": "runPayReturns", "company": company, "year": year, "tabId": tab_id, "calendar": calendar}),
        )
    }

    /// 부가세: probe_vat로 확인한 회계 화면에서 신고기간의 저장된 신고서를 읽는다.
    pub fn run_vat_returns(
        &self,
        company: &str,
        year: i32,
        tab_id: i64,
        (from, to): (NaiveDate, NaiveDate),
    ) -> Result<(), String> {
        let day = |d: NaiveDate| d.format("%Y%m%d").to_string();
        self.request(
            Request::Run,
            json!({"type": "runVatReturns", "company": company, "year": year, "tabId": tab_id, "from": day(from), "to": day(to)}),
        )
    }

    pub fn probe_ledger(&self, company: &str, gisu: u32, company_code: &str) -> Result<(), String> {
        if company.trim().is_empty() || gisu == 0 {
            return Err("대조할 업체명과 기수를 지정하세요.".into());
        }
        self.request(
            Request::LedgerAccounts,
            json!({"type": "probeLedger", "company": company, "gisu": gisu, "companyCode": company_code}),
        )
    }

    pub fn run_ledger(&self, site: &LedgerSite, codes: &BTreeSet<String>) -> Result<(), String> {
        if codes.is_empty() || !codes.iter().all(|code| site.accounts.iter().any(|a| a.code == *code && a.selectable)) {
            return Err("목록에서 대조할 계정을 선택하세요.".into());
        }
        self.request(Request::Run, json!({
            "type": "runLedger", "company": site.company, "gisu": site.gisu, "year": site.from.year(), "tabId": site.tab_id, "codes": codes
        }))
    }

    fn request(&self, request: Request, mut msg: Value) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        if s.waiting.is_some() || (matches!(request, Request::LedgerAccounts) && !s.events.is_empty()) {
            return Err("이미 위하고 요청을 처리 중입니다.".into());
        }
        s.next_id += 1;
        msg["id"] = json!(s.next_id);
        if matches!(request, Request::Run) {
            // 확장이 만든 엑셀을 다운로드 없이 file 메시지로 넘기게 한다. [EXT-D09]
            msg["direct"] = json!(true);
        }
        let Some(client) = s.client() else {
            return Err("크롬 확장 프로그램과 연결되지 않았습니다. 확장 프로그램을 설치했는지, 크롬이 켜져 있는지 확인해 주세요(크롬을 켠 뒤 30초쯤 걸릴 수 있습니다).".into());
        };
        if let Some(why) = s.outdated() {
            return Err(why);
        }
        let msg = msg.to_string();
        client.tx.send(msg.clone()).map_err(|_| "크롬 연결이 끊겼습니다. 잠시 뒤 다시 눌러 주세요.".to_string())?;
        s.asking = (!matches!(request, Request::Run)).then(|| Asking { msg, tried: BTreeSet::new(), why: None });
        s.waiting = Some(request);
        Ok(())
    }

    /// 화면의 응답 대기 시간이 지나면 준비 중인 요청까지 취소한다. 늦은 답은 다음 요청과 섞지 않는다.
    pub fn cancel(&self) {
        self.send_cancel(None);
    }

    /// 사용자가 받기를 멈춘다. 확장은 위하고 조작을 그만두고 받은 파일 목록도 버린다.
    /// reason이 없는 예전 확장은 시간 초과 문구로 멈춘다.
    pub fn stop(&self) {
        self.send_cancel(Some("user"));
    }

    fn send_cancel(&self, reason: Option<&str>) {
        let mut s = self.state.lock().unwrap();
        s.events.clear();
        if s.waiting.take().is_some()
            && let Some(client) = s.client()
        {
            let mut msg = json!({"type":"cancel", "id":s.next_id});
            if let Some(r) = reason {
                msg["reason"] = json!(r);
            }
            let _ = client.tx.send(msg.to_string());
        }
        s.asking = None;
    }

    pub fn take_events(&self) -> Vec<Event> {
        std::mem::take(&mut self.state.lock().unwrap().events)
    }

    /// 연결 하나: 앱의 요청을 보내고, 받은 줄을 소식으로 쌓는다. 연결이 끊기면 돌아온다.
    #[cfg(any(windows, test))]
    async fn handle<S>(&self, id: u64, conn: S)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let (r, mut w) = tokio::io::split(conn);
        let mut lines = BufReader::new(r).lines();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        self.state.lock().unwrap().connect(id, tx);
        loop {
            tokio::select! {
                out = rx.recv() => {
                    let Some(out) = out else { break };
                    if w.write_all((out + "\n").as_bytes()).await.is_err() || w.flush().await.is_err() {
                        break;
                    }
                }
                line = lines.next_line() => {
                    let Ok(Some(line)) = line else { break };
                    let mut s = self.state.lock().unwrap();
                    let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                    if msg["type"] == "diagnosis" {
                        if let Some(c) = s.clients.iter_mut().find(|c| c.id == id && msg["round"] == c.asked) {
                            c.answer = Some(msg);
                        }
                        continue;
                    }
                    if msg["type"] == "screen" {
                        if let Some(c) = s.clients.iter_mut().find(|c| c.id == id) {
                            c.screen = Some((Instant::now(), msg));
                        }
                        continue;
                    }
                    if msg["type"] == "file" {
                        let asked = s.active == Some(id)
                            && matches!(s.waiting, Some(Request::Run))
                            && msg["id"].as_u64() == Some(s.next_id);
                        if let Some(c) = s.clients.iter().find(|c| c.id == id).filter(|_| asked) {
                            let saved = crate::received::store(
                                &self.received,
                                msg["path"].as_str().unwrap_or_default(),
                                msg["data"].as_str().unwrap_or_default(),
                            );
                            let file = saved.as_ref().ok().map(|(path, _)| path);
                            let _ = c.tx.send(json!({"type":"fileSaved", "token":msg["token"], "file":file}).to_string());
                            if matches!(saved, Ok((_, false))) {
                                s.events.push(Event::Log { text: crate::received::UNLISTED.into(), bad: true });
                            }
                        }
                        continue;
                    }
                    let mut parsed = parse(&msg);
                    // 늦은 답이라 반영하지 않더라도 다운로드 폴더에는 남기지 않는다.
                    if let Some(Ok(Event::Done { files, .. })) = &mut parsed {
                        let (left, unlisted) = crate::received::adopt(files, &self.received);
                        if s.waiting.is_some() && msg["id"].as_u64() == Some(s.next_id) {
                            if left > 0 {
                                s.events.push(Event::Log {
                                    text: "받은 엑셀을 옮기지 못해 다운로드 폴더에 남았습니다.".into(),
                                    bad: false,
                                });
                            }
                            if unlisted > 0 {
                                s.events.push(Event::Log { text: crate::received::UNLISTED.into(), bad: true });
                            }
                        }
                    }
                    match parsed {
                        Some(Ok(mut e)) if s.active == Some(id) && s.waiting.is_some() && msg["id"].as_u64() == Some(s.next_id) => {
                            if let (Event::Refused(why), Some(reason)) = (&mut e, msg["elsewhere"].as_str()) {
                                match s.ask_next(std::mem::take(why), reason == "access") {
                                    Some(last) => *why = last,
                                    None => continue,
                                }
                            }
                            // 이전 요청의 늦은 답, probe에 대한 파일 목록 등은 반영하지 않는다.
                            let terminal = match (s.waiting, &e) {
                                (_, Event::Failed(_) | Event::Refused(_))
                                | (Some(Request::Probe), Event::Site { .. })
                                | (Some(Request::LedgerAccounts), Event::LedgerAccounts(_))
                                | (Some(Request::Run), Event::Done { .. }) => true,
                                (Some(Request::Run), Event::Started | Event::Status(_) | Event::Log { .. } | Event::Progress { .. } | Event::TaxBook(_) | Event::Returns(_)) => false,
                                _ => continue,
                            };
                            if terminal {
                                s.waiting = None;
                                s.asking = None;
                            }
                            s.events.push(e);
                        }
                        Some(Err(hello)) => {
                            if let Some(c) = s.clients.iter_mut().find(|c| c.id == id) {
                                c.browser = hello.browser;
                                c.version = Some(hello.version);
                            }
                            s.reload_if_outdated();
                        }
                        _ => {}
                    }
                }
            }
        }
        self.state.lock().unwrap().disconnect(id);
    }
}

#[cfg(windows)]
async fn serve(link: Arc<Link>) -> Result<(), String> {
    use tokio::net::windows::named_pipe::ServerOptions;
    let name = pipe_name();
    let mut server = ServerOptions::new().first_pipe_instance(true).create(&name).map_err(|_| {
        "확장 프로그램 연결 통로를 열지 못했습니다(Taxass가 이미 하나 더 켜져 있을 수 있습니다).".to_string()
    })?;
    let mut id = 0u64;
    loop {
        server.connect().await.map_err(|e| e.to_string())?;
        let conn = server;
        server = ServerOptions::new().create(&name).map_err(|e| e.to_string())?;
        id += 1;
        let (l, n) = (link.clone(), id);
        tokio::spawn(async move { l.handle(n, conn).await });
    }
}

#[cfg(not(windows))]
async fn serve(_link: Arc<Link>) -> Result<(), String> {
    Err("크롬 연결은 Windows에서만 됩니다".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn parse(line: &str) -> Option<Result<Event, Hello>> {
        super::parse(&serde_json::from_str(line).ok()?)
    }

    #[test]
    fn tests_never_open_the_real_connection() {
        let w = shared();
        assert!(LINK.get().is_none());
        assert_eq!(w.link.browser(), None);
        assert!(Arc::ptr_eq(&w.link, &shared().link));
    }

    #[test]
    fn only_a_pc_that_has_the_extension_updates_it_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        let extension = dir.path().join("payroll_extension");
        assert!(!in_use(&extension));
        payroll::extension::write_extension(&extension).unwrap();
        assert!(in_use(&extension));
    }

    #[test]
    fn reads_what_the_extension_sends() {
        assert_eq!(
            parse(r#"{"type":"hello","browser":"Chrome"}"#),
            Some(Err(Hello { browser: "Chrome".into(), version: String::new() }))
        );
        assert_eq!(
            parse(r#"{"type":"hello","browser":"Edge","version":"0.9.1"}"#),
            Some(Err(Hello { browser: "Edge".into(), version: "0.9.1".into() }))
        );
        assert_eq!(parse(r#"{"id":1,"type":"started"}"#), Some(Ok(Event::Started)));
        assert_eq!(
            parse(r#"{"id":1,"type":"refused","message":"메인화면이 아님"}"#),
            Some(Ok(Event::Refused("메인화면이 아님".into())))
        );
        assert_eq!(
            parse(r#"{"type":"log","text":"일용직: 받음","bad":false}"#),
            Some(Ok(Event::Log { text: "일용직: 받음".into(), bad: false }))
        );
        assert_eq!(
            parse(
                r#"{"type":"done","files":["C:\\d\\가짜-202401.xlsx"],"todo":["퇴직소득"],"empty":[0,3,13,4],"results":{"retirement":"check","daily":7},"notes":["맞음"],"trial":{"state":"match","accounts":4},"range":{"from":"20240101","to":"20240930"}}"#
            ),
            Some(Ok(Event::Done {
                files: vec![PathBuf::from(r"C:\d\가짜-202401.xlsx")],
                todo: vec!["퇴직소득".into()],
                results: [("daily", ""), ("retirement", "check")].map(|(k, s)| (k.into(), s.into())).into(),
                empty: vec![0, 3, 4],
                notes: vec!["맞음".into()],
                trial: Trial::Match(4),
                range: Some((
                    NaiveDate::from_ymd_opt(2024, 1, 1).unwrap(),
                    NaiveDate::from_ymd_opt(2024, 9, 30).unwrap(),
                )),
            }))
        );
        assert!(matches!(
            parse(r#"{"type":"site","company":"가상상사","tabId":-1,"year":2024}"#),
            Some(Ok(Event::Refused(_)))
        ));
        assert!(matches!(
            parse(r#"{"type":"refused","message":"알 수 없는 요청: probe"}"#),
            Some(Ok(Event::Refused(m))) if m.contains("새로고침") && m.contains("edge://extensions")
        ));
        assert_eq!(parse("not json"), None);
        assert_eq!(parse(r#"{"type":"unknown"}"#), None);
    }

    #[test]
    fn extension_files_agree_with_app() {
        let js = include_str!("../../payroll/extension/background.js");
        assert!(js.contains(&format!("const HOST = \"{HOST_NAME}\"")));
        let manifest: Value = serde_json::from_str(include_str!("../../payroll/extension/manifest.json")).unwrap();
        // 크롬 방식: key(공개키) SHA-256의 앞 16바이트를 a~p 글자로 쓴 것이 확장 프로그램 ID다.
        use base64::Engine;
        use sha2::Digest;
        let der = base64::engine::general_purpose::STANDARD.decode(manifest["key"].as_str().unwrap()).unwrap();
        let digest = sha2::Sha256::digest(&der);
        let id: String = digest[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect();
        assert_eq!(id, EXTENSION_ID);
        assert_eq!(payroll::extension::version(), manifest["version"].as_str().unwrap());
        assert_ne!(EXTENSION_ID, cardsales::native_host::EXTENSION_ID);
        assert_ne!(pipe_name(), cardsales::bridge::pipe_name());
        // 같은 확장의 카드매출 부분은 카드매출 도우미를 찾고, 인사말에 부분을 적는다.
        let card = include_str!("../../payroll/extension/card.js");
        assert!(card.contains(&format!("const HOST = \"{}\"", cardsales::native_host::HOST_NAME)));
        assert!(card.contains(r#"type: "hello", part: "card""#));
        assert!(js.contains(r#"type: "hello", part: "payroll""#));
    }

    #[test]
    fn the_helper_picks_the_pipe_from_the_hello() {
        let (card, pay) = (cardsales::bridge::pipe_name(), pipe_name());
        let old_card = cardsales::native_host::EXTENSION_ID;
        assert_eq!(pipe_for(EXTENSION_ID, br#"{"type":"hello","part":"card","browser":"Chrome"}"#), card);
        assert_eq!(pipe_for(EXTENSION_ID, br#"{"type":"hello","part":"payroll","browser":"Chrome"}"#), pay);
        // 예전 확장(부분 없음)은 ID로 가린다.
        assert_eq!(pipe_for(old_card, br#"{"type":"hello","browser":"Chrome"}"#), card);
        assert_eq!(pipe_for(EXTENSION_ID, br#"{"type":"hello","browser":"Chrome"}"#), pay);
    }

    #[test]
    fn ledger_accounts_require_a_valid_term_and_unique_codes() {
        let mut msg = json!({"type":"ledgerAccounts", "company":"가상상사", "companyCode":"7000001", "gisu":45, "tabId":7,
            "year":2026, "from":"20261001", "to":"20270930",
            "accounts":[{"code":"10800","name":"외상매출금","amount":-5000,"selectable":true,"note":""}]});
        let Some(Ok(Event::LedgerAccounts(site))) = super::parse(&msg) else { panic!() };
        assert_eq!(site.accounts[0].amount, -5000);
        assert_eq!(site.to.year(), 2027);
        for (key, value) in
            [("from", json!("20260931")), ("to", json!("20280930")), ("year", json!(2027)), ("gisu", json!(0))]
        {
            let mut invalid = msg.clone();
            invalid[key] = value;
            assert!(matches!(super::parse(&invalid), Some(Ok(Event::Refused(_)))));
        }
        let mut unfit = msg.clone();
        unfit["accounts"][0]["selectable"] = json!(false);
        assert!(matches!(super::parse(&unfit), Some(Ok(Event::Refused(_)))), "고를 수 없는 계정은 이유가 있어야 한다");
        unfit["accounts"][0]["note"] = json!("어음·차입금 계정은 직접 받기에서 뺍니다.");
        let Some(Ok(Event::LedgerAccounts(site))) = super::parse(&unfit) else { panic!() };
        assert!(!site.accounts[0].selectable);
        let (link, _rx) = Link::connected();
        let codes = BTreeSet::from(["10800".to_string()]);
        assert!(link.run_ledger(&site, &codes).is_err());
        let duplicate = msg["accounts"][0].clone();
        msg["accounts"].as_array_mut().unwrap().push(duplicate);
        assert!(matches!(super::parse(&msg), Some(Ok(Event::Refused(_)))));
    }

    #[test]
    fn vat_asks_for_the_ledger_with_its_own_requests() {
        let (link, mut rx) = Link::connected();
        let next = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>| {
            serde_json::from_str::<Value>(&rx.try_recv().unwrap()).unwrap()
        };
        link.probe_vat().unwrap();
        assert_eq!(next(&mut rx), json!({"type": "probeVat", "id": 1}));
        link.push_for_test(Event::Site {
            company: "가상상사".into(),
            company_code: "1000001".into(),
            year: 2026,
            tab_id: 7,
        });
        assert!(link.run_vat(" ".into(), 2026, 7).is_err());
        assert!(link.run_vat("가상상사".into(), 26, 7).is_err());
        assert!(rx.try_recv().is_err(), "잘못된 값으로는 보내지 않는다");
        link.run_vat("가상상사".into(), 2026, 7).unwrap();
        assert_eq!(
            next(&mut rx),
            json!({"type": "runVat", "id": 2, "direct":true, "company": "가상상사", "year": 2026, "tabId": 7})
        );
        assert!(link.probe().is_err(), "부가세를 받는 동안 급여 요청은 받지 않는다");
    }

    #[test]
    fn saved_returns_are_read_whole_or_not_at_all() {
        let read = |v: Value| match parse(&v.to_string()) {
            Some(Ok(e)) => e,
            _ => panic!("소식이어야 한다"),
        };
        let pay =
            json!({"earned":"202407", "paid":"202412", "half":true, "report":1, "count":2, "rows":[["A01", 1, -5, 3]]});
        let msg = |r: &Value| json!({"type":"returns", "id":2, "kind":"pay", "returns":[r]});
        let one = PayReturn {
            earned: (2024, 7),
            paid: (2024, 12),
            semiannual: true,
            report: 1,
            count: 2,
            rows: vec![("A01".into(), [1, -5, 3])],
        };
        assert_eq!(read(msg(&pay)), Event::Returns(Returns::Pay(vec![one])));
        for (key, bad) in [("earned", json!("202413")), ("report", json!(4)), ("rows", json!([["A01", 1, null, 3]]))] {
            let mut wrong = pay.clone();
            wrong[key] = bad;
            assert!(matches!(read(msg(&wrong)), Event::Failed(_)), "{key}");
        }
        let vat = json!({"type":"returns", "id":2, "kind":"vat", "returns":[{"count":0, "late":false, "cells":{"3004":"-5"}}]});
        let cells = [("3004".to_string(), "-5".to_string())].into();
        assert_eq!(read(vat), Event::Returns(Returns::Vat(vec![VatReturn { count: 0, late: false, cells }])));
        assert!(matches!(read(json!({"type":"returns", "id":2, "returns":[]})), Event::Failed(_)));
    }

    #[test]
    fn an_outdated_extension_is_told_to_reload_once_and_cannot_start_a_fetch() {
        let (link, mut rx) = Link::connected();
        link.expect_version("0.9.1");
        assert!(rx.try_recv().is_err(), "인사말 전에는 버전을 모르므로 보내지 않는다");
        assert_eq!(link.outdated(), None);
        {
            let mut s = link.state.lock().unwrap();
            s.clients[0].version = Some("0.9.0".into());
            s.reload_if_outdated();
            s.reload_if_outdated();
        }
        assert_eq!(serde_json::from_str::<Value>(&rx.try_recv().unwrap()).unwrap(), json!({"type": "reload"}));
        assert!(rx.try_recv().is_err(), "한 번만 보낸다");
        let why = link.probe().unwrap_err();
        assert!(why.contains("새 버전(0.9.1)으로 바꾸는 중"), "{why}");
        assert!(rx.try_recv().is_err(), "예전 확장에는 받기를 시키지 않는다");
        // 다시 불러와도 예전 버전이 그대로면(다시 불러오기를 모르는 확장) 손으로 새로고침하라고 한다.
        link.state.lock().unwrap().reload_at.insert("Chrome".into(), Instant::now() - RELOAD_WAIT);
        let why = link.outdated().unwrap();
        assert!(
            why.contains("예전 버전(0.9.0)")
                && why.contains("chrome://extensions")
                && why.contains("edge://extensions"),
            "{why}"
        );
        link.state.lock().unwrap().clients[0].version = Some("0.9.1".into());
        assert_eq!(link.outdated(), None);
        link.probe().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&rx.try_recv().unwrap()).unwrap()["type"], "probe");
    }

    #[tokio::test]
    async fn the_hello_of_an_outdated_extension_gets_a_reload() {
        let link = Arc::new(Link::default());
        link.expect_version("9.9.9");
        let (app, ext) = tokio::io::duplex(4096);
        let l = link.clone();
        let task = tokio::spawn(async move { l.handle(1, app).await });
        let (r, mut w) = tokio::io::split(ext);
        let mut lines = BufReader::new(r).lines();
        w.write_all(b"{\"type\":\"hello\",\"browser\":\"Chrome\",\"version\":\"0.9.0\"}\n").await.unwrap();
        let line = lines.next_line().await.unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), json!({"type": "reload"}));
        assert!(link.probe().unwrap_err().contains("바꾸는 중"));
        drop(w);
        drop(lines);
        task.await.unwrap();
        assert_eq!(link.outdated(), None, "연결이 끊기면 버전도 잊는다");
    }

    #[test]
    fn timeout_cancels_only_the_waiting_request_and_allows_retry() {
        let (link, mut rx) = Link::connected();
        link.probe().unwrap();
        link.cancel();
        link.cancel();
        link.probe().unwrap();
        let mut next = || serde_json::from_str::<Value>(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(next(), json!({"id":1, "type":"probe"}));
        assert_eq!(next(), json!({"id":1, "type":"cancel"}));
        assert_eq!(next(), json!({"id":2, "type":"probe"}));
        link.stop();
        assert_eq!(next(), json!({"id":2, "type":"cancel", "reason":"user"}));
        link.stop();
        assert!(rx.try_recv().is_err(), "멈출 요청이 없으면 보내지 않는다");
    }

    #[tokio::test]
    async fn two_browsers_stay_connected_and_the_one_with_the_screen_is_used() {
        let link = Arc::new(Link::default());
        let mut ends = Vec::new();
        for (id, name) in [(1, "Edge"), (2, "Chrome")] {
            let (app, ext) = tokio::io::duplex(4096);
            let l = link.clone();
            tokio::spawn(async move { l.handle(id, app).await });
            let (r, mut w) = tokio::io::split(ext);
            w.write_all(format!("{{\"type\":\"hello\",\"browser\":\"{name}\"}}\n").as_bytes()).await.unwrap();
            while !link.browser().is_some_and(|b| b.ends_with(name)) {
                tokio::task::yield_now().await;
            }
            ends.push((BufReader::new(r).lines(), w));
        }
        assert_eq!(link.browser().as_deref(), Some("Edge, Chrome"));
        let read = async |end: &mut (tokio::io::Lines<BufReader<_>>, _)| {
            serde_json::from_str::<Value>(&end.0.next_line().await.unwrap().unwrap()).unwrap()
        };
        let events = async || loop {
            let e = link.take_events();
            if !e.is_empty() {
                break e;
            }
            tokio::task::yield_now().await;
        };

        link.probe().unwrap();
        let id = read(&mut ends[0]).await["id"].clone();
        let no_tab = json!({"id":id, "type":"refused", "message":"화면 없음", "elsewhere":"tab"});
        ends[0].1.write_all(format!("{no_tab}\n").as_bytes()).await.unwrap();
        assert_eq!(read(&mut ends[1]).await, json!({"id":id, "type":"probe"}));
        let site =
            json!({"id":id, "type":"site", "company":"가상상사", "companyCode":"1000001", "year":2026, "tabId":7});
        ends[1].1.write_all(format!("{site}\n").as_bytes()).await.unwrap();
        assert_eq!(
            events().await,
            vec![Event::Site { company: "가상상사".into(), company_code: "1000001".into(), year: 2026, tab_id: 7 }]
        );
        link.run_scoped(Prior::default(), vec!["exits"], "가상상사".into(), 2026, 2026, 7, vec![]).unwrap();
        assert_eq!(read(&mut ends[1]).await["type"], "runScoped", "확인에 답한 브라우저에서 받는다");
        link.stop();
        assert_eq!(read(&mut ends[1]).await["type"], "cancel");

        // 두 곳 모두 없으면 권한이 꺼졌다는 이유를 알린다.
        link.probe().unwrap();
        for (n, why, elsewhere) in [(1, "권한 꺼짐", "access"), (0, "화면 없음", "tab")] {
            let id = read(&mut ends[n]).await["id"].clone();
            let msg = json!({"id":id, "type":"refused", "message":why, "elsewhere":elsewhere});
            ends[n].1.write_all(format!("{msg}\n").as_bytes()).await.unwrap();
        }
        assert_eq!(events().await, vec![Event::Refused("권한 꺼짐".into())]);

        let round = link.begin_diagnosis();
        assert_eq!(link.diagnose(round).len(), 2);
        assert_eq!(read(&mut ends[1]).await, json!({"type":"diagnose", "round":round}));
        for reply in [round + 1, round] {
            let msg = json!({"type":"diagnosis", "round":reply});
            ends[1].1.write_all(format!("{msg}\n").as_bytes()).await.unwrap();
        }
        while link.diagnose(round)[1].answer.is_none() {
            tokio::task::yield_now().await;
        }
        assert!(link.diagnose(round)[0].answer.is_none());
        assert_eq!(link.diagnose(round)[1].answer.as_ref().unwrap()["round"], round);
    }

    #[test]
    fn the_first_minute_is_connecting_not_a_failure() {
        let now = Instant::now();
        assert!(connecting(now));
        assert!(!connecting(now.checked_sub(Duration::from_secs(61)).unwrap()));
        started();
        assert_eq!(Link::default().waiting_text(), CONNECTING);
        assert!(Link::connected().0.waiting_text().contains("확인하는 중"));
    }

    #[test]
    fn the_open_screen_says_what_can_be_received() {
        let hr = json!({"access":true, "tabs":1, "mains":1, "asleep":false, "company":"가상상사", "year":2026, "gisu":null, "companyCode":""});
        let mut books = hr.clone();
        (books["year"], books["gisu"], books["companyCode"]) = (Value::Null, json!(16), json!("0000000"));
        let why = |v: &Value, want| match judge("Chrome", v, want).1 {
            Screen::Blocked(w) => w,
            other => panic!("{other:?}"),
        };
        assert!(matches!(judge("Chrome", &hr, Want::Payroll).1, Screen::Open(o) if o.year == Some(2026)));
        assert!(why(&books, Want::Payroll).contains("인사 메인화면"));
        assert!(matches!(judge("Chrome", &books, Want::Ledger).1, Screen::Open(o) if o.gisu == Some(16)));
        assert!(why(&hr, Want::Ledger).contains("기수"));
        let mut both = json!({"payroll": hr, "accounting": books});
        assert!(matches!(judge("Chrome", &both, Want::Payroll).1, Screen::Open(o) if o.year == Some(2026)));
        assert!(matches!(judge("Chrome", &both, Want::Ledger).1, Screen::Open(o) if o.gisu == Some(16)));
        both["payroll"]["mains"] = json!(2);
        assert!(why(&both, Want::Payroll).contains("여러 개"));
        assert!(matches!(judge("Chrome", &both, Want::Ledger).1, Screen::Open(_)));
        for (key, value, text) in [
            ("access", json!(false), "권한"),
            ("tabs", json!(0), "열린 위하고 화면이 없습니다"),
            ("mains", json!(0), "메인화면이 아닙니다"),
            ("mains", json!(2), "여러 개"),
            ("asleep", json!(true), "재워"),
            ("company", json!(""), "업체를 읽지"),
        ] {
            let mut v = hr.clone();
            v[key] = value;
            assert!(why(&v, Want::Payroll).contains(text), "{key}");
        }
    }

    #[test]
    fn the_browser_showing_the_company_is_the_one_asked_to_receive() {
        let (link, mut first) = Link::connected();
        let (tx, mut second) = tokio::sync::mpsc::unbounded_channel();
        link.state.lock().unwrap().connect(2, tx);
        assert_eq!(link.screen(Want::Payroll), Screen::Waiting);
        assert!(first.try_recv().is_err(), "인사말 전에는 묻지 않는다");
        let books = json!({"access":true, "tabs":1, "mains":1, "company":"가상상사", "gisu":16});
        let hr = json!({"access":true, "tabs":1, "mains":1, "company":"가상다른", "year":2026});
        {
            let mut s = link.state.lock().unwrap();
            for (c, v) in s.clients.iter_mut().zip([books, hr]) {
                c.version = Some("1".into());
                c.screen = Some((Instant::now(), v));
            }
        }
        for _ in 0..3 {
            assert!(matches!(link.screen(Want::Payroll), Screen::Open(o) if o.company == "가상다른"));
        }
        assert_eq!(first.try_recv().unwrap(), r#"{"type":"look"}"#);
        assert!(first.try_recv().is_err(), "그릴 때마다 묻지 않는다");
        second.try_recv().unwrap();
        link.probe().unwrap();
        assert!(second.try_recv().unwrap().contains("probe"));
        assert!(first.try_recv().is_err());
        link.look_again();
        assert_eq!(link.screen(Want::Payroll), Screen::Waiting);
    }

    #[tokio::test]
    async fn files_handed_over_during_a_run_are_saved_and_answered() {
        let dir = tempfile::tempdir().unwrap();
        let link = Arc::new(Link { received: dir.path().join("received"), ..Default::default() });
        let (app, ext) = tokio::io::duplex(1 << 16);
        let l = link.clone();
        let task = tokio::spawn(async move { l.handle(1, app).await });
        while link.browser().is_none() {
            tokio::task::yield_now().await;
        }
        let (r, mut w) = tokio::io::split(ext);
        let mut lines = BufReader::new(r).lines();
        let file = |id: u64, token: &str| json!({"type":"file", "id":id, "token":token, "path":"Taxass 급여자료/가상 2024/가상-202403.xlsx", "data":"UEs="});
        link.run_scoped(Prior::default(), vec!["monthly"], "가상상사".into(), 2024, 2024, 7, vec![3]).unwrap();
        let run: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(run["direct"], true);
        let mut bad = file(1, "b");
        bad["path"] = json!("../가상.xlsx");
        for m in [
            file(9, "늦은 답"),
            file(1, "a"),
            bad,
            json!({"type":"progress", "id":1, "kind":"monthly", "month":3, "state":"got"}),
        ] {
            w.write_all(format!("{m}\n").as_bytes()).await.unwrap();
        }
        let answers: Vec<Value> = [lines.next_line().await, lines.next_line().await]
            .map(|l| serde_json::from_str(&l.unwrap().unwrap()).unwrap())
            .into();
        assert_eq!(
            (&answers[0]["token"], &answers[1]["token"]),
            (&json!("a"), &json!("b")),
            "다른 요청에는 답하지 않는다"
        );
        let saved = PathBuf::from(answers[0]["file"].as_str().unwrap());
        assert_eq!(std::fs::read(&saved).unwrap(), b"PK");
        assert!(saved.starts_with(dir.path().join("received")) && answers[1]["file"].is_null());
        w.write_all(format!("{}\n", json!({"type":"done", "id":1, "files":[&saved]})).as_bytes()).await.unwrap();
        drop((w, lines));
        task.await.unwrap();
        let events = link.take_events();
        assert_eq!(events[0], Event::Progress { kind: "monthly".into(), month: 3, state: "got".into() });
        assert!(matches!(&events[1..], [Event::Done { files, .. }] if files[..] == [saved]), "{events:?}");
    }

    #[tokio::test]
    async fn disconnect_after_start_reports_failure() {
        let link = Arc::new(Link::default());
        let (app, mut ext) = tokio::io::duplex(4096);
        let l = link.clone();
        let task = tokio::spawn(async move { l.handle(1, app).await });
        while link.browser().is_none() {
            tokio::task::yield_now().await;
        }
        link.run_scoped(Prior::default(), vec!["monthly"], "가상상사".into(), 2024, 2024, 7, vec![3]).unwrap();
        let mut line = String::new();
        BufReader::new(&mut ext).read_line(&mut line).await.unwrap();
        ext.write_all(b"{\"id\":1,\"type\":\"started\"}\n").await.unwrap();
        drop(ext);
        task.await.unwrap();
        assert!(matches!(link.take_events().as_slice(), [Event::Started, Event::Failed(_)]));
    }

    #[tokio::test]
    async fn sends_run_and_collects_events_until_the_browser_leaves() {
        let link = Arc::new(Link::default());
        assert!(link.probe().is_err(), "연결 전에는 받기를 시킬 수 없다");
        let (app, ext) = tokio::io::duplex(1 << 16);
        let l = link.clone();
        let task = tokio::spawn(async move { l.handle(7, app).await });

        let (r, mut w) = tokio::io::split(ext);
        let mut lines = BufReader::new(r).lines();
        w.write_all(b"{\"type\":\"hello\",\"browser\":\"Chrome\"}\n").await.unwrap();
        // 연결이 잡힐 때까지 기다린 뒤 받기를 시킨다.
        while link.browser().as_deref() != Some("Chrome") {
            tokio::task::yield_now().await;
        }
        link.probe().unwrap();
        assert!(link.probe().is_err(), "아직 이전 확인 요청이 끝나지 않음");
        let probe: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(probe["type"], "probe");
        let probe_id = probe["id"].as_u64().unwrap();
        for msg in [
            json!({"type":"done","id":probe_id}),
            json!({"type":"site","company":"이전","year":2024,"tabId":9,"id":probe_id - 1}),
            json!({"type":"site","company":"가상상사","companyCode":"1000001","year":2024,"tabId":7,"id":probe_id}),
        ] {
            w.write_all(format!("{msg}\n").as_bytes()).await.unwrap();
        }
        loop {
            let events = link.take_events();
            if !events.is_empty() {
                assert_eq!(
                    events,
                    vec![Event::Site {
                        company: "가상상사".into(),
                        company_code: "1000001".into(),
                        year: 2024,
                        tab_id: 7
                    }]
                );
                break;
            }
            tokio::task::yield_now().await;
        }
        for months in [vec![], vec![7, 7], vec![0], vec![13]] {
            assert!(
                link.run_scoped(Prior::default(), vec!["monthly"], "가상상사".into(), 2024, 2024, 7, months).is_err()
            );
        }
        link.run_scoped(
            Prior { pay: true, daily: true, settlement: true, next_month: false },
            vec!["monthly", "exits"],
            "가상상사".into(),
            2024,
            2023,
            7,
            vec![0, 6, 7, 9],
        )
        .unwrap();
        let sent: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(sent["type"], "runScoped");
        assert_eq!(sent["company"], "가상상사");
        assert_eq!(sent["year"], 2024);
        assert_eq!(sent["target"], 2023);
        assert_eq!(sent["tabId"], 7);
        assert_eq!(sent["months"], json!([0, 6, 7, 9]));
        assert_eq!(sent["prior"], true);
        assert_eq!(sent["priorDaily"], true);
        assert_eq!(sent["settlement"], true);
        assert_eq!(sent["nextMonth"], false);
        assert_eq!(sent["kinds"], json!(["monthly", "exits"]));
        w.write_all(format!("{{\"id\":{},\"type\":\"started\"}}\n", sent["id"]).as_bytes()).await.unwrap();
        for msg in [
            json!({"type":"done","id":probe_id,"files":["stale.xlsx"]}),
            json!({"type":"done","id":sent["id"],"files":[],"todo":[],"results":{"exits":"none"}}),
        ] {
            w.write_all(format!("{msg}\n").as_bytes()).await.unwrap();
        }
        drop(w);
        drop(lines);
        task.await.unwrap();
        assert_eq!(
            link.take_events(),
            vec![
                Event::Started,
                Event::Done {
                    files: vec![],
                    todo: vec![],
                    empty: vec![],
                    results: [("exits".into(), "none".into())].into(),
                    notes: vec![],
                    trial: Trial::Unknown,
                    range: None,
                },
            ]
        );
        assert_eq!(link.browser(), None, "브라우저가 떠나면 연결 없음으로 돌아간다");
    }
}
