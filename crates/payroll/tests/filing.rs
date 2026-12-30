#![allow(clippy::needless_range_loop)]

use payroll::filing::{
    Batch, Book, Change, Office,
    Period::{self, *},
    Status, Store,
};
use payroll::{BUSINESS, DAILY, EXITS, Ledger, MONTHLY, OTHER, RETIREMENT, Sheet};
use std::path::{Path, PathBuf};

fn company(code: &str) -> Office {
    Office { code: code.into(), name: "가상상사".into() }
}
fn fixture(name: &str) -> Sheet {
    Sheet::read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/full").join(name)).unwrap()
}
fn setup(deferred: bool) -> (Store, Book) {
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    let book = db.load(company("A"), 2024, true, deferred).unwrap();
    (db, book)
}
fn mock(kind: &'static str, m: u32, n: i64) -> Sheet {
    let amount = n.to_string();
    let rows = match kind {
        MONTHLY => vec![
            vec!["사원코드", "사원명", "", "", "", "주민등록번호"],
            vec!["", "", "지급액계", "소득세", "지방소득세"],
            vec!["01", "가상직원", &amount, "10", "1", "저장하지 않을 값"],
            vec!["합계", "", &amount, "10", "1"],
        ],
        EXITS => vec![vec!["Code", "사원명", "완료"], vec!["01", "가상직원", "Y"]],
        RETIREMENT => {
            vec![vec!["Code", "사원명", "퇴직금", "소득세", "지방소득세"], vec!["01", "가상직원", &amount, "20", "2"]]
        }
        _ => unreachable!(),
    };
    Sheet {
        path: PathBuf::from(format!("가상상사-{kind}-{m}.xlsx")),
        kind,
        month: m,
        payroll_year: 2024,
        employer: "가상상사".into(),
        date1904: false,
        rows: rows
            .into_iter()
            .enumerate()
            .map(|(i, r)| (i as u32 + 1, r.into_iter().enumerate().map(|(c, v)| (c as u32 + 1, v.into())).collect()))
            .collect(),
    }
}
fn import(db: &mut Store, b: &mut Book, p: Period, files: &[Sheet], empty: &[u32], types: &[usize]) {
    // 일용직이 없다고 하면 전년도 12월 일용직도 없다고 확인한 것으로 본다.
    let empty_prior_daily = types.contains(&1) && b.fetch_prior_daily(p);
    let batch =
        Batch { files, empty_pay: empty, empty_types: types, empty_prior_daily, mapped: true, ..Default::default() };
    db.change(b, Change::Import(p, batch)).unwrap();
}
fn close(db: &mut Store, b: &mut Book, p: Period) {
    let v = b.review("").unwrap().0;
    db.change(b, Change::Close(p, &v)).unwrap();
}
#[test]
fn partial_progress_is_persistent_isolated_and_atomic() {
    let (mut db, mut a) = setup(false);
    let mut stale = a.clone();
    import(&mut db, &mut a, All, &[mock(MONTHLY, 1, 1200)], &[2], &[]);
    let mut b = db.load(company("B"), 2024, true, false).unwrap();
    assert_eq!(b.status()[0][1], Status::Missing);
    import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 500)], &[], &[]);
    let mut a = db.load(company("A"), 2024, false, false).unwrap();
    assert!(a.ledger().semiannual);
    assert_eq!(a.ledger().v[1][3], Some(1200));
    assert_eq!(a.ledger().v[2][3], Some(0));
    assert_eq!(a.ledger().v[3][3], None);
    assert_eq!(a.status()[0][2], Status::Empty);
    assert!(!serde_json::to_string(&a).unwrap().contains("저장하지 않을 값"));
    let mut invalid = mock(MONTHLY, 3, 1200);
    invalid.employer = "다른업체".into();
    let batch = [mock(MONTHLY, 1, 777), invalid];
    assert!(db.change(&mut a, Change::Import(First, Batch { files: &batch, ..Batch::default() })).is_err());
    assert_eq!(a.ledger().v[1][3], Some(1200));
    assert!(db.change(&mut stale, Change::Import(All, Batch::default())).is_err());
    let v = a.review("").unwrap().0;
    assert!(db.change(&mut a, Change::Close(First, &v)).is_err());
}
#[test]
fn lock_draft_cancel_confirm_and_separate_filing_record() {
    let (mut db, mut b) = setup(false);
    import(
        &mut db,
        &mut b,
        First,
        &[mock(MONTHLY, 1, 100), mock(EXITS, 0, 0), mock(RETIREMENT, 0, 200)],
        &[2, 3, 4, 5, 6],
        &[1, 2, 3, 6],
    );
    close(&mut db, &mut b, First);
    assert_eq!(b.months(All).unwrap(), (7..=12).collect::<Vec<_>>());
    assert!(b.months(First).is_err());
    assert!(db.change(&mut b, Change::Import(All, Batch { empty_pay: &[1], ..Default::default() })).is_err());
    db.change(&mut b, Change::Correct(First)).unwrap();
    import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 999)], &[], &[]);
    let mut b = db.load(company("A"), 2024, true, false).unwrap();
    assert_eq!(b.draft(), Some(First));
    db.change(&mut b, Change::Cancel).unwrap();
    assert_eq!(b.ledger().v[1][3], Some(100));
    db.change(&mut b, Change::Correct(First)).unwrap();
    let stale = b.review("").unwrap().0;
    import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 300), mock(RETIREMENT, 0, 400)], &[], &[]);
    assert!(db.change(&mut b, Change::Confirm(&stale)).is_err());
    let v = b.review("").unwrap().0;
    db.change(&mut b, Change::Confirm(&v)).unwrap();
    assert_eq!(b.ledger().exits[0].retirement, Some([400, 20, 2]));
    assert_eq!(b.original().unwrap().exits[0].retirement, Some([200, 20, 2]));
    let revision = *b.pending().keys().next().unwrap();
    db.change(&mut b, Change::Filed(revision)).unwrap();
    assert!(db.change(&mut b, Change::Filed(revision)).is_err());
    import(&mut db, &mut b, Second, &[mock(MONTHLY, 7, 900)], &[8, 9, 10, 11, 12], &[1, 2, 3, 4, 5, 6]);
    assert_eq!(b.original().unwrap().v[7], b.ledger().v[7]);
    close(&mut db, &mut b, Second);
    assert_eq!(b.original().unwrap().v[1][3], Some(100));
    assert_eq!(b.ledger().v[1][3], Some(300));
    assert_eq!(b.original().unwrap().exits[0].retirement, Some([200, 20, 2]));
}
#[test]
fn carry_is_per_company_once_and_locked_on_following_year() {
    let (mut db, mut b) = setup(true);
    assert_eq!(b.months(First).unwrap(), [1, 2, 3, 4, 5]);
    assert_eq!(b.months(Second).unwrap(), [6, 7, 8, 9, 10, 11]);
    assert_eq!(b.months(All).unwrap().len(), 12);
    assert_eq!(b.fetch_months(First).unwrap(), [0, 1, 2, 3, 4, 5]);
    assert_eq!(b.fetch_months(Second).unwrap(), [6, 7, 8, 9, 10, 11]);
    assert_eq!(b.fetch_months(All).unwrap(), (0..=12).collect::<Vec<_>>());
    import(&mut db, &mut b, All, &[mock(MONTHLY, 12, 12345)], &[], &[]);
    let other = db.load(company("B"), 2025, true, true).unwrap();
    assert!(!other.ledger().has_prior_december());
    let next = db.load(company("A"), 2025, true, true).unwrap();
    let mut again = db.load(company("A"), 2025, true, true).unwrap();
    assert_eq!(next.version(), again.version());
    assert_eq!(again.ledger().v[0][3], Some(12345));
    assert_eq!(again.ledger().annual(3), 0);
    assert_eq!(again.fetch_months(First).unwrap(), [1, 2, 3, 4, 5], "이어받은 이월은 다시 받지 않는다");
    import(&mut db, &mut again, First, &[], &[1, 2, 3, 4, 5], &[1, 2, 3, 4, 5, 6]);
    close(&mut db, &mut again, First);
    assert!(db.change(&mut b, Change::Import(All, Batch { empty_pay: &[12], ..Default::default() })).is_err());
    let b = db.load(company("A"), 2024, true, true).unwrap();
    assert!(!b.months(All).unwrap().contains(&12));
}
#[test]
fn annual_import_does_not_zero_unselected_or_overwrite_closed_rows() {
    let (mut db, mut b) = setup(false);
    let mut files: Vec<_> = (1..=12).map(|m| fixture(&format!("가상상사-2024{m:02}.xlsx"))).collect();
    files.extend(["일용직급여.xlsx", "사업소득조회.xlsx", "기타소득조회.xlsx"].map(fixture));
    // 중도퇴사 명단을 "자료 없음"으로 확인했으므로 그 해 퇴사자는 없다. 대장으로 추정한 퇴사(Ledger::build)는
    // G~J열에서 빼고 그 달 세액은 E·F열에 둔다.
    let mut expected = Ledger::build(&files).unwrap();
    for m in 1..=12 {
        let v = &mut expected.v[m];
        for t in 0..2 {
            v[5 + t] = Some(v[5 + t].unwrap_or(0) + v[9 + t].unwrap_or(0));
            v[9 + t] = Some(0);
        }
        v[7] = Some(0);
        v[8] = Some(0);
    }
    for e in &mut expected.employees {
        e.inferred_exit = None;
    }
    import(&mut db, &mut b, All, &files, &[], &[4, 5, 6]);
    assert_eq!(b.ledger().v, expected.v);
    assert_eq!(b.ledger().net, expected.net);
    assert_eq!(b.ledger().employees, expected.employees);
    close(&mut db, &mut b, First);
    import(&mut db, &mut b, All, &[], &[], &[1, 2, 3, 6]);
    for m in 1..=6 {
        assert_eq!(b.ledger().v[m], expected.v[m]);
    }
    for m in 7..=12 {
        assert_eq!(b.ledger().v[m][13..=24], [Some(0); 12]);
    }
    assert_eq!(b.original().unwrap().v, b.ledger().v);
}
#[test]
fn monthly_filer_can_only_correct_explicit_period() {
    let (mut db, _) = setup(false);
    let mut b = db.load(company("A"), 2026, false, true).unwrap();
    import(&mut db, &mut b, Month(4), &[], &[4], &[1, 2, 3, 4, 5, 6]);
    close(&mut db, &mut b, Month(4));
    assert!(!b.ledger().deferred);
    assert_eq!(b.months(First).unwrap(), [1, 2, 3, 5, 6]);
    db.change(&mut b, Change::Correct(Month(4))).unwrap();
    assert_eq!(b.months(Month(4)).unwrap(), [4]);
    assert!(b.months(All).is_err());
}

// [PAY-D26]
#[test]
fn several_months_close_together_or_not_at_all() {
    let (mut db, _) = setup(false);
    let mut b = db.load(company("A"), 2026, false, false).unwrap();
    import(&mut db, &mut b, All, &[], &[1, 2, 3, 5], &[1, 2, 3, 4, 5, 6]);
    let before = b.version();
    let review = b.review("").unwrap().0;
    let e = db.close_all(&mut b, &[Month(1), Month(4), Month(5), Month(6)], &review).unwrap_err();
    assert!(e.contains("4월: 미입력된 급여") && e.contains("6월: 미입력된 급여") && !e.contains("5월"), "{e}");
    let stored = db.load(company("A"), 2026, false, false).unwrap();
    for book in [&b, &stored] {
        assert!(book.version() == before && book.periods().iter().all(|p| !book.locked(*p)));
    }
    assert!(db.close_all(&mut b, &[], &review).is_err());

    let mut stale = b.clone();
    db.close_all(&mut b, &[Month(1), Month(2), Month(5)], &review).unwrap();
    let closed = |b: &Book| b.periods().into_iter().filter(|p| b.locked(*p)).collect::<Vec<_>>();
    assert_eq!(closed(&b), [Month(1), Month(2), Month(5)]);
    assert_eq!(closed(&db.load(company("A"), 2026, false, false).unwrap()), closed(&b));
    assert!(db.close_all(&mut b, &[Month(3)], &review).is_err(), "마감 뒤에는 다시 확인한 결과가 필요하다");
    assert!(db.close_all(&mut stale, &[Month(3)], &review).is_err());

    // 하나씩 마감한 것과 같은 장부가 된다.
    let mut one = db.load(company("B"), 2026, false, false).unwrap();
    import(&mut db, &mut one, All, &[], &[1, 2, 3, 5], &[1, 2, 3, 4, 5, 6]);
    for m in [1, 2, 5] {
        close(&mut db, &mut one, Month(m));
    }
    assert_eq!(closed(&one), closed(&b));
    assert_eq!(one.original().unwrap().v, b.original().unwrap().v);
    db.change(&mut b, Change::Reopen(Month(2))).unwrap();
    assert_eq!(closed(&b), [Month(1), Month(5)]);
}

#[test]
fn actual_file_reopen_keeps_filings_immutable_and_invalidates_other_windows() {
    let path = std::env::temp_dir().join(format!(
        "taxass-journal-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    {
        let mut db = Store::open(&path).unwrap();
        let mut b = db.load(company("C"), 2024, true, false).unwrap();
        import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 500)], &[2, 3, 4, 5, 6], &[1, 2, 3, 4, 5, 6]);
        close(&mut db, &mut b, First);
        db.change(&mut b, Change::Correct(First)).unwrap();
        import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 600)], &[], &[]);
    }
    {
        let mut db = Store::open(&path).unwrap();
        let mut b = db.load(company("C"), 2024, false, false).unwrap();
        let mut other = Store::open(&path).unwrap();
        let mut same = other.load(company("C"), 2024, true, false).unwrap();
        let (token, cells) = b.review("").unwrap();
        assert!(cells.iter().flat_map(|(_, rows)| rows).flatten().any(|(n, red)| *red && n == "600"));
        assert_eq!(b.draft(), Some(First));
        db.change(&mut b, Change::Confirm(&token)).unwrap();
        assert!(other.change(&mut same, Change::Confirm(&token)).is_err());
        let revision = *b.pending().keys().next().unwrap();
        db.change(&mut b, Change::Filed(revision)).unwrap();
        let sql = rusqlite::Connection::open(&path).unwrap();
        for event in ["close", "revision"] {
            let n: i64 = sql
                .query_row("SELECT COUNT(*) FROM history WHERE event=? AND snapshot IS NOT NULL", [event], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 1);
        }
        assert!(sql.execute("DELETE FROM history WHERE event='close'", []).is_err());
        assert!(sql.execute("UPDATE history SET snapshot=NULL WHERE event='revision'", []).is_err());
        assert_eq!(
            sql.query_row("SELECT filed_version FROM history WHERE event='filed'", [], |r| r.get::<_, i64>(0)).unwrap(),
            revision
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn changed_carry_refreshes_open_book_but_rejects_manual_shadow() {
    let (mut db, mut prev) = setup(true);
    import(&mut db, &mut prev, All, &[mock(MONTHLY, 12, 500)], &[], &[]);
    let mut next = db.load(company("A"), 2025, true, true).unwrap();
    let prior = mock(MONTHLY, 12, 900);
    assert!(db.change(&mut next, Change::Import(First, Batch { files: &[prior], ..Default::default() })).is_err());
    assert!(db.change(&mut next, Change::Import(First, Batch { empty_pay: &[0], ..Default::default() })).is_err());
    import(&mut db, &mut prev, All, &[mock(MONTHLY, 12, 750)], &[], &[]);
    assert!(db.change(&mut next, Change::Import(First, Batch { empty_pay: &[1], ..Default::default() })).is_err());
    let next = db.load(company("A"), 2025, true, true).unwrap();
    assert_eq!(next.ledger().v[0][3], Some(750));
    let reloaded = db.load(company("A"), 2025, true, true).unwrap();
    assert_eq!(reloaded.version(), next.version());
}

#[test]
fn current_december_does_not_reopen_other_types_after_both_locks() {
    let (mut db, mut b) = setup(true);
    import(&mut db, &mut b, All, &[], &(0..=11).collect::<Vec<_>>(), &[1, 2, 3, 4, 5, 6]);
    close(&mut db, &mut b, First);
    close(&mut db, &mut b, Second);
    assert_eq!(b.months(All).unwrap(), [12]);
    // 12월 일용직은 12월 급여와 함께 다음 해 상반기에 신고하므로 열려 있다.
    for k in 1..=3 {
        let r = db.change(&mut b, Change::Import(All, Batch { empty_types: &[k], ..Default::default() }));
        assert_eq!(r.is_ok(), k == 1, "{k}");
    }
    import(&mut db, &mut b, All, &[mock(MONTHLY, 12, 9)], &[], &[]);
    assert_eq!(b.ledger().v[12][3], Some(9));
}

#[test]
fn xlsx_frozen_half_does_not_drift_when_later_payroll_arrives() {
    let (mut db, mut b) = setup(false);
    let jan = |gross, annual: &str| {
        let mut sheet = mock(MONTHLY, 1, gross);
        sheet.rows.get_mut(&2).unwrap().extend([(7, "연말정산소득세".into()), (8, "연말정산지방소득세".into())]);
        sheet.rows.get_mut(&3).unwrap().extend([(7, annual.into()), (8, "5".into())]);
        sheet
    };
    import(
        &mut db,
        &mut b,
        First,
        &[jan(100, "50"), mock(EXITS, 0, 0), mock(RETIREMENT, 0, 999)],
        &[2, 3, 4, 5, 6],
        &[1, 2, 3, 6],
    );
    close(&mut db, &mut b, First);
    let (_, before) = b.review("").unwrap();
    let original = b.ledger().clone();
    import(&mut db, &mut b, Second, &[mock(MONTHLY, 7, 450)], &[8, 9, 10, 11, 12], &[1, 2, 3, 4, 5, 6]);
    let (_, after) = b.review("").unwrap();
    assert_eq!(&before[0].1[6..13], &after[0].1[6..13]);
    assert_eq!(b.ledger().v[1], original.v[1]);
    assert_eq!(b.ledger().exits, original.exits);
    assert_eq!(b.ledger().employees[0].inferred_exit, original.employees[0].inferred_exit);
    assert!(!after.iter().flat_map(|(_, rows)| rows).flatten().any(|(_, red)| *red));
    db.change(&mut b, Change::Correct(First)).unwrap();
    import(&mut db, &mut b, First, &[jan(200, "100")], &[], &[]);
    assert_eq!(b.original().unwrap().extra("E1"), Some(50));
    assert_eq!(b.ledger().extra("E1"), Some(100));
    let (token, preview) = b.review("").unwrap();
    assert!(preview.iter().flat_map(|(_, rows)| rows).flatten().any(|(v, red)| *red && v == "100"));
    db.change(&mut b, Change::Confirm(&token)).unwrap();
    assert_eq!(b.original().unwrap().extra("E1"), Some(50));
}

fn annual_exit(paid: &str, left: Option<&str>) -> [Sheet; 2] {
    let mut list = mock(EXITS, 0, 0);
    if let Some(date) = left {
        list.rows.get_mut(&1).unwrap().push((4, "퇴사일".into()));
        list.rows.get_mut(&2).unwrap().push((4, date.into()));
    }
    let mut pay = mock(RETIREMENT, 0, 2_000_000);
    pay.rows.get_mut(&1).unwrap().push((6, "지급년월".into()));
    pay.rows.get_mut(&2).unwrap().push((6, paid.into()));
    [list, pay]
}

#[test]
fn partial_year_cutoff_is_not_an_exit_and_later_salary_can_resolve_it() {
    let (mut db, mut b) = setup(false);
    let mut files: Vec<_> = (1..=6).map(|m| mock(MONTHLY, m, 450_000)).collect();
    files.extend(annual_exit("2024-10", None));
    import(&mut db, &mut b, First, &files, &[], &[1, 2, 3, 6]);
    let mut b = db.load(company("A"), 2024, true, false).unwrap();
    let (review, cells) = b.review("").unwrap();
    assert_eq!(b.ledger().exits[0].month, None);
    let exits = &cells.iter().find(|(n, _)| n == "퇴직소득").unwrap().1;
    assert!(exits.iter().any(|r| r[0].0 == "?" && r[3].0 == "2,000,000"));
    assert!(db.change(&mut b, Change::Close(First, &review)).is_err());
    let rest: Vec<_> = (7..=10).map(|m| mock(MONTHLY, m, 450_000)).collect();
    import(&mut db, &mut b, Second, &rest, &[11, 12], &[1, 2, 3, 6]);
    assert_eq!(b.ledger().exits.len(), 1);
    assert_eq!(b.ledger().exits[0].month, Some(10));
    assert_eq!(b.ledger().exits[0].retirement, Some([2_000_000, 20, 2]));
    close(&mut db, &mut b, First);
}

#[test]
fn partial_year_later_hire_does_not_abort_receipt_or_disappear() {
    let (mut db, mut b) = setup(false);
    let mut other = mock(MONTHLY, 4, 1_240_000);
    other.rows.get_mut(&3).unwrap()[0].1 = "02".into();
    let [list, pay] = annual_exit("2024-10", None);
    import(&mut db, &mut b, First, &[other, list, pay], &[1, 2, 3, 5, 6], &[1, 2, 3, 6]);
    assert_eq!(b.ledger().v[4][3], Some(1_240_000));
    let (review, cells) = b.review("").unwrap();
    let exits = &cells.iter().find(|(n, _)| n == "퇴직소득").unwrap().1;
    assert!(exits.iter().any(|r| r[0].0 == "?" && r[3].0 == "2,000,000"));
    assert!(db.change(&mut b, Change::Close(First, &review)).is_err());
    let [list, pay] = annual_exit("2024-10", None);
    import(&mut db, &mut b, Second, &[mock(MONTHLY, 10, 450_000), list, pay], &[7, 8, 9, 11, 12], &[1, 2, 3, 6]);
    assert_eq!(b.ledger().exits.len(), 1);
    assert_eq!(b.ledger().exits[0].month, Some(10));
    close(&mut db, &mut b, First);
    close(&mut db, &mut b, Second);
}

#[test]
fn partial_year_explicit_exit_respects_close_and_never_uses_payment_as_exit() {
    for (left, paid, month) in [("2024-06-30", "2024-07", 6), ("2024-10-31", "2024-11", 10)] {
        let (mut db, mut b) = setup(false);
        let mut files: Vec<_> = (1..=6).map(|m| mock(MONTHLY, m, 450_000)).collect();
        files.extend(annual_exit(paid, Some(left)));
        import(&mut db, &mut b, First, &files, &[], &[1, 2, 3, 6]);
        assert_eq!(b.ledger().exits.iter().any(|x| x.month == Some(6)), month == 6);
        if month == 6 {
            assert_eq!(b.ledger().v[6][8], Some(2_700_000));
        }
        close(&mut db, &mut b, First);
        let before = b.ledger().v[6];
        let mut rest: Vec<_> = (7..=month).map(|m| mock(MONTHLY, m, 450_000)).collect();
        rest.extend(annual_exit(paid, Some(left)));
        import(&mut db, &mut b, Second, &rest, &(month + 1..=12).collect::<Vec<_>>(), &[1, 2, 3, 6]);
        assert_eq!(b.ledger().exits.len(), 1);
        assert_eq!(b.ledger().exits[0].month, Some(month));
        assert_eq!(b.ledger().v[6], before);
        close(&mut db, &mut b, Second);
    }
}

#[test]
fn open_earlier_exit_is_rechecked_on_salary_only_import() {
    let (mut db, mut b) = setup(false);
    let [list, pay] = annual_exit("2024-10", None);
    import(&mut db, &mut b, First, &[mock(MONTHLY, 4, 300_000), list, pay], &[1, 2, 3, 5, 6], &[1, 2, 3, 6]);
    assert_eq!(b.ledger().exits[0].month, Some(4));
    import(&mut db, &mut b, Second, &[mock(MONTHLY, 10, 400_000)], &[7, 8, 9, 11, 12], &[1, 2, 3, 6]);
    assert_eq!(b.ledger().exits[0].month, Some(10));
    assert_eq!(b.ledger().v[4][7], Some(0));
    assert_eq!(b.ledger().v[10][8], Some(700_000));
    assert_eq!(b.status()[5][4], Status::Empty);
    close(&mut db, &mut b, First);
}

#[test]
fn next_month_absence_resolves_true_june_exit_without_backdating_payment() {
    let (mut db, mut b) = setup(false);
    let [list, pay] = annual_exit("2024-07", None);
    import(&mut db, &mut b, First, &[mock(MONTHLY, 6, 700_000), list, pay], &[1, 2, 3, 4, 5], &[1, 2, 3, 6]);
    assert!(b.pending_exit_at(6));
    import(&mut db, &mut b, Second, &[], &[7], &[]);
    assert_eq!(b.ledger().exits[0].month, Some(6));
    assert_eq!(b.ledger().v[6][7], Some(1));
    assert_eq!(b.ledger().v[6][8], Some(700_000));
    assert_eq!(b.status()[5][6], Status::Data);
    close(&mut db, &mut b, First);
}

#[test]
fn uncertain_correction_cannot_be_confirmed_and_replacement_can_clear_it() {
    let (mut db, mut b) = setup(false);
    import(&mut db, &mut b, First, &[mock(MONTHLY, 6, 250_000)], &[1, 2, 3, 4, 5], &[1, 2, 3, 4, 5, 6]);
    close(&mut db, &mut b, First);
    db.change(&mut b, Change::Correct(First)).unwrap();
    import(&mut db, &mut b, First, &annual_exit("2024-09", None), &[], &[]);
    let v = b.review("").unwrap().0;
    assert!(db.change(&mut b, Change::Confirm(&v)).unwrap_err().contains("퇴사월"));
    assert_eq!(b.draft(), Some(First));
    let (mut list, mut pay) = (mock(EXITS, 0, 0), mock(RETIREMENT, 0, 0));
    list.rows.remove(&2);
    pay.rows.remove(&2);
    import(&mut db, &mut b, First, &[mock(MONTHLY, 6, 400_000), list, pay], &[], &[]);
    assert!(b.ledger().exits.is_empty());
    let v = b.review("").unwrap().0;
    db.change(&mut b, Change::Confirm(&v)).unwrap();
    assert_eq!(b.original().unwrap().v[6][3], Some(250_000));
}
#[test]
fn reopen_unlocks_one_period_and_the_next_close_takes_the_new_values() {
    let (mut db, mut b) = setup(false);
    import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 100)], &[2, 3, 4, 5, 6], &[1, 2, 3, 4, 5, 6]);
    assert!(db.change(&mut b, Change::Reopen(First)).is_err());
    close(&mut db, &mut b, First);
    db.change(&mut b, Change::Correct(First)).unwrap();
    assert!(db.change(&mut b, Change::Reopen(First)).is_err());
    db.change(&mut b, Change::Cancel).unwrap();

    db.change(&mut b, Change::Reopen(First)).unwrap();
    let mut b = db.load(company("A"), 2024, true, false).unwrap();
    assert!(!b.locked(First));
    assert_eq!(b.months(First).unwrap(), [1, 2, 3, 4, 5, 6]);
    import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 700)], &[], &[]);
    assert_eq!(b.original().unwrap().v[1][3], Some(700));
    close(&mut db, &mut b, First);
    assert_eq!(b.original().unwrap().v[1][3], Some(700));
    assert!(b.locked(First));
}
#[test]
fn reopening_one_half_keeps_the_other_half_frozen_with_deferred_pay() {
    let (mut db, mut b) = setup(true);
    let files: Vec<_> = (1..=11).map(|m| mock(MONTHLY, m, i64::from(m) * 100)).collect();
    import(&mut db, &mut b, All, &files, &[0], &[1, 2, 3, 4, 5, 6]);
    close(&mut db, &mut b, First);
    close(&mut db, &mut b, Second);
    let before = b.original().unwrap();
    db.change(&mut b, Change::Reopen(First)).unwrap();
    let after = b.original().unwrap();
    for m in 6..=11 {
        assert_eq!(after.v[m], before.v[m]);
    }
    assert_eq!(after.no_pay, before.no_pay);
    assert!(b.locked(Second) && !b.locked(First));
}
#[test]
fn only_rows_with_unfilled_open_months_offer_the_no_data_check() {
    let (mut db, mut b) = setup(false);
    assert!(b.unfilled(All, 1));
    import(&mut db, &mut b, All, &[], &[], &[1]);
    assert!(!b.unfilled(All, 1));
    assert!(b.unfilled(All, 2));
    import(&mut db, &mut b, First, &[], &[1, 2, 3, 4, 5, 6], &[2, 3, 4, 5, 6]);
    close(&mut db, &mut b, First);
    assert!(!b.unfilled(First, 2));
    assert!(b.unfilled(All, 2));
}
#[test]
fn books_list_by_company_then_year_and_delete_takes_one_book_with_its_history() {
    let dir = std::env::temp_dir().join(format!("taxass-books-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite3");
    let _ = std::fs::remove_file(&path);
    let mut db = Store::open(&path).unwrap();
    let other = Office { code: "9".into(), name: "가나상사".into() };
    db.load(company("A"), 2026, true, false).unwrap();
    let mut b = db.load(company("A"), 2024, true, false).unwrap();
    db.load(other, 2025, true, false).unwrap();
    import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 100)], &[2, 3, 4, 5, 6], &[1, 2, 3, 4, 5, 6]);
    close(&mut db, &mut b, First);

    let list = db.books().unwrap();
    let keys: Vec<_> = list.iter().map(|e| (e.office.code.as_str(), e.year)).collect();
    assert_eq!(keys, [("9", 2025), ("A", 2024), ("A", 2026)]);
    assert_eq!(list[1].closed, Some(vec![First]));
    assert_eq!(list[2].closed, Some(vec![]));
    assert!(!list[1].changed.is_empty());

    let raw = rusqlite::Connection::open(&path).unwrap();
    assert!(raw.execute("DELETE FROM history WHERE code='A' AND year=2024", []).is_err());
    db.delete("A", 2026).unwrap();
    assert!(db.delete("A", 2026).is_err());
    assert_eq!(db.years("A").unwrap(), [2024]);
    let left: i64 =
        raw.query_row("SELECT COUNT(*) FROM history WHERE code='A' AND year=2026", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
    db.delete("9", 2025).unwrap();
    assert_eq!(db.offices().unwrap(), [company("A")]);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.books().unwrap().len(), 1);
    drop((raw, db, reopened));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_book_and_a_wehago_company_are_linked_one_to_one_until_the_book_is_gone() {
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    db.load(company("A"), 2023, true, false).unwrap();
    let before = db.load(company("A"), 2024, true, false).unwrap();
    db.load(company("B"), 2024, true, false).unwrap();
    db.link("A", "1000001").unwrap();
    db.link("A", "1000001").unwrap();
    for (code, other) in [("A", "1000002"), ("B", "1000001"), ("없음", "1000003"), ("B", ""), ("B", "x")] {
        assert!(db.link(code, other).is_err(), "{code} {other}");
    }
    assert_eq!(db.linked().unwrap(), [("A".to_string(), "1000001".to_string())].into());
    assert!(db.load(company("A"), 2024, true, false).unwrap().version() == before.version(), "장부는 바뀌지 않는다");
    db.unlink("A").unwrap();
    assert!(db.linked().unwrap().is_empty());
    assert!(db.load(company("A"), 2024, true, false).unwrap().version() == before.version(), "끊어도 장부는 그대로다");
    db.link("A", "1000001").unwrap();
    db.delete("A", 2023).unwrap();
    assert_eq!(db.linked().unwrap().len(), 1);
    db.delete("A", 2024).unwrap();
    assert!(db.linked().unwrap().is_empty());
    db.link("B", "1000001").unwrap();
}

fn salary_month(m: u32, last: u32, last_tax: i64) -> Sheet {
    let mut people: Vec<(&str, &str, i64, i64)> = vec![("01", "가상갑", 1_000, 10)];
    if m <= last {
        people.push(("02", "가상을", 2_000, if m == last { last_tax } else { 20 }));
    }
    let mut rows = vec![
        vec!["사원코드".to_string(), "사원명".into(), "".into(), "".into(), "".into()],
        vec!["".into(), "".into(), "지급액계".into(), "소득세".into(), "지방소득세".into()],
    ];
    for &(code, name, pay, tax) in &people {
        rows.push(vec![code.into(), name.into(), pay.to_string(), tax.to_string(), (tax / 10).to_string()]);
    }
    let sum = |f: fn(&(&str, &str, i64, i64)) -> i64| people.iter().map(f).sum::<i64>().to_string();
    rows.push(vec!["합계".into(), "".into(), sum(|p| p.2), sum(|p| p.3), sum(|p| p.3 / 10)]);
    sheet(MONTHLY, m, rows)
}
fn exit_names(rows: &[[&str; 3]]) -> Sheet {
    let mut all = vec![vec!["Code".to_string(), "사원명".into(), "퇴사일".into()]];
    all.extend(rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()));
    sheet(EXITS, 12, all)
}
fn sheet(kind: &'static str, month: u32, rows: Vec<Vec<String>>) -> Sheet {
    Sheet {
        path: PathBuf::from(format!("가상상사-{kind}-{month}.xlsx")),
        kind,
        month,
        payroll_year: 2024,
        employer: "가상상사".into(),
        date1904: false,
        rows: rows
            .into_iter()
            .enumerate()
            .map(|(i, r)| (i as u32 + 1, r.into_iter().enumerate().map(|(c, v)| (c as u32 + 1, v)).collect()))
            .collect(),
    }
}
/// 1~12월 대장과(있으면) 명단을 넣는다. 일용·사업·기타·퇴직소득은 자료 없음으로 확인한다.
fn year_with(last: u32, last_tax: i64, list: Option<&[[&str; 3]]>) -> (Store, Book) {
    let (mut db, mut b) = setup(false);
    let mut files: Vec<Sheet> = (1..=12).map(|m| salary_month(m, last, last_tax)).collect();
    if let Some(rows) = list {
        files.push(exit_names(rows));
    }
    import(&mut db, &mut b, All, &files, &[], &[1, 2, 3, 5, 6]);
    (db, b)
}
fn notes(b: &Book) -> String {
    b.ledger().review_notes([22, 23]).join("\n")
}

#[test]
fn codes_differing_only_in_leading_zeros_are_reported_and_never_merged() {
    let run = |code: &str, name: &str, both: bool| {
        let (mut db, mut b) = setup(false);
        let mut feb = mock(MONTHLY, 2, 1000);
        let row = feb.rows.get_mut(&3).unwrap();
        (row[0].1, row[1].1) = (code.into(), name.into());
        if both {
            let mut first = mock(MONTHLY, 2, 1000).rows.remove(&3).unwrap();
            first[2].1 = "0".into();
            first[3].1 = "0".into();
            first[4].1 = "0".into();
            let total = feb.rows.remove(&4).unwrap();
            feb.rows.insert(4, first);
            feb.rows.insert(5, total);
        }
        import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 1000), feb], &[], &[]);
        (b.ledger().employees.len(), notes(&b).contains("앞의 0만 다름"))
    };
    assert_eq!(run("1", "가상직원", false), (2, true));
    assert_eq!(run("01", "가상직원", false), (1, false));
    assert_eq!(run("1", "다른직원", false), (2, false));
    assert_eq!(run("2", "가상직원", false), (2, false));
    assert_eq!(run("1", "가상직원", true), (2, false), "같은 달에 함께 있으면 다른 사람이다");
}

#[test]
fn a_payroll_with_only_zero_amounts_counts_as_no_pay() {
    let with = |total: &str, tax: &str| {
        let mut s = mock(MONTHLY, 6, 0);
        for row in [3, 4] {
            let cells = s.rows.get_mut(&row).unwrap();
            (cells[2].1, cells[3].1, cells[4].1) = (total.into(), tax.into(), "0".into());
        }
        s
    };
    assert!(with("0", "0").zero_pay());
    for (total, tax) in [("0", "-10"), ("", "0"), ("0", ""), ("0", "모름"), ("모름", "0"), ("10", "0")] {
        assert!(!with(total, tax).zero_pay(), "{total:?} {tax:?}");
    }
    // 합계 줄의 0은 빈칸으로 오기도 하고, 해당 없는 수당은 비어 있을 수 있다.
    let mut blank = with("0", "0");
    let cells = blank.rows.get_mut(&4).unwrap();
    (cells[3].1, cells[4].1) = ("".into(), "".into());
    blank.rows.get_mut(&2).unwrap().push((7, "식대".into()));
    assert!(blank.zero_pay());
    blank.rows.get_mut(&3).unwrap().push((7, "모름".into()));
    assert!(!blank.zero_pay(), "나머지 칸도 못 읽은 값은 0이 아니다");

    let (mut db, mut b) = setup(false);
    import(&mut db, &mut b, First, &[mock(MONTHLY, 5, 1000), mock(MONTHLY, 6, 1000)], &[], &[]);
    let put = |db: &mut Store, b: &mut Book, s: Sheet| {
        db.change(b, Change::Import(First, Batch { files: &[s], mapped: true, ..Default::default() }))
    };
    // 필요한 제목이 빠지면 막고 있던 급여를 그대로 둔다. 제목 없는 열의 금액을 0원으로 지나치지 않는다.
    let before = (b.version(), b.ledger().v[6]);
    for (row, name) in [(1, "사원명"), (2, "소득세"), (2, "지방소득세")] {
        for hidden in ["0", "500"] {
            let mut s = with("0", "0");
            let at = s.header(row, name);
            s.rows.get_mut(&row).unwrap().retain(|(c, _)| *c != at);
            if row == 2 {
                s.rows.get_mut(&3).unwrap().iter_mut().find(|(c, _)| *c == at).unwrap().1 = hidden.into();
            }
            let why = put(&mut db, &mut b, s).unwrap_err();
            assert!(why.contains(name), "{why}");
            assert!((b.version(), b.ledger().v[6]) == before && b.status()[0][6] == Status::Data);
        }
    }
    // 사원 줄이 잘못된 0원 대장도 있던 급여를 지우지 않는다.
    let broken = |edit: &dyn Fn(&mut Sheet)| {
        let mut s = with("0", "0");
        edit(&mut s);
        s
    };
    let person = with("0", "0").rows[&3].clone();
    let sum = with("0", "0").rows[&4].clone();
    for s in [
        broken(&|s| s.rows.get_mut(&3).unwrap()[0].1.clear()),
        broken(&|s| s.rows.get_mut(&3).unwrap()[1].1.clear()),
        broken(&|s| drop(s.rows.insert(5, person.clone()))),
        broken(&|s| drop(s.rows.insert(5, sum.clone()))),
        broken(&|s| drop(s.rows.remove(&4))),
    ] {
        assert!(!s.zero_pay());
        put(&mut db, &mut b, s).unwrap_err();
        assert!((b.version(), b.ledger().v[6]) == before && b.status()[0][6] == Status::Data);
    }
    put(&mut db, &mut b, with("0", "0")).unwrap();
    assert_eq!((b.status()[0][5], b.status()[0][6]), (Status::Data, Status::Empty));
    assert_eq!((b.ledger().v[6][2], b.ledger().v[6][3]), (Some(0), Some(0)));
}

// [EXT-D03]
#[test]
fn a_zero_payroll_never_replaces_the_prior_december_or_a_closed_month() {
    let zero = |year: i32, m: u32| {
        let mut s = mock(MONTHLY, m, 0);
        s.payroll_year = year;
        for row in [3, 4] {
            let cells = s.rows.get_mut(&row).unwrap();
            (cells[3].1, cells[4].1) = ("0".into(), "0".into());
        }
        s
    };
    let put = |db: &mut Store, b: &mut Book, files: &[Sheet]| {
        db.change(b, Change::Import(All, Batch { files, mapped: true, ..Default::default() }))
    };
    let (mut db, mut b) = setup(true);
    put(&mut db, &mut b, &[zero(2023, 12), mock(MONTHLY, 1, 1000)]).unwrap();
    assert_eq!((b.status()[0][0], b.status()[0][1]), (Status::Missing, Status::Data), "함께 넣은 달은 그대로 넣는다");
    assert!(b.missing(All).unwrap().contains(&0) && !b.ledger().has_prior_december());

    let mut prior = mock(MONTHLY, 12, 1000);
    prior.payroll_year = 2023;
    put(&mut db, &mut b, &[prior]).unwrap();
    let kept = b.ledger().v[0];
    assert!(b.status()[0][0] == Status::Data && kept.contains(&Some(1000)), "{kept:?}");
    put(&mut db, &mut b, &[zero(2023, 12)]).unwrap();
    assert!(b.status()[0][0] == Status::Data && b.ledger().v[0] == kept, "있던 전년도 12월을 지우지 않는다");

    // 익월지급 상반기는 전년도 12월부터 5월까지다.
    let half: Vec<Sheet> = (2..=5).map(|m| mock(MONTHLY, m, 1000)).collect();
    import(&mut db, &mut b, First, &half, &[], &[1, 2, 3, 4, 5, 6]);
    close(&mut db, &mut b, First);
    let closed = (b.version(), b.ledger().v);
    for s in [zero(2023, 12), zero(2024, 3)] {
        assert!(put(&mut db, &mut b, &[s]).unwrap_err().contains("마감"));
        assert!((b.version(), b.ledger().v) == closed && b.status()[0][3] == Status::Data);
    }
}

#[test]
fn with_an_exit_list_an_unlisted_leaver_is_unpaid_leave_not_an_exit() {
    // 02는 6월(환급 -40) 이후 대장에서 빠졌지만 명단에는 01만 있다(12월 퇴사).
    let (_db, b) = year_with(6, -40, Some(&[["01", "가상갑", ""]]));
    let v = &b.ledger().v[6];
    assert_eq!((v[7], v[8], v[9], v[10]), (Some(0), Some(0), Some(0), Some(0)), "6월 G~J");
    assert_eq!((v[5], v[6]), (Some(10 - 40), Some(1 - 4)), "6월 세액은 E·F");
    let n = notes(&b);
    assert!(n.contains("02 가상을 · 6월 이후 대장에서 빠졌지만 중도퇴사자 목록에 없음"), "{n}");
    assert!(!n.contains("6월 퇴사로 집계"), "{n}");

    // 명단이 없으면 지금처럼 6월 퇴사로 추정한다.
    let (_db, b) = year_with(6, -40, None);
    let v = &b.ledger().v[6];
    assert_eq!((v[7], v[8], v[9], v[10]), (Some(1), Some(12_000), Some(-40), Some(-4)));
    assert_eq!((v[5], v[6]), (Some(10), Some(1)));
}

#[test]
fn a_blank_code_total_line_in_the_exit_list_is_not_a_leaver() {
    let (mut db, mut b) = year_with(6, -40, Some(&[["02", "가상을", ""], ["", "합계 1명", ""]]));
    assert_eq!(b.ledger().exits.len(), 1);
    assert_eq!(b.ledger().exits[0].month, Some(6));
    close(&mut db, &mut b, First);
    close(&mut db, &mut b, Second);
}

#[test]
fn a_listed_month_that_differs_from_the_last_salary_month_blocks_closing_and_names_both() {
    // 명단은 5월 퇴사, 대장 마지막 등재는 6월
    let (mut db, mut b) = year_with(6, -40, Some(&[["02", "가상을", "2024-05"]]));
    assert_eq!(b.ledger().exits[0].month, None);
    let n = notes(&b);
    assert!(n.contains("명단의 퇴사월(5월)과 급여대장 마지막 등재월(6월)이 다릅니다"), "{n}");
    let v = b.review("").unwrap().0;
    let e = db.change(&mut b, Change::Close(First, &v)).unwrap_err();
    assert!(e.contains("5월") && e.contains("6월") && e.contains("가상을"), "{e}");
}

#[test]
fn a_listed_december_leaver_without_refund_is_an_exit() {
    // 01은 12월까지 등재, 12월 소득세 10(환급 아님)
    let (_db, b) = year_with(6, 20, Some(&[["01", "가상갑", ""], ["02", "가상을", ""]]));
    let v = &b.ledger().v[12];
    assert_eq!((v[7], v[8], v[9], v[10]), (Some(1), Some(12_000), Some(10), Some(1)), "12월 G~J");
    assert_eq!((v[5], v[6]), (Some(0), Some(0)), "12월 E·F");
}

#[test]
fn a_listed_leaver_with_extra_tax_moves_it_to_exit_columns() {
    let (_db, b) = year_with(6, 30, Some(&[["02", "가상을", ""]]));
    let v = &b.ledger().v[6];
    assert_eq!((v[7], v[8], v[9], v[10]), (Some(1), Some(12_000), Some(30), Some(3)), "6월 G~J");
    assert_eq!((v[5], v[6]), (Some(10), Some(1)), "E·F에는 01만");
    assert_eq!(b.ledger().net[6], [Some(40), Some(4)], "E·F + I·J = 대장 세목 합계");
}

#[test]
fn a_listed_leaver_with_zero_tax_counts_with_zero_exit_tax() {
    let (_db, b) = year_with(6, 0, Some(&[["02", "가상을", ""]]));
    let v = &b.ledger().v[6];
    assert_eq!((v[7], v[8], v[9], v[10]), (Some(1), Some(12_000), Some(0), Some(0)));
    assert_eq!((v[5], v[6]), (Some(10), Some(1)));
}

fn first_half_with_list() -> (Store, Book) {
    // 01은 명단에 있고, 02는 명단에 없이 1~6월 계속 등재. 7월 이후 대장은 아직 넣지 않았다.
    let (mut db, mut b) = setup(false);
    let mut files: Vec<Sheet> = (1..=6).map(|m| salary_month(m, 12, 20)).collect();
    files.push(exit_names(&[["01", "가상갑", ""]]));
    import(&mut db, &mut b, All, &files, &[], &[1, 2, 3, 5, 6]);
    (db, b)
}

#[test]
fn a_month_not_yet_imported_does_not_make_anyone_an_unpaid_leaver() {
    let (_db, b) = first_half_with_list();
    let n = notes(&b);
    assert!(!n.contains("대장에서 빠졌지만"), "{n}");
}

#[test]
fn the_next_salary_month_without_the_person_makes_the_unpaid_leave_note() {
    let (mut db, mut b) = first_half_with_list();
    import(&mut db, &mut b, All, &[salary_month(7, 6, 20)], &[], &[]);
    let n = notes(&b);
    assert!(n.contains("02 가상을 · 6월 이후 대장에서 빠졌지만 중도퇴사자 목록에 없음"), "{n}");
}

#[test]
fn the_next_month_confirmed_without_pay_makes_the_unpaid_leave_note() {
    let (mut db, mut b) = first_half_with_list();
    import(&mut db, &mut b, All, &[], &[7], &[]);
    let n = notes(&b);
    assert!(n.contains("02 가상을 · 6월 이후 대장에서 빠졌지만 중도퇴사자 목록에 없음"), "{n}");
}

#[test]
fn an_unlisted_december_refund_stays_in_monthly_tax() {
    // 02는 12월까지 등재하고 12월 환급 -40. 명단에는 01만 있다.
    let (_db, b) = year_with(12, -40, Some(&[["01", "가상갑", ""]]));
    let v = &b.ledger().v[12];
    assert_eq!((v[7], v[8], v[9], v[10]), (Some(1), Some(12_000), Some(10), Some(1)), "12월 G~J는 01만");
    assert_eq!((v[5], v[6]), (Some(-40), Some(-4)), "02의 환급은 E·F");
    assert_eq!(b.ledger().net[12], [Some(-30), Some(-3)]);
    let n = notes(&b);
    assert!(n.contains("02 가상을 · 12월 환급이 있지만 중도퇴사자 목록에 없음 → 퇴사로 보지 않음"), "{n}");
}

#[test]
fn a_list_imported_later_recomputes_exits_and_keeps_the_ledger_total() {
    // 명단 없이 넣으면 02의 6월 추가 납부 30은 추정 퇴사라도 E·F에 남는다.
    let (mut db, mut b) = year_with(6, 30, None);
    let v = &b.ledger().v[6];
    assert_eq!((v[7], v[9], v[10]), (Some(1), Some(0), Some(0)));
    assert_eq!((v[5], v[6]), (Some(40), Some(4)));
    import(&mut db, &mut b, All, &[exit_names(&[["02", "가상을", ""]])], &[], &[]);
    let l = b.ledger();
    assert_eq!(l.exits.len(), 1);
    assert_eq!(l.exits[0].month, Some(6));
    for m in 1..=12 {
        let v = &l.v[m];
        for t in 0..2 {
            assert_eq!(
                Some(v[5 + t].unwrap_or(0) + v[9 + t].unwrap_or(0)),
                l.net[m][t],
                "{m}월 E·F + I·J = 대장 세목 합계"
            );
        }
    }
    let v = &l.v[6];
    assert_eq!((v[7], v[8], v[9], v[10]), (Some(1), Some(12_000), Some(30), Some(3)));
    assert_eq!((v[5], v[6]), (Some(10), Some(1)));
}

/// 위하고 '연말정산현황 > 중도퇴직자 연말정산현황' 엑셀 모양: 머리글 세 줄, 한 사람이 세 줄(사원코드/사원명/정산년월),
/// 사원코드가 빈 묶음은 정산월별 합계, 맨 아래는 '총 계' 묶음.
fn settlement_status(people: &[(&str, &str, &str)]) -> Sheet {
    let mut rows: Vec<Vec<String>> = vec![
        vec!["No".into(), "사원코드".into(), "급여총액(현)".into()],
        vec!["".into(), "사원명".into(), "상여+인정상여".into()],
        vec!["".into(), "정산년월".into(), "주식매수".into()],
    ];
    let mut no = 0;
    for &(code, name, month) in people {
        for (c, n) in [(code, name), ("", "합계")] {
            no += 1;
            rows.push(vec![no.to_string(), c.into(), "1000".into()]);
            rows.push(vec!["".into(), n.into(), "0".into()]);
            rows.push(vec!["".into(), month.into(), "0".into()]);
        }
    }
    rows.push(vec!["".into(), "총  계".into(), "2000".into()]);
    rows.push(vec!["".into(), "".into(), "0".into()]);
    rows.push(vec!["".into(), format!("{}명", people.len()), "0".into()]);
    sheet(EXITS, 12, rows)
}

#[test]
fn the_settlement_status_file_names_the_leavers_and_their_months() {
    let (mut db, mut b) = setup(false);
    let mut files: Vec<Sheet> = (1..=12).map(|m| salary_month(m, 6, 30)).collect();
    files.push(settlement_status(&[("02", "가상을", "2024-06")]));
    import(&mut db, &mut b, All, &files, &[], &[1, 2, 3, 5, 6]);
    let l = b.ledger();
    assert_eq!(l.exits.len(), 1, "합계·총계 묶음은 퇴사자가 아니다");
    assert_eq!((l.exits[0].code.as_str(), l.exits[0].month, l.exits[0].reported_month), ("02", Some(6), Some(6)));
    let v = &l.v[6];
    assert_eq!((v[7], v[8], v[9], v[10]), (Some(1), Some(12_000), Some(30), Some(3)));
    close(&mut db, &mut b, First);
}

// 위하고가 붙인 이름으로는 계속근무자와 중도퇴사자를 가릴 수 없어 급여대장과 비교한다. [PAY-D37]
#[test]
fn an_unnamed_settlement_status_is_sorted_by_who_is_still_paid() {
    // 01은 12월까지, 02는 2월까지 급여대장에 있다.
    let year: Vec<Sheet> = (1..=12).map(|m| salary_month(m, 2, 30)).collect();
    let unnamed = |people: &[(&str, &str, &str)]| {
        let mut s = settlement_status(people);
        (s.path, s.payroll_year, s.employer) = (PathBuf::from("연말정산현황_20260101.xlsx"), 0, String::new());
        s
    };
    let sort = |files: &[Sheet], people: &[(&str, &str, &str)]| {
        let (mut db, mut b) = setup(false);
        import(&mut db, &mut b, All, files, &[], &[]);
        let mut sheets = vec![unnamed(people)];
        b.sort_settlement(&mut sheets).map(|_| (sheets[0].kind, sheets[0].payroll_year))
    };
    let (stay, left) = (("1", "가상갑", "2024-02"), ("02", "가상을", "2024-02"));
    let gone = ("77", "가상병", "2024-02");
    assert_eq!(sort(&year, &[stay]).unwrap(), (payroll::SETTLEMENT, 2023));
    assert_eq!(sort(&year, &[left]).unwrap(), (EXITS, 0));
    assert_eq!(sort(&year, &[left, gone]).unwrap_err().matches("가릴 수 없습니다").count(), 1);
    // 3월 이후에 정산한 사람이 있으면 전년도 연말정산이 아니다.
    assert_eq!(sort(&year, &[("01", "가상갑", "2024-03")]).unwrap(), (EXITS, 0));
    // 정산하고 바로 그만둔 사람의 급여총액이 올해 받은 급여(4,000원)보다 많으면 전년도 1년치다. 앞 달 대장이 빠지면 금액을 믿지 않는다.
    let sort_paid = |files: &[Sheet], gross: &str| {
        let (_, b) = setup(false);
        let mut s = unnamed(&[stay, left]);
        s.rows.get_mut(&10).unwrap().iter_mut().find(|(c, _)| *c == 3).unwrap().1 = gross.into();
        let mut all = files.to_vec();
        all.push(s);
        b.sort_settlement(&mut all).map(|_| all.pop().unwrap().kind)
    };
    assert_eq!(sort_paid(&year, "4001").unwrap(), payroll::SETTLEMENT);
    assert!(sort_paid(&year, "4000").is_err() && sort_paid(&year[1..], "4001").is_err());
    // 섞여 있거나, 코드만 같은 다른 사람이거나, 2월 뒤 급여대장이 없으면 넣지 않고 이름을 알린다.
    for (files, people) in [
        (&year[..], vec![stay, left]),
        (&year[..], vec![("01", "다른사람", "2024-02")]),
        (&year[..2], vec![stay]),
        (&[][..], vec![stay]),
    ] {
        let e = sort(files, &people).unwrap_err();
        assert!(e.contains("-연말정산-2023.xlsx") && e.contains("-중도퇴사자-2024.xlsx"), "{e}");
    }
    // 앞의 0만 다른 코드의 동명이인(01은 12월까지, 1은 2월까지)은 코드가 똑같은 쪽을 본다.
    let twins: Vec<Sheet> = (1..=12)
        .map(|m| {
            let mut s = salary_month(m, 2, 30);
            for (c, v) in s.rows.values_mut().flatten() {
                match (*c, v.as_str()) {
                    (1, "02") => *v = "1".into(),
                    (2, "가상을") => *v = "가상갑".into(),
                    _ => {}
                }
            }
            s
        })
        .collect();
    assert_eq!(sort(&twins, &[("1", "가상갑", "2024-02")]).unwrap(), (EXITS, 0));
    assert_eq!(sort(&twins, &[("01", "가상갑", "2024-02")]).unwrap(), (payroll::SETTLEMENT, 2023));
    assert!(sort(&twins, &[("001", "가상갑", "2024-02")]).is_err(), "둘 가운데 누구인지 모른다");
    // 수정한 급여대장을 함께 넣으면 바뀔 달의 옛 대장은 보지 않는다. 옛 대장에는 02가 12월까지, 새 대장에는 2월까지 있다.
    let (mut db, mut b) = setup(false);
    let old: Vec<Sheet> = (1..=12).map(|m| salary_month(m, 12, 30)).collect();
    import(&mut db, &mut b, All, &old, &[], &[]);
    let mut fixed = year.clone();
    fixed.push(unnamed(&[left]));
    assert!(!b.sort_settlement(&mut fixed).unwrap());
    assert_eq!(fixed[12].kind, EXITS);
    let mut alone = vec![unnamed(&[left])];
    assert!(b.sort_settlement(&mut alone).unwrap(), "급여대장을 바꾸지 않으면 장부의 대장을 본다");
    // 이름으로 아는 파일은 그대로 두고, 함께 넣는 급여대장도 본다.
    let (_, b) = setup(false);
    let mut together = year.clone();
    together.push(unnamed(&[stay]));
    together.push(settlement_status(&[stay]));
    assert!(b.sort_settlement(&mut together).unwrap());
    assert_eq!((together[12].kind, together[13].kind), (payroll::SETTLEMENT, EXITS));
}

#[test]
fn with_deferred_pay_the_settlement_month_is_one_month_after_the_exit() {
    let (mut db, mut b) = setup(true);
    let mut files: Vec<Sheet> = (1..=12).map(|m| salary_month(m, 6, 30)).collect();
    // 02는 6월 귀속 퇴사라 7월에 정산했고, 99는 정산년월 1월(전년도 12월 귀속 퇴사)이라 이 해 명단이 아니다.
    files.push(settlement_status(&[("99", "가상전년", "2024-01"), ("02", "가상을", "2024-07")]));
    import(&mut db, &mut b, All, &files, &[], &[1, 2, 3, 5, 6]);
    let l = b.ledger();
    assert_eq!(l.exits.len(), 1);
    assert_eq!((l.exits[0].code.as_str(), l.exits[0].month), ("02", Some(6)));
}

// [PAY-D27]
#[test]
fn monthly_filing_with_next_month_pay_moves_only_the_leavers() {
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    let mut files: Vec<Sheet> = (1..=12).map(|m| salary_month(m, 6, 30)).collect();
    files.push(settlement_status(&[("99", "가상전년", "2024-01"), ("02", "가상을", "2024-07")]));
    let mut b = db.load(company("A"), 2024, false, true).unwrap();
    assert!(!b.ledger().deferred && b.ledger().pays_next_month());
    assert_eq!(b.fetch_months(All).unwrap(), (1..=12).collect::<Vec<_>>(), "전년도 12월은 필요 없다");
    import(&mut db, &mut b, All, &files, &[], &[1, 2, 3, 5, 6]);
    assert_eq!(b.ledger().exits.len(), 1);
    assert_eq!(b.ledger().exits[0].month, Some(6));
    let mut b = db.load(company("A"), 2024, false, false).unwrap();
    assert!(b.ledger().monthly_deferred, "저장된 방식 그대로 연다");
    assert!(db.saved("A", 2024).unwrap().unwrap().deferred);
    for m in 1..=12 {
        close(&mut db, &mut b, Period::Month(m));
    }

    let mut same = db.load(company("B"), 2024, false, false).unwrap();
    import(&mut db, &mut same, All, &files, &[], &[1, 2, 3, 5, 6]);
    for m in 1..=12 {
        assert_eq!(same.ledger().v[m][3..=4], b.ledger().v[m][3..=4], "{m}월 급여는 귀속월 그대로");
    }
    assert!(same.ledger().exits.iter().any(|e| e.code == "02" && e.month != Some(6)));
}

// [PAY-D32]
#[test]
fn a_leaver_settled_in_the_month_of_leaving_is_not_moved_when_payroll_lists_that_month() {
    for semiannual in [true, false] {
        for (settled, month) in [("2024-06", Some(6)), ("2024-07", Some(6)), ("2024-08", None), ("2024-05", None)] {
            let mut db = Store::open(Path::new(":memory:")).unwrap();
            let mut b = db.load(company("A"), 2024, semiannual, true).unwrap();
            let mut files: Vec<Sheet> = (1..=12).map(|m| salary_month(m, 6, 30)).collect();
            files.push(settlement_status(&[("02", "가상을", settled)]));
            import(&mut db, &mut b, All, &files, if semiannual { &[0] } else { &[] }, &[1, 2, 3, 5, 6]);
            let l = b.ledger();
            assert_eq!((l.exits.len(), l.exits[0].month), (1, month), "{semiannual} {settled}");
            assert_eq!(notes(&b).contains("퇴사월 미확정"), month.is_none(), "{settled}: {}", notes(&b));
            if month.is_some() {
                let v = &l.v[6];
                assert_eq!((v[7], v[8], v[9], v[10]), (Some(1), Some(12_000), Some(30), Some(3)), "{settled}");
            }
        }
    }
}

#[test]
fn with_deferred_pay_a_december_leaver_settled_next_january_is_a_december_exit() {
    let (mut db, mut b) = setup(true);
    let mut files: Vec<Sheet> = (1..=12).map(|m| salary_month(m, 12, 30)).collect();
    files.push(settlement_status(&[("02", "가상을", "2025-01")]));
    import(&mut db, &mut b, All, &files, &[], &[1, 2, 3, 5, 6]);
    let l = b.ledger();
    assert_eq!(l.exits.len(), 1);
    assert_eq!((l.exits[0].code.as_str(), l.exits[0].month), ("02", Some(12)));
    let v = &l.v[12];
    assert_eq!((v[7], v[9], v[10]), (Some(1), Some(30), Some(3)));
    let guide = payroll::guide_lines(l);
    let basis = guide.iter().find(|(k, _)| k == "중도퇴사 기준").map(|(_, v)| v.as_str()).unwrap_or("");
    assert!(basis.contains("익월지급이라 한 달 앞 귀속월로 봄"), "{guide:?}");
    assert!(!guide.iter().any(|(k, _)| k == "중도퇴사 추정"), "{guide:?}");
}

#[test]
fn an_unlisted_leaver_with_a_refund_is_flagged_for_both() {
    let (_db, b) = year_with(6, -40, Some(&[["01", "가상갑", ""]]));
    let n = notes(&b);
    assert!(n.contains("02 가상을 · 6월 이후 대장에서 빠졌지만 중도퇴사자 목록에 없음"), "{n}");
    assert!(n.contains("6월 환급이 있지만 중도퇴사자 목록에 없음"), "{n}");
    assert!(n.contains("중도퇴사 정산을 하지 않은 퇴사자인지 확인하세요"), "{n}");
}

#[test]
fn audit_rollover_preserves_december_listed_leaver_through_next_close() {
    let (mut db, mut prior) = setup(true);
    let mut files: Vec<_> = (1..=12).map(|m| salary_month(m, 12, 30)).collect();
    files.push(exit_names(&[["02", "가상을", "2024-12-31"]]));
    import(&mut db, &mut prior, All, &files, &[0], &[1, 2, 3, 5, 6]);
    let mut next = db.load(company("A"), 2025, true, true).unwrap();
    import(&mut db, &mut next, First, &[], &[1, 2, 3, 4, 5], &[1, 2, 3, 4, 5, 6]);
    close(&mut db, &mut next, First);
    let (l, o) = next.output_pair("").unwrap();
    // 일반 소득세·지방세, 퇴사 인원·연간 지급액·소득세·지방세. 양쪽이 모두 0인 이월을 통과시키지 않는다.
    let expected = [10, 1, 1, 24_000, 30, 3].map(Some);
    assert_eq!(prior.ledger().v[12][5..=10], expected, "전년 12월 원장");
    assert_eq!(l.v[0][5..=10], expected, "다음 해 상반기 마감 후 전년 12월");
    let preview = payroll::output::preview(&payroll::output::review_bytes(&l, &o).unwrap()).unwrap();
    let carry_cells: Vec<_> = preview[0].1[3][4..10].iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(carry_cells, ["10", "1", "1", "24,000", "30", "3"], "검토 엑셀 E4:J4");
}

#[test]
fn audit_recreated_book_does_not_accept_previous_review() {
    let (mut db, mut old) = setup(false);
    import(&mut db, &mut old, First, &[mock(MONTHLY, 1, 100)], &[2, 3, 4, 5, 6], &[1, 2, 3, 4, 5, 6]);
    let review = old.review("").unwrap().0;
    db.delete("A", 2024).unwrap();
    let mut new = db.load(company("A"), 2024, true, false).unwrap();
    import(&mut db, &mut new, First, &[mock(MONTHLY, 1, 900)], &[2, 3, 4, 5, 6], &[1, 2, 3, 4, 5, 6]);
    assert!(db.change(&mut new, Change::Close(First, &review)).is_err());
    assert!(db.change(&mut old, Change::Import(First, Batch::default())).is_err());
    close(&mut db, &mut new, First);
}

#[test]
fn audit_missing_previous_book_requires_verification_before_using_carry() {
    let (mut db, mut prior) = setup(true);
    import(&mut db, &mut prior, All, &[mock(MONTHLY, 12, 500)], &[], &[]);
    let mut next = db.load(company("A"), 2025, true, true).unwrap();
    assert_eq!(next.ledger().v[0][3], Some(500));
    db.delete("A", 2024).unwrap();
    next = db.load(company("A"), 2025, true, true).unwrap();
    assert_eq!(next.status()[0][0], Status::Missing);
    import(&mut db, &mut next, First, &[mock(MONTHLY, 12, 900)], &[], &[]);
    assert_eq!(next.ledger().v[0][3], Some(900));
}

#[test]
fn an_empty_last_december_is_asked_again_instead_of_inherited_as_no_pay() {
    let (mut db, mut prior) = setup(true);
    import(&mut db, &mut prior, All, &[mock(MONTHLY, 11, 500)], &[12], &[]);
    let next = |db: &mut Store| db.load(company("A"), 2025, true, true).unwrap();
    let mut b = next(&mut db);
    assert_eq!((prior.status()[0][12], b.status()[0][0]), (Status::Empty, Status::Missing));
    assert_eq!(b.fetch_months(First).unwrap()[0], 0);
    assert!(b.missing(First).unwrap().contains(&0));

    import(&mut db, &mut b, First, &[], &[0], &[]);
    assert_eq!(next(&mut db).status()[0][0], Status::Empty, "사람이 확인한 없음은 다시 열어도 남는다");

    import(&mut db, &mut prior, All, &[mock(MONTHLY, 12, 700)], &[], &[]);
    let b = next(&mut db);
    assert_eq!((b.status()[0][0], b.ledger().v[0][3]), (Status::Data, Some(700)));
    assert!(!b.fetch_months(First).unwrap().contains(&0));

    import(&mut db, &mut prior, All, &[], &[12], &[]);
    let b = next(&mut db);
    assert_eq!((b.status()[0][0], b.ledger().v[0][3]), (Status::Missing, None), "이미 이어받은 것도 되돌린다");
}

#[test]
fn audit_retirement_with_name_and_money_without_code_is_not_an_empty_period() {
    let (mut db, mut book) = setup(false);
    let mut retirement = mock(RETIREMENT, 0, 5_000_000);
    retirement.rows.get_mut(&2).unwrap().retain(|(column, _)| *column != 1);
    let files = [mock(MONTHLY, 1, 100), mock(EXITS, 0, 0), retirement];
    let err = db
        .change(
            &mut book,
            Change::Import(
                First,
                Batch {
                    files: &files,
                    empty_pay: &[2, 3, 4, 5, 6],
                    empty_types: &[1, 2, 3, 6],
                    mapped: true,
                    ..Default::default()
                },
            ),
        )
        .expect_err("식별 불가 개인행");
    assert!(err.contains("코드") && err.contains('2'), "{err}");
    assert_eq!(book.status()[5][1], Status::Missing);
}

#[test]
fn audit_mismatched_annual_settlement_total_rejects_source() {
    let (mut db, mut b) = setup(false);
    for (income, local, fail) in [("100", "10", false), ("900", "10", true), ("100", "90", true)] {
        let mut sheet = mock(MONTHLY, 1, 500);
        sheet.rows.get_mut(&2).unwrap().extend([(7, "연말정산소득세".into()), (8, "연말정산지방소득세".into())]);
        sheet.rows.get_mut(&3).unwrap().extend([(7, "100".into()), (8, "10".into())]);
        sheet.rows.get_mut(&4).unwrap().extend([(7, income.into()), (8, local.into())]);
        let res = db.change(&mut b, Change::Import(First, Batch { files: &[sheet], ..Default::default() }));
        assert_eq!(res.is_err(), fail);
    }
}

#[test]
fn linked_partial_year_knows_the_exit_tax_but_not_the_annual_wages() {
    let (mut db, mut prior) = setup(true);
    import(
        &mut db,
        &mut prior,
        All,
        &[salary_month(12, 12, 30), exit_names(&[["02", "가상을", "2024-12-31"]])],
        &[],
        &[],
    );
    let next = db.load(company("A"), 2025, true, true).unwrap();
    let row = next.ledger().v[0];
    assert_eq!((row[5], row[7], row[8], row[9]), (Some(10), Some(1), None, Some(30)));
}

#[test]
fn removing_source_book_does_not_change_closed_carry() {
    let (mut db, mut prior) = setup(true);
    import(&mut db, &mut prior, All, &[mock(MONTHLY, 12, 500)], &[], &[]);
    let mut next = db.load(company("A"), 2025, true, true).unwrap();
    import(&mut db, &mut next, First, &[], &[1, 2, 3, 4, 5], &[1, 2, 3, 4, 5, 6]);
    close(&mut db, &mut next, First);
    db.delete("A", 2024).unwrap();
    let next = db.load(company("A"), 2025, true, true).unwrap();
    assert!(next.locked(First));
    assert_eq!(next.original().unwrap().v[0][3], Some(500));
}

/// (지급월, 이름, 지급액) 줄로 된 일용직 자료
fn daily_sheet(year: i32, lines: &[(u32, &str, i64)]) -> Sheet {
    let head = ["No", "17.성명", "19.주민등록번호", "20.지급월", "24.총지급액(과세소득)", "25.비과세소득", "", ""];
    let sub = ["", "", "", "", "", "", "26.소득세", "27.지방소득세"];
    let text = |r: [&str; 8]| r.map(String::from).to_vec();
    let mut rows = vec![text(head), text(sub)];
    for (i, (m, name, amount)) in lines.iter().enumerate() {
        rows.push(vec![
            (i + 1).to_string(),
            name.to_string(),
            "800101-*******".into(),
            format!("{m:02}"),
            amount.to_string(),
            "0".into(),
            "10".into(),
            "1".into(),
        ]);
    }
    let mut s = sheet(DAILY, 0, rows);
    s.payroll_year = year;
    s.path = PathBuf::from(format!("가상상사-일용직-{year}.xlsx"));
    s
}
fn following(db: &mut Store, year: i32) -> Book {
    db.load(company("A"), year, true, true).unwrap()
}
fn halves(b: &Book) -> (Vec<Option<i64>>, Vec<(String, String)>) {
    ((0..=12).map(|m| b.ledger().v[m][14]).collect(), payroll::output::guide_lines(b.ledger()))
}

// [PAY-D19]
#[test]
fn daily_pay_can_follow_the_salary_months_with_last_december_in_the_first_half() {
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    let mut b = following(&mut db, 2024);
    assert!(b.fetch_prior_daily(First) && b.fetch_prior_daily(All) && !b.fetch_prior_daily(Second));
    let year: Vec<_> = (1..=12).map(|m| (m, "일용갑", i64::from(m) * 100)).collect();
    // 전년도 자료는 한 해 전체여도 12월분만 쓴다.
    let last = [(11, "일용을", 7), (12, "일용을", 5000), (12, "일용갑", 40)];
    import(&mut db, &mut b, All, &[daily_sheet(2024, &year), daily_sheet(2023, &last)], &[], &[]);
    let (pay, guide) = halves(&b);
    assert_eq!(pay[..2], [Some(5040), Some(100)]);
    assert_eq!((pay[12], b.ledger().v[0][13], b.ledger().day_records), (Some(1200), Some(2), 12));
    assert_eq!(b.status()[1], [Status::Data; 13]);
    assert!(guide.iter().any(|(k, v)| k == "일용직 신고" && v.contains("계(1~5월)") && v.contains("계(6~11월)")));
    assert!(b.ledger().notes.iter().any(|n| n.starts_with("일용직 전년도 12월: ")), "{:?}", b.ledger().notes);

    // 상반기만 다시 받으면 1~5월만 바뀌고, 전년도 12월과 그 안내는 남는다.
    let twice: Vec<_> = (1..=12).map(|m| (m, "일용갑", 9)).collect();
    import(&mut db, &mut b, First, &[daily_sheet(2024, &twice)], &[], &[]);
    let (pay, _) = halves(&b);
    assert_eq!((pay[0], pay[5], pay[6], pay[11]), (Some(5040), Some(9), Some(600), Some(1100)));
    assert!(b.ledger().notes.iter().any(|n| n.starts_with("일용직 전년도 12월: ")));

    // 결과 엑셀: 상반기 계 12행은 1~5월, 하반기 계 19행은 6~11월, 12월은 20행, 전년도 12월은 4행.
    let sheets = payroll::output::preview(&payroll::output::review_bytes(b.ledger(), b.ledger()).unwrap()).unwrap();
    let text = format!("{sheets:?}");
    for total in [5040, 45, 5100, 1200] {
        assert!(text.contains(&payroll::num(total)), "{total}: {text}");
    }
    assert!(
        db.change(&mut b, Change::Import(Second, Batch { empty_prior_daily: true, ..Default::default() })).is_err()
    );
}

#[test]
fn the_first_half_waits_for_last_december_daily_pay_and_the_next_year_inherits_it() {
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    let mut b = following(&mut db, 2024);
    let year: Vec<_> = (1..=12).map(|m| (m, "일용갑", 100)).collect();
    import(&mut db, &mut b, All, &[daily_sheet(2024, &year)], &(0..=12).collect::<Vec<_>>(), &[2, 3, 4, 5, 6]);
    assert!(b.prior_daily_missing(First) && !b.prior_daily_missing(Second));
    let v = b.review("").unwrap().0;
    let e = db.change(&mut b, Change::Close(First, &v)).unwrap_err();
    assert!(e.contains("전년도 12월 일용직"), "{e}");
    close(&mut db, &mut b, Second);
    db.change(&mut b, Change::Import(First, Batch { empty_prior_daily: true, ..Default::default() })).unwrap();
    assert_eq!((b.status()[1][0], b.ledger().v[0][14], b.ledger().v[3][14]), (Status::Empty, Some(0), Some(100)));
    close(&mut db, &mut b, First);
    assert_eq!(b.original().unwrap().v[0], b.ledger().v[0]);

    let mut next = following(&mut db, 2025);
    assert_eq!((next.status()[1][0], next.ledger().v[0][14]), (Status::Data, Some(100)));
    assert!(!next.fetch_prior_daily(All) && !next.prior_daily_missing(All));
    let again = daily_sheet(2024, &year);
    assert!(db.change(&mut next, Change::Import(All, Batch { files: &[again], ..Default::default() })).is_err());
    db.delete("A", 2024).unwrap();
    let next = following(&mut db, 2025);
    assert_eq!((next.status()[1][0], next.ledger().v[0][14]), (Status::Missing, None));
    assert!(next.fetch_prior_daily(All));
}

#[test]
fn books_that_grouped_daily_pay_by_payment_month_join_the_salary_months_when_opened() {
    let dir = std::env::temp_dir().join(format!("taxass-daily-basis-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("book.sqlite3");
    let mut db = Store::open(&path).unwrap();
    // 기준을 통일하기 전에 저장한 장부로 되돌린다.
    let make_old = || {
        let c = rusqlite::Connection::open(&path).unwrap();
        let text: String =
            c.query_row("SELECT state FROM book WHERE code='A' AND year=2024", [], |r| r.get(0)).unwrap();
        let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
        old["current"]["ledger"].as_object_mut().unwrap().remove("daily_follows");
        c.execute("UPDATE book SET state=?1 WHERE code='A' AND year=2024", [old.to_string()]).unwrap();
    };
    let sums = |b: &Book| {
        let sheets = payroll::output::preview(&payroll::output::review_bytes(b.ledger(), b.ledger()).unwrap()).unwrap();
        let text = format!("{sheets:?}");
        [21_000, 57_000, 15_000, 51_000].map(|n| text.contains(&payroll::num(n)))
    };
    let mut b = following(&mut db, 2024);
    let year: Vec<_> = (1..=12).map(|m| (m, "일용갑", i64::from(m) * 1000)).collect();
    import(&mut db, &mut b, All, &[daily_sheet(2024, &year)], &(0..=12).collect::<Vec<_>>(), &[2, 3, 4, 5, 6]);
    assert_eq!(sums(&b), [false, false, true, true], "1~5월, 6~11월");
    make_old();

    let mut b = following(&mut db, 2024);
    assert!(b.ledger().daily_follows && b.fetch_prior_daily(All) && b.prior_daily_missing(First));
    assert_eq!(sums(&b), [false, false, true, true]);

    // 지급월대로 이미 마감한 장부는 신고한 묶음 그대로 두고, 마감을 풀면 바꾼다.
    db.change(&mut b, Change::Import(First, Batch { empty_prior_daily: true, ..Default::default() })).unwrap();
    close(&mut db, &mut b, First);
    make_old();
    let mut b = following(&mut db, 2024);
    assert!(!b.ledger().daily_follows);
    assert_eq!(sums(&b), [true, true, false, false]);
    db.change(&mut b, Change::Reopen(First)).unwrap();
    assert!(b.ledger().daily_follows && b.prior_daily_missing(First));
    db.change(&mut b, Change::Import(First, Batch { empty_prior_daily: true, ..Default::default() })).unwrap();

    let same = db.load(company("B"), 2024, true, false).unwrap();
    assert!(!same.ledger().daily_follows, "당월지급이면 뜻이 없다");
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn overwriting_a_book_keeps_its_code_and_history_and_reconnects_the_next_year() {
    let path = std::env::temp_dir().join(format!("taxass-overwrite-{}.sqlite3", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut db = Store::open(&path).unwrap();
    let mut b = db.load(company("A"), 2024, true, true).unwrap();
    import(&mut db, &mut b, All, &[mock(MONTHLY, 12, 500)], &[], &[]);
    assert_eq!(db.load(company("A"), 2025, true, true).unwrap().status()[0][0], Status::Data, "12월을 이어받음");

    let kept = db.peek("A", 2024).unwrap();
    let (mut new, old) = db.blank_over("A", 2024, true, false).unwrap();
    assert_eq!(new.fetch_months(All).unwrap(), (1..=12).collect::<Vec<_>>());
    assert_eq!(db.peek("A", 2024).unwrap(), kept, "받기 전에는 저장하지 않는다");
    assert!(db.change(&mut new, Change::Import(All, Batch::default())).is_err(), "덮어쓰기로만 저장된다");
    let files = [mock(MONTHLY, 1, 700)];
    let batch = || Change::Import(All, Batch { files: &files, mapped: true, ..Default::default() });

    // 그사이 다른 창이 바꾸면 덮어쓰지 않는다.
    import(&mut db, &mut b, All, &[], &[1], &[]);
    let kept = db.peek("A", 2024).unwrap();
    assert!(db.overwrite(&mut new, &old, batch()).is_err());
    assert_eq!(db.peek("A", 2024).unwrap(), kept);

    let (mut new, old) = db.blank_over("A", 2024, true, false).unwrap();
    db.overwrite(&mut new, &old, batch()).unwrap();
    let mut now = db.load(company("A"), 2024, true, true).unwrap();
    assert!(!now.ledger().deferred);
    assert_eq!((now.status()[0][1], now.status()[0][12]), (Status::Data, Status::Missing));
    assert_eq!(db.offices().unwrap().len(), 1);
    assert_eq!(
        db.load(company("A"), 2025, true, true).unwrap().status()[0][0],
        Status::Missing,
        "바뀐 12월은 다시 받는다"
    );
    import(&mut db, &mut now, All, &[], &[2], &[]);
    let sql = rusqlite::Connection::open(&path).unwrap();
    let count = |event: &str| -> i64 {
        sql.query_row("SELECT COUNT(*) FROM history WHERE year=2024 AND event=?", [event], |r| r.get(0)).unwrap()
    };
    assert_eq!((count("new"), count("overwrite")), (1, 1), "예전 이력도 남는다");
    drop((db, sql));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_book_whose_december_was_filed_next_year_is_not_overwritten() {
    let (mut db, mut b) = setup(true);
    let months: Vec<u32> = (0..=12).collect();
    import(&mut db, &mut b, All, &[], &months, &[1, 2, 3, 4, 5, 6]);
    let mut next = db.load(company("A"), 2025, true, true).unwrap();
    import(&mut db, &mut next, All, &[], &months, &[1, 2, 3, 4, 5, 6]);
    assert!(!db.saved("A", 2024).unwrap().unwrap().guarded);
    close(&mut db, &mut next, First);
    assert!(db.saved("A", 2024).unwrap().unwrap().guarded);
    assert!(db.blank_over("A", 2024, true, false).is_err());
    assert!(db.saved("A", 2023).unwrap().is_none());
}

/// (귀속년월, 지급일) 줄마다 1000원씩인 사업·기타소득 자료
fn income_sheet(kind: &'static str, lines: &[(&str, &str)]) -> Sheet {
    let head = if kind == OTHER {
        ["소득자명", "주민(사업자)등록번호", "", "귀속년월", "지급년월일", "지급금액", "소득/법인세", "지방소득세"]
    } else {
        ["소득자명", "주민(외국인)등록번호", "", "귀속년월", "지급년월일", "지급액", "소득세", "지방소득세"]
    };
    let mut rows = vec![head.map(String::from).to_vec()];
    rows.extend(
        lines.iter().map(|(a, p)| ["가상을", "800101-*******", "", a, p, "1000", "30", "3"].map(String::from).to_vec()),
    );
    sheet(kind, 0, rows)
}

#[test]
fn income_paid_in_a_later_month_is_accepted_after_a_close_unless_it_changes_the_closed_half() {
    let months = |m: &[u8]| m.iter().map(|&m| Period::Month(m)).collect::<Vec<_>>();
    let (jan, feb) = (("2024-01", "2024-01-25"), ("2024-02", "2024-02-25"));
    let (june, oct) = (("2024-06", "2024-06-25"), ("2024-10", "2024-11-10"));
    let (june_later, june_too) = (("2024-06", "2024-07-10"), ("2024-06", "2024-06-30"));
    let dec = ("2024-12", "2025-01-10");
    // (반기 여부, 마감, 마감 전 자료, 마감 뒤 자료, 받아들이는지)
    let cases = [
        (false, months(&[1, 2]), vec![jan, feb], vec![jan, feb, ("2024-03", "2024-04-10")], true),
        (false, months(&[1, 2]), vec![("2024-01", "2024-02-10")], vec![("2024-01", "2024-02-10"), june], true),
        (true, vec![First], vec![jan, feb], vec![jan, feb, oct], true),
        (true, vec![First], vec![jan, june], vec![jan, june, oct], true),
        (true, vec![First], vec![jan], vec![jan, june_later], true),
        // 마감한 상반기 계의 6월분이 빠지거나 새로 드는 자료
        (true, vec![First], vec![jan, june], vec![jan, june, june_later], false),
        (true, vec![First], vec![jan], vec![jan, june_too, june_later], false),
        (true, vec![First], vec![("2024-01", "2024-02-10")], vec![("2024-01", "2024-02-10"), june], false),
        // 마감한 하반기 계의 12월분
        (true, vec![Second], vec![jan, ("2024-12", "2024-12-20")], vec![jan, dec], false),
    ];
    for (kind, k) in [(BUSINESS, 2), (OTHER, 3)] {
        for (i, (semiannual, closed, before, after, accepted)) in cases.iter().enumerate() {
            let column = 13 + 4 * (k - 1) + 1;
            let types: Vec<usize> = (1..=6).filter(|&t| t != k).collect();
            let run = |shut: &[Period]| {
                let mut db = Store::open(Path::new(":memory:")).unwrap();
                let mut b = db.load(company("A"), 2024, *semiannual, false).unwrap();
                let every: Vec<u32> = (1..=12).collect();
                import(&mut db, &mut b, All, &[income_sheet(kind, before)], &every, &types);
                for &p in shut {
                    close(&mut db, &mut b, p);
                }
                let files = [income_sheet(kind, after)];
                let result = db.change(&mut b, Change::Import(All, Batch { files: &files, ..Default::default() }));
                (result, b)
            };
            let (result, b) = run(closed);
            if *accepted {
                result.unwrap();
                let (_, open) = run(&[]);
                let values = |b: &Book| (0..=12).map(|m| b.ledger().v[m][column].unwrap_or(0)).collect::<Vec<_>>();
                assert_eq!(values(&b), values(&open), "{kind} {i}: 마감하지 않고 받은 것과 같다");
                assert_eq!(values(&b).iter().sum::<i64>(), 1000 * after.len() as i64, "{kind} {i}");
                assert_eq!(b.original().unwrap().v, b.ledger().v, "{kind} {i}: 신고분은 그대로다");
            } else {
                assert!(result.unwrap_err().contains("지급 반기 경계"), "{kind} {i}");
            }
        }
    }
}
