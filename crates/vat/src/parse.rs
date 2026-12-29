//! 회계프로그램 매입매출장 엑셀에서 실제 상세 거래만 엄격하게 읽는다(원본 `tally/parser.py`).
//!
//! 셀 값은 openpyxl이 넘기던 종류(날짜, 숫자, 문자열, 참·거짓, 빈칸)로 맞추고, 오류 문구의 값 표시는
//! 파이썬 `repr`과 같게 쓴다.

use std::io::{Cursor, Read, Seek};
use std::path::Path;
use std::sync::LazyLock;

use calamine::{Data, Reader, Sheets, open_workbook_auto, open_workbook_auto_from_rs};
use chrono::{NaiveDate, NaiveDateTime};
use regex::Regex;
use rust_decimal::Decimal;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Empty,
    Number(f64),
    Str(String),
    Bool(bool),
    DateTime(NaiveDateTime),
}

pub const REQUIRED_COLUMNS: [&str; 12] = [
    "구분",
    "전표일자",
    "거래처",
    "품명",
    "공급가액",
    "부가세",
    "합계",
    "매입/매출 유형",
    "계정코드",
    "계정과목",
    "카드사명",
    "카드번호",
];

/// 도우미가 복수거래 매입에 분개장에서 찾은 계정을 적는 열. 손으로 받은 파일에는 없다. [VAT-D04]
pub const SPLIT_COLUMN: &str = "복수거래 계정";

const HEADER_ALIASES: [(&str, &[&str]); 13] = [
    ("구분", &["구분"]),
    ("전표일자", &["전표일자"]),
    ("거래처", &["거래처"]),
    ("품명", &["품명"]),
    ("공급가액", &["공급가액"]),
    ("부가세", &["부가세", "세액"]),
    ("합계", &["합계", "합계금액"]),
    ("매입/매출 유형", &["매입/매출유형", "매입매출유형"]),
    ("계정과목", &["계정과목"]),
    ("카드사명", &["카드사명"]),
    ("카드번호", &["카드번호"]),
    ("전자세금", &["전자세금"]),
    (SPLIT_COLUMN, &["복수거래계정"]),
];

const AGGREGATE_CAPTION_ENDINGS: [&str; 5] = ["월계", "누계", "합계", "총계", "소계"];

#[derive(Debug, Clone, PartialEq)]
pub struct Transaction {
    pub row_id: String,
    pub sheet: String,
    pub source_row: u32,
    pub division: String,
    pub date: NaiveDate,
    /// `YYYY-MM`
    pub month: String,
    pub vendor: String,
    pub item: String,
    pub supply_amount: Decimal,
    pub tax_amount: Decimal,
    pub total_amount: Decimal,
    pub original_type: String,
    pub account_code: String,
    pub account_name: String,
    pub card_company: String,
    pub card_number: String,
    /// `전자`, `종이`, 또는 전자세금 열이 없으면 빈 문자열
    pub electronic: String,
    /// 복수거래의 계정별 공급가액. 비어 있으면 한 계정 거래이거나 분개장에서 찾지 못한 것이다.
    pub splits: Vec<Split>,
    /// 복수거래 열에 적힌 글(찾지 못한 까닭과 후보 포함)
    pub split_note: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    pub code: String,
    pub name: String,
    pub supply: Decimal,
}

/// 파이썬 `str(float)`과 같은 표기(정수 값은 정수로 읽은 셀처럼 소수점 없이)
fn number_text(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 { format!("{}", v as i64) } else { format!("{v}") }
}

/// 파이썬 `repr(str)`
pub fn py_str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// 파이썬 `repr(value)`
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::Empty => "None".into(),
        Value::Number(n) => number_text(*n),
        Value::Str(s) => py_str_repr(s),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::DateTime(d) => {
            use chrono::{Datelike, Timelike};
            let mut s =
                format!("datetime.datetime({}, {}, {}, {}, {}", d.year(), d.month(), d.day(), d.hour(), d.minute());
            if d.second() != 0 || d.nanosecond() != 0 {
                s.push_str(&format!(", {}", d.second()));
            }
            if d.nanosecond() != 0 {
                s.push_str(&format!(", {}", d.nanosecond() / 1000));
            }
            s.push(')');
            s
        }
    }
}

/// 파이썬 `str(value).strip()`
fn clean_text(v: &Value) -> String {
    match v {
        Value::Empty => String::new(),
        Value::Number(n) => number_text(*n),
        Value::Str(s) => s.trim().to_string(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::DateTime(d) => d.format("%Y-%m-%d %H:%M:%S").to_string(),
    }
}

fn normalize_header(v: &Value) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
    if *v == Value::Empty {
        return String::new();
    }
    let raw = match v {
        Value::Str(s) => s.clone(),
        other => clean_text(other),
    };
    RE.replace_all(&raw, "").trim().to_string()
}

fn clean_code(v: &Value) -> String {
    match v {
        Value::Empty => String::new(),
        Value::Number(n) => number_text(*n),
        other => {
            let text = clean_text(other);
            match text.strip_suffix(".0") {
                Some(head) if !head.is_empty() && head.chars().all(|c| c.is_ascii_digit()) => head.to_string(),
                _ => text,
            }
        }
    }
}

/// `datetime.strptime` 형식 `%Y-%m-%d`, `%Y.%m.%d`, `%Y/%m/%d`(월·일은 한 자리도 받는다)
fn parse_date(v: &Value) -> Option<NaiveDate> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\d{4})([-./])(1[0-2]|0[1-9]|[1-9])([-./])(3[01]|[12]\d|0[1-9]|[1-9]| [1-9])$").unwrap()
    });
    match v {
        Value::DateTime(d) => Some(d.date()),
        Value::Str(s) => {
            let c = RE.captures(s.trim())?;
            if c[2] != c[4] {
                return None;
            }
            NaiveDate::from_ymd_opt(c[1].parse().ok()?, c[3].parse().ok()?, c[5].trim().parse().ok()?)
        }
        _ => None,
    }
}

/// 파이썬 `Decimal(text)`
fn parse_decimal(text: &str) -> Option<Decimal> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let ok_chars = t.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'));
    if !ok_chars {
        return None;
    }
    if t.contains(['e', 'E']) {
        return Decimal::from_scientific(t).ok();
    }
    let body = t.strip_prefix(['+', '-']).unwrap_or(t);
    if body.is_empty() || body == "." || body.matches('.').count() > 1 || body.contains(['+', '-']) {
        return None;
    }
    t.parse::<Decimal>().ok()
}

fn parse_amount(v: &Value, sheet: &str, row: u32, column: &str) -> Result<Decimal, String> {
    let invalid = || {
        format!(
            "금액 형식 오류. 시트={sheet}, 행={row}, 열={column}, 값={}. 임의로 추정하지 않았습니다. 원본 값을 확인하세요.",
            py_repr(v)
        )
    };
    match v {
        Value::Bool(_) | Value::Empty => Err(format!(
            "금액 형식 오류. 시트={sheet}, 행={row}, 열={column}, 값={}. 숫자 또는 천 단위 구분기호가 있는 숫자인지 확인하세요.",
            py_repr(v)
        )),
        Value::Number(n) => parse_decimal(&number_text(*n)).ok_or_else(invalid),
        other => {
            let mut text = clean_text(other);
            if text.is_empty() {
                return Err(format!(
                    "금액 형식 오류. 시트={sheet}, 행={row}, 열={column}, 값은 비어 있습니다. 원본 상세 거래의 금액을 확인하세요."
                ));
            }
            if text.starts_with('(') && text.ends_with(')') && text.len() >= 2 {
                text = format!("-{}", &text[1..text.len() - 1]);
            }
            parse_decimal(&taxass_money::ungroup(&text).ok_or_else(invalid)?).ok_or_else(invalid)
        }
    }
}

/// 전표일자 칸에 소계·합계 이름이 있고 유형·계정이 없는 줄. 유형이나 계정이 있으면 거래이므로 날짜 오류로 멈춘다.
fn is_total_row(row: &[Value], columns: &ColumnMap) -> bool {
    let at = |name: &str| cell(row, col(columns, name).expect("필수 열"));
    clean_text(at("전표일자")).contains('계')
        && is_aggregate_caption(at("전표일자"))
        && ["매입/매출 유형", "계정코드", "계정과목"].iter().all(|c| clean_text(at(c)).is_empty())
}

fn is_aggregate_caption(v: &Value) -> bool {
    static NON_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\W_]+").unwrap());
    static COUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+건$").unwrap());
    let text = NON_WORD.replace_all(&clean_text(v), "").into_owned();
    text == "계"
        || (text.chars().count() <= 8 && AGGREGATE_CAPTION_ENDINGS.iter().any(|e| text.ends_with(e)))
        || COUNT.is_match(&text)
}

/// 열 이름 → 열 위치(0부터)와 인식한 열 이름 목록
pub type ColumnMap = Vec<(&'static str, usize)>;

fn col(map: &ColumnMap, name: &str) -> Option<usize> {
    map.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
}

fn column_map(headers: &[Value]) -> (ColumnMap, Vec<&'static str>) {
    let normalized: Vec<String> = headers.iter().map(normalize_header).collect();
    let mut mapping: ColumnMap = Vec::new();
    let mut recognized = Vec::new();
    for (logical, aliases) in HEADER_ALIASES {
        if let Some(i) = normalized.iter().position(|h| aliases.contains(&h.as_str())) {
            mapping.push((logical, i));
            recognized.push(logical);
        }
    }
    if let Some(account) = col(&mapping, "계정과목")
        && let Some(i) = normalized[..account].iter().rposition(|h| h.to_lowercase() == "code")
    {
        mapping.push(("계정코드", i));
        recognized.push("계정코드");
    }
    (mapping, recognized)
}

fn has_all(map: &ColumnMap) -> bool {
    REQUIRED_COLUMNS.iter().all(|c| col(map, c).is_some())
}

fn cell(row: &[Value], i: usize) -> &Value {
    static EMPTY: Value = Value::Empty;
    row.get(i).unwrap_or(&EMPTY)
}

fn looks_like_detail(row: &[Value], columns: &ColumnMap) -> bool {
    let at = |name: &str| cell(row, col(columns, name).expect("필수 열"));
    let (mapping, _) = column_map(row);
    if has_all(&mapping) {
        return false;
    }
    if matches!(clean_text(at("구분")).as_str(), "매입" | "매출") {
        return true;
    }
    if ["매입/매출 유형", "계정코드", "계정과목"].iter().any(|c| !clean_text(at(c)).is_empty()) {
        return true;
    }
    // 품명이 '3건'이어도 매입·매출 구분이나 계정이 있으면 상세 거래다.
    if ["구분", "거래처", "품명"].iter().any(|c| is_aggregate_caption(at(c))) {
        return false;
    }
    let has_party = ["거래처", "품명"].iter().any(|c| !clean_text(at(c)).is_empty());
    let has_amount = ["공급가액", "부가세", "합계"].iter().any(|c| !clean_text(at(c)).is_empty());
    has_party && has_amount
}

fn normalize_type(v: &Value) -> String {
    let text = clean_text(v);
    match text.split_once('.') {
        Some((_, rest)) => rest.trim().to_string(),
        None => text,
    }
}

fn electronic_flag(row: &[Value], columns: &ColumnMap) -> String {
    match col(columns, "전자세금") {
        None => String::new(),
        Some(i) => {
            let status = clean_text(cell(row, i));
            if status.starts_with("전자") || status == "국세청성공" { "전자" } else { "종이" }.into()
        }
    }
}

/// `원재료(153) 800000` 줄들. `확인 필요`로 시작하면 도우미가 나누지 못한 것이다.
fn parse_splits(text: &str, supply: Decimal) -> Result<Vec<Split>, String> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.+)\((\d{3}|\d{5})\) (-?\d+)$").unwrap());
    if text.is_empty() || text.starts_with("확인 필요") {
        return Ok(vec![]);
    }
    let splits = text
        .lines()
        .map(|line| {
            let c =
                LINE.captures(line.trim()).ok_or_else(|| format!("{SPLIT_COLUMN} 형식 오류: {}", py_str_repr(line)))?;
            let supply = c[3].parse().map_err(|_| format!("{SPLIT_COLUMN} 금액 오류: {}", py_str_repr(line)))?;
            Ok(Split { name: c[1].trim().to_string(), code: c[2].to_string(), supply })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let total: Decimal = splits.iter().map(|s| s.supply).sum();
    if total != supply {
        return Err(format!("{SPLIT_COLUMN} 합계 {total}가 공급가액 {supply}와 다릅니다."));
    }
    Ok(splits)
}

pub struct SheetGrid {
    pub name: String,
    pub rows: Vec<Vec<Value>>,
}

fn to_value(d: &Data) -> Value {
    match d {
        Data::Empty => Value::Empty,
        Data::Int(i) => Value::Number(*i as f64),
        Data::Float(f) => Value::Number(*f),
        Data::String(s) => Value::Str(s.clone()),
        Data::Bool(b) => Value::Bool(*b),
        Data::DateTime(dt) => match dt.as_datetime() {
            Some(d) => Value::DateTime(d),
            None => Value::Number(dt.as_f64()),
        },
        Data::DateTimeIso(s) | Data::DurationIso(s) => Value::Str(s.clone()),
        Data::Error(e) => Value::Str(format!("{e}")),
    }
}

/// 통합 문서의 모든 시트를 1행·A열부터 채운 격자로 읽는다(실제 셀 기준).
pub fn read_grids(path: &Path) -> Result<Vec<SheetGrid>, String> {
    extract_grids(open_workbook_auto(path))
}

fn extract_grids<RS: Read + Seek>(wb: Result<Sheets<RS>, calamine::Error>) -> Result<Vec<SheetGrid>, String> {
    let mut wb = wb.map_err(|e| format!("엑셀 파일을 열 수 없습니다. 파일 형식과 암호 설정을 확인하세요. {e}"))?;
    let mut out = Vec::new();
    for name in wb.sheet_names().to_vec() {
        let range = wb
            .worksheet_range(&name)
            .map_err(|e| format!("엑셀 파일을 열 수 없습니다. 파일 형식과 암호 설정을 확인하세요. {e}"))?;
        let mut rows: Vec<Vec<Value>> = Vec::new();
        if let Some((r0, c0)) = range.start() {
            for (i, r) in range.rows().enumerate() {
                let abs = r0 as usize + i;
                while rows.len() <= abs {
                    rows.push(Vec::new());
                }
                let mut values = vec![Value::Empty; c0 as usize];
                values.extend(r.iter().map(to_value));
                while values.last() == Some(&Value::Empty) {
                    values.pop();
                }
                rows[abs] = values;
            }
        }
        out.push(SheetGrid { name, rows });
    }
    Ok(out)
}

fn find_header(grids: &[SheetGrid]) -> Result<(usize, usize, ColumnMap), String> {
    let mut best_sheet = "알 수 없음".to_string();
    let mut best: Vec<&'static str> = Vec::new();
    let mut ledgers: Vec<(usize, usize, ColumnMap)> = Vec::new();
    for (si, g) in grids.iter().enumerate() {
        for r in 0..30 {
            let row = g.rows.get(r).map(Vec::as_slice).unwrap_or(&[]);
            let (mapping, recognized) = column_map(row);
            if recognized.len() > best.len() {
                best_sheet = g.name.clone();
                best = recognized;
            }
            if has_all(&mapping) {
                ledgers.push((si, r + 1, mapping));
                break;
            }
        }
    }
    if ledgers.len() > 1 {
        let names = ledgers.iter().map(|(si, _, _)| grids[*si].name.as_str()).collect::<Vec<_>>().join(", ");
        return Err(format!(
            "필수 열이 모두 있는 원장 시트가 여러 개입니다. 시트={names}. \
             여러 원장 시트를 합치는 처리는 아직 검증되지 않아 한 시트만 처리하지 않고 중단했습니다. \
             원장 시트가 하나인 파일로 다시 내보내세요."
        ));
    }
    if let Some(found) = ledgers.pop() {
        return Ok(found);
    }
    let missing: Vec<&str> = REQUIRED_COLUMNS.iter().copied().filter(|c| !best.contains(c)).collect();
    let or_none = |v: &[&str]| if v.is_empty() { "없음".to_string() } else { v.join(", ") };
    Err(format!(
        "필수 열을 찾지 못했습니다. 찾지 못한 열={}, 인식한 열={}, 문제가 발생한 시트={best_sheet}. \
         전체 매입매출장 원본 형식과 열 제목을 확인하세요.",
        or_none(&missing),
        or_none(&best)
    ))
}

/// 전체 매입매출장에서 날짜가 있는 상세 거래만 읽는다.
pub fn parse_workbook(path: &Path) -> Result<Vec<Transaction>, String> {
    let grids = read_grids(path)?;
    parse_grids(&grids)
}

/// Parse the same bytes the caller verified, without reopening the source path.
pub fn parse_workbook_bytes(bytes: &[u8]) -> Result<Vec<Transaction>, String> {
    parse_grids(&extract_grids(open_workbook_auto_from_rs(Cursor::new(bytes)))?)
}

pub type QueryRange = (NaiveDate, NaiveDate);

#[derive(Default)]
pub struct QueryHeader {
    pub range: Option<QueryRange>,
    pub unreadable: bool,
    pub companies: Vec<String>,
}

fn collect_header_companies(parts: &[String], companies: &mut Vec<String>) {
    static OWNER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:^\s*|[|;·]\s*|\s+)(?:회사명|사업장명|업체명|상호\s*\(법인명\)|상호명?|법인명)(?:\s*[:：]\s*|\s+|$)",
        )
        .unwrap()
    });
    static NEXT_FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:^|[\s|;·,]+)(?:회사명|사업장명|업체명|상호명?|법인명|조회\s*기간|기간|사업자등록번호|대표자명?|(?:사업장\s*)?(?:주소|소재지)|도로명\s*주소|우편번호)\s*[:：]",
        )
        .unwrap()
    });
    for (i, part) in parts.iter().enumerate() {
        for line in part.lines() {
            for label in OWNER.find_iter(line) {
                let prefix = line[..label.start()].trim();
                if !prefix.is_empty()
                    && !label.as_str().starts_with(['|', ';', '·'])
                    && !prefix.contains([':', '：'])
                    && prefix != "매입매출장"
                {
                    continue;
                }
                let inline = line[label.end()..].trim();
                let value = if inline.is_empty() { parts.get(i + 1).map_or("", String::as_str) } else { inline };
                let name = NEXT_FIELD.find(value).map_or(value, |field| &value[..field.start()]).trim();
                if !name.is_empty() && !companies.iter().any(|n| n == name) {
                    companies.push(name.to_owned());
                }
            }
        }
    }
}

fn query_header(rows: &[Vec<Value>]) -> Result<QueryHeader, String> {
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^\s*(?:조\s*회\s*)?|[\s|·;]조\s*회\s*|[|·;]\s*)기\s*간(?:\s*[:：]\s*|\s+|$)").unwrap()
    });
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        let d = r"(\d{4}[-./]\d{1,2}[-./]\d{1,2}|\d{8}|\d{4}\s*년\s*\d{1,2}\s*월\s*\d{1,2}\s*일)";
        Regex::new(&format!(r"^\s*{d}(?:\s*[~～∼–—-]\s*|\s+){d}(?:[\s|·;]|$)")).unwrap()
    });
    let date = |s: &str| {
        if s.contains('년') {
            NaiveDate::parse_from_str(&s.split_whitespace().collect::<String>(), "%Y년%m월%d일").ok()
        } else {
            parse_date(&Value::Str(s.into())).or_else(|| NaiveDate::parse_from_str(s, "%Y%m%d").ok())
        }
    };
    let mut header = QueryHeader::default();
    for row in rows {
        let parts: Vec<String> = row
            .iter()
            .map(|v| match v {
                Value::DateTime(dt) => dt.date().to_string(),
                _ => clean_text(v),
            })
            .collect();
        collect_header_companies(&parts, &mut header.companies);
        for (i, part) in parts.iter().enumerate() {
            for label in LABEL.find_iter(part) {
                let tail = [&part[label.end()..], &parts[i + 1..].join(" ")].join(" ");
                let dates = RANGE
                    .captures(tail.trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == '：'))
                    .and_then(|m| Some((date(&m[1])?, date(&m[2])?)));
                let Some(range) = dates else {
                    header.unreadable = true;
                    continue;
                };
                if range.0 > range.1 {
                    return Err("매입매출장 머리말의 조회기간 시작일이 종료일보다 늦습니다.".into());
                }
                if header.range.replace(range).is_some_and(|old| old != range) {
                    return Err("매입매출장 머리말에 서로 다른 조회기간이 있습니다.".into());
                }
            }
        }
    }
    Ok(header)
}

pub fn parse_manual_workbook_bytes(bytes: &[u8]) -> Result<(Vec<Transaction>, QueryHeader), String> {
    let grids = extract_grids(open_workbook_auto_from_rs(Cursor::new(bytes)))?;
    let (si, header_row, columns) = find_header(&grids)?;
    let sheet = &grids[si];
    let heading = query_header(&sheet.rows[..header_row - 1])?;
    Ok((parse_sheet(sheet, header_row, columns)?, heading))
}

pub fn parse_grids(grids: &[SheetGrid]) -> Result<Vec<Transaction>, String> {
    let (si, header_row, columns) = find_header(grids)?;
    parse_sheet(&grids[si], header_row, columns)
}

fn parse_sheet(sheet: &SheetGrid, header_row: usize, columns: ColumnMap) -> Result<Vec<Transaction>, String> {
    let width = columns.iter().map(|(_, i)| *i).max().unwrap_or(0) + 1;
    let at = |row: &[Value], name: &str| cell(row, col(&columns, name).expect("필수 열")).clone();
    let mut out = Vec::new();
    for (idx, full) in sheet.rows.iter().enumerate().skip(header_row) {
        let source_row = (idx + 1) as u32;
        let row = &full[..full.len().min(width)];
        let raw_date = at(row, "전표일자");
        let date = parse_date(&raw_date);
        let division = clean_text(&at(row, "구분"));
        let Some(date) = date else {
            let date_text = clean_text(&raw_date);
            if is_total_row(row, &columns) || !looks_like_detail(row, &columns) {
                continue;
            }
            if date_text.is_empty() {
                return Err(format!(
                    "전표일자 누락. 시트={}, 행={source_row}. 구분·유형·거래처·금액 등 상세 거래 정보가 있지만 \
                     전표일자가 비어 있어 임의로 건너뛰지 않았습니다. 원본 전표일자를 확인하세요.",
                    sheet.name
                ));
            }
            return Err(format!(
                "전표일자 형식 오류. 시트={}, 행={source_row}, 값={}. 상세 거래로 보이지만 날짜를 읽을 수 없어 \
                 임의로 건너뛰지 않았습니다. 원본 전표일자 형식을 확인하세요.",
                sheet.name,
                py_repr(&raw_date)
            ));
        };
        if division != "매입" && division != "매출" {
            return Err(format!(
                "구분 값 오류. 시트={}, 행={source_row}, 값={}. 매입 또는 매출인지 확인하세요.",
                sheet.name,
                py_str_repr(&division)
            ));
        }
        let amount = |name: &str| parse_amount(&at(row, name), &sheet.name, source_row, name);
        let supply_amount = amount("공급가액")?;
        let tax_amount = amount("부가세")?;
        let total_amount = amount("합계")?;
        if supply_amount.checked_add(tax_amount) != Some(total_amount) {
            return Err(format!(
                "거래 금액 불일치. 시트={}, 행={source_row}: 공급가액 {supply_amount} + 부가세 {tax_amount}가 합계 {total_amount}와 다릅니다.",
                sheet.name
            ));
        }
        let split_note = col(&columns, SPLIT_COLUMN).map(|i| clean_text(cell(row, i))).unwrap_or_default();
        let splits = parse_splits(&split_note, supply_amount)
            .map_err(|e| format!("{e} 시트={}, 행={source_row}.", sheet.name))?;
        out.push(Transaction {
            row_id: format!("{}:{source_row}", sheet.name),
            sheet: sheet.name.clone(),
            source_row,
            division,
            date,
            month: date.format("%Y-%m").to_string(),
            vendor: clean_text(&at(row, "거래처")),
            item: clean_text(&at(row, "품명")),
            supply_amount,
            tax_amount,
            total_amount,
            original_type: normalize_type(&at(row, "매입/매출 유형")),
            account_code: clean_code(&at(row, "계정코드")),
            account_name: clean_text(&at(row, "계정과목")),
            card_company: clean_text(&at(row, "카드사명")),
            card_number: clean_text(&at(row, "카드번호")),
            electronic: electronic_flag(row, &columns),
            splits,
            split_note,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Value {
        Value::Str(v.into())
    }

    #[test]
    fn reprs_like_python() {
        assert_eq!(py_repr(&s("1,000원")), "'1,000원'");
        assert_eq!(py_repr(&s("it's")), "\"it's\"");
        assert_eq!(py_repr(&Value::Number(45000.0)), "45000");
        assert_eq!(py_repr(&Value::Number(1.5)), "1.5");
        assert_eq!(py_repr(&Value::Empty), "None");
        let d = NaiveDate::from_ymd_opt(2026, 1, 3).unwrap().and_hms_opt(0, 0, 0).unwrap();
        assert_eq!(py_repr(&Value::DateTime(d)), "datetime.datetime(2026, 1, 3, 0, 0)");
    }

    #[test]
    fn compound_accounts_must_add_up_to_the_supply_amount() {
        let supply = Decimal::from(1000);
        let read = |text: &str| parse_splits(text, supply);
        let two = read("원재료(도급)(156) 1200\n운반비(82400) -200").unwrap();
        assert_eq!((two[0].name.as_str(), two[0].code.as_str()), ("원재료(도급)", "156"));
        assert_eq!(two[1].supply, Decimal::from(-200));
        assert!(read("").unwrap().is_empty() && read("확인 필요: 분개장에서 찾지 못했습니다.").unwrap().is_empty());
        assert!(read("원재료(153) 999").unwrap_err().contains("합계"));
        assert!(read("원재료 1000").unwrap_err().contains("형식"));
    }

    #[test]
    fn declared_electronic_status_and_amount_total() {
        let mut header = REQUIRED_COLUMNS.map(|name| s(if name == "계정코드" { "Code" } else { name })).to_vec();
        header.push(s("전자세금"));
        let mut detail = vec![
            s("매입"),
            s("2026-01-05"),
            s("가상"),
            s("비품"),
            s("100000"),
            s("10000"),
            s("110000"),
            s("51.과세"),
            s("20600"),
            s("비품"),
            s(""),
            s(""),
            s("국세청성공"),
        ];
        let parse =
            |row: Vec<Value>| parse_grids(&[SheetGrid { name: "자료".into(), rows: vec![header.clone(), row] }]);
        assert_eq!(parse(detail.clone()).unwrap()[0].electronic, "전자");
        detail[4] = s("0");
        assert!(parse(detail).unwrap_err().contains("합계"));
    }

    #[test]
    fn dates() {
        let d = |v: &str| parse_date(&s(v)).map(|d| d.to_string());
        assert_eq!(d("2026-01-05").as_deref(), Some("2026-01-05"));
        assert_eq!(d("2026.1.5").as_deref(), Some("2026-01-05"));
        assert_eq!(d("2026/3/5").as_deref(), Some("2026-03-05"));
        assert_eq!(d("2026-02-30"), None);
        assert_eq!(d("2026-1/5"), None);
        assert_eq!(d("26-01-05"), None);
        assert_eq!(parse_date(&Value::Number(45000.0)), None, "날짜 서식 없는 일련번호는 추정하지 않는다");
    }

    #[test]
    fn amounts() {
        let a = |v: Value| parse_amount(&v, "S", 1, "공급가액");
        assert!(a(s("1,0,00")).is_err());
        assert_eq!(a(s("1,234")), Ok(Decimal::from(1234)));
        assert_eq!(a(s("(500)")), Ok(Decimal::from(-500)));
        assert_eq!(a(Value::Number(12.5)), Ok("12.5".parse().unwrap()));
        assert!(a(s("1,000원")).unwrap_err().contains("값='1,000원'"));
        assert!(a(Value::Empty).unwrap_err().contains("숫자 또는 천 단위"));
        assert!(a(s(" ")).unwrap_err().contains("값은 비어 있습니다"));
    }

    #[test]
    fn missing_date_on_a_sale_is_not_a_count_row() {
        let header = REQUIRED_COLUMNS.map(|name| s(if name == "계정코드" { "Code" } else { name }));
        let mut grid = SheetGrid {
            name: "가상".into(),
            rows: vec![header.to_vec(), vec![s(""), s(""), s("3건")], vec![s(""), s("누 계")]],
        };
        assert!(parse_grids(std::slice::from_ref(&grid)).unwrap().is_empty());
        grid.rows.push(vec![s("매출"), s(""), s("가상상사"), s("3건"), s("100"), s("10"), s("110"), s("11.과세")]);
        assert!(parse_grids(&[grid]).unwrap_err().contains("전표일자 누락"));
    }

    #[test]
    fn a_date_mentioning_a_total_word_is_an_error_not_a_total_row() {
        let header = REQUIRED_COLUMNS.map(|name| s(if name == "계정코드" { "Code" } else { name }));
        let read =
            |row: Vec<Value>| parse_grids(&[SheetGrid { name: "가상".into(), rows: vec![header.to_vec(), row] }]);
        let sums = [s("100"), s("10"), s("110")];
        let row = |division: &str, date: &str, account: &[Value]| {
            [&[s(division), s(date), s("가상상사"), s("물품")][..], &sums[..], account].concat()
        };
        for date in ["계약일 미정", "날짜 미정", "합계"] {
            let error = read(row("매입", date, &[s("51.과세"), s("146"), s("상품")])).unwrap_err();
            assert!(error.contains("전표일자 형식 오류"), "{date}");
        }
        assert!(read(row("매입", "계약일 미정", &[])).is_err());
        for date in ["월 계", "누  계", "[ 합 계 ]", "소계"] {
            assert!(read(row("", date, &[])).unwrap().is_empty(), "{date}");
        }
        assert!(read(header.to_vec()).unwrap().is_empty());
    }

    #[test]
    fn captions_and_codes() {
        assert!(is_aggregate_caption(&s("월계")));
        assert!(is_aggregate_caption(&s("합  계")));
        assert!(is_aggregate_caption(&s("12건")));
        assert!(!is_aggregate_caption(&s("가나 상사")));
        assert_eq!(clean_code(&Value::Number(146.0)), "146");
        assert_eq!(clean_code(&s("153.0")), "153");
        assert_eq!(normalize_type(&s("51.과세")), "과세");
        assert_eq!(normalize_header(&s("매입/매출\n유형")), "매입/매출유형");
    }
}
