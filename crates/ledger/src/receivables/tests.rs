use super::*;
use rust_xlsxwriter::Workbook;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
}

#[test]
fn same_balance_does_not_hide_partial_payment() {
    let book = Book {
        totals: Some([0, 200, 100, 100]),
        days: BTreeMap::from([(day(20), [100, 0]), (day(22), [0, 60]), (day(23), [0, 40]), (day(30), [100, 0])]),
        ..Default::default()
    };
    let c = book.check("A".into(), day(30), false);
    assert_eq!(c.reverse, Some(Daily::from([(day(30), 100)])));
    assert_eq!(c.status, Status::NeedDetails);
    assert!(c.forward.is_none());
    assert!(c.issues[0].contains("11-22"));
}

#[test]
fn old_debit_and_equal_totals_on_different_days_are_flagged() {
    let book = Book {
        totals: Some([0, 200, 100, 100]),
        days: BTreeMap::from([(day(1), [100, 0]), (day(3), [0, 100]), (day(5), [100, 0])]),
        ..Default::default()
    };
    assert_eq!(book.check("A".into(), day(30), false).status, Status::Check);
    let book = Book {
        totals: Some([0, 100, 0, 100]),
        days: BTreeMap::from([(day(29), [100, 0])]),
        scheduled: Daily::from([(day(30), 100)]),
        ..Default::default()
    };
    assert_eq!(book.check("A".into(), day(30), true).status, Status::Check);
}

#[test]
fn reverse_uses_account_even_when_partner_differs() {
    let book =
        Book { totals: Some([0, 150, 0, 150]), days: BTreeMap::from([(day(30), [100, 0])]), ..Default::default() };
    let c = book.check("A".into(), day(30), false);
    assert_eq!(c.status, Status::Difference);
    assert_eq!(c.reverse.unwrap()[&day(30)], 100);
    assert_eq!(c.balance, Some(150));
}

#[test]
fn reads_original_sheet_in_ledger_order_and_reconciles_net_by_trade_date() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("card-review-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let save = |filename: &str, rows: &[&[&str]]| -> anyhow::Result<_> {
        let mut book = Workbook::new();
        book.add_worksheet().write(0, 0, "집계")?;
        let sheet = book.add_worksheet();
        for (i, row) in rows.iter().enumerate() {
            sheet.write_row(i as u32, 0, row.iter().copied())?;
        }
        let file = dir.join(filename);
        book.save(&file)?;
        Ok(file)
    };
    let partners = save(
        "partners.xlsx",
        &[
            &["거래처", "전기(월)이월", "차변", "대변", "잔액"],
            &["삼성카드", "10", "0", "10", "0"],
            &["국민카드 ", "0", "90", "60", "30"],
            &["합계", "10", "90", "70", "30"],
        ],
    )?;
    let account = save(
        "account.xlsx",
        &[
            &["일자", "적요", "거래처", "차변", "대변"],
            &["", "전기이월", "", "10", ""],
            &["01-02", "", "삼성카드", "", "10"],
            &["11-26", "", "국민카드", "10", ""],
            &["11-26", "", "국민카드", "20", ""],
            &["11-27", "", "국민카드", "30", ""],
            &["11-30", "", "국민카드", "", "60"],
            &["11-30", "", "국민카드", "30", ""],
            &["", "[ 월 계 ]", "", "90", "60"],
        ],
    )?;
    let detail = save(
        "details.xlsx",
        &[
            &["거래일자", "카드사", "승인번호", "지급금액(A-B-C)", "지급예정일"],
            &["2026-11-30", "KB카드", "a", "30", "20261202"],
            &["2026-11-27", "KB카드", "b", "30", "20261130"],
            &["2026-12-01", "KB카드", "c", "20", "20261203"],
        ],
    )?;
    let cards = review(&account, &partners, std::slice::from_ref(&detail), day(1))?;
    assert_eq!(cards.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["삼성카드", "국민카드"]);
    assert!(cards.iter().all(|c| c.status == Status::Matched));
    assert_eq!(cards[0].payments[0].sources, [(None, 10)]);
    assert_eq!(cards[1].payments[0].sources, [(Some(day(26)), 30), (Some(day(27)), 30)]);
    assert_eq!(cards[1].scheduled, Some(Daily::from([(day(30), 30)])));
    assert!(review(&account, &partners, &[detail.clone(), detail.clone()], day(1)).is_err());
    assert!(review(&account, &partners, &[], day(1).pred_opt().unwrap()).is_err());
    for path in [account, partners, detail] {
        std::fs::remove_file(path)?;
    }
    std::fs::remove_dir(dir)?;
    Ok(())
}
