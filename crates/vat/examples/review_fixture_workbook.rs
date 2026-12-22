//! Synthetic QA only. Generate a real Taxass result from four invented journal entries.
use std::path::Path;
use vat::{CompanySettings, Period, Transaction, process_transactions};
fn entry(id: &str, side: &str, typ: &str, code: &str, supply: i64, tax: i64) -> Transaction {
    Transaction {
        row_id: id.into(),
        sheet: "합성".into(),
        source_row: 4,
        division: side.into(),
        date: chrono::NaiveDate::from_ymd_opt(2026, 2, 10).unwrap(),
        month: "2026-02".into(),
        vendor: "가상거래처".into(),
        item: "시험용".into(),
        supply_amount: supply.into(),
        tax_amount: tax.into(),
        total_amount: (supply + tax).into(),
        original_type: typ.into(),
        account_code: code.into(),
        account_name: if side == "매출" { "상품매출".into() } else { "기타".into() },
        card_company: String::new(),
        card_number: String::new(),
        electronic: String::new(),
        splits: vec![],
        split_note: String::new(),
    }
}
fn main() {
    let mut c = CompanySettings::basic("가상상사", "택시").unwrap();
    c.card_deduction_eligible = false;
    let ts = vec![
        entry("1", "매출", "과세", "401", 1_000_000, 100_000),
        entry("2", "매입", "과세", "811", 300_000, 30_000),
        entry("3", "매입", "카과", "811", 110_000, 11_000),
        entry("4", "매입", "면세", "146", 50_000, 0),
    ];
    let r = process_transactions(&ts, &c, Some(Period { year: 2026, half: 1, kind: "예정" })).unwrap();
    vat::export_workbook(&r, Path::new(&std::env::args_os().nth(1).expect("output XLSX"))).unwrap();
}
