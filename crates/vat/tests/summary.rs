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
