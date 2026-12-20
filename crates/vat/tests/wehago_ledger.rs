// 확장이 위하고 서버 자료로 쓰는 매입매출장(crates/payroll/tests/direct, 가짜 회사)을 부가세 집계가 그대로 읽는지 본다.
// 고정 파일은 crates/payroll/tests/extension.test.cjs의 LEDGER_ROWS로 만든다.

use rust_decimal::Decimal;

#[test]
fn ledger_built_from_wehago_server_reads_as_the_screen_export() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct/가상상사-매입매출장-2026.xlsx");
    let rows = vat::parse::parse_workbook_bytes(&std::fs::read(path).unwrap()).unwrap();
    let got: Vec<_> = rows
        .iter()
        .map(|t| {
            (
                t.division.as_str(),
                t.date.to_string(),
                t.vendor.as_str(),
                t.supply_amount,
                t.tax_amount,
                t.total_amount,
                t.original_type.as_str(),
                t.account_code.as_str(),
                t.account_name.as_str(),
                t.card_company.as_str(),
                t.card_number.as_str(),
                t.electronic.as_str(),
            )
        })
        .collect();
    let d = Decimal::from;
    assert_eq!(
        got,
        vec![
            (
                "매출",
                "2026-01-05".into(),
                "가상상회",
                d(100000),
                d(10000),
                d(110000),
                "과세",
                "401",
                "상품매출",
                "",
                "",
                "전자"
            ),
            (
                "매입",
                "2026-01-10".into(),
                "가상주유소",
                d(50000),
                d(5000),
                d(55000),
                "카과",
                "822",
                "차량유지비",
                "가상카드",
                "123456789",
                "종이"
            ),
            ("매입", "2026-01-11".into(), "가상식당", d(0), d(0), d(0), "과세", "811", "복리후생비", "", "", "종이"),
        ]
    );
}
