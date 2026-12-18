//! End-to-end, from actual XLSX/PDF bytes to the user-visible result. No customer files.
use vat::review::{Row, prepare_bytes};
const XLSX: &[u8] = include_bytes!("review-fixtures/finalized.xlsx");
const PDF: &[u8] = include_bytes!("review-fixtures/return.pdf");
fn row<'a>(rows: &'a [Row], name: &str) -> &'a Row {
    rows.iter().find(|r| r.item == name).unwrap()
}
#[test]
fn same_name_only_then_exact_comparison() {
    let pending = prepare_bytes(XLSX, PDF).unwrap();
    assert_eq!(pending.identity.business_number, "000-00-00000");
    assert_eq!(pending.identity.return_name, "가상상사");
    assert_eq!(pending.identity.period, "2026년 1기 예정");
    let r = pending.confirm();
    for (name, value) in [
        ("(9) 매출 합계 세액", 100000),
        ("(15) 그 밖의 공제매입 세액", 13500),
        ("(17) 공제받지 못할 매입 세액", 500),
        ("(19) 그 밖의 경감·공제 세액", 2700),
        ("(30) 최종 납부·환급 세액", 53400),
    ] {
        let got = row(&r.rows, name);
        assert_eq!(got.workbook, Ok(value), "{name}");
        assert_eq!(got.pdf, Ok(value), "{name}");
    }
    for row in &r.rows {
        assert_eq!(row.difference(), Some(0), "{row:?}")
    }
}
#[test]
fn one_won_is_a_difference() {
    let r = prepare_bytes(XLSX, include_bytes!("review-fixtures/one-won.pdf")).unwrap().confirm();
    let bad: Vec<_> = r.rows.iter().filter(|r| r.difference() != Some(0)).collect();
    assert_eq!(bad.len(), 1);
    assert_eq!(bad[0].difference(), Some(-1));
    assert!(bad[0].item.starts_with("(30)"));
}
#[test]
fn wrong_company_blocks_even_when_all_amounts_match() {
    let e = prepare_bytes(XLSX, include_bytes!("review-fixtures/other-name.pdf")).unwrap_err();
    assert!(e.contains("사업장명 불일치"), "{e}");
}
