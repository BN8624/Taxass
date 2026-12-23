use payroll::compare::{Comparison, Filed, FiledRow, compare};
use payroll::filing::{Batch, Book, Change, Office, Period, Store};
use payroll::{DAILY, MONTHLY, SETTLEMENT, Sheet};
use std::path::{Path, PathBuf};

fn sheet(kind: &'static str, year: i32, month: u32, rows: Vec<Vec<String>>) -> Sheet {
    Sheet {
        path: PathBuf::from(format!("가상상사-{kind}-{year}-{month}.xlsx")),
        kind,
        month,
        payroll_year: year,
        employer: "가상상사".into(),
        date1904: false,
        rows: (1..)
            .zip(rows)
            .map(|(i, r)| (i, (1..).zip(r).filter(|(_, v): &(u32, String)| !v.is_empty()).collect()))
            .collect(),
    }
}
fn text(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter().map(|r| r.iter().map(|v| v.to_string()).collect()).collect()
}
/// 한 사람, 지급액 1000(자가운전 100 포함), 소득세 10. 2월에 연말정산 -70.
fn salary(year: i32, m: u32) -> Sheet {
    let end = if m == 2 { "-70" } else { "0" };
    let line = |code, name| -> Vec<&str> { vec![code, name, "1000", "10", "1", "100", end, "0"] };
    sheet(
        MONTHLY,
        year,
        m,
        text(&[
            &["사원코드", "사원명"],
            &["", "", "지급액계", "소득세", "지방소득세", "자가운전", "연말정산소득세", "연말정산지방소득세"],
            &line("01", "가상갑"),
            &line("합계", ""),
        ]),
    )
}
fn daily(year: i32) -> Sheet {
    let mut rows = text(&[
        &["성명", "주민등록번호", "지급월", "총지급액(과세소득)", "비과세소득"],
        &["", "", "", "", "", "소득세", "지방소득세"],
    ]);
    for m in 1..=12 {
        rows.push(
            text(&[&["일용갑", "800101-*******", &m.to_string(), &(m * 100).to_string(), "0", "2", "0"]]).remove(0),
        );
    }
    sheet(DAILY, year, 0, rows)
}
/// 연말정산현황. 계속근무자 두 사람(총급여 5000·7000, 차감소득세 -100·30)과 사원코드가 빈 소계
fn year_end(total: &str) -> Sheet {
    let person = |no: &str, code: &str, pay: &str, tax: &str| {
        text(&[&[no, code, pay, "0", tax], &["", "가상", "", "", "-5"], &["", "2025-02", "", "0", ""]])
    };
    let mut rows = text(&[
        &["No", "사원코드", "총급여", "제출비과세(현)", "차감소득세"],
        &["", "사원명", "근로소득공제", "미제출비과세(현)", "차감지방소득세"],
        &["", "정산년월", "근로소득금액", "제출비과세(종전+납세)", "차감농특세"],
    ]);
    rows.extend(person("1", "01", "5000", "-100"));
    rows.extend(person("2", "", "5000", "-100"));
    rows.extend(person("3", "02", "7000", "30"));
    rows.extend(text(&[&[" ", "총  계", total, "0", "-70"], &["", "", "", "", "-10"], &["", "2명", "", "0", ""]]));
    sheet(SETTLEMENT, 2024, 0, rows)
}

fn open(semiannual: bool, deferred: bool, follows: bool) -> (Store, Book) {
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    let b = db
        .load_with(Office { code: "A".into(), name: "가상상사".into() }, 2025, semiannual, deferred, follows)
        .unwrap();
    (db, b)
}
fn put(db: &mut Store, b: &mut Book, files: &[Sheet]) -> Result<(), String> {
    db.change(b, Change::Import(Period::All, Batch { files, empty_types: &[2, 3, 4, 5, 6], ..Default::default() }))
}
fn filled(semiannual: bool, deferred: bool, follows: bool) -> (Store, Book) {
    let (mut db, mut b) = open(semiannual, deferred, follows);
    let mut files: Vec<_> = (1..=12).map(|m| salary(2025, m)).collect();
    files.extend([daily(2025), year_end("12000")]);
    if deferred {
        files.push(salary(2024, 12));
    }
    if follows {
        files.push(daily(2024));
    }
    put(&mut db, &mut b, &files).unwrap();
    (db, b)
}
fn filed(semiannual: bool, earned: u32, paid: u32, rows: &[(&str, i64, i64, i64)]) -> Filed {
    Filed {
        semiannual,
        earned: (2025, earned),
        paid: (2025, paid),
        rows: rows.iter().map(|&(c, a, b, d)| FiledRow { code: c.into(), values: [Ok(a), Ok(b), Ok(d)] }).collect(),
    }
}
fn differing(c: &Comparison) -> Vec<(&str, Option<i64>, Option<i64>)> {
    c.lines.iter().filter(|l| !l.matches()).map(|l| (l.code, l.difference(1), l.difference(2))).collect()
}

#[test]
fn the_year_end_report_is_kept_once_and_fills_the_result_cell() {
    let (mut db, mut b) = filled(true, true, false);
    let s = b.ledger().settlement.unwrap();
    assert_eq!((s.people, s.pay, s.tax, s.local), (2, 12_000, -70, -10), "소계 줄은 세지 않는다");
    assert_eq!(b.output_pair("").unwrap().0.extra("D1"), Some(12_000));
    assert!(put(&mut db, &mut b, &[year_end("11999")]).unwrap_err().contains("총계가 다릅니다"));
    let mut wrong = year_end("12000");
    wrong.payroll_year = 2025;
    assert!(put(&mut db, &mut b, &[wrong]).unwrap_err().contains("전년도 자료가 아닙니다"));

    let review = b.review("").unwrap().0;
    db.change(&mut b, Change::Close(Period::First, &review)).unwrap();
    assert!(!b.fetch_settlement(Period::All));
    let again =
        db.change(&mut b, Change::Import(Period::Second, Batch { files: &[year_end("12000")], ..Default::default() }));
    assert!(again.unwrap_err().contains("마감"));
    assert_eq!(b.output_pair("").unwrap().1.extra("D1"), Some(12_000));
}

#[test]
fn a_deferred_half_matches_the_return_and_people_never_count_as_a_difference() {
    let (_db, b) = filled(true, true, true);
    // 전년도 12월 + 1~5월: 급여 900×6, 일용 1200+100+…+500
    let rows = [
        ("A01", 1, 5400, 60),
        ("A03", 99, 2700, 12),
        ("A04", 7, 12_000, -70),
        ("A10", 107, 20_100, 2),
        ("A99", 107, 20_100, 2),
    ];
    let c = compare(&b, &filed(true, 1, 6, &rows)).unwrap();
    assert_eq!(c.period, Period::First);
    assert_eq!(c.lines.iter().map(|l| l.code).collect::<Vec<_>>(), ["A01", "A03", "A04", "A10", "A99"]);
    assert_eq!((differing(&c), c.notes.as_slice()), (vec![], &[][..]));

    let second = [("A01", 1, 5400, 60), ("A03", 1, 5100, 12), ("A10", 2, 10_500, 72), ("A99", 2, 10_500, 71)];
    let c = compare(&b, &filed(true, 7, 12, &second)).unwrap();
    assert_eq!(differing(&c), [("A99", Some(0), Some(1))]);
}

#[test]
fn the_other_daily_basis_is_named_only_when_it_matches_exactly() {
    let (_db, b) = filled(true, true, true);
    let c = compare(&b, &filed(true, 1, 6, &[("A03", 6, 2100, 12)])).unwrap();
    assert!(c.notes.iter().any(|n| n.contains("지급월대로")), "{:?}", c.notes);
    let c = compare(&b, &filed(true, 1, 6, &[("A03", 6, 2101, 12)])).unwrap();
    assert!(!c.notes.iter().any(|n| n.contains("지급월대로")));
    let (_db, b) = filled(true, true, false);
    let c = compare(&b, &filed(true, 7, 12, &[("A03", 6, 5100, 12)])).unwrap();
    assert!(c.notes.iter().any(|n| n.contains("급여 귀속월에 맞춤")));
    // 전년도 12월 일용직을 모르면 짐작하지 않는다.
    let c = compare(&b, &filed(true, 1, 6, &[("A03", 6, 1500, 10)])).unwrap();
    assert!(!c.notes.iter().any(|n| n.contains("급여 귀속월에 맞춤")));
}

#[test]
fn unknown_values_are_never_shown_as_equal() {
    let (mut db, mut b) = open(true, false, false);
    put(&mut db, &mut b, &[salary(2025, 1)]).unwrap();
    let mut f = filed(
        true,
        1,
        6,
        &[("A01", 1, 900, 10), ("A04", 2, 12_000, -70), ("A10", 3, 12_900, -60), ("A99", 3, 12_900, -60)],
    );
    let c = compare(&b, &f).unwrap();
    assert_eq!(differing(&c), [("A04", None, None), ("A10", None, None), ("A99", None, None)]);
    assert!(c.notes.iter().any(|n| n.contains("전년도 연말정산현황이 없습니다")), "{:?}", c.notes);
    assert!(c.notes.iter().any(|n| n.contains("들어오지 않은 자료") && n.contains("월별 급여대장")));
    f.rows[0].values[1] = Err("읽지 못함".into());
    assert_eq!(differing(&compare(&b, &f).unwrap())[0].0, "A01");
}

#[test]
fn another_cycle_or_year_is_not_compared() {
    let (_db, b) = filled(true, false, false);
    assert!(compare(&b, &filed(false, 3, 4, &[])).unwrap_err().contains("매월"));
    let mut f = filed(true, 1, 6, &[]);
    f.paid.0 = 2024;
    assert!(compare(&b, &f).unwrap_err().contains("2024년"));
}

#[test]
fn monthly_returns_use_the_month_they_name_and_take_the_settlement_where_it_was_filed() {
    let (_db, b) = filled(false, false, false);
    let feb = [
        ("A01", 1, 900, 10),
        ("A03", 1, 200, 2),
        ("A04", 2, 12_000, -70),
        ("A10", 4, 13_100, -58),
        ("A99", 4, 13_100, -58),
    ];
    let c = compare(&b, &filed(false, 2, 3, &feb)).unwrap();
    assert_eq!((c.period, differing(&c)), (Period::Month(2), vec![]));
    let mar = [("A01", 1, 900, 10), ("A03", 1, 300, 2), ("A10", 2, 1200, 12), ("A99", 2, 1200, 12)];
    assert!(differing(&compare(&b, &filed(false, 3, 3, &mar)).unwrap()).is_empty());
}
