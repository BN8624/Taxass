//! 원천 자료를 월별 집계로 모은다. 원본 `Ledger` 클래스와 같은 순서·같은 규칙이다.
//!
//! 열 번호(c)는 결과 양식의 열(A=1 … X=24)과 같다.
//! 2 급여 인원, 3 지급액, 4 신고서, 5·6 급여 소득세·지방세, 7·8 퇴사 인원·누적급여,
//! 9·10 퇴사 소득세·지방세, 11 식대(제출비과세), 12 자가운전(미제출비과세),
//! 13~16 일용직, 17~20 사업소득, 21~24 기타소득(인원·지급액·소득세·지방세).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate, NaiveDateTime};
use regex::Regex;

use crate::interest::Payout;
use crate::review::{Employee, EmployeeMonth};
use crate::source::{BUSINESS, DAILY, EXITS, INTEREST, MONTHLY, OTHER, RETIREMENT, Sheet, TYPES, num};

pub const LABELS: [&str; 24] = [
    "월",
    "급여 인원",
    "급여 지급액",
    "신고서",
    "급여 소득세",
    "급여 지방세",
    "퇴사 인원",
    "퇴사 누적급여",
    "퇴사 소득세",
    "퇴사 지방세",
    "식대(제출)",
    "자가운전(미제출)",
    "일용 인원",
    "일용 지급액",
    "일용 소득세",
    "일용 지방세",
    "사업 인원",
    "사업 지급액",
    "사업 소득세",
    "사업 지방세",
    "기타 인원",
    "기타 지급액",
    "기타 소득세",
    "기타 지방세",
];

/// 결과 시트에 넣는 단일 칸(연말정산 세액, 연말 대조 등)
pub const EXTRA_KEYS: [&str; 13] =
    ["D13", "D20", "D1", "E1", "F1", "E2", "F2", "H22", "H23", "I23", "J23", "H24", "H25"];

fn read_extra<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<(&'static str, Option<i64>)>, D::Error> {
    let items: Vec<(String, Option<i64>)> = serde::Deserialize::deserialize(de)?;
    if items.iter().map(|(k, _)| k.as_str()).ne(EXTRA_KEYS) {
        return Err(serde::de::Error::custom("급여 집계 양식 버전이 다릅니다."));
    }
    Ok(EXTRA_KEYS.into_iter().zip(items.into_iter().map(|(_, v)| v)).collect())
}

pub type Grid = [[Option<i64>; 25]; 13];

/// 중도퇴사자 목록의 한 사람과 급여대장에서 찾은 퇴사월(마지막 등재월)
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    pub code: String,
    pub name: String,
    pub month: Option<u32>,
    /// 원천에 명시된 퇴사년월. 퇴직금 지급일은 퇴사일이 아니다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_month: Option<u32>,
    /// 익월지급에서 한 달 앞으로 옮기기 전의 정산월(같은 해일 때만). 급여대장에 이 달까지 있으면 이 달이 퇴사월이다. [PAY-D32]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_month: Option<u32>,
    pub employee: Option<String>,
    /// 퇴직소득 자료의 [퇴직금, 퇴직소득세, 퇴직지방소득세]. 자료가 없으면 None(빈칸).
    pub retirement: Option<[i64; 3]>,
    /// 퇴직소득 자료의 지급년월별 금액. 지급년월이 없는 자료와 예전 장부는 비어 있다. [PAY-D23]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub payments: Vec<RetirementPaid>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RetirementPaid {
    pub year: i32,
    pub month: u32,
    pub amounts: [i64; 3],
}

impl Exit {
    /// 급여대장의 마지막 등재월이 `last`인 사람의 명단 퇴사월 [PAY-D32]
    pub(crate) fn listed_month(&self, last: u32) -> Option<u32> {
        self.settled_month.filter(|m| *m == last).or(self.reported_month)
    }

    /// 명단의 퇴사월과 급여대장 마지막 등재월이 다르면 (명단 퇴사월, 마지막 등재월). 둘은 같아야 한다.
    pub fn month_conflict(&self, employees: &[Employee]) -> Option<(u32, u32)> {
        let last = *self.match_employee(employees)?.listed().last()?;
        let reported = self.listed_month(last)?;
        (reported != last).then_some((reported, last))
    }

    pub(crate) fn match_employee<'a>(&self, employees: &'a [Employee]) -> Option<&'a Employee> {
        unique(
            employees
                .iter()
                .filter(|e| if self.code.is_empty() { e.name == self.name } else { same_code(&e.code, &self.code) }),
        )
    }

    pub(crate) fn same_person(&self, other: &Self) -> bool {
        same_code(&self.code, &other.code) || (self.code.is_empty() && other.code.is_empty() && self.name == other.name)
    }

    fn record_date(&mut self, s: &Sheet, row: u32, cols: &[u32], year: i32) -> Result<(), String> {
        for &col in cols {
            let text = s.at(row, col).trim();
            if text.is_empty() || text == "-" {
                continue;
            }
            let (y, m) = parse_year_month(text, s.date1904).ok_or_else(|| s.err(row, "퇴사일을 확인하세요."))?;
            if y != year || self.reported_month.is_some_and(|prev| prev != m) {
                return Err(s.err(row, "퇴사일의 연도 또는 퇴사월이 일치하지 않습니다."));
            }
            self.reported_month = Some(m);
        }
        Ok(())
    }
}

fn exit_date_columns(s: &Sheet) -> Vec<u32> {
    ["퇴사일", "퇴직일", "퇴사일자", "퇴직일자", "퇴사년월", "퇴직년월"]
        .iter()
        .map(|key| s.header(1, key))
        .filter(|&c| c > 0)
        .collect()
}

/// 반기 신고 표에서 한 소득의 계 경계(각 계의 마지막 귀속월). 원천징수이행상황신고는 반기마다 지급 1~6월분과
/// 지급 7~12월분을 내므로, 귀속월로 놓은 표에서 상반기 계는 1~5월(익월지급) 또는 1~6월(당월지급)이고 하반기 계는
/// 그 다음 달부터 11월 또는 12월까지다. 11월에서 끝나면 12월(다음 해 1월 지급)은 계 뒤에 따로 둔다.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Halves {
    pub first: usize,
    pub second: usize,
}

impl Halves {
    /// 귀속월 = 지급월: 1~6, 계, 7~12, 계
    pub const SAME_MONTH: Halves = Halves { first: 6, second: 12 };
    /// 다음 달 지급: 1~5, 계, 6~11, 계, 12
    pub const NEXT_MONTH: Halves = Halves { first: 5, second: 11 };

    /// 귀속월(0은 전년도 이전 귀속분)이 들어가는 신고: 1 상반기, 2 하반기, 3 다음 해 상반기
    pub fn half(self, month: usize) -> u8 {
        if month <= self.first {
            1
        } else if month <= self.second {
            2
        } else {
            3
        }
    }
}

/// 귀속년월과 지급월이 다른 건이 있는 사업·기타소득(표는 늘 귀속월 기준이고, 반기 계의 경계를 지급일로 정한다)
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct PaidLater {
    pub halves: Halves,
    /// 귀속년월과 지급월이 다른 건수
    pub differing: usize,
    /// 12월 귀속분을 다음 해 1월에 지급한 건수(자료를 1월~다음 해 1월 지급분으로 내려받았을 때)
    pub next_january: usize,
    /// 지급 반기와 놓인 계가 다른 건(한 귀속월이 두 반기로 나뉘어 지급된 경우 등)
    pub crossing: Vec<Moved>,
}

/// 사업·기타소득 한 건(귀속년월, 지급일, 지급액)
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct Moved {
    pub year: i32,
    pub month: u32,
    pub paid: NaiveDate,
    pub amount: i64,
    /// 소득세·지방소득세. 저장하지 않던 때 받은 건은 None [PAY-D23]
    #[serde(default)]
    pub taxes: Option<[i64; 2]>,
}

/// 반기 계의 경계를 지급일로 정한다. 경계 달(6월·12월) 귀속분을 그 반기 안에 준 건이 다음 신고로 넘겨 준 건보다
/// 많으면 그 달까지(1~6월·7~12월), 아니면 그 전 달까지(1~5월·6~11월)다. 같거나 없으면 익월지급으로 본다(이 소득엔
/// 귀속과 지급이 다른 건이 있다). 한 귀속월을 두 신고에 나눠 줬으면 적은 쪽이 확인할 건(`crossing`)이 된다.
fn halves_of(items: &[(usize, u8, Moved)]) -> Halves {
    let end = |month: usize, here: u8| {
        let count = |half: u8| items.iter().filter(|(ar, h, _)| *ar == month && *h == half).count();
        if count(here) > count(here + 1) { month } else { month - 1 }
    };
    Halves { first: end(6, 1), second: end(12, 2) }
}

/// 전년도 연말정산현황(계속근무자)의 합계. 이 해 2월 신고분 연말정산(신고서 A04)이다. [PAY-D21]
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct Settlement {
    pub people: i64,
    /// 총급여(종전 근무지 포함)
    pub pay: i64,
    /// 제출비과세(현 + 종전). 신고서 A04 총지급액에는 총급여와 함께 들어간다.
    pub untaxed: i64,
    /// 차감소득세·차감지방소득세
    pub tax: i64,
    pub local: i64,
    /// 사원코드와 주현소득세(기납부)·차감소득세·차감지방소득세. 예전 장부에는 없다. [PAY-D29]
    #[serde(default)]
    pub each: Vec<(String, [i64; 3])>,
}

impl Settlement {
    pub(crate) fn read(s: &Sheet) -> Result<Self, String> {
        let (no, code) = (s.need(1, "No")?, s.need(1, "사원코드")?);
        let (pay, tax, local) = (s.need(1, "총급여")?, s.need(1, "차감소득세")?, s.need(2, "차감지방소득세")?);
        let untaxed = [(0, s.need(1, "제출비과세(현)")?), (2, s.need(3, "제출비과세(종전+납세)")?)];
        let prepaid = s.header(1, "주현소득세");
        let settled = s.need(3, "정산년월")?;
        let of = |row: u32, people: i64| -> Result<Self, String> {
            let mut sum = 0;
            for (line, col) in untaxed {
                sum += s.money(row + line, col, false)?;
            }
            // 위하고는 0인 합계를 빈칸으로 쓴다. 빠진 값은 총계와 어긋나 드러난다.
            Ok(Self {
                people,
                pay: s.money(row, pay, false)?,
                untaxed: sum,
                tax: s.money(row, tax, false)?,
                local: s.money(row + 1, local, false)?,
                each: vec![],
            })
        };
        let (mut out, mut total) = (Self::default(), None);
        for row in s.rows_after(3) {
            let id = s.at(row, code).split_whitespace().collect::<String>();
            if id == "총계" {
                total = Some(of(row, 0)?);
            } else if !id.is_empty() && s.at(row, no).parse::<u32>().is_ok() {
                // 전년도 중이나 올해 2월까지 정산한 것만 전년도 연말정산이다. 도우미도 이 범위로 묻는다. [PAY-D21]
                match parse_year_month(s.at(row + 2, settled).trim(), s.date1904) {
                    Some((y, m)) if y == s.payroll_year || (y == s.payroll_year + 1 && m <= 2) => {}
                    _ => {
                        return Err(s.err(
                            row + 2,
                            &format!("정산년월이 {}년 연말정산이 아닙니다. 원천을 확인하세요.", s.payroll_year),
                        ));
                    }
                }
                let one = of(row, 1)?;
                out.people += 1;
                out.pay += one.pay;
                out.untaxed += one.untaxed;
                out.tax += one.tax;
                out.local += one.local;
                if prepaid > 0 {
                    let sums = [s.money(row, prepaid, false)?, one.tax, one.local];
                    out.each.push((s.at(row, code).to_string(), sums));
                }
            }
        }
        if total != Some(Self { people: 0, each: vec![], ..out.clone() }) {
            return Err("연말정산현황의 사원별 금액과 총계가 다릅니다. 원천을 확인하세요.".into());
        }
        Ok(out)
    }
}

/// 위하고 연말정산현황 엑셀의 한 사람
pub(crate) struct Settled {
    pub code: String,
    pub name: String,
    pub year: i32,
    pub month: u32,
    /// 급여총액(현). 비과세와 상여는 뺀 값이라 실제 받은 급여보다 크지 않다.
    pub gross: i64,
}

impl Sheet {
    /// 위하고 연말정산현황 모양의 사람들. 다른 모양이면 비어 있다.
    pub(crate) fn settled(&self) -> Result<Vec<Settled>, String> {
        let (no, code) = (self.header(1, "No"), self.header(1, "사원코드"));
        let (name, month) = (self.header(2, "사원명"), self.header(3, "정산년월"));
        let gross = self.header(1, "급여총액(현)");
        if [no, code, name, month, gross].contains(&0) {
            return Ok(vec![]);
        }
        let mut out = vec![];
        for row in self.rows_after(3) {
            if self.at(row, no).parse::<u32>().is_err() || self.at(row, code).is_empty() {
                continue;
            }
            let (year, m) = parse_year_month(self.at(row + 2, month).trim(), self.date1904)
                .ok_or_else(|| self.err(row + 2, "정산년월을 확인하세요."))?;
            out.push(Settled {
                code: self.at(row, code).into(),
                name: self.at(row + 1, name).into(),
                year,
                month: m,
                gross: self.money(row, gross, false)?,
            });
        }
        Ok(out)
    }
}

/// 같은 사원코드인지(앞의 0은 보지 않는다)
pub(crate) fn same_code(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && a.trim_start_matches('0') == b.trim_start_matches('0')
}

/// 코드가 없는 쪽을 성명으로 대조할 때는 후보가 한 명이어야 한다.
fn unique<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct Ledger {
    /// `[월][열]`. 0열은 쓰지 않는다. 0행은 전년도 12월(귀속) 급여대장(익월지급용, 넣었을 때만)과 사업·기타소득의
    /// 전년도 이전 귀속분(있을 때만). 사업·기타소득도 귀속월 기준이다.
    pub v: Grid,
    /// `EXTRA_KEYS` 순서의 단일 칸 값
    #[serde(deserialize_with = "read_extra")]
    pub extra: Vec<(&'static str, Option<i64>)>,
    pub notes: Vec<String>,
    /// 급여대장 파일명의 사업장명(`사업장명-YYYYMM.xlsx`)
    pub employer: String,
    /// 중도퇴사자 목록(퇴사월 순)
    pub exits: Vec<Exit>,
    /// 중도퇴사자 목록 파일을 넣었는지(비어 있어도 대조한다)
    pub exits_given: bool,
    /// 퇴직소득 자료에 있지만 중도퇴사자 목록에 없는 사람(코드, 성명)
    pub retirement_unmatched: Vec<(String, String)>,
    /// 반기 신고면 true(반기별 집계), 월별 신고면 false(월별 집계). 결과 엑셀의 시트 모양을 정한다.
    pub semiannual: bool,
    /// 급여를 다음 달에 지급(귀속월 ≠ 지급월)하면 true. 반기 신고에서만 쓴다. 급여 열은 귀속월 기준으로 두고
    /// 맨 위에 전년도 12월(귀속) 한 줄(`v[0]`)을 더하며, 반기 계는 1~5월·6~11월이 된다.
    pub deferred: bool,
    /// 월별 신고의 익월지급. 달마다 귀속월로 신고하므로 묶음은 그대로고 중도퇴사자의 정산년월만 한 달 앞으로 읽는다. [PAY-D27]
    #[serde(default)]
    pub monthly_deferred: bool,
    /// 일용직을 급여 귀속월과 같은 달로 묶어 신고한다. 익월지급이면 늘 true다. false인 익월지급 장부는 기준을 통일하기
    /// 전에 지급월대로 마감한 것뿐이다(`Book::unify_daily`). [PAY-D19]
    #[serde(default)]
    pub daily_follows: bool,
    pub year: i32,
    pub day_records: i64,
    pub biz_records: i64,
    pub other_records: i64,
    pub continuing_meals: i64,
    pub continuing_taxable_pay: i64,
    pub has_daily: bool,
    pub has_business: bool,
    pub has_other: bool,
    /// 사업소득(0)·기타소득(1)에 귀속년월과 지급월이 다른 건이 있을 때 그 반기 계 경계와 확인할 건
    pub paid_later: [Option<PaidLater>; 2],
    /// `[월][소득세·지방세]`: 급여대장의 월 세목 합계(퇴사분 포함)
    pub net: [[Option<i64>; 2]; 13],
    /// 급여대장에 나온 사원(처음 나온 순서)
    pub employees: Vec<Employee>,
    /// 급여가 없는 달로 확인해 급여 칸을 0으로 넣은 월(급여대장 파일 없이 집계한 달)
    pub no_pay: Vec<u32>,
    /// 이자배당소득(귀속월 순). 예전 장부에는 없다.
    #[serde(default)]
    pub payouts: Vec<Payout>,
    /// 전년도 연말정산. 받지 않았으면 None [PAY-D21]
    #[serde(default)]
    pub settlement: Option<Settlement>,
}

static RE_ID_SEPARATORS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s-]").unwrap());
static RE_YEAR_MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})[-./]?(\d{1,2})$").unwrap());
static RE_SERIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4,5}(\.\d+)?$").unwrap());
static RE_DATE_LOOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})([-/])(\d{1,2})[-/](\d{1,2})$").unwrap());
static RE_DATE_DOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})\.(\d{2})\.(\d{2})$").unwrap());
static RE_DATE_COMPACT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})(\d{2})(\d{2})$").unwrap());
static RE_DATE_TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2}):(\d{2})$").unwrap());

/// 원본이 받는 지급일 형식: 엑셀 일련번호, `yyyy-M-d`, `yyyy/M/d`, `yyyy.MM.dd`, `yyyyMMdd`, 날짜·시각
pub(crate) fn parse_pay_date(v: &str, date1904: bool) -> Option<NaiveDate> {
    if RE_SERIAL.is_match(v) {
        let serial: f64 = v.parse().ok()?;
        let serial = serial + if date1904 { 1462.0 } else { 0.0 };
        let base = NaiveDate::from_ymd_opt(1899, 12, 30)?;
        return base.checked_add_signed(chrono::Duration::days(serial.floor() as i64));
    }
    let ymd = |y: &str, m: &str, d: &str| NaiveDate::from_ymd_opt(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    if let Some(c) = RE_DATE_LOOSE.captures(v) {
        // `yyyy-M-d`와 `yyyy/M/d`: 구분자는 앞뒤가 같아야 한다.
        let sep = &c[2];
        let second_sep = v[c.get(3)?.end()..].chars().next()?;
        if second_sep.to_string() != sep {
            return None;
        }
        return ymd(&c[1], &c[3], &c[4]);
    }
    if let Some(c) = RE_DATE_DOT.captures(v).or_else(|| RE_DATE_COMPACT.captures(v)) {
        return ymd(&c[1], &c[2], &c[3]);
    }
    if let Some(c) = RE_DATE_TIME.captures(v) {
        let date = ymd(&c[1], &c[2], &c[3])?;
        let t = chrono::NaiveTime::from_hms_opt(c[4].parse().ok()?, c[5].parse().ok()?, c[6].parse().ok()?)?;
        return Some(NaiveDateTime::new(date, t).date());
    }
    None
}

/// 귀속년월(`yyyy-MM`, `yyyyMM`, `yyyy.MM`, 날짜)을 (연, 월)로
pub(crate) fn parse_year_month(v: &str, date1904: bool) -> Option<(i32, u32)> {
    if let Some(c) = RE_YEAR_MONTH.captures(v) {
        let (y, m): (i32, u32) = (c[1].parse().ok()?, c[2].parse().ok()?);
        // 다섯 자리 숫자는 `20243` 같은 연월이 아니면 날짜 칸의 일련번호(45352)다.
        let serial = v.len() == 5 && v.bytes().all(|b| b.is_ascii_digit()) && !(1900..2100).contains(&y);
        if serial {
            return parse_pay_date(v, date1904).map(|d| (d.year(), d.month()));
        }
        return (1..=12).contains(&m).then_some((y, m));
    }
    parse_pay_date(v, date1904).map(|d| (d.year(), d.month()))
}

/// .NET `Int32.TryParse`: 앞뒤 공백과 앞쪽 부호를 허용한다.
fn parse_int(s: &str) -> Option<i64> {
    let t = s.trim();
    let body = t.strip_prefix(['+', '-']).unwrap_or(t);
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let v: i64 = t.parse().ok()?;
    if v < i64::from(i32::MIN) || v > i64::from(i32::MAX) {
        return None;
    }
    Some(v)
}

impl Ledger {
    pub(crate) fn empty() -> Self {
        Self {
            v: [[None; 25]; 13],
            extra: EXTRA_KEYS.iter().map(|k| (*k, None)).collect(),
            notes: Vec::new(),
            employer: String::new(),
            exits: Vec::new(),
            exits_given: false,
            retirement_unmatched: Vec::new(),
            semiannual: true,
            deferred: false,
            monthly_deferred: false,
            daily_follows: false,
            year: 0,
            day_records: 0,
            biz_records: 0,
            other_records: 0,
            continuing_meals: 0,
            continuing_taxable_pay: 0,
            has_daily: false,
            has_business: false,
            has_other: false,
            paid_later: [None, None],
            net: [[None; 2]; 13],
            employees: Vec::new(),
            no_pay: Vec::new(),
            payouts: Vec::new(),
            settlement: None,
        }
    }

    /// 2월 급여대장에 적힌 그 사람의 연말정산소득세. 없으면 0 [PAY-D29]
    pub(crate) fn first_settled(&self, code: &str) -> i64 {
        let e = self.employees.iter().find(|e| same_code(&e.code, code));
        e.and_then(|e| e.months[crate::filing::SETTLEMENT_MONTH]).map_or(0, |m| m.annual)
    }

    pub fn extra(&self, key: &str) -> Option<i64> {
        self.extra.iter().find(|(k, _)| *k == key).and_then(|(_, v)| *v)
    }

    pub fn set_extra(&mut self, key: &str, value: Option<i64>) {
        if let Some((_, v)) = self.extra.iter_mut().find(|(k, _)| *k == key) {
            *v = value;
        }
    }

    /// 확인 사항을 더한다. 같은 문구는 한 번만 넣는다.
    pub(crate) fn note(&mut self, message: String) {
        if !self.notes.contains(&message) {
            self.notes.push(message);
        }
    }

    fn add_extra(&mut self, key: &str, value: i64) {
        let cur = self.extra(key).unwrap_or(0);
        self.set_extra(key, Some(cur + value));
    }

    /// 열의 연간 합계(빈칸은 0)
    pub fn annual(&self, c: usize) -> i64 {
        (1..=12).map(|m| self.v[m][c].unwrap_or(0)).sum()
    }

    fn add(&mut self, m: usize, c: usize, v: i64) -> Result<(), String> {
        let cur = self.v[m][c].unwrap_or(0);
        self.v[m][c] = Some(cur.checked_add(v).ok_or("금액 합계가 너무 큽니다.")?);
        Ok(())
    }

    /// 원천 파일들로 집계한다. 월별 급여대장 12개가 필요하고, 다른 소득 자료는 유형별로 1개까지다.
    /// 익월지급용 전년도 12월 급여대장을 더 넣을 수 있다(`v[0]`).
    pub fn build(sources: &[Sheet]) -> Result<Ledger, String> {
        Self::build_with_no_pay(sources, &[])
    }

    /// `build`와 같되, `no_pay`의 달은 급여가 없는 달로 보고 급여 칸을 0으로 넣는다.
    /// 급여대장과 `no_pay`가 합쳐 1~12월이어야 한다. 급여대장이 하나도 없으면 업체·연도는
    /// Taxass가 붙인 파일 이름(`업체-유형-연도`)에서 읽는다.
    pub fn build_with_no_pay(sources: &[Sheet], no_pay: &[u32]) -> Result<Ledger, String> {
        let mut monthly: Vec<&Sheet> = sources.iter().filter(|s| s.kind == MONTHLY).collect();
        let year = monthly.iter().map(|s| s.payroll_year).max().unwrap_or(0);
        let is_prior = |s: &Sheet| s.payroll_year == year - 1 && s.month == 12;
        let prior: Vec<&Sheet> = monthly.iter().copied().filter(|s| is_prior(s)).collect();
        monthly.retain(|s| !is_prior(s));
        monthly.sort_by_key(|s| s.month);
        let distinct: HashSet<u32> = monthly.iter().map(|s| s.month).collect();
        let empty: HashSet<u32> = no_pay.iter().copied().collect();
        if no_pay.iter().any(|m| !(1..=12).contains(m)) || empty.len() != no_pay.len() {
            return Err("급여 없는 달은 1~12월 중에서 한 번씩만 고르세요.".into());
        }
        if let Some(m) = distinct.intersection(&empty).min() {
            return Err(format!("{m}월은 급여대장이 있어 급여 없는 달로 볼 수 없습니다."));
        }
        let count = |kind: &str| sources.iter().filter(|s| s.kind == kind).count();
        if monthly.len() + no_pay.len() != 12
            || distinct.len() + empty.len() != 12
            || count(DAILY) > 1
            || count(BUSINESS) > 1
            || count(OTHER) > 2
            || count(EXITS) > 1
            || count(RETIREMENT) > 1
            || count(INTEREST) > 2
            || sources.iter().any(|s| !TYPES.contains(&s.kind))
        {
            return Err(
                "월별 급여대장 1~12월을 선택하세요. 일용직·사업소득·기타소득 자료는 유형별로 1개까지 추가할 수 있습니다."
                    .into(),
            );
        }
        if monthly.iter().any(|s| s.payroll_year != monthly[0].payroll_year || s.employer != monthly[0].employer) {
            return Err("월별 급여대장의 사업장 또는 연도가 서로 다릅니다.".into());
        }
        let mut data = Ledger::empty();
        if let Some(first) = monthly.first() {
            data.year = first.payroll_year;
            data.employer = first.employer.clone();
        } else {
            // 급여대장이 없는 업체: Taxass가 붙인 이름에서 업체·연도를 읽고, 서로 같아야 한다.
            let named: Vec<&Sheet> = sources.iter().filter(|s| s.payroll_year != 0).collect();
            let Some(first) = named.first() else {
                return Err(
                    "급여대장이 없으면 연도를 알 수 없습니다. 위하고에서 받은 파일(업체-유형-연도.xlsx)을 넣어 주세요."
                        .into(),
                );
            };
            if named.iter().any(|s| s.payroll_year != first.payroll_year || s.employer != first.employer) {
                return Err("넣은 자료의 업체 또는 연도가 서로 다릅니다.".into());
            }
            if named.len() != sources.len() {
                return Err(
                    "급여대장이 없을 때는 위하고에서 받은 이름(업체-유형-연도.xlsx) 그대로의 파일만 넣어 주세요."
                        .into(),
                );
            }
            data.year = first.payroll_year;
            data.employer = first.employer.clone();
        }
        data.read_months(
            &monthly,
            |_| true,
            |_, m, refund| if m < 12 || refund { ExitCall::Inferred } else { ExitCall::Stay },
        )?;
        let mut no_pay = no_pay.to_vec();
        no_pay.sort_unstable();
        for &m in &no_pay {
            let m = m as usize;
            for c in [2, 3, 5, 6, 7, 8, 9, 10, 11, 12] {
                data.v[m][c] = Some(0);
            }
            data.net[m] = [Some(0), Some(0)];
        }
        if no_pay.len() == 12 {
            data.note("급여대장이 없는 업체로 보고 1~12월 급여를 0으로 집계했습니다.".into());
        } else if !no_pay.is_empty() {
            let list: Vec<String> = no_pay.iter().map(|m| format!("{m}월")).collect();
            data.note(format!("{}은 급여가 없는 달로 보고 급여를 0으로 집계했습니다.", list.join("·")));
        }
        data.no_pay = no_pay;
        if let Some(prior) = prior.first() {
            if prior.employer != data.employer {
                return Err("월별 급여대장의 사업장 또는 연도가 서로 다릅니다.".into());
            }
            data.read_prior_december(prior)?;
        }
        if let Some(daily) = sources.iter().find(|s| s.kind == DAILY) {
            data.has_daily = true;
            data.daily(daily)?;
        }
        if let Some(business) = sources.iter().find(|s| s.kind == BUSINESS) {
            data.has_business = true;
            data.income(&[business], false)?;
        }
        let other: Vec<&Sheet> = sources.iter().filter(|s| s.kind == OTHER).collect();
        if !other.is_empty() {
            data.has_other = true;
            data.income(&other, true)?;
        }
        if let Some(exits) = sources.iter().find(|s| s.kind == EXITS) {
            data.read_exits(exits)?;
        }
        if let Some(retirement) = sources.iter().find(|s| s.kind == RETIREMENT) {
            data.read_retirement(retirement)?;
        }
        let interest: Vec<&Sheet> = sources.iter().filter(|s| s.kind == INTEREST).collect();
        if !interest.is_empty() {
            data.read_interest(&interest, false)?;
        }
        Ok(data)
    }

    /// 중도퇴사자 목록의 사원을 사원코드로 급여대장에서 찾아 퇴사월을 붙인다. 사원코드가 빈 행은 건너뛴다.
    /// 퇴사월은 원본 규칙으로 추정한 퇴사월, 없으면 마지막 등재월이다.
    pub(crate) fn read_exits(&mut self, s: &Sheet) -> Result<(), String> {
        if s.header(3, "정산년월") > 0 {
            return self.read_settlements(s);
        }
        let code_col = s.need(1, "Code")?;
        let name_col = s.need(1, "사원명")?;
        let date_cols = exit_date_columns(s);
        let mut exits = Vec::new();
        for row in s.rows_after(1) {
            let code = s.at(row, code_col).to_string();
            let name = s.at(row, name_col).to_string();
            // 사원코드는 비어 있을 수 없다. 빈 줄은 맨 아래 합계 줄 등이다(read_retirement와 같은 규칙).
            if code.is_empty() {
                continue;
            }
            let mut exit = Exit {
                code,
                name,
                month: None,
                reported_month: None,
                settled_month: None,
                employee: None,
                retirement: None,
                payments: vec![],
            };
            exit.record_date(s, row, &date_cols, self.year)?;
            exits.push(exit);
        }
        self.set_exits(exits);
        Ok(())
    }

    /// 위하고 '연말정산현황 > 중도퇴직자 연말정산현황'(정산년월 1~12월) 엑셀. 한 사람이 세 줄이다:
    /// 사원코드 / 사원명 / 정산년월. 사원코드가 빈 묶음은 정산월별 합계, 맨 아래 '총 계' 묶음은 전체 합계다.
    /// 정산년월이 퇴사월이다. 익월지급이면 정산년월은 귀속월의 다음 달이므로 한 달 앞으로 옮긴다.
    /// 퇴사한 달에 바로 정산한 사람은 옮기기 전의 달이 맞으므로 `settled_month`에 남긴다. [PAY-D32]
    /// 익월지급의 정산년월 1월은 전년도 12월 퇴사자이고 이 해 명단이 아니다.
    fn read_settlements(&mut self, s: &Sheet) -> Result<(), String> {
        let no_col = s.need(1, "No")?;
        let code_col = s.need(1, "사원코드")?;
        let name_col = s.need(2, "사원명")?;
        let month_col = s.need(3, "정산년월")?;
        let mut exits = Vec::new();
        for row in s.rows_after(3) {
            let code = s.at(row, code_col).to_string();
            if s.at(row, no_col).parse::<u32>().is_err() || code.is_empty() {
                continue;
            }
            let text = s.at(row + 2, month_col).trim();
            let (y, m) = parse_year_month(text, s.date1904).ok_or_else(|| s.err(row + 2, "정산년월을 확인하세요."))?;
            let settled = (self.pays_next_month() && y == self.year).then_some(m);
            let (y, m) = if self.pays_next_month() { if m == 1 { (y - 1, 12) } else { (y, m - 1) } } else { (y, m) };
            if self.pays_next_month() && y == self.year - 1 && m == 12 {
                continue;
            }
            if y != self.year {
                return Err(s.err(row + 2, "정산년월의 연도가 일치하지 않습니다."));
            }
            let name = s.at(row + 1, name_col).to_string();
            exits.push(Exit {
                code,
                name,
                month: None,
                reported_month: Some(m),
                settled_month: settled,
                employee: None,
                retirement: None,
                payments: vec![],
            });
        }
        self.set_exits(exits);
        Ok(())
    }

    fn set_exits(&mut self, mut exits: Vec<Exit>) {
        for exit in &mut exits {
            if let Some(found) = exit.match_employee(&self.employees) {
                exit.month = found.inferred_exit.or_else(|| found.listed().last().copied());
                exit.employee = Some(found.code.clone());
            }
        }
        exits.sort_by_key(|e| e.month.unwrap_or(13));
        self.exits = exits;
        self.exits_given = true;
    }

    /// 퇴직소득 자료의 퇴직금·소득세·지방소득세를 중도퇴사자 목록의 사람에게 붙인다(사원코드, 없으면 성명).
    /// 사원코드가 빈 행(맨 아래 순인원 합계 등)은 건너뛴다.
    pub(crate) fn read_retirement(&mut self, s: &Sheet) -> Result<(), String> {
        let code_col = s.need(1, "Code")?;
        let name_col = s.need(1, "사원명")?;
        let date_cols = exit_date_columns(s);
        let paid_col = s.header(1, "지급년월");
        let cols = [s.need(1, "퇴직금")?, s.need(1, "소득세")?, s.need(1, "지방소득세")?];
        let rows = s.rows_after(1);
        // 같은 이름으로 서로 다른 사원코드가 들어오면 성명만으로 금액을 합치지 않는다.
        let mut codes_by_name: HashMap<&str, HashSet<&str>> = HashMap::new();
        for &row in &rows {
            let code = s.at(row, code_col);
            if !code.is_empty() {
                codes_by_name.entry(s.at(row, name_col)).or_default().insert(code.trim_start_matches('0'));
            }
        }
        for row in rows {
            let code = s.at(row, code_col).to_string();
            let name = s.at(row, name_col).to_string();
            if code.trim().is_empty() {
                let label = name.split_whitespace().collect::<String>();
                if !label.is_empty()
                    && !matches!(label.as_str(), "합계" | "총계" | "소계")
                    && cols.iter().any(|&c| !s.at(row, c).trim().is_empty())
                {
                    return Err(s.err(row, "퇴직금 개인행의 사원코드가 없습니다. 원천을 확인하세요."));
                }
                continue;
            }
            let values = [s.money(row, cols[0], false)?, s.money(row, cols[1], false)?, s.money(row, cols[2], false)?];
            let mut codes = self.exits.iter().enumerate().filter(|(_, x)| same_code(&x.code, &code)).peekable();
            let found = if codes.peek().is_some() {
                unique(codes)
            } else if !name.is_empty() && codes_by_name[name.as_str()].len() == 1 {
                unique(self.exits.iter().enumerate().filter(|(_, x)| x.name == name)).filter(|(_, x)| {
                    x.code.is_empty()
                        && match &x.employee {
                            Some(c) => same_code(c, &code),
                            None => !self.employees.iter().any(|e| e.name == name),
                        }
                })
            } else {
                None
            };
            match found {
                Some((i, _)) => {
                    self.exits[i].record_date(s, row, &date_cols, self.year)?;
                    let total = self.exits[i].retirement.get_or_insert([0; 3]);
                    for (t, v) in total.iter_mut().zip(values) {
                        *t += v;
                    }
                    let paid = if paid_col > 0 { s.at(row, paid_col).trim() } else { "" };
                    if !paid.is_empty() {
                        let (year, month) = parse_year_month(paid, s.date1904)
                            .ok_or_else(|| s.err(row, "퇴직소득의 지급년월을 확인하세요."))?;
                        self.exits[i].payments.push(RetirementPaid { year, month, amounts: values });
                    }
                }
                None => self.retirement_unmatched.push((code, name)),
            }
        }
        Ok(())
    }

    /// 전년도 12월(귀속) 급여대장이 있는지(익월지급 결과에 꼭 필요)
    pub fn has_prior_december(&self) -> bool {
        self.v[0][3].is_some()
    }

    /// 급여대장(급여 없음 확인 포함)·중도퇴사자가 하나라도 있으면 true. false면 결과표에서 급여 열(B~L)과
    /// 급여 전용 아래 행(22~27)을 숨기고, 전년도 12월 줄도 요구하지 않는다.
    pub fn has_salary(&self) -> bool {
        (0..=12).any(|m| self.v[m][3].is_some()) || !self.exits.is_empty()
    }

    /// 신고 주기와 상관없이 급여를 다음 달에 지급하는지
    pub fn pays_next_month(&self) -> bool {
        self.deferred || self.monthly_deferred
    }

    /// 일용직도 전년도 12월, 1~5월, 6~11월, 12월로 묶는지 [PAY-D19]
    pub fn daily_follows_pay(&self) -> bool {
        self.semiannual && self.deferred && self.daily_follows
    }

    pub fn needs_prior_december(&self) -> bool {
        self.deferred && !self.has_prior_december() && self.has_salary()
    }

    /// 익월지급 업체의 전년도 12월(귀속) 급여대장을 `v[0]`에 모은다. 결과 시트 맨 위 한 줄로만 쓰고
    /// 계·총계에는 넣지 않는다. 퇴사 추정은 12월 규칙과 같다: 올해 대장에 다시 나오지 않고 일반 세목에
    /// 음수 환급이 있으면 중도퇴사(G·I·J열). 누적 지급액(H열)은 전년도 자료가 없어 비운다.
    pub(crate) fn read_prior_december(&mut self, s: &Sheet) -> Result<(), String> {
        let label = "전년도 12월 급여대장";
        let code = s.need(1, "사원코드")?;
        let name = s.need(1, "사원명")?;
        let pay = s.need(2, "지급액계")?;
        let meal = s.header(2, "식대");
        let mut driving: Vec<u32> = Vec::new();
        for c in [s.header(2, "자가운전"), s.header(2, "자가운전보조비")] {
            if c > 0 && !driving.contains(&c) {
                driving.push(c);
            }
        }
        let taxes = [s.need(2, "소득세")?, s.need(2, "지방소득세")?];
        let current: HashSet<&str> = self.employees.iter().map(|e| e.code.as_str()).collect();
        let mut ids: HashSet<String> = HashSet::new();
        let (mut paid, mut count, mut meals, mut vehicles, mut leavers) = (0i64, 0i64, 0i64, 0i64, 0i64);
        let (mut combined, mut exit) = ([0i64; 2], [0i64; 2]);
        let mut total = 0u32;
        for row in s.rows_after(2) {
            let id = s.at(row, code).to_string();
            if id.replace(' ', "") == "합계" {
                if total != 0 {
                    return Err(s.err(row, "합계 행이 중복됐습니다."));
                }
                total = row;
                continue;
            }
            if id.is_empty() || s.at(row, name).is_empty() || !ids.insert(id.clone()) {
                return Err(s.err(row, "사원코드·성명 또는 중복 행을 확인하세요."));
            }
            let gross = s.money(row, pay, true)?;
            paid += gross;
            if gross > 0 {
                count += 1;
            }
            meals += s.money(row, meal, false)?;
            for &c in &driving {
                vehicles += s.money(row, c, false)?;
            }
            let line = [s.money(row, taxes[0], false)?, s.money(row, taxes[1], false)?];
            let leaver = !current.contains(id.as_str()) && line.iter().any(|v| *v < 0);
            if leaver {
                leavers += 1;
            }
            for t in 0..2 {
                combined[t] += line[t];
                if leaver && line[t] < 0 {
                    exit[t] += line[t];
                }
            }
        }
        let mismatch = total == 0
            || s.money(total, pay, true)? != paid
            || s.money(total, taxes[0], true)? != combined[0]
            || s.money(total, taxes[1], true)? != combined[1];
        if mismatch {
            return Err(format!("{label}의 지급액 또는 세액이 상세행 합계와 다릅니다."));
        }
        self.v[0][2] = Some(count);
        self.v[0][3] = Some(paid);
        self.v[0][7] = Some(leavers);
        self.v[0][11] = Some(meals);
        self.v[0][12] = Some(vehicles);
        for t in 0..2 {
            self.net[0][t] = Some(combined[t]);
            self.v[0][9 + t] = Some(exit[t]);
            self.v[0][5 + t] = Some(combined[t] - exit[t]);
        }
        Ok(())
    }

    pub(crate) fn read_months(
        &mut self,
        monthly: &[&Sheet],
        recheck_settlement: impl Fn(usize) -> bool,
        is_exit: impl Fn(&str, usize, bool) -> ExitCall,
    ) -> Result<(), String> {
        let mut cumulative: HashMap<String, i64> = HashMap::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut employee_meals: HashMap<String, i64> = HashMap::new();
        let mut last: HashMap<String, u32> = HashMap::new();
        for sheet in monthly {
            let code = sheet.need(1, "사원코드")?;
            for row in sheet.rows_after(2) {
                last.insert(sheet.at(row, code).to_string(), sheet.month);
            }
        }
        let mut has_year_end = false;
        for s in monthly {
            let m = s.month as usize;
            let code = s.need(1, "사원코드")?;
            let name = s.need(1, "사원명")?;
            let pay = s.need(2, "지급액계")?;
            let meal = s.header(2, "식대");
            // 내보낸 파일에 따라 짧은 이름과 긴 이름이 모두 쓰인다.
            let mut driving: Vec<u32> = Vec::new();
            for c in [s.header(2, "자가운전"), s.header(2, "자가운전보조비")] {
                if c > 0 && !driving.contains(&c) {
                    driving.push(c);
                }
            }
            let unclassified = s.header(2, "기타비과세");
            let (mut meals, mut vehicles, mut unassigned) = (0i64, 0i64, 0i64);
            let taxes = [s.need(2, "소득세")?, s.need(2, "지방소득세")?];
            let annual = [s.header(2, "연말정산소득세"), s.header(2, "연말정산지방소득세")];
            if (annual[0] == 0) != (annual[1] == 0) {
                return Err(s.err(2, "연말정산 세목 열을 확인하세요."));
            }
            has_year_end |= annual[0] > 0;
            let mut ids: HashSet<String> = HashSet::new();
            let (mut paid, mut count, mut candidates, mut candidate_pay, mut without_refund, mut without_refund_pay) =
                (0i64, 0i64, 0i64, 0i64, 0i64, 0i64);
            let mut combined = [0i64; 2];
            let mut exit = [0i64; 2];
            let mut settlement = [0i64; 2];
            let mut total = 0u32;
            for row in s.rows_after(2) {
                let id = s.at(row, code).to_string();
                if id.replace(' ', "") == "합계" {
                    if total != 0 {
                        return Err(s.err(row, "합계 행이 중복됐습니다."));
                    }
                    total = row;
                    continue;
                }
                if id.is_empty() || s.at(row, name).is_empty() || !ids.insert(id.clone()) {
                    return Err(s.err(row, "사원코드·성명 또는 중복 행을 확인하세요."));
                }
                let gross = s.money(row, pay, true)?;
                let mut vehicle = 0i64;
                for &c in &driving {
                    vehicle += s.money(row, c, false)?;
                }
                meals += s.money(row, meal, false)?;
                vehicles += vehicle;
                let meal_now = s.money(row, meal, false)?;
                *employee_meals.entry(id.clone()).or_insert(0) += meal_now;
                unassigned += s.money(row, unclassified, false)?.abs();
                paid += gross;
                if gross > 0 {
                    count += 1;
                }
                *cumulative.entry(id.clone()).or_insert(0) += gross - vehicle;
                let line = [s.money(row, taxes[0], false)?, s.money(row, taxes[1], false)?];
                let refund = line.iter().any(|v| *v < 0);
                let last_row = last[&id] == s.month;
                // 진행 중인 장부의 마지막 달은 다음 달 자료가 오기 전까지 전원 퇴사로 보지 않는다.
                let call = if last_row { is_exit(&id, m, refund) } else { ExitCall::Stay };
                let inferred_exit = call != ExitCall::Stay;
                let e = *index.entry(id.clone()).or_insert_with(|| {
                    self.employees.push(Employee {
                        code: id.clone(),
                        name: s.at(row, name).to_string(),
                        months: [None; 13],
                        inferred_exit: None,
                    });
                    self.employees.len() - 1
                });
                self.employees[e].months[m] =
                    Some(EmployeeMonth { gross, vehicle, meal: meal_now, tax: line, annual: 0 });
                if inferred_exit {
                    self.employees[e].inferred_exit = Some(s.month);
                }
                if m == 12 && !inferred_exit {
                    self.continuing_meals += employee_meals[&id];
                    self.continuing_taxable_pay += cumulative[&id] - employee_meals[&id];
                }
                if inferred_exit {
                    candidates += 1;
                    candidate_pay += cumulative[&id];
                    if !refund && call == ExitCall::Inferred {
                        without_refund += 1;
                        without_refund_pay += cumulative[&id];
                    }
                }
                if refund && !last_row {
                    self.note(format!(
                        "{m}월 환급 후 이후 대장에도 등재된 사례가 있어 해당 세액은 일반 급여에 포함했습니다."
                    ));
                }
                for t in 0..2 {
                    combined[t] += line[t];
                    // 명단 퇴사자는 퇴사월 세액이 환급·추가 납부·0 무엇이든 I·J열, 추정 퇴사는 환급만 I·J열이다.
                    if call == ExitCall::Listed || (inferred_exit && line[t] < 0) {
                        exit[t] += line[t];
                    }
                    if annual[t] != 0 {
                        let value = s.money(row, annual[t], false)?;
                        settlement[t] += value;
                        if t == 0 {
                            self.employees[e].months[m].as_mut().unwrap().annual = value;
                        }
                        let dest = format!("{}{}", if t == 0 { "E" } else { "F" }, if value >= 0 { "1" } else { "2" });
                        self.add_extra(&dest, value);
                    }
                }
            }
            let mismatch = total == 0 || s.money(total, pay, true)? != paid || {
                let mut bad = false;
                for t in 0..2 {
                    if s.money(total, taxes[t], true)? != combined[t] {
                        bad = true;
                        break;
                    }
                }
                bad
            };
            if mismatch {
                return Err(format!("{m}월 급여대장의 지급액 또는 세액이 상세행 합계와 다릅니다."));
            }
            for t in 0..2 {
                // 원천이 연말정산 합계를 제공한 세목을 대조한다. 합계가 없는 예전 양식은 계속 읽는다.
                if recheck_settlement(m)
                    && annual[t] > 0
                    && !s.at(total, annual[t]).trim().is_empty()
                    && s.money(total, annual[t], true)? != settlement[t]
                {
                    return Err(s.err(total, "연말정산 세액 합계가 상세행 합계와 다릅니다."));
                }
            }
            let allowance_mismatch = s.money(total, meal, false)? != meals || {
                let mut total_vehicles = 0i64;
                for &c in &driving {
                    total_vehicles += s.money(total, c, false)?;
                }
                total_vehicles != vehicles
            };
            if allowance_mismatch {
                return Err(s.err(total, "비과세 수당 합계가 상세행 합계와 다릅니다."));
            }
            self.v[m][11] = Some(meals);
            self.v[m][12] = Some(vehicles);
            if unassigned != 0 {
                self.notes.push(format!(
                    "{m}월 기타비과세 금액은 식대·자가운전 분류에 포함하지 않았습니다. 별도 확인하세요."
                ));
            }
            self.v[m][3] = Some(paid);
            self.v[m][2] = Some(count);
            self.v[m][7] = Some(candidates);
            self.v[m][8] = Some(candidate_pay);
            for t in 0..2 {
                self.net[m][t] = Some(combined[t]);
                self.v[m][9 + t] = Some(exit[t]);
                self.v[m][5 + t] = Some(combined[t] - exit[t]);
            }
            if without_refund > 0 {
                self.notes.push(format!(
                    "{m}월 퇴사 추정 {candidates}명 중 {without_refund}명은 환급 없이 이후 대장에서 빠진 경우입니다. 해당 누적급여 {}원.",
                    num(without_refund_pay)
                ));
            }
        }
        if has_year_end {
            for a in ["E1", "F1", "E2", "F2"] {
                if self.extra(a).is_none() {
                    self.set_extra(a, Some(0));
                }
            }
        }
        self.set_extra("H22", Some(self.continuing_meals));
        self.set_extra("H23", Some(self.continuing_taxable_pay));
        Ok(())
    }

    pub(crate) fn daily(&mut self, s: &Sheet) -> Result<[i64; 13], String> {
        let mut records = [0; 13];
        let month = s.need(1, "지급월")?;
        let id = s.need(1, "주민등록번호")?;
        let person = s.need(1, "성명")?;
        let gross = s.need(1, "총지급액(과세소득)")?;
        let tax = s.need(2, "소득세")?;
        let local = s.need(2, "지방소득세")?;
        let exempt = s.need(1, "비과세소득")?;
        let mut people: HashSet<String> = HashSet::new();
        let mut other = 0i64;
        for m in 1..=12 {
            for c in 13..=16 {
                self.v[m][c] = Some(0);
            }
        }
        for row in s.rows_after(2) {
            let raw = s.at(row, month).trim_end_matches('월');
            let m = match parse_int(raw) {
                Some(m) if (1..=12).contains(&m) => m as usize,
                _ => return Err(s.err(row, "지급월은 1~12여야 합니다.")),
            };
            let key = self.person_key(s, row, id, person)?;
            if people.insert(format!("{m}/{key}")) {
                self.add(m, 13, 1)?;
            }
            let g = s.money(row, gross, true)?;
            self.add(m, 14, g)?;
            let t = s.money(row, tax, false)?;
            self.add(m, 15, t)?;
            let l = s.money(row, local, false)?;
            self.add(m, 16, l)?;
            other += s.money(row, exempt, false)?.abs();
            self.day_records += 1;
            records[m] += 1;
        }
        if other != 0 {
            self.notes.push("일용직 비과세소득이 있습니다. 일용 지급액은 원천의 과세소득만 합산했습니다.".into());
        }
        Ok(records)
    }

    pub(crate) fn person_key(&mut self, s: &Sheet, row: u32, id: u32, name: u32) -> Result<String, String> {
        let a = RE_ID_SEPARATORS.replace_all(s.at(row, id), "").into_owned();
        let b = s.at(row, name);
        if b.is_empty() {
            return Err(s.err(row, "소득자 성명이 누락됐습니다."));
        }
        // 식별번호를 비워 내려받은 자료는 성명으로 구분한다(원본 Payroll은 오류로 멈췄다).
        if a.is_empty() {
            let message = format!(
                "{}에 식별번호가 없는 행은 성명으로 구분했습니다. 동명이인이면 해당 월의 인원을 확인하세요.",
                s.kind
            );
            self.note(message);
            return Ok(format!("/{b}"));
        }
        if a.contains('*') || a.contains('●') {
            let message = format!(
                "{}의 가린 식별번호는 성명과 함께 구분했습니다. 동명이인이면 해당 월의 인원을 확인하세요.",
                s.kind
            );
            self.note(message);
            return Ok(format!("{a}/{b}"));
        }
        Ok(a)
    }

    /// 사업소득 또는 기타소득. 기타소득은 도우미 파일 하나이거나 화면에서 거주·비거주를 따로 받은 두 파일이다.
    pub(crate) fn income(&mut self, sheets: &[&Sheet], other: bool) -> Result<[i64; 13], String> {
        Sheet::check_pair(sheets)?;
        let kind = if other { OTHER } else { BUSINESS };
        let mut records = [0; 13];
        let dest = if other { 21 } else { 17 };
        for m in 1..=12 {
            for c in dest..dest + 4 {
                self.v[m][c] = Some(0);
            }
        }
        let mut people: HashSet<String> = HashSet::new();
        let mut skipped = 0i64;
        // 이 해 귀속분: (귀속월(0은 전년도 이전), 지급 반기(1 상반기, 2 하반기, 3 다음 해 1월), 건)
        let mut items: Vec<(usize, u8, Moved)> = Vec::new();
        // 비거주자 지급의 건수·금액·소득구분
        let mut nonresident = (0, 0i64, Vec::<String>::new());
        for s in sheets {
            let name = s.need(1, "소득자명")?;
            let id = s.need(1, if other { "주민(사업자)등록번호" } else { "주민(외국인)등록번호" })? + 1;
            let date = s.need(1, "지급년월일")?;
            let gross = s.need(1, if other { "지급금액" } else { "지급액" })?;
            let tax = s.need(1, if other { "소득/법인세" } else { "소득세" })?;
            let local = s.need(1, "지방소득세")?;
            let attribution = s.header(1, "귀속년월");
            let income = if other { s.header(1, "소득구분") } else { 0 };
            let residence = s.header(1, "거주구분");
            let mut total_row = 0u32;
            // 모든 행의 [지급액, 소득세, 지방세](연간소득계 검산용)
            let mut all = [0i64; 3];
            for row in s.rows_after(1) {
                let category = s.at(row, id);
                if s.at(row, name).is_empty() && ["연간소득계", "소액징수계", "소액제외계"].contains(&category)
                {
                    if category == "연간소득계" {
                        total_row = row;
                    }
                    continue;
                }
                let day =
                    parse_pay_date(s.at(row, date), s.date1904).ok_or_else(|| s.err(row, "지급일을 확인하세요."))?;
                // 귀속과 지급이 다르면 자료를 1월~다음 해 1월 지급분으로 내려받는다(12월 귀속분을 다음 해 1월에 지급).
                let next_january = day.year() == self.year + 1 && day.month() == 1;
                if day.year() != self.year && !next_january {
                    return Err(s.err(row, "지급연도가 섞여 있습니다. 한 연도씩 내보내세요."));
                }
                let key = self.person_key(s, row, id, name)?;
                let g = s.money(row, gross, true)?;
                let t = s.money(row, tax, false)?;
                let l = s.money(row, local, false)?;
                for (sum, x) in all.iter_mut().zip([g, t, l]) {
                    *sum = sum.checked_add(x).ok_or("금액 합계가 너무 큽니다.")?;
                }
                let abroad = match if residence > 0 { s.at(row, residence) } else { "" } {
                    "거주" => false,
                    "비거주" => true,
                    "" if residence == 0 => s.is_nonresident(),
                    _ => return Err(s.err(row, "거주 구분을 확인하세요.")),
                };
                let raw = if attribution > 0 { s.at(row, attribution) } else { "" };
                let (ay, am) = match parse_year_month(raw, s.date1904) {
                    Some(ym) => ym,
                    None => {
                        if !raw.is_empty() {
                            let message =
                                format!("{}의 귀속년월을 읽지 못한 행은 지급월을 귀속월로 보았습니다.", s.kind);
                            self.note(message);
                        }
                        (day.year(), day.month())
                    }
                };
                if (ay, am) > (day.year(), day.month()) {
                    return Err(s.err(row, "귀속년월이 지급일보다 늦습니다."));
                }
                if other {
                    self.other_records += 1;
                } else {
                    self.biz_records += 1;
                }
                if ay > self.year {
                    // 귀속도 다음 해인 건은 이 해 자료가 아니다.
                    skipped += 1;
                    continue;
                }
                if abroad {
                    nonresident.0 += 1;
                    nonresident.1 = nonresident.1.checked_add(g).ok_or("금액 합계가 너무 큽니다.")?;
                    let income = if income > 0 { s.at(row, income).to_string() } else { String::new() };
                    if !income.is_empty() && !nonresident.2.contains(&income) {
                        nonresident.2.push(income);
                    }
                }
                // 표는 귀속월 기준이다. 0행은 전년도 이전 귀속분(반기 신고 표의 맨 위 줄).
                let ar = if ay == self.year { am as usize } else { 0 };
                records[ar] += 1;
                if people.insert(format!("{ar}/{key}")) {
                    self.add(ar, dest, 1)?;
                }
                self.add(ar, dest + 1, g)?;
                self.add(ar, dest + 2, t)?;
                self.add(ar, dest + 3, l)?;
                let half = if next_january {
                    3
                } else if day.month() <= 6 {
                    1
                } else {
                    2
                };
                items.push((ar, half, Moved { year: ay, month: am, paid: day, amount: g, taxes: Some([t, l]) }));
            }
            if total_row != 0
                && (all[0] != s.money(total_row, gross, false)?
                    || all[1] != s.money(total_row, tax, false)?
                    || all[2] != s.money(total_row, local, false)?)
            {
                return Err(s.err(total_row, "지급 상세와 연간소득계의 금액 또는 세액이 다릅니다."));
            }
            let read = s.rows_after(1).into_iter().filter(|&row| !s.at(row, name).is_empty()).count();
            if total_row == 0 && read > 0 {
                self.note(format!(
                    "{} 파일에 ‘연간소득계’ 줄이 없어 빠진 건이 있는지 확인하지 못했습니다. 읽은 {}건, 지급액 합계 {}원을 위하고 화면과 대조하세요.",
                    s.kind,
                    read,
                    num(all[0])
                ));
            }
        }
        if nonresident.0 > 0 {
            let (n, sum, incomes) = nonresident;
            self.note(format!(
                "{kind}에 비거주자 지급 {n}건, {}원을 더했습니다(소득구분 {}). 기타소득이 아닌 소득이 섞여 있으면 신고서에서 나누어 적으세요.",
                num(sum),
                if incomes.is_empty() { "없음".to_string() } else { incomes.join(", ") }
            ));
        }
        let differing = items.iter().filter(|(_, _, x)| (x.year, x.month) != (x.paid.year(), x.paid.month())).count();
        if differing > 0 {
            let halves = halves_of(&items);
            let crossing =
                items.iter().filter(|(ar, half, _)| halves.half(*ar) != *half).map(|(_, _, x)| x.clone()).collect();
            self.notes.push(format!(
                "{}에 귀속년월과 지급월이 다른 건이 {}건 있습니다. 결과 표에서는 {}을 귀속월 기준으로 놓습니다(원천징수이행상황신고서는 지급월 기준).",
                kind,
                differing,
                kind
            ));
            let next_january = items.iter().filter(|(_, half, _)| *half == 3).count();
            self.paid_later[usize::from(other)] = Some(PaidLater { halves, differing, next_january, crossing });
        }
        if skipped > 0 {
            self.notes.push(format!(
                "{}에서 귀속년월이 {}년인 다음 해 1월 지급분 {}건은 이 해 자료가 아니어서 뺐습니다.",
                kind,
                self.year + 1,
                skipped
            ));
        }
        Ok(records)
    }
}

/// 급여대장 마지막 등재월의 사원을 중도퇴사(G~J열)로 볼지.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ExitCall {
    /// 퇴사 아님: 세액은 그 달 E·F열
    Stay,
    /// 대장으로 추정한 퇴사: 환급 세액만 I·J열
    Inferred,
    /// 중도퇴사자 명단에 있는 퇴사: 퇴사월 세액 전부(환급·추가 납부·0) I·J열
    Listed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pay_dates() {
        let d = |s: &str| parse_pay_date(s, false).map(|d| d.to_string());
        assert_eq!(d("2024-10-31").as_deref(), Some("2024-10-31"));
        assert_eq!(d("2024-1-5").as_deref(), Some("2024-01-05"));
        assert_eq!(d("2024/1/5").as_deref(), Some("2024-01-05"));
        assert_eq!(d("2024.01.05").as_deref(), Some("2024-01-05"));
        assert_eq!(d("2024.1.5"), None);
        assert_eq!(d("20240105").as_deref(), Some("2024-01-05"));
        assert_eq!(d("2024-01-05T13:00:00").as_deref(), Some("2024-01-05"));
        assert_eq!(d("2024-01-05 13:00:00").as_deref(), Some("2024-01-05"));
        assert_eq!(d("2024-1/5"), None);
        assert_eq!(d("45296").as_deref(), Some("2024-01-05"));
        assert_eq!(d("45296.5").as_deref(), Some("2024-01-05"));
        assert_eq!(parse_pay_date("43834", true).map(|d| d.to_string()).as_deref(), Some("2024-01-05"));
        assert_eq!(d("2024-02-30"), None);
    }

    #[test]
    fn year_months_from_date_cells() {
        let ym = |s: &str| parse_year_month(s, false);
        for text in ["2024-03", "2024.03", "2024/3", "202403", "20243", "45352", "45352.5", "45380", "2024-03-01"] {
            assert_eq!(ym(text), Some((2024, 3)), "{text}");
        }
        assert_eq!(parse_year_month("43890", true), Some((2024, 3)));
        assert_eq!((ym("202413"), ym("3월분")), (None, None));
    }

    #[test]
    fn month_numbers() {
        assert_eq!(parse_int("5"), Some(5));
        assert_eq!(parse_int("05"), Some(5));
        assert_eq!(parse_int(" 5 "), Some(5));
        assert_eq!(parse_int("+5"), Some(5));
        assert_eq!(parse_int("5a"), None);
        assert_eq!(parse_int(""), None);
    }
}
