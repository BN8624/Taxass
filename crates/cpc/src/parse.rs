//! 원본 엑셀 셀 값에서 날짜와 금액을 읽는다. 원본 `parseDate`·`parseAmount`·`detectDateOrder`와 같은 규칙이다.

use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate};
use regex::Regex;

use crate::js;

/// 엑셀에서 읽은 셀 하나. SheetJS가 넘기던 값의 종류와 맞춘다.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Empty,
    Number(f64),
    /// 날짜 서식이 붙은 숫자 셀(엑셀 일련번호).
    Date(f64),
    Text(String),
    Error(String),
    Bool(bool),
}

impl Cell {
    pub fn is_empty(&self) -> bool {
        matches!(self, Cell::Empty)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateOrder {
    /// 월/일/연
    Mdy,
    /// 일/월/연
    Dmy,
}

static RE_YMD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]{4})[./-]([0-9]{1,2})[./-]([0-9]{1,2})(?:[ T].*)?$").unwrap());
static RE_COMPACT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([0-9]{4})([0-9]{2})([0-9]{2})$").unwrap());
static RE_KOREAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]{4})\s*년\s*([0-9]{1,2})\s*월\s*([0-9]{1,2})\s*(?:일)?").unwrap());
static RE_XXY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]{1,2})[./-]([0-9]{1,2})[./-]([0-9]{4})(?:[ T].*)?$").unwrap());
static RE_YY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]{2})[./-]([0-9]{1,2})[./-]([0-9]{1,2})(?:[ T].*)?$").unwrap());
static RE_ACCOUNTING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\(([\s\S]*)\)\s*(?:원)?$").unwrap());
static RE_CURRENCY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[₩￦$€£¥원]").unwrap());
static RE_SEPARATORS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s,]").unwrap());
static RE_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]+(?:\.[0-9]+)?$").unwrap());

/// 2자리 연도: 00–69 → 2000–2069, 70–99 → 1970–1999
fn expand_two_digit_year(yy: u32) -> i32 {
    if yy <= 69 { 2000 + yy as i32 } else { 1900 + yy as i32 }
}

/// JavaScript `new Date(y, m - 1, d)`가 넘치지 않고 같은 연·월·일을 돌려줄 때만 유효하다.
/// JS는 0–99년을 1900년대로 바꾸므로 그 연도는 무효가 된다.
fn make_valid_date(y: i64, m: i64, d: i64) -> Option<NaiveDate> {
    if !(100..=275_000).contains(&y) {
        return None;
    }
    NaiveDate::from_ymd_opt(y as i32, u32::try_from(m).ok()?, u32::try_from(d).ok()?)
}

fn num(s: &str) -> i64 {
    s.parse().unwrap_or(-1)
}

/// 엑셀 일련번호를 날짜로 바꾼다(1899-12-30 기준, 시각은 버린다).
pub fn serial_to_date(serial: f64) -> Option<NaiveDate> {
    // 엑셀이 표시할 수 있는 마지막 날짜는 9999-12-31이다.
    if !(0.0..2_958_466.0).contains(&serial) {
        return None;
    }
    const BASE_MS: f64 = -2_209_161_600_000.0; // Date.UTC(1899, 11, 30)
    const DAY_MS: f64 = 86_400_000.0;
    let ms = (BASE_MS + serial * DAY_MS).trunc();
    if ms.abs() > 8.64e15 {
        return None;
    }
    let days = (ms / DAY_MS).floor() as i64;
    NaiveDate::from_ymd_opt(1970, 1, 1)?.checked_add_signed(chrono::Duration::days(days))
}

fn cell_text(cell: &Cell) -> Option<String> {
    match cell {
        Cell::Text(s) => Some(s.clone()),
        Cell::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub fn parse_date(cell: &Cell, order: DateOrder) -> Option<NaiveDate> {
    let raw = match cell {
        Cell::Empty => return None,
        Cell::Number(v) if v.fract() == 0.0 && (10_000_000.0..100_000_000.0).contains(v) => {
            let n = *v as i64;
            return make_valid_date(n / 10000, n / 100 % 100, n % 100);
        }
        Cell::Number(v) | Cell::Date(v) => return serial_to_date(*v),
        Cell::Text(s) if s.is_empty() => return None,
        other => cell_text(other)?,
    };
    let s = js::trim(&raw);

    if let Some(c) = RE_YMD.captures(s) {
        return make_valid_date(num(&c[1]), num(&c[2]), num(&c[3]));
    }
    if let Some(c) = RE_COMPACT.captures(s) {
        return make_valid_date(num(&c[1]), num(&c[2]), num(&c[3]));
    }
    if let Some(c) = RE_KOREAN.captures(s) {
        return make_valid_date(num(&c[1]), num(&c[2]), num(&c[3]));
    }
    if let Some(c) = RE_XXY.captures(s) {
        return match order {
            DateOrder::Dmy => make_valid_date(num(&c[3]), num(&c[2]), num(&c[1])),
            DateOrder::Mdy => make_valid_date(num(&c[3]), num(&c[1]), num(&c[2])),
        };
    }
    if let Some(c) = RE_YY.captures(s) {
        let y = expand_two_digit_year(c[1].parse().ok()?);
        return make_valid_date(i64::from(y), num(&c[2]), num(&c[3]));
    }
    None
}

/// 파일 전체를 훑어 첫 숫자가 12를 넘는 `xx/xx/YYYY` 유효한 날짜가 있으면 일/월/연으로 본다.
pub fn detect_date_order<'a>(cells: impl IntoIterator<Item = &'a Cell>) -> DateOrder {
    for cell in cells {
        let Some(raw) = cell_text(cell) else { continue };
        if raw.is_empty() {
            continue;
        }
        if let Some(c) = RE_XXY.captures(js::trim(&raw))
            && num(&c[1]) > 12
            && make_valid_date(num(&c[3]), num(&c[2]), num(&c[1])).is_some()
        {
            return DateOrder::Dmy;
        }
    }
    DateOrder::Mdy
}

/// 금액 해석 결과. 실패하면 `ok == false`이고 값은 0이다.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Amount {
    pub ok: bool,
    pub value: f64,
}

impl Amount {
    const ZERO: Amount = Amount { ok: true, value: 0.0 };
    const FAIL: Amount = Amount { ok: false, value: 0.0 };
}

/// 통화기호·천단위 쉼표·회계식 괄호 음수·부호를 인식한다.
pub fn parse_amount(cell: &Cell) -> Amount {
    let raw = match cell {
        Cell::Empty => return Amount::ZERO,
        Cell::Number(v) => {
            return if v.is_finite() { Amount { ok: true, value: *v } } else { Amount::FAIL };
        }
        // 날짜 셀은 JS에서 Date 객체 문자열이 되어 해석에 실패한다.
        Cell::Date(_) | Cell::Error(_) => return Amount::FAIL,
        Cell::Text(s) => s.clone(),
        Cell::Bool(b) => b.to_string(),
    };
    let mut s = js::trim(&raw).to_string();
    if s.is_empty() {
        return Amount::ZERO;
    }

    let mut neg = false;
    if let Some(c) = RE_ACCOUNTING.captures(&s) {
        neg = true;
        let mut inner = js::trim(&c[1]).to_string();
        if inner.starts_with('-') || inner.starts_with('+') {
            inner = js::trim(&inner[1..]).to_string();
        }
        s = inner;
    } else if let Some(rest) = s.strip_prefix('-') {
        neg = true;
        s = js::trim(rest).to_string();
    } else if let Some(rest) = s.strip_prefix('+') {
        s = js::trim(rest).to_string();
    }

    let s = RE_CURRENCY.replace_all(&s, "");
    let s = RE_SEPARATORS.replace_all(&s, "");
    if s.is_empty() || s == "." || s == "-" || !RE_NUMBER.is_match(&s) {
        return Amount::FAIL;
    }
    match s.parse::<f64>() {
        Ok(n) if n.is_finite() => Amount { ok: true, value: if neg { -n } else { n } },
        _ => Amount::FAIL,
    }
}

/// 가장 많이 나온 연도(동률이면 먼저 나온 연도)를 고른다.
pub fn mode_year(dates: impl IntoIterator<Item = NaiveDate>) -> Option<i32> {
    let mut counts: Vec<(i32, usize)> = Vec::new();
    for d in dates {
        match counts.iter_mut().find(|(y, _)| *y == d.year()) {
            Some((_, c)) => *c += 1,
            None => counts.push((d.year(), 1)),
        }
    }
    let mut best: Option<(i32, usize)> = None;
    for (y, c) in counts {
        if best.is_none_or(|(_, bc)| c > bc) {
            best = Some((y, c));
        }
    }
    best.map(|(y, _)| y)
}

#[cfg(test)]
mod tests {
    //! 원본 저장소 test/parse-boundary-test.js의 경계값을 옮긴 것.
    use super::*;

    fn t(s: &str) -> Cell {
        Cell::Text(s.to_string())
    }
    fn ymd(d: Option<NaiveDate>) -> Option<String> {
        d.map(|d| d.format("%Y-%m-%d").to_string())
    }
    fn pd(s: &str) -> Option<String> {
        ymd(parse_date(&t(s), DateOrder::Mdy))
    }
    fn some(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn parse_date_boundaries() {
        assert_eq!(pd("2024.01.05"), some("2024-01-05"));
        assert_eq!(pd("2024-01-05"), some("2024-01-05"));
        assert_eq!(pd("2024/1/5"), some("2024-01-05"));
        assert_eq!(pd("20240105"), some("2024-01-05"));
        assert_eq!(pd("1/5/2024"), some("2024-01-05"));
        assert_eq!(pd("12/31/2024"), some("2024-12-31"));
        assert_eq!(ymd(parse_date(&t("25/1/2024"), DateOrder::Dmy)), some("2024-01-25"));
        assert_eq!(ymd(parse_date(&t("1/12/2024"), DateOrder::Dmy)), some("2024-12-01"));
        assert_eq!(ymd(parse_date(&t("1/12/2024"), DateOrder::Mdy)), some("2024-01-12"));
        assert_eq!(pd("24.01.05"), some("2024-01-05"));
        assert_eq!(pd("24/01/05"), some("2024-01-05"));
        assert_eq!(pd("69.12.31"), some("2069-12-31"));
        assert_eq!(pd("70.01.01"), some("1970-01-01"));
        assert_eq!(pd("2024년 1월 5일"), some("2024-01-05"));
        assert_eq!(pd("2024년1월5일"), some("2024-01-05"));
        assert_eq!(pd(""), None);
        assert_eq!(pd("not-a-date"), None);
        assert_eq!(pd("2/30/2024"), None);
        assert_eq!(pd("2024.13.01"), None);
        // JS Date는 0–99년을 1900년대로 바꾸므로 무효
        assert_eq!(pd("0024.01.05"), None);
    }

    #[test]
    fn numeric_yyyymmdd_is_a_calendar_date() {
        let parse = |n| ymd(parse_date(&Cell::Number(n), DateOrder::Mdy));
        assert_eq!(parse(20260115.0), some("2026-01-15"));
        assert_eq!(parse(20260229.0), None);
        assert_eq!(parse(20240229.0), some("2024-02-29"));
    }

    #[test]
    fn parse_date_from_serial() {
        // 45296 = 2024-01-05
        assert_eq!(ymd(parse_date(&Cell::Number(45296.0), DateOrder::Mdy)), some("2024-01-05"));
        assert_eq!(ymd(parse_date(&Cell::Date(45296.75), DateOrder::Mdy)), some("2024-01-05"));
        assert_eq!(parse_date(&Cell::Empty, DateOrder::Mdy), None);
        assert_eq!(parse_date(&Cell::Bool(true), DateOrder::Mdy), None);
    }

    #[test]
    fn detect_date_order_boundaries() {
        let order = |v: &[&str]| detect_date_order(v.iter().map(|s| t(s)).collect::<Vec<_>>().iter());
        assert_eq!(order(&[]), DateOrder::Mdy);
        assert_eq!(order(&["1/5/2024", "12/31/2024", "6/15/2024"]), DateOrder::Mdy);
        assert_eq!(order(&["1/5/2024", "13/1/2024"]), DateOrder::Dmy);
        assert_eq!(order(&["25/12/2024"]), DateOrder::Dmy);
        assert_eq!(order(&["31/1/2024", "2/1/2024"]), DateOrder::Dmy);
        assert_eq!(order(&["12/1/2024", "1/12/2024"]), DateOrder::Mdy);
        assert_eq!(order(&["2024-01-05", "2024-12-31"]), DateOrder::Mdy);
        assert_eq!(order(&["2024.01.05", "5/1/2024", "20/3/2024"]), DateOrder::Dmy);
        let mixed = [Cell::Date(45296.0), t("5/1/2024")];
        assert_eq!(detect_date_order(mixed.iter()), DateOrder::Mdy);
    }

    #[test]
    fn impossible_day_is_not_evidence_for_reversing_the_entire_file() {
        for invalid in ["32/01/2026", "31/02/2026", "29/02/2025"] {
            let cells = [t("01/02/2026"), t("10/13/2026"), t(invalid)];
            let order = detect_date_order(&cells);
            assert_eq!(ymd(parse_date(&cells[0], order)), some("2026-01-02"));
            assert!(parse_date(&cells[1], order).is_some());
            assert!(parse_date(&cells[2], order).is_none());
        }
        let valid = [t("01/02/2024"), t("29/02/2024")];
        assert_eq!(ymd(parse_date(&valid[0], detect_date_order(&valid))), some("2024-02-01"));
    }

    #[test]
    fn mode_year_boundaries() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        let mixed = [d(2024, 1, 5), d(2024, 5, 10), d(2024, 12, 1), d(2001, 5, 24), d(1999, 1, 15)];
        assert_eq!(mode_year(mixed), Some(2024));
        assert_eq!(mode_year([d(2024, 3, 1), d(2024, 6, 1)]), Some(2024));
        assert_eq!(mode_year([]), None);
        let typo = [d(2024, 1, 5), d(2024, 2, 1), d(2024, 3, 1), d(1989, 12, 25)];
        assert_eq!(mode_year(typo), Some(2024));
        // 동률이면 먼저 나온 연도
        assert_eq!(mode_year([d(2023, 1, 1), d(2024, 1, 1)]), Some(2023));
    }

    #[test]
    fn parse_amount_boundaries() {
        let ok = |v: f64| Amount { ok: true, value: v };
        let pa = |s: &str| parse_amount(&t(s));
        assert_eq!(parse_amount(&Cell::Number(1000.0)), ok(1000.0));
        assert_eq!(pa("1,000"), ok(1000.0));
        assert_eq!(pa("₩1,000"), ok(1000.0));
        assert_eq!(pa("₩ 1,000"), ok(1000.0));
        assert_eq!(pa("(1,000)"), ok(-1000.0));
        assert_eq!(pa("(₩1,000)"), ok(-1000.0));
        assert_eq!(pa("(1,000원)"), ok(-1000.0));
        assert_eq!(pa("(1,000)원"), ok(-1000.0));
        assert_eq!(pa("(1,000) 원"), ok(-1000.0));
        assert_eq!(pa("(-1,000)"), ok(-1000.0));
        assert_eq!(pa("(+1,000)"), ok(-1000.0));
        assert_eq!(pa("-1,000"), ok(-1000.0));
        assert_eq!(pa("+500"), ok(500.0));
        assert_eq!(pa(""), ok(0.0));
        assert_eq!(parse_amount(&Cell::Empty), ok(0.0));
        assert_eq!(pa("abc"), Amount::FAIL);
        assert_eq!(pa("₩"), Amount::FAIL);
        assert_eq!(pa("1,234.5"), ok(1234.5));
        assert_eq!(parse_amount(&Cell::Number(f64::NAN)), Amount::FAIL);
        assert_eq!(parse_amount(&Cell::Date(45296.0)), Amount::FAIL);
    }
}
