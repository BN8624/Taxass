//! 상세 거래를 업종 틀의 블록·열에 월별로 배치하고 요약 값과 검산을 계산한다(원본 `tally/core.py`).

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::{Decimal, RoundingStrategy};

use crate::parse::Transaction;
use crate::profiles::{
    EXEMPT_CARD_COLUMNS, EXEMPT_PAYMENT, INPUT_DEEMED, Profile, ZERO_PAYMENT, account_parent, profile_for,
};
use crate::settings::CompanySettings;

pub const PURCHASE_INVOICE_TYPES: [&str; 5] = ["과세", "불공", "공통", "공통매입", "공통매입세액"];
pub const PURCHASE_EXEMPT_TYPES: [&str; 4] = ["면세", "의제", "의제매입", "의제매입세액"];
pub const PURCHASE_CARD_TYPES: [&str; 6] = ["카과", "현과", "카면", "카영", "현면", "현영"];
pub const SALES_PAYMENT_TYPES: [&str; 8] = ["카과", "현과", "건별", "카면", "카영", "현면", "현영", "면건"];
pub const CANDIDATE_TYPES: [&str; 3] = ["과세", "카과", "현과"];

pub const PURCHASE: &str = "purchase";
pub const EXEMPT: &str = "exempt";
pub const NONDEDUCTIBLE: &str = "nondeductible";
/// 예전 결과(`Form::Classic`)에서 카과·카면·현과·현면을 한 줄에 두던 블록
pub const CARD: &str = "card";
pub const CARD_TAXABLE: &str = "card_taxable";
pub const CASH_TAXABLE: &str = "cash_taxable";
pub const CARD_EXEMPT: &str = "card_exempt";
pub const CASH_EXEMPT: &str = "cash_exempt";
/// 카과 계와 현과 계를 더한 칸. 거래를 배치하지 않는 표시용 블록이라 `layout`에는 없다.
pub const DEDUCTIBLE: &str = "deductible";
pub const SALES: &str = "sales";
pub const PAYMENT: &str = "payment";

pub fn block_title(block: &str) -> &'static str {
    match block {
        PURCHASE => "매입 세금계산서",
        EXEMPT => "면세매입",
        NONDEDUCTIBLE => "불공",
        CARD => "카드외 매입",
        CARD_TAXABLE => "카과 매입",
        CASH_TAXABLE => "현과 매입",
        CARD_EXEMPT => "카면 매입",
        CASH_EXEMPT => "현면 매입",
        SALES => "매출 세금계산서",
        PAYMENT => "결제 채널 매출",
        _ => "",
    }
}

const DEFAULT_PAYMENT_ORDER: [&str; 7] = ["카드", "현영", "제로페이", "현금", "카드면세", "현영면세", "면세현금"];

/// 집계표 모양. `Classic`은 2026-12-22 전에 저장한 결과를 다시 읽을 때와 원본 tally 비교에만 쓴다. [VAT-D03]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Current,
    Classic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Period {
    pub year: i32,
    pub half: u8,
    /// `예정`, `확정`, `확정6`
    pub kind: &'static str,
}

impl Period {
    fn month_numbers(&self) -> std::ops::Range<u32> {
        let mut start = if self.half == 1 { 1 } else { 7 };
        if self.kind == "확정" {
            start += 3;
        }
        let count = if self.kind == "확정6" { 6 } else { 3 };
        start..start + count
    }

    pub fn months(&self) -> Vec<String> {
        self.month_numbers().map(|m| format!("{}-{m:02}", self.year)).collect()
    }

    /// 신고기간의 첫날과 마지막 날
    pub fn dates(&self) -> Option<(chrono::NaiveDate, chrono::NaiveDate)> {
        let months = self.month_numbers();
        let first = chrono::NaiveDate::from_ymd_opt(self.year, months.start, 1)?;
        Some((first, first.checked_add_months(chrono::Months::new(months.len() as u32))?.pred_opt()?))
    }

    pub fn covered_by(&self, (from, to): crate::parse::QueryRange) -> bool {
        self.dates().is_some_and(|(first, last)| from <= first && last <= to)
    }

    pub fn label(&self) -> String {
        let kind = if self.kind == "확정6" { "확정(6개월)" } else { self.kind };
        format!("{}년 {}기 {kind}", self.year, self.half)
    }

    fn order(&self) -> (i32, u8, u8) {
        (
            self.year,
            self.half,
            match self.kind {
                "예정" => 0,
                "확정" => 1,
                _ => 2,
            },
        )
    }
}

fn quarter_period(month: &str) -> Period {
    let year: i32 = month[..4].parse().unwrap_or(0);
    let number: u32 = month[5..7].parse().unwrap_or(1);
    Period {
        year,
        half: if number <= 6 { 1 } else { 2 },
        kind: if matches!(number, 1 | 2 | 3 | 7 | 8 | 9) { "예정" } else { "확정" },
    }
}

pub fn available_periods<'a>(months: impl IntoIterator<Item = &'a String>) -> Vec<Period> {
    let mut found: Vec<Period> = Vec::new();
    for m in months {
        let q = quarter_period(m);
        for p in [q, Period { kind: "확정6", ..q }] {
            if !found.contains(&p) {
                found.push(p);
            }
        }
    }
    found.sort_by_key(Period::order);
    found
}

/// 마지막 거래 월까지 끝난 가장 최근 분기, 없으면 마지막 거래 월의 분기
pub fn default_period(months: &[String]) -> Option<Period> {
    let mut ordered = months.to_vec();
    ordered.sort();
    let last = ordered.last()?.clone();
    let completed: Vec<Period> = available_periods(&ordered)
        .into_iter()
        .filter(|p| p.kind != "확정6" && p.months().last().is_some_and(|m| *m <= last))
        .collect();
    Some(completed.last().copied().unwrap_or_else(|| quarter_period(&last)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub label: String,
    /// `tax`(매수·공급가액·세액), `exempt`(매수·금액), `amount`(합계금액)
    pub kind: &'static str,
    pub sum_of: Vec<String>,
    pub extra: bool,
}

impl Column {
    fn new(label: &str, kind: &'static str, extra: bool) -> Self {
        Self { label: label.to_string(), kind, sum_of: vec![], extra }
    }

    fn sum(label: &str, kind: &'static str, of: Vec<String>) -> Self {
        Self { label: label.to_string(), kind, sum_of: of, extra: false }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SummaryRow {
    pub key: &'static str,
    pub label: &'static str,
    pub supply: Option<Decimal>,
    pub tax: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CheckValue {
    Empty,
    Int(i64),
    Dec(Decimal),
    Text(String),
}

impl CheckValue {
    fn number(&self) -> Option<Decimal> {
        match self {
            CheckValue::Int(i) => Some(Decimal::from(*i)),
            CheckValue::Dec(d) => Some(*d),
            _ => None,
        }
    }

    pub fn display(&self) -> String {
        match self {
            CheckValue::Empty => String::new(),
            CheckValue::Int(i) => i.to_string(),
            CheckValue::Dec(d) => d.normalize().to_string(),
            CheckValue::Text(s) => s.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckRow {
    pub check: String,
    /// `통과`, `실패`, `정보`
    pub status: &'static str,
    pub expected: CheckValue,
    pub actual: CheckValue,
    pub difference: CheckValue,
    pub detail: String,
}

fn validation_row(check: &str, expected: CheckValue, actual: CheckValue, detail: &str) -> CheckRow {
    let (e, a) = (expected.number(), actual.number());
    let difference = match (e, a, &expected, &actual) {
        (Some(_), Some(_), CheckValue::Int(x), CheckValue::Int(y)) => CheckValue::Int(y - x),
        (Some(x), Some(y), _, _) => CheckValue::Dec(y - x),
        _ => CheckValue::Text(String::new()),
    };
    let equal = match (e, a) {
        (Some(x), Some(y)) => x == y,
        _ => expected == actual,
    };
    CheckRow {
        check: check.to_string(),
        status: if equal { "통과" } else { "실패" },
        expected,
        actual,
        difference,
        detail: detail.to_string(),
    }
}

fn information_row(check: &str, value: CheckValue, detail: &str) -> CheckRow {
    CheckRow {
        check: check.to_string(),
        status: "정보",
        expected: CheckValue::Text(String::new()),
        actual: value,
        difference: CheckValue::Text(String::new()),
        detail: detail.to_string(),
    }
}

/// 상세 거래와 파생 값(기간 포함 여부, 블록·열, 후보 근거)
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// 복수거래를 나눈 줄은 계정·금액이 그 계정 몫이다.
    pub t: Transaction,
    /// 매수. 복수거래는 금액이 가장 큰 계정 줄만 1이고 나머지는 0이다. [VAT-D04]
    pub count: i64,
    pub in_period: bool,
    pub block: &'static str,
    pub column: String,
    pub override_note: String,
    pub candidate_reason: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Agg {
    pub count: i64,
    pub supply: Decimal,
    pub tax: Decimal,
    pub total: Decimal,
}

impl Agg {
    pub fn field(&self, name: &str) -> Decimal {
        match name {
            "count" => Decimal::from(self.count),
            "supply" => self.supply,
            "tax" => self.tax,
            _ => self.total,
        }
    }
}

/// (블록, 열, 월) → 집계
pub type Cells = BTreeMap<(String, String, String), Agg>;

#[derive(Debug, Clone)]
pub struct ProcessingResult {
    pub form: Form,
    pub rows: Vec<Row>,
    pub settings: CompanySettings,
    pub profile: Profile,
    pub period: Option<Period>,
    pub periods: Vec<Period>,
    pub empty_months: Vec<String>,
    /// 블록 순서를 지킨 열 구성
    pub layout: Vec<(&'static str, Vec<Column>)>,
    pub cells: Cells,
    pub summary: Vec<SummaryRow>,
    /// 불공 후보·미분류·구분요망 행 번호(`rows` 기준)
    pub candidates: Vec<usize>,
    pub unclassified: Vec<usize>,
    pub review: Vec<usize>,
    pub validation: Vec<CheckRow>,
    pub validation_passed: bool,
    pub notes: Vec<String>,
}

impl ProcessingResult {
    /// 복수거래를 나눈 줄이 아니라 원장의 거래로 센다. [VAT-D04]
    pub fn in_period_count(&self) -> i64 {
        self.rows.iter().filter(|r| r.in_period).map(|r| r.count).sum()
    }

    pub fn layout_of(&self, block: &str) -> Option<&Vec<Column>> {
        self.layout.iter().find(|(b, _)| *b == block).map(|(_, c)| c)
    }

    pub fn summary_value(&self, key: &str, tax: bool) -> Decimal {
        self.summary
            .iter()
            .find(|r| r.key == key)
            .and_then(|r| if tax { r.tax } else { r.supply })
            .unwrap_or(Decimal::ZERO)
    }
}

/// Excel ROUNDDOWN(x, 0): 0 방향 버림
pub fn d0(v: Decimal) -> Decimal {
    v.trunc()
}

/// Excel ROUNDUP(x, 0): 0에서 멀어지는 방향 올림
pub fn u0(v: Decimal) -> Decimal {
    v.round_dp_with_strategy(0, RoundingStrategy::AwayFromZero)
}

fn fold(s: &str) -> String {
    s.to_lowercase()
}

fn matches_any(value: &str, keywords: &[&str]) -> bool {
    let normalized = fold(value).replace(' ', "");
    keywords.iter().any(|k| normalized.contains(&fold(k).replace(' ', "")))
}

fn is_zero_pay(t: &Transaction) -> bool {
    let context = [&t.vendor, &t.item, &t.card_company, &t.card_number].map(|s| s.as_str()).join(" ");
    let n = fold(&context).replace(' ', "");
    n.contains("제로페이") || (n.contains("제로") && n.contains("페이"))
}

pub fn find_nondeductible_candidate(t: &Transaction, settings: &CompanySettings) -> String {
    if t.division != "매입" || !CANDIDATE_TYPES.contains(&t.original_type.as_str()) {
        return String::new();
    }
    let account = fold(&format!("{} {}", t.account_code, t.account_name));
    let context = fold(&format!("{} {} {}", t.vendor, t.item, t.account_name));
    let mut reasons = Vec::new();
    if account.contains("접대비") || account.contains("기업업무추진비") {
        reasons.push(format!("계정과목 {} {}", t.account_code, t.account_name));
    }
    for (label, keywords) in [
        ("차량 관련 값", &settings.vehicle_keywords),
        ("거래처 후보", &settings.vendor_keywords),
        ("사업 무관 가능성", &settings.personal_keywords),
    ] {
        let hits: Vec<&str> = keywords.iter().filter(|k| context.contains(&fold(k))).map(String::as_str).collect();
        if !hits.is_empty() {
            reasons.push(format!("{label}: {}", hits.join(", ")));
        }
    }
    reasons.join("; ")
}

fn payment_column(t: &Transaction, profile: &Profile) -> String {
    match t.original_type.as_str() {
        "카과" => {
            if is_zero_pay(t) {
                return "제로페이".into();
            }
            for (label, keywords) in &profile.channels {
                if [&t.vendor, &t.item, &t.card_company].iter().any(|v| matches_any(v, keywords)) {
                    return (*label).into();
                }
            }
            "카드".into()
        }
        "현과" => "현영".into(),
        "건별" => "현금".into(),
        "카면" => "카드면세".into(),
        "현면" => "현영면세".into(),
        "카영" => "카드영세".into(),
        "현영" => "현영영세".into(),
        _ => "면세현금".into(),
    }
}

fn sales_column(t: &Transaction) -> String {
    match t.original_type.as_str() {
        "영세" => return "영세".into(),
        "면세" => return "면세".into(),
        _ => {}
    }
    let code = account_parent(&t.account_code);
    if code.chars().count() == 3 && code.chars().all(|c| c.is_ascii_digit()) && code.starts_with('2') {
        return "고정".into();
    }
    let name = t.account_name.trim();
    let name = if name.is_empty() { "세금계산서" } else { name };
    if name.replace(' ', "") == "회사설정계정과목" { "수입금액".into() } else { name.into() }
}

fn card_block(kind: &str) -> &'static str {
    match kind {
        "카과" => CARD_TAXABLE,
        "현과" => CASH_TAXABLE,
        "카면" | "카영" => CARD_EXEMPT,
        _ => CASH_EXEMPT,
    }
}

fn place(t: &Transaction, settings: &CompanySettings, profile: &Profile, form: Form) -> (&'static str, String, String) {
    let kind = t.original_type.as_str();
    let code = t.account_code.as_str();
    if t.division == "매입" {
        if PURCHASE_INVOICE_TYPES.contains(&kind) {
            let (column, note) =
                profile.purchase_column(code, &settings.fixed_asset_codes, &settings.account_overrides);
            return (PURCHASE, column, note);
        }
        if PURCHASE_EXEMPT_TYPES.contains(&kind) {
            return (EXEMPT, profile.exempt_column(code, &settings.account_overrides), String::new());
        }
        if kind == "영세" {
            return (EXEMPT, "영세".into(), String::new());
        }
        if PURCHASE_CARD_TYPES.contains(&kind) {
            if form == Form::Classic {
                return (CARD, profile.card_column(kind, code), String::new());
            }
            let block = card_block(kind);
            return match kind {
                "카과" | "현과" => {
                    let (column, note) =
                        profile.purchase_column(code, &settings.fixed_asset_codes, &settings.account_overrides);
                    (block, column, note)
                }
                // 영세율은 면세가 아니라 의제매입 대상 금액에 섞이지 않게 따로 둔다.
                "카영" | "현영" => (block, "영세".into(), String::new()),
                _ => (block, profile.exempt_column(code, &settings.account_overrides), String::new()),
            };
        }
    } else if t.division == "매출" {
        if ["과세", "영세", "면세"].contains(&kind) {
            return (SALES, sales_column(t), String::new());
        }
        if SALES_PAYMENT_TYPES.contains(&kind) {
            return (PAYMENT, payment_column(t, profile), String::new());
        }
    }
    ("", String::new(), String::new())
}

fn ordered_extras(present: &BTreeSet<String>, fixed: &[&str]) -> Vec<String> {
    present.iter().filter(|l| !l.is_empty() && !fixed.contains(&l.as_str())).cloned().collect()
}

fn build_layout(
    rows: &[Row],
    placed: &[usize],
    profile: &Profile,
    form: Form,
) -> (Vec<(&'static str, Vec<Column>)>, Vec<String>) {
    layout_from_columns(
        placed.iter().map(|&i| {
            let row = &rows[i];
            (row.block, row.column.as_str(), row.t.account_code.as_str())
        }),
        profile,
        form,
    )
}

fn taxable_purchase_columns(present: &BTreeSet<String>, profile: &Profile) -> Vec<Column> {
    let extras = ordered_extras(present, &profile.purchase_columns);
    let labels: Vec<String> =
        profile.purchase_columns.iter().map(|s| s.to_string()).chain(extras.iter().cloned()).collect();
    let mut cols: Vec<Column> = labels.iter().map(|l| Column::new(l, "tax", extras.contains(l))).collect();
    cols.push(Column::sum("계", "tax", labels));
    cols
}

fn exempt_purchase_columns(present: &BTreeSet<String>, profile: &Profile, sum_label: &str) -> Vec<Column> {
    let mut without_zero = present.clone();
    without_zero.remove("영세");
    let fixed = profile.exempt_columns();
    let extras = ordered_extras(&without_zero, &fixed);
    let labels: Vec<String> = fixed.iter().map(|s| s.to_string()).chain(extras.iter().cloned()).collect();
    let mut cols: Vec<Column> = labels.iter().map(|l| Column::new(l, "exempt", extras.contains(l))).collect();
    cols.push(Column::sum(sum_label, "exempt", labels));
    if present.contains("영세") {
        cols.push(Column::new("영세", "exempt", true));
    }
    cols
}

// Both writing and reviewing a saved template must agree on the data-dependent column order.
pub(crate) fn layout_from_columns<'a>(
    placements: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
    profile: &Profile,
    form: Form,
) -> (Vec<(&'static str, Vec<Column>)>, Vec<String>) {
    let mut present: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut first_code: BTreeMap<&str, &str> = BTreeMap::new();
    for (block, label, code) in placements {
        present.entry(block).or_default().insert(label.to_string());
        if block == SALES {
            let entry = first_code.entry(label).or_insert(code);
            *entry = (*entry).min(code);
        }
    }
    let empty = BTreeSet::new();
    let get = |b: &str| present.get(b).unwrap_or(&empty);
    let mut layout: Vec<(&'static str, Vec<Column>)> = Vec::new();
    let mut added: Vec<String> = Vec::new();

    layout.push((PURCHASE, taxable_purchase_columns(get(PURCHASE), profile)));
    if form == Form::Current {
        layout.push((CARD_TAXABLE, taxable_purchase_columns(get(CARD_TAXABLE), profile)));
        layout.push((CASH_TAXABLE, taxable_purchase_columns(get(CASH_TAXABLE), profile)));
    }
    layout.push((EXEMPT, exempt_purchase_columns(get(EXEMPT), profile, "면세 계")));
    layout.push((NONDEDUCTIBLE, vec![Column::new("불공", "tax", false)]));
    if form == Form::Current {
        layout.push((CARD_EXEMPT, exempt_purchase_columns(get(CARD_EXEMPT), profile, "계")));
        layout.push((CASH_EXEMPT, exempt_purchase_columns(get(CASH_EXEMPT), profile, "계")));
    } else {
        let card_extras = ordered_extras(get(CARD), &profile.card_columns);
        let card_labels: Vec<String> =
            profile.card_columns.iter().map(|s| s.to_string()).chain(card_extras.iter().cloned()).collect();
        let taxable_cards: Vec<String> =
            card_labels.iter().filter(|l| !EXEMPT_CARD_COLUMNS.contains(&l.as_str())).cloned().collect();
        let mut cols: Vec<Column> = card_labels
            .iter()
            .map(|l| {
                let kind = if EXEMPT_CARD_COLUMNS.contains(&l.as_str()) { "exempt" } else { "tax" };
                Column::new(l, kind, card_extras.contains(l))
            })
            .collect();
        cols.push(Column::sum("공제 계", "tax", taxable_cards));
        layout.push((CARD, cols));
    }

    let sales_present = get(SALES);
    let mut accounts: Vec<String> =
        sales_present.iter().filter(|l| !["고정", "영세", "면세"].contains(&l.as_str())).cloned().collect();
    if accounts.is_empty() {
        accounts.push("세금계산서".into());
    }
    accounts.sort_by(|a, b| {
        (first_code.get(a.as_str()).copied().unwrap_or("999"), a)
            .cmp(&(first_code.get(b.as_str()).copied().unwrap_or("999"), b))
    });
    let mut taxable_sales = accounts.clone();
    taxable_sales.push("고정".into());
    let mut cols: Vec<Column> = taxable_sales.iter().map(|l| Column::new(l, "tax", false)).collect();
    cols.push(Column::sum("계", "tax", taxable_sales.clone()));
    if sales_present.contains("영세") {
        cols.push(Column::new("영세", "exempt", true));
    }
    if profile.sales_exempt_fixed || sales_present.contains("면세") {
        cols.push(Column::new("면세", "exempt", !profile.sales_exempt_fixed));
    }
    layout.push((SALES, cols));

    let payment_present = get(PAYMENT);
    if !profile.payment_columns.is_empty() || !payment_present.is_empty() {
        let fixed: Vec<&str> = if profile.payment_columns.is_empty() {
            DEFAULT_PAYMENT_ORDER.iter().copied().filter(|l| payment_present.contains(*l)).collect()
        } else {
            profile.payment_columns.clone()
        };
        let extras = ordered_extras(payment_present, &fixed);
        let labels: Vec<String> = fixed.iter().map(|s| s.to_string()).chain(extras.iter().cloned()).collect();
        let is_taxable = |l: &str| l != "현금" && !EXEMPT_PAYMENT.contains(&l) && !ZERO_PAYMENT.contains(&l);
        let taxable: Vec<String> = labels.iter().filter(|l| is_taxable(l)).cloned().collect();
        let exempt: Vec<String> = labels.iter().filter(|l| EXEMPT_PAYMENT.contains(&l.as_str())).cloned().collect();
        let extra = |l: &str| if profile.payment_columns.is_empty() { true } else { extras.iter().any(|e| e == l) };
        let mut cols: Vec<Column> = taxable.iter().map(|l| Column::new(l, "amount", extra(l))).collect();
        cols.push(Column::sum("과세 계", "amount", taxable.clone()));
        if labels.iter().any(|l| l == "현금") {
            cols.push(Column::new("현금", "amount", extra("현금")));
        }
        for l in ZERO_PAYMENT.into_iter().filter(|l| payment_present.contains(*l)) {
            cols.push(Column::new(l, "amount", extra(l)));
        }
        cols.extend(exempt.iter().map(|l| Column::new(l, "amount", extra(l))));
        layout.push((PAYMENT, cols));
        if profile.payment_columns.is_empty() {
            added.push(format!("{} 블록", block_title(PAYMENT)));
        }
    }

    for (block, columns) in &layout {
        added.extend(columns.iter().filter(|c| c.extra).map(|c| format!("{} · {}", block_title(block), c.label)));
    }
    (layout, added)
}

pub fn cell_total<S: AsRef<str>>(cells: &Cells, block: &str, labels: &[S], field: &str) -> Decimal {
    let labels: BTreeSet<&str> = labels.iter().map(|s| s.as_ref()).collect();
    cells
        .iter()
        .filter(|((b, c, _), _)| b == block && labels.contains(c.as_str()))
        .map(|(_, a)| a.field(field))
        .sum::<Decimal>()
        .normalize()
}

pub(crate) const DEEMED_BLOCKS: [&str; 3] = [EXEMPT, CARD_EXEMPT, CASH_EXEMPT];

/// 부가가치세법 제46조: 신용카드매출전표 등 발행세액공제의 연간(1기+2기) 한도. 공제율 13/1000과 함께 2027-12-31까지다(2026-12 개정으로 1년 연장).
pub const CARD_CREDIT_LIMIT: i64 = 10_000_000;

fn summary(
    cells: &Cells,
    layout: &[(&'static str, Vec<Column>)],
    settings: &CompanySettings,
    profile: &Profile,
    form: Form,
) -> Vec<SummaryRow> {
    let sum_labels = |block: &str, label: &str| -> Vec<String> {
        layout
            .iter()
            .find(|(b, _)| *b == block)
            .and_then(|(_, cols)| cols.iter().find(|c| c.label == label))
            .map(|c| c.sum_of.clone())
            .unwrap_or_default()
    };
    let z = Decimal::ZERO;
    let tenth = Decimal::new(1, 1);
    let one_one = Decimal::new(11, 1);
    let taxed_supply = cell_total(cells, PURCHASE, &sum_labels(PURCHASE, "계"), "supply");
    // 영세율 매입 세금계산서는 공급가액만 신고서 (10)에 들고 세액은 0이라 10%를 셈하는 금액에는 넣지 않는다. 원본 모양에는 없다. [VAT-D08]
    let zero_purchase = match form {
        Form::Current => cell_total(cells, EXEMPT, &["영세"], "supply"),
        Form::Classic => z,
    };
    let invoice_supply = taxed_supply + zero_purchase;
    let invoice_tax = d0(taxed_supply * tenth);
    let fixed_supply = cell_total(cells, PURCHASE, &["고정"], "supply");
    let fixed_tax = cell_total(cells, PURCHASE, &["고정"], "tax");
    let card_total = |field: &str| -> Decimal {
        let blocks: &[(&str, &str)] = match form {
            Form::Current => &[(CARD_TAXABLE, "계"), (CASH_TAXABLE, "계")],
            Form::Classic => &[(CARD, "공제 계")],
        };
        blocks.iter().map(|(b, l)| cell_total(cells, b, &sum_labels(b, l), field)).sum()
    };
    let (card_supply, card_tax) = (card_total("supply"), card_total("tax"));
    let nd_supply = cell_total(cells, NONDEDUCTIBLE, &["불공"], "supply");
    let nd_tax = cell_total(cells, NONDEDUCTIBLE, &["불공"], "tax");
    let deemed = profile.has_input(INPUT_DEEMED);
    // 의제에는 면세 계산서와 함께 카드·현금영수증으로 산 면세 원재료도 넣는다(예전 결과에는 없다). [VAT-D03]
    let deemed_supply = if deemed && profile.fills_deemed {
        DEEMED_BLOCKS.iter().map(|b| cell_total(cells, b, &[profile.exempt_label], "supply")).sum()
    } else {
        z
    };
    let purchase_supply = invoice_supply + card_supply + deemed_supply - nd_supply;
    let purchase_tax = invoice_tax + card_tax - nd_tax;

    let sales_supply = cell_total(cells, SALES, &sum_labels(SALES, "계"), "supply");
    let sales_tax = d0(sales_supply * tenth);
    let zero_rated = cell_total(cells, SALES, &["영세"], "supply");
    let zero_other = cell_total(cells, PAYMENT, &ZERO_PAYMENT, "total");
    let payment_taxable = cell_total(cells, PAYMENT, &sum_labels(PAYMENT, "과세 계"), "total");
    let card_out_supply = u0(payment_taxable / one_one);
    let card_out_tax = payment_taxable - card_out_supply;
    let cash_total = cell_total(cells, PAYMENT, &["현금"], "total");
    let other_supply = u0(cash_total / one_one);
    let other_tax = cash_total - other_supply;
    let taxable_supply = sales_supply + zero_rated + zero_other + card_out_supply + other_supply;
    let taxable_tax = sales_tax + card_out_tax + other_tax;
    let exempt_invoice = cell_total(cells, SALES, &["면세"], "supply");
    let exempt_payment = cell_total(cells, PAYMENT, &EXEMPT_PAYMENT, "total");
    let exempt_total = exempt_invoice + exempt_payment;
    let payable = taxable_tax - purchase_tax;
    let card_deduction = if settings.card_deduction_eligible {
        z.max(
            d0(payment_taxable * Decimal::from(13) / Decimal::from(1000))
                .min(payable)
                .min(Decimal::from(CARD_CREDIT_LIMIT)),
        )
    } else {
        z
    };
    let taxi_relief = if profile.taxi_relief { z.max(d0(payable * Decimal::new(99, 2))) } else { z };
    let row = |key, label, supply: Option<Decimal>, tax: Option<Decimal>| SummaryRow { key, label, supply, tax };
    let mut rows = vec![
        row("general", "일반", Some(invoice_supply - fixed_supply), Some(invoice_tax - fixed_tax)),
        row("fixed", "고정", Some(fixed_supply), Some(fixed_tax)),
        row("invoice", "세금계산서 계", Some(invoice_supply), Some(invoice_tax)),
        row("card", "카드", Some(card_supply), Some(card_tax)),
    ];
    if deemed {
        rows.push(row("deemed", "의제", Some(deemed_supply), Some(z)));
    }
    rows.extend([
        row("nondeductible", "불공", Some(nd_supply), Some(nd_tax)),
        row("purchase", "매입계", Some(purchase_supply), Some(purchase_tax)),
        row("sales_invoice", "세금계산서", Some(sales_supply), Some(sales_tax)),
        row("zero_rated", "영세", Some(zero_rated), Some(z)),
        row("zero_other", "기타 영세", Some(zero_other), Some(z)),
        row("card_out", "카드외", Some(card_out_supply), Some(card_out_tax)),
        row("other", "기타(건별)", Some(other_supply), Some(other_tax)),
        row("taxable", "과세계", Some(taxable_supply), Some(taxable_tax)),
        row("exempt_invoice", "면세 계산서", Some(exempt_invoice), None),
        row("exempt_payment", "면세 결제", Some(exempt_payment), None),
        row("exempt", "면세계", Some(exempt_total), None),
        row("total_sales", "총매출", Some(taxable_supply + exempt_total), None),
        row("payable", "납부(환급)세액", None, Some(payable)),
        row("card_deduction", "카드공제", None, Some(card_deduction)),
    ]);
    if profile.taxi_relief {
        rows.push(row("taxi_relief", "택시 경감세액", None, Some(taxi_relief)));
    }
    rows.push(row("final", "차감 납부할 세액", None, Some(payable - card_deduction - taxi_relief)));
    if profile.taxi_relief {
        rows.extend([
            row("taxi_drivers", "운수종사자 지급(90%)", None, Some(z.max(u0(payable * Decimal::new(9, 1))))),
            row("taxi_reduction", "감차 보상(5%)", None, Some(z.max(d0(payable * Decimal::new(5, 2))))),
            row("taxi_welfare", "운수종사자 복지(4%)", None, Some(z.max(d0(payable * Decimal::new(4, 2))))),
        ]);
    }
    rows
}

/// 복수거래를 계정별 줄로 나눈다. 세액은 원장에 계정별로 없어 공급가액 비율로 나누고 끝수는 가장 큰 계정에 둔다.
/// 매수는 금액이 가장 큰 계정에만 1을 준다(사용자 결정). [VAT-D04]
fn split_by_account(t: &Transaction) -> Vec<(Transaction, i64)> {
    if t.splits.is_empty() {
        return vec![(t.clone(), 1)];
    }
    let mut largest = 0;
    for (i, s) in t.splits.iter().enumerate() {
        if s.supply.abs() > t.splits[largest].supply.abs() {
            largest = i;
        }
    }
    let mut parts: Vec<(Transaction, i64)> = t
        .splits
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let tax =
                if t.supply_amount.is_zero() { Decimal::ZERO } else { d0(t.tax_amount * s.supply / t.supply_amount) };
            let part = Transaction {
                supply_amount: s.supply,
                tax_amount: tax,
                total_amount: s.supply + tax,
                account_code: s.code.clone(),
                account_name: s.name.clone(),
                ..t.clone()
            };
            (part, i64::from(i == largest))
        })
        .collect();
    let rest = t.tax_amount - parts.iter().map(|(p, _)| p.tax_amount).sum::<Decimal>();
    parts[largest].0.tax_amount += rest;
    parts[largest].0.total_amount += rest;
    parts
}

fn decimal_sum<'a>(rows: impl Iterator<Item = &'a Row>, field: &str) -> Decimal {
    rows.map(|r| match field {
        "supply" => r.t.supply_amount,
        "tax" => r.t.tax_amount,
        _ => r.t.total_amount,
    })
    .sum()
}

/// 거래를 업종 틀에 배치하고 집계·요약·검산을 만든다. 기간을 주지 않으면 기본 기간이다.
pub fn process_transactions(
    transactions: &[Transaction],
    settings: &CompanySettings,
    period: Option<Period>,
) -> Result<ProcessingResult, String> {
    process(transactions, settings, period, Form::Current)
}

/// 원본 tally와 같은 예전 모양. 원본 비교와 예전 결과 파일 읽기에만 쓴다.
pub fn process_classic(
    transactions: &[Transaction],
    settings: &CompanySettings,
    period: Option<Period>,
) -> Result<ProcessingResult, String> {
    process(transactions, settings, period, Form::Classic)
}

fn process(
    transactions: &[Transaction],
    settings: &CompanySettings,
    period: Option<Period>,
    form: Form,
) -> Result<ProcessingResult, String> {
    let mut seen = BTreeSet::new();
    if transactions.iter().any(|t| !seen.insert(t.row_id.clone())) {
        return Err("입력 상세 거래의 row_id가 중복되었습니다.".into());
    }
    let profile = match form {
        Form::Current => profile_for(&settings.industry),
        Form::Classic => profile_for(&settings.industry).original(),
    };
    let months: Vec<String> =
        transactions.iter().map(|t| t.month.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let periods = available_periods(&months);
    let period = period.or_else(|| default_period(&months));
    let period_months: BTreeSet<String> = period.map(|p| p.months().into_iter().collect()).unwrap_or_default();

    let mut rows: Vec<Row> = transactions
        .iter()
        .flat_map(split_by_account)
        .map(|(t, count)| {
            let in_period = period_months.contains(&t.month);
            let (block, column, override_note) =
                if in_period { place(&t, settings, &profile, form) } else { ("", String::new(), String::new()) };
            let candidate_reason = if in_period { find_nondeductible_candidate(&t, settings) } else { String::new() };
            Row { t, count, in_period, block, column, override_note, candidate_reason }
        })
        .collect();

    let placed: Vec<usize> = (0..rows.len()).filter(|&i| !rows[i].block.is_empty()).collect();
    let (layout, added) = build_layout(&rows, &placed, &profile, form);
    let mut cells: Cells = BTreeMap::new();
    let mut add = |block: &str, column: &str, t: &Transaction, count: i64| {
        let a = cells.entry((block.to_string(), column.to_string(), t.month.clone())).or_default();
        a.count += count;
        a.supply += t.supply_amount;
        a.tax += t.tax_amount;
        a.total += t.total_amount;
    };
    for &i in &placed {
        add(rows[i].block, &rows[i].column, &rows[i].t, rows[i].count);
    }
    for &i in &placed {
        if rows[i].block == PURCHASE && rows[i].t.original_type == "불공" {
            add(NONDEDUCTIBLE, "불공", &rows[i].t, rows[i].count);
        }
    }
    let summary = summary(&cells, &layout, settings, &profile, form);

    let in_period: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].in_period).collect();
    let unsupported: Vec<usize> = in_period.iter().copied().filter(|&i| rows[i].block.is_empty()).collect();
    let unclassified: Vec<usize> = in_period.iter().copied().filter(|&i| rows[i].column == "미분류").collect();
    // 업종에 맞지 않는 상품·원재료 계정이라 구분이 잘못되었을 가능성이 큰 매입. 계정 예외로 지정한 코드는 의도한 것으로 본다.
    let review: Vec<usize> = in_period
        .iter()
        .copied()
        .filter(|&i| {
            let t = &rows[i].t;
            t.division == "매입"
                && !settings.account_overrides.contains_key(&t.account_code)
                && !settings.account_overrides.contains_key(account_parent(&t.account_code))
                && profile.needs_review(&t.original_type, &t.account_code)
        })
        .collect();
    let candidates: Vec<usize> = in_period.iter().copied().filter(|&i| !rows[i].candidate_reason.is_empty()).collect();
    let excluded: Vec<usize> = (0..rows.len()).filter(|&i| !rows[i].in_period).collect();
    let override_notes: Vec<String> = rows
        .iter()
        .map(|r| r.override_note.clone())
        .filter(|n| !n.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let int = |n: usize| CheckValue::Int(n as i64);
    let sheets = |rows: &mut dyn Iterator<Item = &Row>| CheckValue::Int(rows.map(|r| r.count).sum());
    let unsupported_detail = if unsupported.is_empty() {
        "기간 안 모든 유형이 집계 대상입니다.".to_string()
    } else {
        let kinds: BTreeSet<String> =
            unsupported.iter().map(|&i| format!("{} {}", rows[i].t.division, rows[i].t.original_type)).collect();
        format!("집계할 수 없는 유형: {}", kinds.into_iter().collect::<Vec<_>>().join(", "))
    };
    let mut checks = vec![
        validation_row(
            "기간 안 상세 거래 없음",
            int(0),
            int(usize::from(in_period.is_empty())),
            "선택한 과세기간에 상세 거래가 없으면 실패합니다.",
        ),
        validation_row("미집계 유형 건수", int(0), int(unsupported.len()), &unsupported_detail),
    ];
    for division in ["매입", "매출"] {
        let source = || in_period.iter().map(|&i| &rows[i]).filter(|r| r.t.division == division);
        let kept = || placed.iter().map(|&i| &rows[i]).filter(|r| r.t.division == division);
        checks.extend([
            validation_row(&format!("{division} 집계 보존 건수"), sheets(&mut source()), sheets(&mut kept()), ""),
            validation_row(
                &format!("{division} 집계 보존 공급가액"),
                CheckValue::Dec(decimal_sum(source(), "supply")),
                CheckValue::Dec(decimal_sum(kept(), "supply")),
                "",
            ),
            validation_row(
                &format!("{division} 집계 보존 세액"),
                CheckValue::Dec(decimal_sum(source(), "tax")),
                CheckValue::Dec(decimal_sum(kept(), "tax")),
                "",
            ),
        ]);
    }
    checks.push(validation_row(
        "계정 미분류 건수",
        int(0),
        int(unclassified.len()),
        "계정코드가 비었거나 세 자리 숫자가 아닌 매입입니다.",
    ));
    if profile.reviews_accounts() {
        checks.push(validation_row(
            "구분요망 건수",
            int(0),
            int(review.len()),
            &format!(
                "{} 업종은 146·153·156 중 세금계산서·카드 과세 매입에 {}, 면세 매입에 {}만 씁니다. \
                 다른 계정은 구분이 잘못되었을 수 있어 구분요망 시트에 모았습니다. 집계 위치는 바꾸지 않았습니다.",
                profile.name, profile.invoice_account, profile.exempt_account
            ),
        ));
    }
    let excluded_months: BTreeSet<&str> = excluded.iter().map(|&i| rows[i].t.month.as_str()).collect();
    let in_rows = || in_period.iter().map(|&i| &rows[i]);
    checks.extend([
        information_row(
            "과세기간",
            CheckValue::Text(period.map(|p| p.label()).unwrap_or_else(|| "없음".into())),
            &period.map(|p| p.months().join(", ")).unwrap_or_default(),
        ),
        information_row("기간 안 상세 거래 건수", sheets(&mut in_rows()), ""),
        information_row(
            "기간 밖 제외 건수",
            sheets(&mut excluded.iter().map(|&i| &rows[i])),
            &excluded_months.into_iter().collect::<Vec<_>>().join(", "),
        ),
        information_row("틀에 없어 기타로 넣은 계정 예외", int(override_notes.len()), &override_notes.join(", ")),
        information_row("틀에 없어 추가한 열·블록", int(added.len()), &added.join(", ")),
        information_row("불공 후보 건수", int(candidates.len()), "판정 없이 불공후보 시트에 목록만 표시합니다."),
        information_row("기간 안 공급가액 합계", CheckValue::Dec(decimal_sum(in_rows(), "supply")), ""),
        information_row("기간 안 세액 합계", CheckValue::Dec(decimal_sum(in_rows(), "tax")), ""),
        information_row("기간 안 합계금액 합계", CheckValue::Dec(decimal_sum(in_rows(), "total")), ""),
    ]);
    for month in period.map(|p| p.months()).unwrap_or_default() {
        checks.push(information_row(
            &format!("{month} 합계금액"),
            CheckValue::Dec(decimal_sum(in_rows().filter(|r| r.t.month == month), "total")),
            "",
        ));
    }
    let validation_passed = checks.iter().filter(|c| c.status != "정보").all(|c| c.status == "통과");
    // 행 순서를 바꾸지 않았으므로 rows를 그대로 넘긴다.
    rows.shrink_to_fit();
    Ok(ProcessingResult {
        form,
        rows,
        settings: settings.clone(),
        profile,
        period,
        periods,
        empty_months: period_months.into_iter().filter(|m| months.binary_search(m).is_err()).collect(),
        layout,
        cells,
        summary,
        candidates,
        unclassified,
        review,
        validation: checks,
        validation_passed,
        notes: added,
    })
}
