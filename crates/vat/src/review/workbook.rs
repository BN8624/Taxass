use super::eval;
use crate::core::{self, Period};
use crate::{CompanySettings, process_transactions};
use calamine::{Data, Range, Reader, Xlsx};
use chrono::NaiveDate;
use regex::Regex;
use rust_decimal::Decimal;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read};
type Cell = (u32, u32);
type Val = Result<Decimal, String>;

pub(super) struct Summary {
    pub name: String,
    pub validation: String,
    pub period: Period,
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub amounts: BTreeMap<String, [Val; 2]>,
}
fn string(sheet: &Range<Data>, p: Cell) -> &str {
    match sheet.get_value(p) {
        Some(Data::String(v)) => v.trim(),
        _ => "",
    }
}
fn formula(sheet: &Range<String>, p: Cell) -> &str {
    sheet.get_value(p).map_or("", String::as_str)
}
fn number(v: Option<&Data>, blank_zero: bool) -> Val {
    match v {
        None | Some(Data::Empty) if blank_zero => Ok(Decimal::ZERO),
        Some(Data::String(s)) if blank_zero && s.is_empty() => Ok(Decimal::ZERO),
        Some(Data::Int(i)) => Ok(Decimal::from(*i)),
        Some(Data::Float(n)) if n.is_finite() => n.to_string().parse().map_err(|_| "숫자 범위 초과".into()),
        _ => Err("빈칸 또는 숫자가 아닌 값".into()),
    }
}
fn address((r, c): Cell) -> String {
    let mut c = c + 1;
    let mut s = String::new();
    while c > 0 {
        c -= 1;
        s.insert(0, (b'A' + (c % 26) as u8) as char);
        c /= 26
    }
    format!("{s}{}", r + 1)
}
fn parse_period(s: &str) -> Result<Period, String> {
    let re = Regex::new(r"^(\d{4})년 ([12])기 (예정|확정|확정\(6개월\))$").unwrap();
    let c = re.captures(s).ok_or("집계표의 과세기간을 식별할 수 없습니다.")?;
    Ok(Period {
        year: c[1].parse().map_err(|_| "연도 오류")?,
        half: c[2].parse().map_err(|_| "기수 오류")?,
        kind: match &c[3] {
            "예정" => "예정",
            "확정" => "확정",
            _ => "확정6",
        },
    })
}
struct Values<'a> {
    package: &'a super::package::Preflight,
    actual: &'a Range<Data>,
    forms: &'a Range<String>,
    expected: &'a Range<Data>,
    rules: &'a Range<String>,
    // Only cells colored green by the exporter can replace a prefilled formula by a number.
    green: HashSet<Cell>,
    summary_col: u32,
    cache: HashMap<Cell, Val>,
}
impl Values<'_> {
    fn read(&mut self, p: Cell, depth: u8) -> Val {
        if depth > 35 {
            return Err("수식 참조 깊이 초과".into());
        }
        if let Some(v) = self.cache.get(&p) {
            return v.clone();
        }
        let rule = formula(self.rules, p);
        let input = formula(self.forms, p);
        let at = address(p);
        let v = if self.package.unsuitable.contains(&p) || (input.is_empty() && self.package.present.contains(&p)) {
            Err(format!("{at}: 지원하지 않는 수식입니다. 저장된 계산값을 사용하지 않았습니다."))
        } else if !rule.is_empty() {
            if rule == input {
                eval::eval(rule, &mut |q| self.read(q, depth + 1))
            } else if input.is_empty() && self.green.contains(&p) {
                number(self.actual.get_value(p), self.green.contains(&p)).map_err(|s| format!("{at}: {s}"))
            } else {
                Err(format!("{at}: 집계표 원본 수식이 바뀌었거나 없습니다."))
            }
        } else if !input.is_empty() {
            Err(format!("{at}: 입력 칸의 수식은 지원하지 않습니다."))
        } else {
            let n = number(self.actual.get_value(p), self.green.contains(&p)).map_err(|s| format!("{at}: {s}"));
            if p.1 > self.summary_col
                && number(self.expected.get_value(p), false).is_ok()
                && n != number(self.expected.get_value(p), false)
            {
                Err(format!("{at}: 양식의 고정값이 바뀌었습니다."))
            } else {
                n
            }
        };
        self.cache.insert(p, v.clone());
        v
    }
}
pub(super) fn read(bytes: &[u8]) -> Result<Summary, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "정상적인 XLSX 파일이 아닙니다.")?;
    const LIMIT: u64 = 192 * 1024 * 1024;
    if archive.len() > 4096 || archive.decompressed_size().is_some_and(|n| n > u128::from(LIMIT)) {
        return Err("집계표의 압축 해제 크기가 제한을 넘습니다.".into());
    }
    // The unmodified rust_xlsxwriter output uses ZIP data descriptors. Unknown
    // aggregate size is not evidence of an oversized or empty workbook.
    if archive.decompressed_size().is_none() {
        let mut remain = LIMIT;
        for i in 0..archive.len() {
            let f = archive.by_index(i).map_err(|_| "엑셀 압축 항목을 읽지 못했습니다.")?;
            let n = std::io::copy(&mut f.take(remain + 1), &mut std::io::sink()).map_err(|_| "엑셀 압축 해제 오류")?;
            remain = remain.checked_sub(n).ok_or("집계표 압축 해제 크기 초과")?;
        }
    }
    let package = super::package::inspect(&mut archive)?;
    drop(archive);
    let mut book = Xlsx::new(Cursor::new(bytes)).map_err(|_| "Taxass 결과 XLSX를 열 수 없습니다.")?;
    let sheet = book
        .worksheet_range("집계표")
        .map_err(|_| "매입매출장 원본이 아니라 녹색 입력을 마치고 저장한 결과 엑셀을 선택하세요.")?;
    let forms = book.worksheet_formula("집계표").map_err(|_| "집계표 수식을 읽을 수 없습니다.")?;
    if string(&sheet, (0, 0)) != "상호" || string(&sheet, (0, 10)) != "부가세 집계표" {
        return Err("Taxass 집계표 서식이 아닙니다.".into());
    }
    let name = string(&sheet, (0, 1)).to_string();
    let period = parse_period(string(&sheet, (0, 4)))?;
    let industry = string(&sheet, (0, 7)).strip_prefix("업종 ").ok_or("집계표 업종 누락")?;
    let mut settings = CompanySettings::basic(&name, industry)?;
    let (rmax, cmax) = sheet.end().ok_or("집계표 없음")?;
    if cmax > 512 || rmax > 256 {
        return Err("지원하지 않는 집계표 크기입니다.".into());
    }
    let cols: Vec<_> = (0..=cmax)
        .filter(|&c| {
            string(&sheet, (2, c)) == "요약"
                && string(&sheet, (2, c + 1)) == "공급가액"
                && string(&sheet, (2, c + 2)) == "세액"
        })
        .collect();
    let [col] = cols.as_slice() else { return Err("요약 머리글이 없거나 중복됩니다.".into()) };
    let col = *col;
    settings.card_deduction_eligible = !(3..=rmax).any(|r| string(&sheet, (r, col)) == "카드공제(비대상)");
    let detail = book.worksheet_range("거래상세").map_err(|_| "원본 양식의 거래상세 시트가 없습니다.")?;
    for (i, (_, h)) in crate::export::DETAIL_HEADERS.iter().enumerate() {
        if string(&detail, (2, i as u32)) != *h {
            return Err("거래상세 머리글이 원본과 다릅니다.".into());
        }
    }
    let mut reference = process_transactions(&[], &settings, Some(period))?;
    let blocks = [core::PURCHASE, core::SALES, core::CARD, core::PAYMENT, core::EXEMPT];
    let mut cols = Vec::new();
    for row in detail.rows().skip(3) {
        let get = |i| match row.get(i) {
            Some(Data::String(v)) => v.as_str(),
            _ => "",
        };
        if get(6) != "포함" {
            continue;
        }
        // An older workbook with zero-rated sales booked as exempt cannot be reconciled correctly.
        if get(4) == "매출" && matches!(get(16), "카영" | "현영") {
            let correct = if get(16) == "카영" { "카드영세" } else { "현영영세" };
            if get(18) != core::block_title(core::PAYMENT) || get(19) != correct {
                return Err("매출 카영·현영이 구 양식으로 분류되어 있습니다. 원장에서 집계표를 다시 생성하세요.".into());
            }
        }
        if let Some(b) = blocks.iter().find(|&&b| core::block_title(b) == get(18)) {
            cols.push((*b, get(19), get(14)));
        }
    }
    reference.layout = core::layout_from_columns(cols.into_iter(), &reference.profile).0;
    let bytes = crate::export::review_template(&reference).map_err(|_| "집계표 서식 구성 실패")?;
    let mut baseline = Xlsx::new(Cursor::new(bytes)).map_err(|_| "집계표 기준을 읽을 수 없습니다.")?;
    let expected = baseline.worksheet_range("집계표").map_err(|_| "기준 표 없음")?;
    let rules = baseline.worksheet_formula("집계표").map_err(|_| "기준 수식 없음")?;
    for (r, c, v) in expected.used_cells() {
        if let Data::String(s) = v
            && (string(&sheet, (r as u32, c as u32)) != s || package.present.contains(&(r as u32, c as u32)))
        {
            return Err(format!("{}: 집계표 행·열 표지가 원본과 다릅니다.", address((r as u32, c as u32))));
        }
    }
    let specs = crate::export::summary_rows(&reference);
    let mut green = HashSet::new();
    for (i, (_, _, kind)) in specs.iter().enumerate() {
        for (j, editable) in crate::export::green_columns(kind).into_iter().enumerate() {
            if editable {
                green.insert((3 + i as u32, col + 1 + j as u32));
            }
        }
    }
    let mut engine = Values {
        package: &package,
        actual: &sheet,
        forms: &forms,
        expected: &expected,
        rules: &rules,
        green,
        summary_col: col,
        cache: HashMap::new(),
    };
    let mut amounts = BTreeMap::new();
    for r in 3..=rmax {
        let label = string(&expected, (r, col));
        if label.is_empty() {
            if !string(&sheet, (r, col)).is_empty() {
                return Err("지원하지 않는 추가 요약 항목이 있습니다.".into());
            }
            continue;
        }
        if amounts.insert(label.to_string(), [engine.read((r, col + 1), 0), engine.read((r, col + 2), 0)]).is_some() {
            return Err(format!("요약 항목 중복: {label}"));
        }
    }
    // The export omits this row only when there are no corresponding ledger entries.
    if !specs.iter().any(|(key, _, _)| *key == "zero_other") {
        amounts.insert("기타 영세".into(), [Ok(Decimal::ZERO), Ok(Decimal::ZERO)]);
    }
    let months = period.months();
    let first = format!("{}-01", months[0]);
    let last = format!("{}-01", months.last().ok_or("기간 누락")?);
    let start = NaiveDate::parse_from_str(&first, "%Y-%m-%d").map_err(|_| "기간 오류")?;
    let end = NaiveDate::parse_from_str(&last, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.checked_add_months(chrono::Months::new(1)))
        .and_then(|d| d.pred_opt())
        .ok_or("기간 오류")?;
    let validation = match book.worksheet_range("검산").ok().as_ref().map(|s| string(s, (0, 0))) {
        Some("검산 결과 · 완료") => "완료",
        Some("검산 결과 · 실패") => "실패",
        _ => "미확인",
    };
    Ok(Summary { name, period, start, end, amounts, validation: validation.into() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn unchanged_taxass_exports_reopen_without_excel_for_every_industry() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let cases: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("cases.json")).unwrap()).unwrap();
        let mut checked = std::collections::BTreeSet::new();
        for case in cases.as_array().unwrap() {
            let c = CompanySettings::from_json(&case["company"]).unwrap();
            if checked.contains(&c.industry) {
                continue;
            }
            let ts = crate::parse_workbook(&fixtures.join(case["ledger"].as_str().unwrap())).unwrap();
            let actual = process_transactions(&ts, &c, None).unwrap();
            let review = read(&crate::workbook_bytes(&actual).unwrap()).unwrap();
            assert_eq!(review.name, c.name);
            for (label, key) in [("일반", "general"), ("세금계산서", "sales_invoice")] {
                for (col, value) in review.amounts[label].iter().enumerate() {
                    assert_eq!(value, &Ok(actual.summary_value(key, col == 1)), "{} / {label}", c.industry);
                }
            }
            checked.insert(c.industry);
        }
        assert_eq!(checked.len(), crate::INDUSTRIES.len());
    }
}
