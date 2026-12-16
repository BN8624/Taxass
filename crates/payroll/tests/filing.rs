use payroll::filing::{
    Batch, Book, Change, Office,
    Period::{self, *},
    Status, Store,
};
use payroll::{EXITS, Ledger, MONTHLY, RETIREMENT, Sheet};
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
    db.change(b, Change::Import(p, Batch { files, empty_pay: empty, empty_types: types, mapped: true })).unwrap();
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
        &[1, 2, 3],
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
    import(&mut db, &mut b, Second, &[mock(MONTHLY, 7, 900)], &[8, 9, 10, 11, 12], &[1, 2, 3, 4, 5]);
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
    import(&mut db, &mut b, All, &[mock(MONTHLY, 12, 12345)], &[], &[]);
    let other = db.load(company("B"), 2025, true, true).unwrap();
    assert!(!other.ledger().has_prior_december());
    let next = db.load(company("A"), 2025, true, true).unwrap();
    let mut again = db.load(company("A"), 2025, true, true).unwrap();
    assert_eq!(next.version(), again.version());
    assert_eq!(again.ledger().v[0][3], Some(12345));
    assert_eq!(again.ledger().annual(3), 0);
    import(&mut db, &mut again, First, &[], &[1, 2, 3, 4, 5], &[1, 2, 3, 4, 5]);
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
    let expected = Ledger::build(&files).unwrap();
    import(&mut db, &mut b, All, &files, &[], &[4, 5]);
    assert_eq!(b.ledger().v, expected.v);
    assert_eq!(b.ledger().net, expected.net);
    assert_eq!(b.ledger().employees, expected.employees);
    close(&mut db, &mut b, First);
    import(&mut db, &mut b, All, &[], &[], &[1, 2, 3]);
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
    import(&mut db, &mut b, Month(4), &[], &[4], &[1, 2, 3, 4, 5]);
    close(&mut db, &mut b, Month(4));
    assert!(!b.ledger().deferred);
    assert_eq!(b.months(First).unwrap(), [1, 2, 3, 5, 6]);
    db.change(&mut b, Change::Correct(Month(4))).unwrap();
    assert_eq!(b.months(Month(4)).unwrap(), [4]);
    assert!(b.months(All).is_err());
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
        import(&mut db, &mut b, First, &[mock(MONTHLY, 1, 500)], &[2, 3, 4, 5, 6], &[1, 2, 3, 4, 5]);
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
        assert!(cells.iter().flatten().any(|(n, red)| *red && n == "500"));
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
    import(&mut db, &mut b, All, &[], &(0..=11).collect::<Vec<_>>(), &[1, 2, 3, 4, 5]);
    close(&mut db, &mut b, First);
    close(&mut db, &mut b, Second);
    assert_eq!(b.months(All).unwrap(), [12]);
    for k in 1..=3 {
        assert!(db.change(&mut b, Change::Import(All, Batch { empty_types: &[k], ..Default::default() })).is_err());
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
        &[1, 2, 3],
    );
    close(&mut db, &mut b, First);
    let (_, before) = b.review("").unwrap();
    let original = b.ledger().clone();
    import(&mut db, &mut b, Second, &[mock(MONTHLY, 7, 450)], &[8, 9, 10, 11, 12], &[1, 2, 3, 4, 5]);
    let (_, after) = b.review("").unwrap();
    assert_eq!(&before[6..13], &after[6..13]);
    assert_eq!(b.ledger().v[1], original.v[1]);
    assert_eq!(b.ledger().exits, original.exits);
    assert_eq!(b.ledger().employees[0].inferred_exit, original.employees[0].inferred_exit);
    assert!(!after.iter().flatten().any(|(_, red)| *red));
    db.change(&mut b, Change::Correct(First)).unwrap();
    import(&mut db, &mut b, First, &[jan(200, "100")], &[], &[]);
    assert_eq!(b.original().unwrap().extra("E1"), Some(50));
    assert_eq!(b.ledger().extra("E1"), Some(100));
    let (token, preview) = b.review("").unwrap();
    assert!(preview.iter().flatten().any(|(v, red)| *red && v == "100"));
    db.change(&mut b, Change::Confirm(&token)).unwrap();
    assert_eq!(b.original().unwrap().extra("E1"), Some(50));
}
