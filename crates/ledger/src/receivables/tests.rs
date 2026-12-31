use super::*;
use rust_xlsxwriter::Workbook;

#[test]
fn mixed_ledgers_do_not_match_by_amount_alone() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("card-mixed-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let a = dir.join("account.xlsx");
    let b = dir.join("partner.xlsx");
    let mut w = Workbook::new();
    w.add_worksheet()
        .write_row(0, 0, ["회사명: 가상A", "2026-01-01 ~ 2026-11-30"])?
        .write_row(1, 0, ["거래처", "전기(월)이월", "차변", "대변", "잔액"])?
        .write_row(2, 0, ["국민카드", "0", "1000", "0", "1000"])?;
    w.save(&b)?;
    for (owner, range, valid) in [
        ("가상A", "2026-01-01 ~ 2026-11-30", true),
        ("가상B", "2026-01-01 ~ 2026-11-30", false),
        ("가상A", "2025-01-01 ~ 2025-11-30", false),
        ("가상A", "2026-10-01 ~ 2026-11-30", false),
    ] {
        let mut w = Workbook::new();
        w.add_worksheet()
            .write(0, 0, format!("회사명: {owner}"))?
            .write(0, 1, range)?
            .write_row(1, 0, ["일자", "적요", "거래처", "차변", "대변"])?
            .write_row(2, 0, ["11-30", "", "국민카드", "1000", ""])?;
        w.save(&a)?;
        let result = review(&a, &b, &[], day(1));
        if valid {
            assert_eq!(result?[0].status, Status::Matched);
        } else {
            assert!(result.is_err(), "{owner} {range}");
        }
    }
    assert_eq!(partner_ledger(&b, day(1))?.company.as_deref(), Some("가상A"));
    let source = partner_ledger(&b, day(1))?.source;
    let bytes = std::fs::read(&b)?;
    std::fs::write(&b, b"changed")?;
    assert!(source.check().is_err());
    std::fs::write(&b, bytes)?;
    assert!(source.check().is_ok());
    assert!(partner_balances(&b, day(1)).is_ok());
    assert!(partner_balances(&b, day(1).pred_opt().unwrap()).is_err());
    std::fs::remove_file(a)?;
    std::fs::remove_file(b)?;
    std::fs::remove_dir(dir)?;
    Ok(())
}

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
}

#[test]
fn reverse_match_does_not_require_earlier_split_payments_to_match() {
    let book = Book {
        totals: Some([0, 200, 100, 100]),
        days: BTreeMap::from([(day(20), [100, 0]), (day(22), [0, 60]), (day(23), [0, 40]), (day(30), [100, 0])]),
        ..Default::default()
    };
    let c = book.check("A".into(), day(30), false);
    assert_eq!(c.reverse, Some(Daily::from([(day(30), 100)])));
    assert_eq!(c.status, Status::Matched);
    assert!(c.forward.is_none() && c.payments.is_empty() && c.issues.is_empty());
}

#[test]
fn old_adjustments_do_not_block_a_recent_match_or_a_cleared_balance() {
    for (paid, balance) in [(0, 100), (100, 0)] {
        let book = Book {
            totals: Some([20, 80, paid, balance]),
            days: BTreeMap::from([(day(1), [-20, 0]), (day(29), [100, 0]), (day(30), [0, paid])]),
            adjustment: true,
            ..Default::default()
        };
        let card = book.check("A".into(), day(30), false);
        assert_eq!(card.status, Status::Matched);
        assert_eq!(card.reverse.unwrap().values().sum::<i64>(), balance);
        assert!(card.forward.is_none());
    }
}

#[test]
fn reverse_failure_runs_forward_and_reports_the_unmatched_payment() {
    let book = Book {
        totals: Some([10, 100, 60, 50]),
        days: BTreeMap::from([(day(1), [0, 10]), (day(28), [100, 0]), (day(29), [0, 50])]),
        ..Default::default()
    };
    let c = book.check("A".into(), day(30), false);
    assert_eq!(c.status, Status::NeedDetails);
    assert_eq!(c.payments[0].sources, [(None, 10)]);
    assert!(c.issues.iter().any(|e| e.contains("11-29")));
}

#[test]
fn old_debit_and_equal_totals_on_different_days_are_flagged() {
    let book = Book {
        totals: Some([0, 100, 0, 100]),
        days: BTreeMap::from([(day(1).pred_opt().unwrap(), [100, 0])]),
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
    assert!(
        cards.iter().all(|c| c.status == Status::Check && c.issues.iter().any(|reason| reason.contains("조회 기간")))
    );
    assert!(cards.iter().all(|c| c.payments.is_empty()));
    assert_eq!(cards[1].reverse, Some(Daily::from([(day(30), 30)])));
    assert_eq!(cards[1].scheduled, Some(Daily::from([(day(30), 30)])));
    assert!(review(&account, &partners, &[detail.clone(), detail.clone()], day(1)).is_err());
    assert!(review(&account, &partners, &[], day(1).pred_opt().unwrap()).is_err());
    let dec = NaiveDate::from_ymd_opt(2025, 12, 30).unwrap();
    save(
        "account.xlsx",
        &[
            &["일자", "적요", "거래처", "차변", "대변"],
            &["", "전기이월", "", "10", ""],
            &["12-30", "", "국민카드", "30", ""],
        ],
    )?;
    save(
        "details.xlsx",
        &[
            &["거래일자", "카드사", "승인번호", "지급금액(A-B-C)", "지급예정일"],
            &["2025-12-30", "KB카드", "a", "10", "01-02"],
            &["2025-12-30", "KB카드", "b", "20", "2026/01/02"],
            &["2025-12-30", "KB카드", "c", "50", "12.31"],
        ],
    )?;
    let cards = review(&account, &partners, std::slice::from_ref(&detail), dec)?;
    assert_eq!(cards[1].scheduled, Some(Daily::from([(dec, 30)])));
    for path in [account, partners, detail] {
        std::fs::remove_file(path)?;
    }
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn received_ledger_splits_opening_by_vendor_and_ignores_later_settlements() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join(format!("card-direct-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let files = [dir.join("carry.xlsx"), dir.join("postings.xlsx")];
    let mut ledger = Workbook::new();
    let mut opening = Workbook::new();
    let a = ledger.add_worksheet();
    let b = opening.add_worksheet();
    for sheet in [&mut *a, &mut *b] {
        sheet.write_row(
            0,
            1,
            ["Taxass 원장 v1", "업체코드 : 123", "기수 : 5", "회계기간 : 2026-01-01 ~ 2026-12-31"],
        )?;
    }
    a.write_string(0, 0, "계정별 원장")?;
    a.write_string(1, 0, "조회기간 : 2026-01-01 ~ 2026-12-31")?;
    a.write_string(2, 0, "회사명 : 가상상사")?;
    a.write_string(3, 0, "계정과목 : [120]미수금")?;
    a.write_row(4, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
    a.write_row(5, 0, ["", "전기이월", "", "", "70", "", "70"])?;
    a.write_row(6, 0, ["2026-01-02", "수금", "001", "삼성카드", "", "20", "50"])?;
    a.write_row(7, 0, ["2026-01-02", "수금", "002", "국민카드", "", "50", "0"])?;
    a.write_row(8, 0, ["2026-11-30", "매출", "002", "국민카드", "80", "", "80"])?;
    a.write_row(9, 0, ["2026-12-02", "수금", "002", "국민카드", "", "80", "0"])?;
    b.write_string(0, 0, "거래처별 초기이월")?;
    b.write_row(1, 0, ["회사명 : 가상상사", "년도 : 2026년"])?;
    b.write_row(2, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
    b.write_row(3, 0, ["001", "삼성카드", "12000", "미수금", "20"])?;
    b.write_row(4, 0, ["002", "국민카드", "12000", "미수금", "50"])?;
    ledger.save(&files[1])?;
    opening.save(&files[0])?;
    let mut request = crate::DirectReview {
        company: "가상상사".into(),
        company_code: "123".into(),
        gisu: 5,
        start: "2026-01-01".parse()?,
        end: "2026-12-31".parse()?,
        cutoff: Some(day(30)),
    };
    let report = review_direct(&files, &request, "12000", &[])?;
    assert!(report.unassigned.is_empty());
    let cards = report.cards;
    assert!(cards.iter().all(|c| c.status == Status::Matched));
    assert_eq!(cards.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["삼성카드", "국민카드"]);
    assert_eq!(cards[0].balance, Some(0));
    assert!(cards.iter().all(|c| c.forward.is_none()));
    assert_eq!(cards[1].reverse, Some(Daily::from([(day(30), 80)])));
    assert!(review_direct(&files, &request, "12100", &[]).is_err());
    ledger.worksheet_from_index(0)?.write_row(8, 0, ["2026-11-30", "미지정 매출", " ", " ", "80", "", "80"])?;
    ledger.save(&files[1])?;
    opening.worksheet_from_index(0)?.write_string(4, 4, "40")?;
    opening.save(&files[0])?;
    let report = review_direct(&files, &request, "12000", &[])?;
    assert!(report.ledgers.check().is_ok() && report.purchases.check().is_ok());
    let original = std::fs::read(&files[0])?;
    std::fs::write(&files[0], b"changed")?;
    assert!(report.ledgers.check().unwrap_err().to_string().contains("다시 대조"));
    std::fs::remove_file(&files[0])?;
    assert!(report.ledgers.check().is_err());
    std::fs::write(&files[0], original)?;
    assert!(report.ledgers.check().is_ok());
    assert_eq!(report.cards.iter().map(|c| c.balance).collect::<Vec<_>>(), [Some(0), Some(-10)]);
    assert_eq!(report.unassigned.len(), 2);
    let gap = &report.unassigned[0].transaction;
    assert_eq!((gap.date, gap.debit, gap.credit), (request.start, 10, 0));
    let posting = &report.unassigned[1].transaction;
    assert_eq!((posting.date, posting.memo.as_str(), posting.debit, posting.credit), (day(30), "미지정 매출", 80, 0));
    let sheet = ledger.worksheet_from_index(0)?;
    sheet.write_row(7, 0, ["2026-01-02", "수금", "003", "KB카드", "", "50", "0"])?;
    ledger.save(&files[1])?;
    let error = review_direct(&files, &request, "12000", &[]).err().unwrap().to_string();
    assert!(error.contains("[000002] 국민카드 전표 0건 · 초기이월 있음"), "{error}");
    assert!(error.contains("[000003] KB카드 전표 1건 (01-02 ~ 01-02)"), "{error}");
    assert!(error.contains("원장 다시 받기") && !error.contains("삼성카드"), "{error}");
    request.company_code = "999".into();
    assert!(review_direct(&files, &request, "12000", &[]).is_err());
    for f in files {
        std::fs::remove_file(f)?;
    }
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn payout_review_obeys_cutoff_preserves_partner_order_and_flags_partial_data() -> anyhow::Result<()> {
    let after = day(30).succ_opt().unwrap();
    let rows = [
        ("KB카드", day(30), after, 120),
        ("KB카드", day(27), day(30), 430),
        ("KB카드", after, after, 99),
        ("농협NH카드", day(28), after, 240),
    ];
    let partners = [("삼성카드".into(), 0), ("국민카드".into(), 120)];
    let cards = compare_payouts(Some(&partners), day(1), rows, [], None)?;
    assert_eq!(cards.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["삼성카드", "국민카드", "농협카드"]);
    assert_eq!(cards[1].scheduled, Some(Daily::from([(day(30), 120)])));
    assert_eq!(cards[1].status, Status::Matched);
    assert_eq!((cards[2].balance, &cards[2].status), (None, &Status::NoLedger));
    assert_eq!(compare_payouts(Some(&partners), day(1), rows, [], Some("미확인"))?[1].status, Status::Check);
    let alone = compare_payouts(None, day(1), rows, [], None)?;
    assert_eq!(alone.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["국민카드", "농협카드"]);
    assert!(alone.iter().all(|c| c.balance.is_none() && c.status == Status::Matched && c.issues.is_empty()));
    assert!(compare_payouts(None, day(1), rows, [], Some("미확인"))?.iter().all(|c| c.status == Status::Check));
    assert!(compare_payouts(Some(&[]), day(1), rows, [], None).is_err());
    let late = LateCancel { trade: day(27), bought: after, amount: -430 };
    let cards = compare_payouts(Some(&partners), day(1), rows, [("KB카드", late.clone())], None)?;
    assert_eq!((&cards[1].status, &cards[1].late_cancels), (&Status::Matched, &vec![late]));
    Ok(())
}
