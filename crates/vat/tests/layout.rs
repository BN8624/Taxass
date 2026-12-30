//! 새 집계표 모양(카과·현과·카면·현면을 한 줄씩)과 복수거래 나누기. [VAT-D03] [VAT-D04]

use calamine::{Data, Reader, Xlsx};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use std::io::Cursor;
use vat::core::{CARD, CARD_EXEMPT, CARD_TAXABLE, CASH_EXEMPT, CASH_TAXABLE, EXEMPT, PURCHASE, cell_total};
use vat::parse::Split;
use vat::{CompanySettings, ProcessingResult, Transaction, process_classic, process_transactions};

fn t(n: u32, kind: &str, supply: i64, tax: i64, code: &str) -> Transaction {
    Transaction {
        row_id: format!("S:{n}"),
        sheet: "S".into(),
        source_row: n,
        division: "매입".into(),
        date: NaiveDate::from_ymd_opt(2026, 2, 5).unwrap(),
        month: "2026-02".into(),
        vendor: "가상상회".into(),
        item: "물품".into(),
        supply_amount: supply.into(),
        tax_amount: tax.into(),
        total_amount: (supply + tax).into(),
        original_type: kind.into(),
        account_code: code.into(),
        account_name: "계정".into(),
        card_company: String::new(),
        card_number: String::new(),
        electronic: String::new(),
        splits: vec![],
        split_note: String::new(),
    }
}

fn basic(industry: &str) -> CompanySettings {
    CompanySettings::basic("가상상사", industry).unwrap()
}

fn cell(r: &ProcessingResult, block: &str, column: &str) -> (i64, i64, i64) {
    let v = |field| i64::try_from(cell_total(&r.cells, block, &[column], field)).unwrap();
    (v("count"), v("supply"), v("tax"))
}

fn supply(r: &ProcessingResult, key: &str) -> i64 {
    r.summary_value(key, false).try_into().unwrap()
}

#[test]
fn card_and_cash_purchases_use_the_invoice_columns_and_exempt_material_joins_deemed() {
    let rows = [
        t(1, "카과", 100, 10, "153"),
        t(2, "카과", 200, 20, "212"),
        t(3, "현과", 300, 30, "830"),
        t(4, "면세", 1000, 0, "153"),
        t(5, "카면", 40, 0, "153"),
        t(6, "카면", 5, 0, "811"),
        t(7, "현면", 60, 0, "153"),
        t(8, "카영", 7000, 0, "153"),
        t(9, "카과", 9, 1, ""),
    ];
    let r = process_transactions(&rows, &basic("기본"), None).unwrap();
    assert_eq!(cell(&r, CARD_TAXABLE, "원재료"), (1, 100, 10));
    assert_eq!(cell(&r, CARD_TAXABLE, "고정"), (1, 200, 20));
    assert_eq!(cell(&r, CARD_TAXABLE, "미분류"), (1, 9, 1));
    assert_eq!(cell(&r, CASH_TAXABLE, "기타"), (1, 300, 30));
    assert_eq!(cell(&r, CARD_EXEMPT, "원재료"), (1, 40, 0));
    assert_eq!(cell(&r, CARD_EXEMPT, "기타"), (1, 5, 0));
    assert_eq!(cell(&r, CASH_EXEMPT, "원재료"), (1, 60, 0));
    assert_eq!(supply(&r, "card"), 609);
    assert_eq!(supply(&r, "deemed"), 1100, "면세 계산서·카면·현면 원재료만, 영세(카영)는 빼고");
    assert_eq!(r.unclassified.len(), 1);
}

// 면세로 산 상품(146)은 그대로 파는 것이라 의제매입이 아니다. 153은 의제매입용이다. [VAT-D09]
#[test]
fn exempt_goods_never_fill_the_deemed_purchase() {
    let rows = [t(1, "면세", 1000, 0, "146"), t(2, "카면", 40, 0, "146"), t(3, "면세", 300, 0, "153")];
    for industry in vat::INDUSTRIES {
        let r = process_transactions(&rows, &basic(industry), None).unwrap();
        let want = if industry == "도소매" { 0 } else { 300 };
        assert_eq!((supply(&r, "deemed"), supply(&r, "purchase")), (want, want), "{industry}");
        let total: i64 = [EXEMPT, CARD_EXEMPT]
            .iter()
            .flat_map(|b| r.layout.iter().find(|(x, _)| x == b))
            .flat_map(|(b, cols)| cols.iter().filter(|c| c.sum_of.is_empty()).map(|c| cell(&r, b, &c.label).1))
            .sum();
        assert_eq!(total, 1340, "{industry} 면세 합계는 그대로");
        let bytes = vat::workbook_bytes(&r).unwrap();
        let mut book: Xlsx<_> = Xlsx::new(Cursor::new(bytes)).unwrap();
        let sheet = book.worksheet_range("집계표").unwrap();
        let (row, col, _) = sheet.cells().find(|(_, _, v)| matches!(v, Data::String(s) if s == "의제")).unwrap();
        let forms = book.worksheet_formula("집계표").unwrap();
        let formula = forms.get_value((row as u32, col as u32 + 1)).cloned().unwrap_or_default();
        assert_eq!(formula.is_empty(), industry == "도소매", "{industry} {formula}");
    }
}

#[test]
fn new_form_keeps_every_amount_of_the_original_form() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut compared = 0;
    for industry in vat::INDUSTRIES {
        let file = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.to_string_lossy().ends_with(&format!("_{industry}.xlsx")))
            .unwrap();
        let rows = vat::parse_workbook(&file).unwrap();
        let settings = basic(industry);
        for period in process_transactions(&rows, &settings, None).unwrap().periods {
            let new = process_transactions(&rows, &settings, Some(period)).unwrap();
            let old = process_classic(&rows, &settings, Some(period)).unwrap();
            // 새 모양의 의제는 카면·현면 원재료를 더하고 면세 상품(146)을 뺀다. [VAT-D03] [VAT-D09]
            let label = new.profile.exempt_label;
            let blocks = [EXEMPT, CARD_EXEMPT, CASH_EXEMPT];
            let deemed = if industry == "도소매" { 0 } else { blocks.iter().map(|b| cell(&new, b, label).1).sum() };
            let moved = deemed - cell(&old, EXEMPT, label).1;
            // 영세율 매입 공급가액은 새 모양에만 든다. [VAT-D08]
            let zero = cell(&new, EXEMPT, "영세").1;
            for (a, b) in new.summary.iter().zip(&old.summary) {
                assert_eq!(a.key, b.key);
                let more = i64::from(matches!(a.key, "deemed" | "purchase") && new.profile.has_input("의제")) * moved
                    + i64::from(matches!(a.key, "general" | "invoice" | "purchase")) * zero;
                assert_eq!(a.supply, b.supply.map(|v| v + Decimal::from(more)), "{industry} {}", a.key);
                assert_eq!(a.tax, b.tax, "{industry} {}", a.key);
            }
            let total = |r: &ProcessingResult, blocks: &[&str], field: &str| -> Decimal {
                r.cells.iter().filter(|((b, _, _), _)| blocks.contains(&b.as_str())).map(|(_, a)| a.field(field)).sum()
            };
            for field in ["count", "supply", "tax"] {
                let cards = [CARD_TAXABLE, CASH_TAXABLE, CARD_EXEMPT, CASH_EXEMPT];
                assert_eq!(total(&new, &cards, field), total(&old, &[CARD], field), "{industry} {field}");
            }
            compared += 1;
        }
    }
    assert!(compared > 6);
}

#[test]
fn compound_purchase_counts_once_on_the_largest_account_and_divides_amounts() {
    let split =
        |code: &str, name: &str, supply: i64| Split { code: code.into(), name: name.into(), supply: supply.into() };
    let mut compound = t(1, "과세", 1_000_001, 100_003, "");
    compound.splits = vec![split("824", "운반비", 200_001), split("153", "원재료", 800_000)];
    let mut refund = t(2, "카면", -300, 0, "");
    refund.splits = vec![split("153", "원재료", -100), split("811", "복리후생비", -200)];
    let r = process_transactions(&[compound, refund], &basic("기본"), None).unwrap();
    assert_eq!(cell(&r, PURCHASE, "원재료"), (1, 800_000, 80_003));
    assert_eq!(cell(&r, PURCHASE, "기타"), (0, 200_001, 20_000));
    assert_eq!(cell(&r, CARD_EXEMPT, "기타"), (1, -200, 0));
    assert_eq!(cell(&r, CARD_EXEMPT, "원재료"), (0, -100, 0));
    assert_eq!(cell(&r, EXEMPT, "원재료"), (0, 0, 0));
    assert!(r.unclassified.is_empty() && r.validation_passed);
    // 저장한 결과를 신고서 검토가 다시 읽을 수 있어야 한다.
    let bytes = vat::workbook_bytes(&r).unwrap();
    vat::review::prepare_bytes(&bytes, include_bytes!("review-fixtures/return.pdf")).unwrap();
}

#[test]
fn compound_purchases_count_once_inside_and_outside_the_period() {
    let split = |code: &str, amount: i64| Split { code: code.into(), name: "계정".into(), supply: amount.into() };
    let mut inside = t(1, "과세", 1000, 100, "");
    inside.splits = vec![split("153", 800), split("830", 200)];
    let mut outside = inside.clone();
    outside.row_id = "S:2".into();
    outside.date = NaiveDate::from_ymd_opt(2026, 5, 5).unwrap();
    outside.month = "2026-05".into();
    let all = [inside, outside, t(3, "과세", 10, 1, "830")];
    let first = vat::core::available_periods(&["2026-02".to_string()])[0];
    let r = process_transactions(&all, &basic("기본"), Some(first)).unwrap();
    assert_eq!((r.rows.len(), r.in_period_count()), (5, 2));
    let shown = |name: &str| format!("{:?}", r.validation.iter().find(|c| c.check == name).unwrap().actual);
    assert_eq!(shown("기간 안 상세 거래 건수"), "Int(2)");
    assert_eq!(shown("기간 밖 제외 건수"), "Int(1)");
}

#[test]
fn saved_summary_follows_the_agreed_order_headings_and_positions() {
    let rows = [t(1, "과세", 100, 10, ""), t(2, "카과", 100, 10, "830"), t(3, "카면", 40, 0, "153")];
    let bytes = vat::workbook_bytes(&process_transactions(&rows, &basic("기본"), None).unwrap()).unwrap();
    let mut book = Xlsx::new(Cursor::new(&bytes)).unwrap();
    let sheet = book.worksheet_range("집계표").unwrap();
    let forms = book.worksheet_formula("집계표").unwrap();
    let text = |at: &str| {
        let (c, r) = at.split_at(1);
        match sheet.get_value((r.parse::<u32>().unwrap() - 1, u32::from(c.as_bytes()[0] - b'A'))) {
            Some(Data::String(s)) => s.clone(),
            other => format!("{other:?}"),
        }
    };
    let formula = |r: u32, c: u32| forms.get_value((r - 1, c)).cloned().unwrap_or_default();
    for (at, want) in [
        ("A3", "매입 세금계산서"),
        ("N3", "매입 과세 계"),
        ("A9", "카과 매입"),
        ("K9", "매입 카과 계"),
        ("A15", "현과 매입"),
        ("K15", "현과 계"),
        ("A21", "면세매입"),
        ("F21", "매입 면세 계"),
        ("K21", "불공"),
        ("N21", "그 밖의 공제매입 계(카과+현과)"),
        ("A27", "카면 매입"),
        ("F27", "매입 카면 계"),
        ("A33", "현면 매입"),
        ("F33", "현면 계"),
        ("A39", "매출 세금계산서"),
        ("H39", "매출 과세 계"),
        ("K39", "매출 면세 계"),
        ("A45", "결제 채널 매출"),
        ("R3", "요약"),
        ("R9", "의제"),
    ] {
        assert_eq!(text(at), want, "{at}");
    }
    assert_eq!(formula(22, 14), "L10+L16", "O22");
    assert_eq!(formula(8, 18), "O25", "S8");
    assert_eq!(formula(9, 18), "C25+C31+C37", "S9");
}
