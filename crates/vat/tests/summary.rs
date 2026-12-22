//! 정본 CANON-12의 요약 산식 사례와 원본 tests/test_core.py의 계산 사례.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use vat::{CompanySettings, Transaction, process_transactions};

#[allow(clippy::too_many_arguments)]
fn t(n: u32, division: &str, kind: &str, supply: i64, tax: i64, code: &str, name: &str, vendor: &str) -> Transaction {
    Transaction {
        row_id: format!("Sheet1:{n}"),
        sheet: "Sheet1".into(),
        source_row: n,
        division: division.into(),
        date: NaiveDate::from_ymd_opt(2026, 7, 1).unwrap(),
        month: "2026-07".into(),
        vendor: vendor.into(),
        item: "품목".into(),
        supply_amount: Decimal::from(supply),
        tax_amount: Decimal::from(tax),
        total_amount: Decimal::from(supply + tax),
        original_type: kind.into(),
        account_code: code.into(),
        account_name: name.into(),
        card_company: String::new(),
        card_number: String::new(),
        electronic: String::new(),
        splits: vec![],
        split_note: String::new(),
    }
}

fn canon_rows() -> Vec<Transaction> {
    vec![
        t(1, "매입", "과세", 1005, 100, "146", "원재료", "거래처"),
        t(2, "매입", "불공", 200, 20, "813", "접대비", "거래처"),
        t(3, "매입", "과세", 1000, 99, "208", "비품", "거래처"),
        t(4, "매입", "카과", 300, 30, "830", "소모품", "거래처"),
        t(5, "매출", "과세", 3000, 300, "401", "상품매출", "거래처"),
        t(6, "매출", "카과", 2000, 200, "401", "상품매출", "거래처"),
        t(7, "매출", "현과", 1000, 100, "401", "상품매출", "거래처"),
        t(8, "매출", "건별", 500, 50, "401", "상품매출", "거래처"),
    ]
}

fn settings(industry: &str, eligible: bool) -> CompanySettings {
    let mut s = CompanySettings::basic("업체", industry).unwrap();
    s.card_deduction_eligible = eligible;
    s
}

fn v(r: &vat::ProcessingResult, key: &str, tax: bool) -> i64 {
    r.summary_value(key, tax).try_into().unwrap()
}

#[test]
fn summary_matches_canon_example() {
    let r = process_transactions(&canon_rows(), &settings("기본", true), None).unwrap();
    for (key, supply, tax) in [
        ("invoice", 2205, 220),
        ("fixed", 1000, 99),
        ("general", 1205, 121),
        ("card", 300, 30),
        ("nondeductible", 200, 20),
        ("purchase", 2305, 230),
        ("sales_invoice", 3000, 300),
        ("card_out", 3000, 300),
        ("other", 500, 50),
        ("taxable", 6500, 650),
    ] {
        assert_eq!((v(&r, key, false), v(&r, key, true)), (supply, tax), "{key}");
    }
    assert_eq!(v(&r, "payable", true), 420);
    assert_eq!(v(&r, "card_deduction", true), 42);
    assert_eq!(v(&r, "final", true), 378);
    assert!(r.validation_passed);
}

#[test]
fn card_deduction_is_capped_by_payable() {
    for (purchase_supply, eligible, payable, deduction) in
        [(1000, true, 1100, 171), (11000, true, 100, 100), (20000, true, -800, 0), (1000, false, 1100, 0)]
    {
        let rows = vec![
            t(1, "매입", "과세", purchase_supply, purchase_supply / 10, "146", "", "거래처"),
            t(2, "매출", "카과", 10000, 1000, "", "", "거래처"),
            t(3, "매출", "현과", 1000, 100, "", "", "거래처"),
            t(4, "매출", "카과", 1000, 100, "", "", "제로페이"),
            t(5, "매출", "카면", 5000, 0, "", "", "거래처"),
        ];
        let r = process_transactions(&rows, &settings("기본", eligible), None).unwrap();
        assert_eq!(v(&r, "card_out", false), 12000);
        assert_eq!(v(&r, "exempt_payment", false), 5000);
        assert_eq!((v(&r, "payable", true), v(&r, "card_deduction", true)), (payable, deduction));
    }
}

#[test]
fn taxi_relief_and_allocation_follow_payable() {
    // (거래, 납부, 택시 경감, 배분 90%·5%·4%, 차감 납부)
    type Case = (Vec<Transaction>, i64, i64, (i64, i64, i64), i64);
    let cases: Vec<Case> = vec![
        (
            vec![t(1, "매출", "과세", 12_345_670, 1_234_567, "416", "운송수입", "거래처")],
            1_234_567,
            1_222_221,
            (1_111_111, 61_728, 49_382),
            12_346,
        ),
        (canon_rows(), 420, 415, (378, 21, 16), 5),
        (
            vec![
                t(1, "매입", "과세", 10_000_000, 1_000_000, "522", "차량유지비", "거래처"),
                t(2, "매출", "과세", 1_000_000, 100_000, "416", "운송수입", "거래처"),
            ],
            -900_000,
            0,
            (0, 0, 0),
            -900_000,
        ),
    ];
    for (rows, payable, relief, shares, fin) in cases {
        let r = process_transactions(&rows, &settings("택시", false), None).unwrap();
        let basic = process_transactions(&rows, &settings("기본", false), None).unwrap();
        assert_eq!(r.layout, basic.layout);
        assert_eq!(v(&r, "payable", true), payable);
        assert_eq!(v(&r, "taxi_relief", true), relief);
        assert_eq!((v(&r, "taxi_drivers", true), v(&r, "taxi_reduction", true), v(&r, "taxi_welfare", true)), shares);
        assert_eq!(v(&r, "final", true), fin);
        assert!(!basic.summary.iter().any(|s| s.key == "taxi_relief"));
    }
}

#[test]
fn other_sales_are_reversed_from_total_amount() {
    let rows = vec![
        t(1, "매출", "건별", 1_008_420, 100_849, "", "", "거래처"),
        t(2, "매출", "건별", -500, -50, "", "", "거래처"),
    ];
    let r = process_transactions(&rows, &settings("기본", true), None).unwrap();
    assert_eq!((v(&r, "other", false), v(&r, "other", true)), (1_007_927, 100_792));
}

#[test]
fn duplicated_row_id_stops_processing() {
    let mut rows = canon_rows();
    rows[1].row_id = rows[0].row_id.clone();
    assert!(process_transactions(&rows, &settings("기본", true), None).is_err());
}

#[test]
fn wehago_zero_rated_card_and_receipt_reach_box_six_not_exempt_or_deduction() {
    // Synthesize a real .xlsx with the same type prefixes used in WEHAGO sales exports.
    let mut book = rust_xlsxwriter::Workbook::new();
    let sh = book.add_worksheet();
    for (c, name) in vat::parse::REQUIRED_COLUMNS.into_iter().enumerate() {
        sh.write_string(0, c as u16, if name == "계정코드" { "code" } else { name }).unwrap();
    }
    for (r, (kind, supply, tax)) in
        [("17.카과", 10_000, 1_000), ("19.카영", 50_000, 0), ("24.현영", 30_000, 0)].into_iter().enumerate()
    {
        let r = r as u32 + 1;
        for (c, value) in
            [(0, "매출"), (1, "2026-02-10"), (2, "가상거래처"), (3, "시험"), (7, kind), (8, "401"), (9, "상품매출")]
        {
            sh.write_string(r, c, value).unwrap();
        }
        for (c, n) in [(4, supply), (5, tax), (6, supply + tax)] {
            sh.write_number(r, c, n as f64).unwrap();
        }
    }
    let path = std::env::temp_dir().join(format!("taxass-zero-rated-{}.xlsx", std::process::id()));
    book.save(&path).unwrap();
    let parsed = vat::parse_workbook(&path);
    std::fs::remove_file(path).unwrap();
    let mut company = CompanySettings::basic("가상상사", "기본").unwrap();
    company.card_deduction_eligible = true;
    let result = process_transactions(&parsed.unwrap(), &company, None).unwrap();
    assert!(result.validation_passed);
    for (key, supply, tax) in [
        ("zero_rated", 0, 0),
        ("zero_other", 80_000, 0),
        ("card_out", 10_000, 1_000),
        ("taxable", 90_000, 1_000),
        ("exempt_payment", 0, 0),
        ("exempt", 0, 0),
        ("card_deduction", 0, 143),
    ] {
        assert_eq!((v(&result, key, false), v(&result, key, true)), (supply, tax), "{key}");
    }
    // Recalculate the generated Excel formulas with the same review path as the GUI.
    let report = vat::review::prepare_bytes(
        &vat::workbook_bytes(&result).unwrap(),
        include_bytes!("review-fixtures/return.pdf"),
    )
    .unwrap()
    .confirm();
    for (prefix, suffix, value) in [
        ("(3)", "공급가액", 10_000),
        ("(5)", "공급가액", 0),
        ("(6)", "공급가액", 80_000),
        ("(9)", "공급가액", 90_000),
        ("(9)", "세액", 1_000),
        ("(20)", "세액", 143),
    ] {
        assert_eq!(
            report.rows.iter().find(|r| r.item.starts_with(prefix) && r.item.ends_with(suffix)).unwrap().workbook,
            Ok(value),
            "{prefix} {suffix}"
        );
    }
    // Old exports booked these same transactions as exempt. Never silently report (6) as zero from one.
    let mut old = result;
    old.rows.iter_mut().find(|r| r.t.original_type == "카영").unwrap().column = "카드면세".into();
    let error =
        vat::review::prepare_bytes(&vat::workbook_bytes(&old).unwrap(), include_bytes!("review-fixtures/return.pdf"))
            .unwrap_err();
    assert!(error.contains("다시 생성"), "{error}");
}

#[test]
fn zero_rated_columns_follow_cash_and_precede_exempt_payments() {
    let rows =
        ["건별", "카영", "현영", "카면", "현면"].map(|typ| t(1, "매출", typ, 330, 0, "401", "상품매출", "가상상사"));
    let mut rows = rows.to_vec();
    for (i, row) in rows.iter_mut().enumerate() {
        row.row_id = i.to_string();
    }
    let result = process_transactions(&rows, &settings("기본", true), None).unwrap();
    let cols = &result.layout.iter().find(|(b, _)| *b == vat::core::PAYMENT).unwrap().1;
    let idx = |l| cols.iter().position(|c| c.label == l).unwrap();
    assert!(idx("현금") < idx("카드영세") && idx("카드영세") < idx("현영영세") && idx("현영영세") < idx("카드면세"));
    assert!(idx("현영영세") < idx("현영면세"));
    assert_eq!(v(&result, "zero_other", false), 660);
    assert_eq!(v(&result, "exempt_payment", false), 660);
}

#[test]
fn detailed_asset_account_keeps_source_code_and_specific_override() {
    let source = t(1, "매입", "과세", 100_000, 10_000, "20600", "비품", "가상");
    let mut s = settings("기본", true);
    let result = process_transactions(std::slice::from_ref(&source), &s, None).unwrap();
    assert_eq!(result.rows[0].t.account_code, "20600");
    assert_eq!((v(&result, "fixed", false), v(&result, "fixed", true)), (100_000, 10_000));
    assert!(result.validation_passed);
    s.account_overrides.insert("206".into(), "고정".into());
    s.account_overrides.insert("20600".into(), "기타".into());
    let r = process_transactions(&[source], &s, None).unwrap();
    assert_eq!(v(&r, "general", false), 100_000);
}

#[test]
fn each_filing_period_flags_a_month_with_no_purchase_or_sale_without_failing_amount_checks() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ledger_0_기본.xlsx");
    let full = vat::parse_workbook(&file).unwrap();
    let company = settings("기본", true);
    let all = process_transactions(&full, &company, None).unwrap();
    assert_eq!(all.periods.len(), 6);
    for period in all.periods {
        let normal = process_transactions(&full, &company, Some(period)).unwrap();
        let removed = period.months().into_iter().rfind(|month| full.iter().any(|t| &t.month == month)).unwrap();
        let short: Vec<_> = full.iter().filter(|t| t.month != removed).cloned().collect();
        if removed == "2026-06" {
            assert_eq!(full.len() - short.len(), 14);
        }
        let result = process_transactions(&short, &company, Some(period)).unwrap();
        let expected: Vec<_> =
            period.months().into_iter().filter(|m| *m == removed || normal.empty_months.contains(m)).collect();
        assert_eq!(result.empty_months, expected);
        if result.rows.iter().any(|r| r.in_period) && normal.validation_passed {
            assert!(result.validation_passed);
        }
    }
}
