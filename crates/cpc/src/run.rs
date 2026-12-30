//! 원본 엑셀 표에서 날짜별 합계를 모으고, 기간별 목표 금액을 배분해 결과 행을 만든다.
//! 원본 `runProc`의 처리 순서와 로그 문구를 그대로 따른다.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{Datelike, Months, NaiveDate};
use sha2::{Digest, Sha256};

use crate::distribute::{self, DistError, Options, Slot};
use crate::js::{self, Rand, group};
use crate::parse;
use crate::table::Table;

/// 배분 기간 하나: 시작 월~끝 월(포함)과 목표 금액.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Period {
    pub start_month: u32,
    pub end_month: u32,
    pub amount: i64,
}

/// 기수별 화면의 한 기(1기 또는 2기) 입력.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TermInput {
    #[default]
    Off,
    /// 예정·확정을 나눠 입력: 앞 3개월, 뒤 3개월
    Split { preliminary: i64, final_: i64 },
    /// 6개월 일괄
    Whole(i64),
}

pub fn term_periods(first: TermInput, second: TermInput) -> Vec<Period> {
    let mut out = Vec::new();
    for (input, start) in [(first, 1), (second, 7)] {
        match input {
            TermInput::Off => {}
            TermInput::Split { preliminary, final_ } => {
                out.push(Period { start_month: start, end_month: start + 2, amount: preliminary });
                out.push(Period { start_month: start + 3, end_month: start + 5, amount: final_ });
            }
            TermInput::Whole(amount) => {
                out.push(Period { start_month: start, end_month: start + 5, amount });
            }
        }
    }
    out
}

/// 월별 입력(0이면 제외)을 배분 기간 목록으로 바꾼다.
pub fn month_periods(amounts: &[i64; 12]) -> Vec<Period> {
    (1..=12u32)
        .zip(amounts)
        .filter(|(_, a)| **a > 0)
        .map(|(m, a)| Period { start_month: m, end_month: m, amount: *a })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// 원본 파일 이름(확장자 포함). 난수 시드와 결과 파일 이름에 쓴다.
    pub file_name: String,
    /// 과세 매출이면 true, 면세 매출이면 false
    pub taxable: bool,
    pub periods: Vec<Period>,
    /// 위하고에 물은 것이 확실한 기간. 직접 넣은 엑셀은 None이고 머리말의 조회기간을 쓴다. [CPC-D02]
    pub covered: Option<(NaiveDate, NaiveDate)>,
    /// 면세: 1000원 시작 + 250원 단위 모드(월별·면세에서만 켤 수 있다)
    pub unit_250: bool,
    pub unit: i64,
    /// 0이면 미입력(자동)
    pub min_amount: i64,
    /// 0이면 미입력
    pub max_amount: i64,
    pub item: String,
    /// 과세유형 코드(숫자 문자열)
    pub tax_code: String,
    pub base_account: String,
    pub other_account: String,
}

impl Request {
    pub fn total(&self) -> i64 {
        self.periods.iter().map(|p| p.amount).sum()
    }
}

/// 결과 시트의 셀. `None`은 빈 칸(원본의 null), `Text("")`는 빈 문자열이다.
#[derive(Debug, Clone, PartialEq)]
pub enum OutCell {
    Int(i64),
    Text(String),
    None,
}

pub const OUTPUT_HEADER: [&str; 18] = [
    "년도",
    "월",
    "일",
    "매입매출구분(1-매출/2-매입)",
    "과세유형",
    "불공제사유",
    "신용카드거래처코드",
    "신용카드사명",
    "신용카드(가맹점)번호",
    "거래처명",
    "사업자(주민)등록번호",
    " 공급가액 ",
    " 부가세 ",
    "품명",
    "전자세금(1.전자)",
    "기본계정",
    "상대계정",
    "현금영수증 승인번호",
];

pub const OUTPUT_SHEET: &str = "매출자료 & 매입자료";

#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub rows: Vec<Vec<OutCell>>,
    pub count: usize,
    pub sum: i64,
    /// 저장할 때 기본으로 제안할 파일 이름
    pub file_name: String,
    /// 기간별 배분 결과(저장 전 확인용). 원본에는 없는 정보라 로그와 따로 둔다.
    pub periods: Vec<PeriodSummary>,
    /// 조회 범위와 거래가 없는 달 안내. 원본과 대조하는 로그에 넣지 않는다.
    pub notes: Vec<String>,
}

/// 한 기간의 배분 결과: 목표 금액, 배분 합계, 건수, 한 건 최소·최대 금액
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodSummary {
    pub start_month: u32,
    pub end_month: u32,
    pub target: i64,
    pub sum: i64,
    pub count: usize,
    pub min: i64,
    pub max: i64,
}

/// 한 달이면 `12월`, 여러 달이면 `1~3월`
fn month_range(start: u32, end: u32) -> String {
    if start == end { format!("{start}월") } else { format!("{start}~{end}월") }
}

impl PeriodSummary {
    /// 예: `1~3월: 목표 1,000,000원 · 합계 1,000,000원 · 25건 · 한 건 32,000~48,000원`
    pub fn describe(&self) -> String {
        let months = month_range(self.start_month, self.end_month);
        let check = if self.sum == self.target { "" } else { " ⚠️ 목표와 다름" };
        format!(
            "{months}: 목표 {}원 · 합계 {}원 · {}건 · 한 건 {}~{}원{check}",
            group(self.target),
            group(self.sum),
            self.count,
            group(self.min),
            group(self.max)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// 처리 전에 막힌 입력 오류(로그 없이 안내만 한다)
    Input(String),
    Cancelled,
    Error(String),
}

impl Failure {
    pub fn message(&self) -> &str {
        match self {
            Failure::Input(m) | Failure::Error(m) => m,
            Failure::Cancelled => "중단됨",
        }
    }
}

pub struct RunResult<T = Output> {
    pub logs: Vec<String>,
    pub outcome: Result<T, Failure>,
}

impl<T> RunResult<T> {
    fn map<U>(self, f: impl FnOnce(T) -> U) -> RunResult<U> {
        RunResult { logs: self.logs, outcome: self.outcome.map(f) }
    }
}

pub struct PreparedOutput {
    pub output: Output,
    source: PathBuf,
    digest: [u8; 32],
}

impl PreparedOutput {
    pub fn source(&self) -> &Path {
        &self.source
    }

    pub fn write_if_current(&self, target: &Path) -> Result<(), String> {
        let bytes = std::fs::read(&self.source).map_err(|e| format!("원본을 다시 확인할 수 없습니다: {e}"))?;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) != self.digest {
            return Err("계산 후 원본 파일이 바뀌었습니다. 다시 산출한 뒤 저장하세요.".into());
        }
        crate::table::write_output(target, &self.output)
    }
}

const CANCELLED: &str = "취소";

struct Group {
    date: NaiveDate,
    original: f64,
    /// 0이 아닌 금액이 한 줄이라도 있는 날. 없으면 배분할 자료가 없는 날이다.
    has_amount: bool,
    assigned: i64,
}

/// 결과 파일 이름: `원본이름_결과_과세.xlsx`
pub fn output_file_name(source: &str, taxable: bool) -> String {
    // 원본: file.name.split('.').slice(0, -1).join('.')
    let stem = match source.rfind('.') {
        Some(i) => &source[..i],
        None => "",
    };
    format!("{stem}_결과_{}.xlsx", if taxable { "과세" } else { "면세" })
}

/// 원본 표를 처리한다. `cancelled`가 true를 돌려주면 다음 확인 지점에서 멈춘다.
pub fn run(req: &Request, table: &Table, cancelled: &dyn Fn() -> bool) -> RunResult {
    let total = req.total();
    if total <= 0 {
        return RunResult {
            logs: Vec::new(), outcome: Err(Failure::Input("배분할 금액을 입력해주세요.".into()))
        };
    }
    let mut logs = vec![format!("🚀 [시작] {} / 총액: {}원", if req.taxable { "과세" } else { "면세" }, group(total))];
    let outcome = match process(req, table, total, cancelled, &mut logs) {
        Ok(out) => {
            logs.push(format!("💾 {}건 엑셀 생성 중...", out.count));
            Ok(out)
        }
        Err(msg) if msg == CANCELLED => {
            logs.push("🛑 중단됨.".into());
            Err(Failure::Cancelled)
        }
        Err(msg) => {
            logs.push(format!("❌ 오류: {msg}"));
            Err(Failure::Error(msg))
        }
    };
    RunResult { logs, outcome }
}

pub fn run_file(req: &Request, path: &Path, cancelled: &dyn Fn() -> bool) -> RunResult {
    prepare_file(req, path, cancelled).map(|p| p.output)
}

pub fn prepare_file(req: &Request, path: &Path, cancelled: &dyn Fn() -> bool) -> RunResult<PreparedOutput> {
    if req.total() <= 0 {
        return RunResult {
            logs: Vec::new(), outcome: Err(Failure::Input("배분할 금액을 입력해주세요.".into()))
        };
    }
    let input = std::fs::read(path)
        .map_err(|e| format!("엑셀 파일을 열 수 없습니다: {e}"))
        .and_then(|bytes| Ok((crate::table::source_sheet(&bytes)?, <[u8; 32]>::from(Sha256::digest(&bytes)))));
    match input {
        Ok((table, digest)) => {
            run(req, &table, cancelled).map(|output| PreparedOutput { output, source: path.into(), digest })
        }
        Err(msg) => RunResult {
            logs: vec![
                format!("🚀 [시작] {} / 총액: {}원", if req.taxable { "과세" } else { "면세" }, group(req.total())),
                format!("❌ 오류: {msg}"),
            ],
            outcome: Err(Failure::Error(msg)),
        },
    }
}

/// 목표 달이 그 해의 조회 범위 안에 온전히 드는지. 마지막 거래일로 판단하지 않는다(거래 없는 달은 정상이다).
fn covers((from, to): (NaiveDate, NaiveDate), y: i32, p: &Period) -> bool {
    let first = NaiveDate::from_ymd_opt(y, p.start_month, 1);
    let last = NaiveDate::from_ymd_opt(y, p.end_month, 1).and_then(|d| d.checked_add_months(Months::new(1)));
    first.zip(last).is_some_and(|(a, b)| from <= a && b.pred_opt().is_some_and(|b| b <= to))
}

fn process(
    req: &Request,
    table: &Table,
    total: i64,
    cancelled: &dyn Fn() -> bool,
    logs: &mut Vec<String>,
) -> Result<Output, String> {
    let check = || if cancelled() { Err(CANCELLED.to_string()) } else { Ok(()) };
    check()?;
    if table.rows.is_empty() {
        return Err("엑셀 데이터 없음".into());
    }

    let (date_col, amount_col) = table.source_columns()?;
    logs.push(format!("🔍 인식 열 -> 날짜: [{}], 금액: [{}]", table.headers[date_col], table.headers[amount_col]));

    let covered = req.covered.or(table.period);
    let targets = || req.periods.iter().filter(|p| p.amount > 0);
    // 조회 범위를 확인한 해와 배분하는 해가 같아야 한다. 목표 기간을 모두 덮는 해가 하나일 때만 그 해로 정한다. [CPC-D02]
    let covered_year = match covered {
        None => None,
        Some((from, to)) => {
            let years = from.year()..=to.year();
            if let Some(p) = targets().find(|p| !years.clone().any(|y| covers((from, to), y, p))) {
                return Err(format!(
                    "목표 기간 {}이 자료의 조회 범위({from} ~ {to})를 벗어나 계산하지 않습니다. 그 기간까지 조회한 자료로 다시 산출하세요.",
                    month_range(p.start_month, p.end_month)
                ));
            }
            let whole: Vec<i32> = years.filter(|y| targets().all(|p| covers((from, to), *y, p))).collect();
            let [year] = whole[..] else {
                return Err(format!(
                    "자료의 조회 범위({from} ~ {to})에서 목표 기간의 연도를 하나로 정할 수 없어 계산하지 않습니다. 한 해만 조회한 자료로 다시 산출하세요."
                ));
            };
            Some(year)
        }
    };

    let order = parse::detect_date_order(table.rows.iter().map(|r| table.cell(r, date_col)));
    logs.push(match order {
        parse::DateOrder::Dmy => "📅 날짜 순서: D/M/Y로 해석함 (첫 숫자가 12를 넘는 행 감지)".into(),
        parse::DateOrder::Mdy => "📅 날짜 순서: M/D/Y로 해석함".into(),
    });

    // 날짜별 합계. 처음 나온 순서를 유지한다(결과 행 순서가 이 순서를 따른다).
    let mut groups: Vec<Group> = Vec::new();
    let mut index: HashMap<NaiveDate, usize> = HashMap::new();
    let mut invalid_dates = 0usize;
    let mut invalid_amounts = 0usize;
    for row in &table.rows {
        check()?;
        let Some(date) = parse::parse_date(table.cell(row, date_col), order) else {
            invalid_dates += 1;
            continue;
        };
        let cell = table.cell(row, amount_col);
        if let parse::Cell::Error(error) = cell {
            return Err(format!(
                "{date}: 원본의 {} 칸이 엑셀 오류({error})입니다. 수정한 뒤 다시 산출하세요.",
                table.headers[amount_col]
            ));
        }
        let amount = parse::parse_amount(cell);
        if !amount.ok {
            if matches!(cell, parse::Cell::Text(text) if text.contains(',')) {
                return Err(format!("{date} 원본 금액의 쉼표 위치를 확인하세요."));
            }
            invalid_amounts += 1;
        }
        let i = *index.entry(date).or_insert_with(|| {
            groups.push(Group { date, original: 0.0, has_amount: false, assigned: 0 });
            groups.len() - 1
        });
        groups[i].original += amount.value;
        groups[i].has_amount |= amount.value != 0.0;
    }
    if invalid_dates > 0 {
        logs.push(format!("⚠️ 날짜를 해석할 수 없는 {invalid_dates}행 제외 (사유: 날짜 파싱 실패)"));
    }
    if invalid_amounts > 0 {
        logs.push(format!("⚠️ 금액을 해석할 수 없는 {invalid_amounts}셀 (0으로 처리, 사유: 금액 파싱 실패)"));
    }
    let total_rows = table.rows.len();
    let exclude_rate = invalid_dates as f64 / total_rows as f64;
    if exclude_rate > 0.2 {
        logs.push(format!(
            "🚨 날짜 제외율이 {}%로 높습니다 (20% 초과). 원본 날짜 텍스트 형식을 확인하세요.",
            js::to_fixed_1(exclude_rate * 100.0)
        ));
    }

    if groups.is_empty() {
        return Err("유효한 데이터 없음".into());
    }
    let dates = groups.len();
    groups.retain(|g| g.has_amount);
    if groups.is_empty() {
        return Err("데이터 없음: 원본 금액이 모두 0이거나 비어 있습니다.".into());
    }
    if groups.len() < dates {
        logs.push(format!("⚠️ 원본 금액이 0이거나 없는 날짜 {}일 제외", dates - groups.len()));
    }
    if let Some((from, to)) = table.period
        && let Some(g) = groups.iter().find(|g| g.date < from || g.date > to)
    {
        return Err(format!(
            "{} 거래가 엑셀에 적힌 조회기간({from} ~ {to}) 밖에 있어 계산하지 않습니다. 원본의 조회기간과 거래일을 확인하세요.",
            g.date
        ));
    }
    let year = covered_year.or_else(|| parse::mode_year(groups.iter().map(|g| g.date)));
    let before = groups.len();
    groups.retain(|g| Some(g.date.year()) == year);
    let excluded = before - groups.len();
    if excluded > 0 {
        let basis = if covered_year.is_some() { "목표 연도" } else { "최빈 연도" };
        logs.push(format!("⚠️ {basis}({})와 다른 연도 {excluded}건 제외", year.unwrap_or_default()));
    }
    if groups.is_empty() {
        return Err(match covered_year {
            Some(y) => format!("{y}년에 배분할 원본 날짜가 없습니다."),
            None => "유효한 데이터 없음".into(),
        });
    }

    let mut notes = vec![];
    if covered.is_none() {
        notes.push(
            "⚠️ 조회 범위 미확인: 엑셀에서 조회기간을 읽지 못했습니다. 목표 기간 전체를 조회한 자료인지 확인하세요."
                .into(),
        );
    }
    let idle: Vec<_> = (1..=12)
        .filter(|m| targets().any(|p| (p.start_month..=p.end_month).contains(m)))
        .filter(|m| !groups.iter().any(|g| g.date.month() == *m))
        .map(|m| format!("{m}월"))
        .collect();
    if !idle.is_empty() {
        notes.push(format!("거래가 없는 달: {}", idle.join(", ")));
    }

    let mut rand = Rand::new(&format!("{}{}", req.file_name, total));
    let (unit, min_amount, max_amount) =
        if req.unit_250 { (250, 1000, 0) } else { (req.unit, req.min_amount, req.max_amount) };
    let opts = Options { unit, min_amount, max_amount, cancelled };

    let mut summaries = Vec::new();
    for period in &req.periods {
        check()?;
        if period.amount <= 0 {
            continue;
        }
        let members: Vec<usize> = (0..groups.len())
            .filter(|&i| (period.start_month..=period.end_month).contains(&groups[i].date.month()))
            .collect();
        if members.is_empty() {
            return Err(format!(
                "{}에 배분할 원본 날짜가 없습니다. 부분 결과는 생성하지 않습니다.",
                month_range(period.start_month, period.end_month)
            ));
        }
        for &i in &members {
            groups[i].assigned = 0;
        }
        let slots: Vec<Slot<NaiveDate>> =
            members.iter().map(|&i| Slot { key: groups[i].date, weight_base: groups[i].original }).collect();
        let result = distribute::distribute(&slots, period.amount, &mut rand, &opts).map_err(|e| match e {
            DistError::Cancelled => CANCELLED.to_string(),
            DistError::Invalid(m) => m,
        })?;
        for (&i, &a) in members.iter().zip(&result.amounts) {
            groups[i].assigned = a;
        }
        let used: Vec<i64> = result.amounts.iter().copied().filter(|&a| a > 0).collect();
        summaries.push(PeriodSummary {
            start_month: period.start_month,
            end_month: period.end_month,
            target: period.amount,
            sum: used.iter().sum(),
            count: used.len(),
            min: used.iter().copied().min().unwrap_or(0),
            max: used.iter().copied().max().unwrap_or(0),
        });
        logs.push(format!(
            "   ↳ 평균기준 {}: 사용 {}/{}일 / 평균 {}원 / 범위 {}~{}원 / {}",
            if req.unit_250 { "250원 모드" } else { "일반 모드" },
            result.count,
            result.available,
            group(js::round(result.avg) as i64),
            group(result.low),
            group(result.high),
            result.reason
        ));
        logs.push(format!(
            "✅ {}: {}원 평균±30% 분배 완료!",
            month_range(period.start_month, period.end_month),
            group(period.amount)
        ));
    }
    check()?;

    let tax_code = js::parse_int_nonzero(&req.tax_code);
    let base_account = js::parse_int_nonzero(&req.base_account);
    let other_account = js::parse_int_nonzero(&req.other_account);
    let int_or_blank = |v: Option<i64>| v.map_or(OutCell::Text(String::new()), OutCell::Int);
    let blank = || OutCell::Text(String::new());

    let mut rows = Vec::new();
    let mut sum = 0i64;
    for g in &groups {
        check()?;
        if g.assigned <= 0 {
            continue;
        }
        let (supply, vat) = if req.taxable {
            let supply = js::round(g.assigned as f64 / 1.1) as i64;
            (supply, OutCell::Int(g.assigned - supply))
        } else {
            (g.assigned, OutCell::None)
        };
        rows.push(vec![
            OutCell::Int(i64::from(g.date.year())),
            OutCell::Int(i64::from(g.date.month())),
            OutCell::Int(i64::from(g.date.day())),
            OutCell::Int(1),
            int_or_blank(tax_code),
            blank(),
            blank(),
            blank(),
            blank(),
            blank(),
            blank(),
            OutCell::Int(supply),
            vat,
            OutCell::Text(req.item.clone()),
            blank(),
            int_or_blank(base_account),
            int_or_blank(other_account),
            blank(),
        ]);
        sum += g.assigned;
    }

    if rows.is_empty() {
        return Err("결과 데이터 0건".into());
    }
    if sum != total {
        return Err(format!("요청 합계와 결과 합계가 다릅니다. 요청 {}원 / 결과 {}원", group(total), group(sum)));
    }
    check()?;
    Ok(Output {
        count: rows.len(),
        rows,
        sum,
        file_name: output_file_name(&req.file_name, req.taxable),
        periods: summaries,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_from_terms() {
        let p = term_periods(TermInput::Split { preliminary: 10, final_: 20 }, TermInput::Whole(30));
        assert_eq!(
            p,
            vec![
                Period { start_month: 1, end_month: 3, amount: 10 },
                Period { start_month: 4, end_month: 6, amount: 20 },
                Period { start_month: 7, end_month: 12, amount: 30 },
            ]
        );
        assert!(term_periods(TermInput::Off, TermInput::Off).is_empty());
    }

    #[test]
    fn periods_from_months_skip_zero() {
        let mut m = [0i64; 12];
        m[0] = 5;
        m[11] = 7;
        assert_eq!(
            month_periods(&m),
            vec![
                Period { start_month: 1, end_month: 1, amount: 5 },
                Period { start_month: 12, end_month: 12, amount: 7 },
            ]
        );
    }

    #[test]
    fn output_names() {
        assert_eq!(output_file_name("매출.xlsx", true), "매출_결과_과세.xlsx");
        assert_eq!(output_file_name("a.b.xls", false), "a.b_결과_면세.xlsx");
        assert_eq!(output_file_name("noext", true), "_결과_과세.xlsx");
    }
}
