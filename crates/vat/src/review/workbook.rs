use super::eval;
use crate::core::{self, Period};
use crate::{CompanySettings, process_classic, process_transactions};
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
    pub alerts: Vec<(String, String)>,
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
    // 연 한도 행이 없는 결과는 한도를 넣기 전에 저장한 것이라 그때의 수식으로 읽는다.
    let limited = (3..=rmax).any(|r| string(&sheet, (r, col)) == crate::export::PRIOR_CARD_CREDIT);
    let detail = book.worksheet_range("거래상세").map_err(|_| "원본 양식의 거래상세 시트가 없습니다.")?;
    // 카과·현과·카면·현면을 한 줄에 두던 결과는 그때의 틀과 의제 수식으로 읽는다. [VAT-D03]
    let classic = (0..=rmax).any(|r| string(&sheet, (r, 0)) == core::block_title(core::CARD));
    let form = if classic { core::Form::Classic } else { core::Form::Current };
    for (i, (_, h)) in crate::export::detail_headers(form).iter().enumerate() {
        if string(&detail, (2, i as u32)) != *h {
            return Err("거래상세 머리글이 원본과 다릅니다.".into());
        }
    }
    let process = if classic { process_classic } else { process_transactions };
    let mut reference = process(&[], &settings, Some(period))?;
    let blocks: &[&'static str] = if classic {
        &[core::PURCHASE, core::SALES, core::CARD, core::PAYMENT, core::EXEMPT]
    } else {
        &[
            core::PURCHASE,
            core::CARD_TAXABLE,
            core::CASH_TAXABLE,
            core::EXEMPT,
            core::CARD_EXEMPT,
            core::CASH_EXEMPT,
            core::SALES,
            core::PAYMENT,
        ]
    };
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
    reference.layout = core::layout_from_columns(cols.into_iter(), &reference.profile, form).0;
    let bytes = crate::export::review_template(&reference, limited).map_err(|_| "집계표 서식 구성 실패")?;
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
    let specs = crate::export::summary_rows(&reference, limited);
    // 영세율 매입을 요약에 넣기 전에 저장한 결과는 (10)·(16)·(18)이 모자라 비교하지 않는다. [VAT-D08]
    if let Some(i) = specs.iter().position(|(key, _, _)| *key == "invoice") {
        let at = (3 + i as u32, col + 1);
        let rule = formula(&rules, at);
        if rule.split_once('+').is_some_and(|(taxed, _)| formula(&forms, at) == taxed) {
            return Err("영세율 매입이 요약에서 빠진 예전 결과입니다. 원장에서 집계표를 다시 생성하세요.".into());
        }
    }
    // 면세 상품을 의제에 넣던 도소매의 예전 결과. 사람이 숫자로 고쳤으면 그대로 읽는다. [VAT-D09]
    if let Some(i) = specs.iter().position(|(key, _, _)| *key == "deemed") {
        let at = (3 + i as u32, col + 1);
        if formula(&rules, at).is_empty() && !formula(&forms, at).is_empty() {
            return Err("면세 상품이 의제에 들어간 예전 결과입니다. 원장에서 집계표를 다시 생성하세요.".into());
        }
    }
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
    let checks = book.worksheet_range("검산").ok();
    let alerts = checks.iter().flat_map(|s| {
        let rows = (0..=s.end().map_or(0, |e| e.0)).filter(|r| string(s, (*r, 1)) == "확인 필요");
        rows.map(|r| (string(s, (r, 0)).to_string(), string(s, (r, 5)).to_string()))
    });
    let alerts = alerts.collect();
    let validation = match checks.as_ref().map(|s| string(s, (0, 0))) {
        Some("검산 결과 · 완료") => "완료",
        Some("검산 결과 · 실패") => "실패",
        _ => "미확인",
    };
    Ok(Summary { name, period, start, end, amounts, validation: validation.into(), alerts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// 카드 결제 11억(공급 10억)인 2기 결과. 공제 전 13/1000은 14,300,000원, 납부세액은 100,000,000원이다.
    fn large_card_sales() -> crate::ProcessingResult {
        let sale = crate::Transaction {
            row_id: "S:1".into(),
            sheet: "S".into(),
            source_row: 1,
            division: "매출".into(),
            date: NaiveDate::from_ymd_opt(2026, 7, 1).unwrap(),
            month: "2026-07".into(),
            vendor: "가상거래처".into(),
            item: "품목".into(),
            supply_amount: 1_000_000_000.into(),
            tax_amount: 100_000_000.into(),
            total_amount: 1_100_000_000.into(),
            original_type: "카과".into(),
            account_code: "401".into(),
            account_name: "상품매출".into(),
            card_company: String::new(),
            card_number: String::new(),
            electronic: String::new(),
            splits: vec![],
            split_note: String::new(),
        };
        process_transactions(&[sale], &CompanySettings::basic("가상상사", "기본").unwrap(), None).unwrap()
    }

    #[test]
    fn checks_left_open_in_the_workbook_reach_the_review() {
        let mut result = large_card_sales();
        let open = |r: &crate::ProcessingResult| read(&crate::workbook_bytes(r).unwrap()).unwrap().alerts;
        assert!(open(&result).is_empty());
        for (check, status) in [("위하고 월계 대조", "확인 필요"), ("무거래 월", "확인함")] {
            let row = crate::core::CheckRow {
                check: check.into(),
                status,
                expected: crate::core::CheckValue::Empty,
                actual: crate::core::CheckValue::Empty,
                difference: crate::core::CheckValue::Empty,
                detail: "가상 설명".into(),
            };
            result.validation.insert(0, row);
        }
        assert_eq!(open(&result), [("위하고 월계 대조".to_string(), "가상 설명".to_string())]);
    }

    fn with_sheet(bytes: &[u8], edit: impl Fn(&str) -> String) -> Vec<u8> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().to_string();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            if name == "xl/worksheets/sheet1.xml" {
                data = edit(&String::from_utf8(data).unwrap()).into_bytes();
            }
            out.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut out, &data).unwrap();
        }
        out.finish().unwrap().into_inner()
    }

    #[test]
    fn zero_rated_purchase_invoice_adds_supply_but_no_tax() {
        let buy = |n: u32, kind: &str, supply: i64, tax: i64, code: &str| crate::Transaction {
            row_id: format!("S:{n}"),
            source_row: n,
            division: "매입".into(),
            supply_amount: supply.into(),
            tax_amount: tax.into(),
            total_amount: (supply + tax).into(),
            original_type: kind.into(),
            account_code: code.into(),
            ..large_card_sales().rows[0].t.clone()
        };
        let company = CompanySettings::basic("가상상사", "기본").unwrap();
        let taxed = [buy(1, "과세", 1005, 100, "146"), buy(2, "과세", 1000, 100, "208")];
        let mut rows = taxed.to_vec();
        rows.extend([buy(3, "영세", 700, 0, "146"), buy(4, "면세", 5000, 0, "811"), buy(5, "카영", 90, 0, "146")]);
        let result = process_transactions(&rows, &company, None).unwrap();
        assert!(result.validation_passed);
        let bytes = crate::workbook_bytes(&result).unwrap();
        let review = read(&bytes).unwrap();
        for (key, label, supply, tax) in [
            ("general", "일반", 1705, 100),
            ("fixed", "고정", 1000, 100),
            ("invoice", "세금계산서 계", 2705, 200),
            ("purchase", "매입계", 2705, 200),
        ] {
            let want = [Decimal::from(supply), Decimal::from(tax)];
            assert_eq!([result.summary_value(key, false), result.summary_value(key, true)], want, "{label}");
            assert_eq!(review.amounts[label], want.map(Ok), "{label}");
        }

        // 영세율 매입을 빼고 저장하던 결과는 비교하지 않고, 영세율이 없는 예전 결과는 그대로 읽는다.
        let sum = Regex::new(r"<f>([A-Z]+\d+)\+[A-Z]+\d+</f>").unwrap();
        let old = with_sheet(&bytes, |text| sum.replace_all(text, "<f>$1</f>").into_owned());
        assert!(read(&old).is_err_and(|e| e.contains("영세율 매입이 요약에서 빠진 예전 결과")));
        let plain = crate::workbook_bytes(&process_transactions(&taxed, &company, None).unwrap()).unwrap();
        assert_eq!(read(&plain).unwrap().amounts["일반"], [Ok(Decimal::from(1005)), Ok(Decimal::from(100))]);
    }

    // [VAT-D09]
    #[test]
    fn a_wholesale_result_that_counted_goods_as_deemed_must_be_made_again() {
        let company = CompanySettings::basic("가상상사", "도소매").unwrap();
        let goods = crate::Transaction {
            division: "매입".into(),
            supply_amount: 5000.into(),
            tax_amount: 0.into(),
            total_amount: 5000.into(),
            original_type: "면세".into(),
            account_code: "146".into(),
            ..large_card_sales().rows[0].t.clone()
        };
        let bytes = crate::workbook_bytes(&process_transactions(&[goods], &company, None).unwrap()).unwrap();
        assert_eq!(read(&bytes).unwrap().amounts["의제"][0], Ok(Decimal::ZERO));
        let mut book = Xlsx::new(Cursor::new(&bytes)).unwrap();
        let sheet = book.worksheet_range("집계표").unwrap();
        let (r, c, _) = sheet.cells().find(|(_, _, v)| matches!(v, Data::String(s) if s == "의제")).unwrap();
        let at = address((r as u32, c as u32 + 1));
        let cell = Regex::new(&format!(r#"<c r="{at}"( s="\d+")?/>"#)).unwrap();
        let fill = |body: &str| {
            with_sheet(&bytes, |text| {
                assert!(cell.is_match(text));
                cell.replace(text, format!(r#"<c r="{at}"$1>{body}</c>"#)).into_owned()
            })
        };
        assert!(read(&fill("<f>C25</f><v>5000</v>")).is_err_and(|e| e.contains("의제에 들어간 예전 결과")));
        assert_eq!(read(&fill("<v>70</v>")).unwrap().amounts["의제"][0], Ok(Decimal::from(70)));
    }

    /// 저장한 파일의 녹색 칸에 사용자가 숫자를 넣은 것처럼 만든다.
    fn with_prior_credit(bytes: &[u8], amount: i64) -> Vec<u8> {
        let mut book = Xlsx::new(Cursor::new(bytes)).unwrap();
        let sheet = book.worksheet_range("집계표").unwrap();
        let (r, c, _) = sheet
            .used_cells()
            .find(|(_, _, v)| matches!(v, Data::String(s) if s == crate::export::PRIOR_CARD_CREDIT))
            .unwrap();
        let start = sheet.start().unwrap();
        let at = address((start.0 + r as u32, start.1 + c as u32 + 2));
        let cell = Regex::new(&format!(r#"<c r="{at}"( s="\d+")?/>"#)).unwrap();
        with_sheet(bytes, |text| {
            assert_eq!(cell.find_iter(text).count(), 1, "{at}");
            cell.replace(text, format!(r#"<c r="{at}"$1><v>{amount}</v></c>"#)).into_owned()
        })
    }

    #[test]
    fn card_credit_stops_at_the_annual_limit_minus_what_was_already_taken() {
        let result = large_card_sales();
        assert_eq!(result.summary_value("card_deduction", true), Decimal::from(10_000_000));
        let bytes = crate::workbook_bytes(&result).unwrap();
        for (prior, credit) in [(None, 10_000_000), (Some(3_000_000), 7_000_000), (Some(12_000_000), 0)] {
            let saved = prior.map_or_else(|| bytes.clone(), |n| with_prior_credit(&bytes, n));
            let review = read(&saved).unwrap();
            assert_eq!(review.amounts["카드공제"][1], Ok(Decimal::from(credit)), "{prior:?}");
            assert_eq!(review.amounts["차감 납부할 세액"][1], Ok(Decimal::from(100_000_000 - credit)), "{prior:?}");
        }
    }

    #[test]
    fn workbook_saved_before_the_limit_is_read_with_its_own_formula() {
        let old = crate::export::workbook_without_limit(&large_card_sales()).unwrap();
        assert_eq!(read(&old).unwrap().amounts["카드공제"][1], Ok(Decimal::from(14_300_000)));
    }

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
            let old = process_classic(&ts, &c, None).unwrap();
            for result in [&actual, &old] {
                let review = read(&crate::workbook_bytes(result).unwrap()).unwrap();
                assert_eq!(review.name, c.name);
                for (label, key) in
                    [("일반", "general"), ("카드", "card"), ("의제", "deemed"), ("세금계산서", "sales_invoice")]
                {
                    let Some(values) = review.amounts.get(label) else { continue };
                    for (col, value) in values.iter().enumerate() {
                        let want = result.summary_value(key, col == 1);
                        assert_eq!(value, &Ok(want), "{} {:?} / {label}", c.industry, result.form);
                    }
                }
            }
            checked.insert(c.industry);
        }
        assert_eq!(checked.len(), crate::INDUSTRIES.len());
    }
}
