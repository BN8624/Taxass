use payroll::compare::{Comparison, Filed, FiledRow, compare};
use payroll::filing::{Batch, Book, Change, Office, Period, Store};
use payroll::{BUSINESS, DAILY, EXITS, MONTHLY, RETIREMENT, SETTLEMENT, Sheet};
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
fn year_end(total: &str) -> Sheet {
    year_end_untaxed(total, ["0"; 2], ["0"; 2])
}
/// 연말정산현황. 계속근무자 두 사람(총급여 5000·7000, 차감소득세 -100·30)과 사원코드가 빈 소계. 제출비과세는 02의 현·종전과 총계
fn year_end_untaxed(total: &str, second: [&str; 2], sum: [&str; 2]) -> Sheet {
    let person = |no: &str, code: &str, pay: &str, tax: &str| {
        let [now, before] = if code == "02" { second } else { ["0"; 2] };
        text(&[&[no, code, pay, now, tax], &["", "가상", "", "", "-5"], &["", "2025-02", "", before, ""]])
    };
    let mut rows = text(&[
        &["No", "사원코드", "총급여", "제출비과세(현)", "차감소득세"],
        &["", "사원명", "근로소득공제", "미제출비과세(현)", "차감지방소득세"],
        &["", "정산년월", "근로소득금액", "제출비과세(종전+납세)", "차감농특세"],
    ]);
    rows.extend(person("1", "01", "5000", "-100"));
    rows.extend(person("2", "", "5000", "-100"));
    rows.extend(person("3", "02", "7000", "30"));
    rows.extend(text(&[
        &[" ", "총  계", total, sum[0], "-70"],
        &["", "", "", "", "-10"],
        &["", "2명", "", sum[1], ""],
    ]));
    sheet(SETTLEMENT, 2024, 0, rows)
}

#[test]
fn a_year_end_report_settled_in_another_year_is_refused() {
    for (month, ok) in [
        ("2024-06", true),
        ("2025-01", true),
        ("2025-02", true),
        ("2025-03", false),
        ("2022-02", false),
        ("2026-02", false),
        ("", false),
    ] {
        let (mut db, mut b) = open(false, false);
        let mut s = year_end("12000");
        // 02의 정산년월
        s.rows.get_mut(&12).unwrap().iter_mut().find(|(c, _)| *c == 2).unwrap().1 = month.into();
        let done = put(&mut db, &mut b, &[s]);
        assert_eq!((done.is_ok(), b.ledger().settlement.is_some()), (ok, ok), "{month}: {done:?}");
        assert!(ok || done.unwrap_err().contains("정산년월"), "{month}");
    }
}

fn open(semiannual: bool, deferred: bool) -> (Store, Book) {
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    let b = db.load(Office { code: "A".into(), name: "가상상사".into() }, 2025, semiannual, deferred).unwrap();
    (db, b)
}
fn put(db: &mut Store, b: &mut Book, files: &[Sheet]) -> Result<(), String> {
    db.change(b, Change::Import(Period::All, Batch { files, empty_types: &[2, 3, 4, 5, 6], ..Default::default() }))
}
fn filled(semiannual: bool, deferred: bool) -> (Store, Book) {
    let (mut db, mut b) = open(semiannual, deferred);
    let mut files: Vec<_> = (1..=12).map(|m| salary(2025, m)).collect();
    files.extend([daily(2025), year_end("12000")]);
    if deferred {
        files.push(salary(2024, 12));
    }
    if deferred {
        files.push(daily(2024));
    }
    put(&mut db, &mut b, &files).unwrap();
    (db, b)
}
fn filed(semiannual: bool, earned: u32, paid: u32, rows: &[(&str, i64, i64, i64)]) -> Filed {
    Filed {
        amended: false,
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
    let (mut db, mut b) = filled(true, true);
    let s = b.ledger().settlement.clone().unwrap();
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
    let (_db, b) = filled(true, true);
    // 전년도 12월 + 1~5월: 급여 900×6, 일용 1200+100+…+500
    let rows = [
        ("A01", 1, 5400, 60),
        ("A03", 99, 2700, 12),
        ("A04", 7, 12_000, -70),
        ("A10", 107, 20_100, 2),
        ("A99", 107, 20_100, 2),
    ];
    let c = compare(&b, &filed(true, 1, 6, &rows), None).unwrap();
    assert_eq!(c.period, Period::First);
    assert_eq!(c.lines.iter().map(|l| l.code).collect::<Vec<_>>(), ["A01", "A03", "A04", "A10", "A99"]);
    assert_eq!((differing(&c), c.notes.as_slice()), (vec![], &[][..]));

    let second = [("A01", 1, 5400, 60), ("A03", 1, 5100, 12), ("A10", 2, 10_500, 72), ("A99", 2, 10_500, 71)];
    let c = compare(&b, &filed(true, 7, 12, &second), None).unwrap();
    assert_eq!(differing(&c), [("A99", Some(0), Some(1))]);
}

#[test]
fn a_return_that_counts_daily_pay_by_payment_month_is_named_only_when_it_matches_exactly() {
    let (_db, b) = filled(true, true);
    for (from, to, pay, tax, told) in [(1, 6, 2100, 12, true), (1, 6, 2101, 12, false), (7, 12, 5700, 12, true)] {
        let c = compare(&b, &filed(true, from, to, &[("A03", 6, pay, tax)]), None).unwrap();
        assert_eq!(c.notes.iter().any(|n| n.contains("지급월로 신고")), told, "{pay} {:?}", c.notes);
    }
}

#[test]
fn unknown_values_are_never_shown_as_equal() {
    let (mut db, mut b) = open(true, false);
    put(&mut db, &mut b, &[salary(2025, 1)]).unwrap();
    let mut f = filed(
        true,
        1,
        6,
        &[("A01", 1, 900, 10), ("A04", 2, 12_000, -70), ("A10", 3, 12_900, -60), ("A99", 3, 12_900, -60)],
    );
    let c = compare(&b, &f, None).unwrap();
    assert_eq!(differing(&c), [("A04", None, None), ("A10", None, None), ("A99", None, None)]);
    assert!(c.notes.iter().any(|n| n.contains("전년도 연말정산현황이 없습니다")), "{:?}", c.notes);
    assert!(c.notes.iter().any(|n| n.contains("들어오지 않은 자료") && n.contains("월별 급여대장")));
    assert!(c.missing.contains(&"월별 급여대장"));
    f.rows[0].values[1] = Err("읽지 못함".into());
    assert_eq!(differing(&compare(&b, &f, None).unwrap())[0].0, "A01");
}

#[test]
fn another_cycle_or_year_is_not_compared() {
    let (_db, b) = filled(true, false);
    assert!(compare(&b, &filed(false, 3, 4, &[]), None).unwrap_err().contains("매월"));
    let mut f = filed(true, 1, 6, &[]);
    f.paid.0 = 2024;
    assert!(compare(&b, &f, None).unwrap_err().contains("2024년"));
}

#[test]
fn monthly_returns_use_the_month_they_name_and_take_the_settlement_where_it_was_filed() {
    let (_db, b) = filled(false, false);
    let feb = [
        ("A01", 1, 900, 10),
        ("A03", 1, 200, 2),
        ("A04", 2, 12_000, -70),
        ("A10", 4, 13_100, -58),
        ("A99", 4, 13_100, 0),
    ];
    let c = compare(&b, &filed(false, 2, 3, &feb), None).unwrap();
    assert_eq!((c.period, differing(&c)), (Period::Month(2), vec![]));
    let mar = [("A01", 1, 900, 10), ("A03", 1, 300, 2), ("A10", 2, 1200, 12), ("A99", 2, 1200, 12)];
    assert!(differing(&compare(&b, &filed(false, 3, 3, &mar), None).unwrap()).is_empty());
}

// [PAY-D20] [PAY-D21]
#[test]
fn year_end_pay_includes_reported_untaxed_pay_and_a_refund_never_lowers_the_total_tax() {
    let (mut db, mut b) = open(false, false);
    let mut files: Vec<_> = (1..=12).map(|m| salary(2025, m)).collect();
    files.extend([year_end_untaxed("12000", ["300", "40"], ["300", "40"]), split_business("500")]);
    let batch = Batch { files: &files, empty_types: &[1, 3, 4, 5, 6], ..Default::default() };
    db.change(&mut b, Change::Import(Period::All, batch)).unwrap();
    let mut business = split_business("500");
    for v in business.rows.values_mut().flatten().map(|c| &mut c.1).filter(|v| *v == "2025-06") {
        *v = "2025-02".into();
    }
    let batch = Batch { files: &[business], ..Default::default() };
    db.change(&mut b, Change::Import(Period::All, batch)).unwrap();
    let feb = [
        ("A01", 1, 900, 10),
        ("A04", 2, 12_340, -70),
        ("A10", 3, 13_240, -60),
        ("A30", 3, 1800, 45),
        ("A99", 6, 15_040, 45),
    ];
    let c = compare(&b, &filed(false, 2, 2, &feb), None).unwrap();
    assert_eq!((differing(&c), c.notes.as_slice()), (vec![], &[][..]));
    assert_eq!(b.output_pair("").unwrap().0.extra("D1"), Some(12_000), "결과표는 총급여 그대로");
}

// [PAY-D29]
#[test]
fn a_person_settled_again_adds_the_first_settlement_only_when_the_prepaid_tax_proves_it() {
    // 전년도 급여대장 소득세 10×12, 2월 첫 정산 -70, 다시 정산해 기납부세액 50, 추가로 낼 세금 500
    let report = |prepaid: &str| {
        let mut rows = text(&[
            &["No", "사원코드", "총급여", "제출비과세(현)", "주현소득세", "차감소득세"],
            &["", "사원명", "", "", "", "차감지방소득세"],
            &["", "정산년월", "", "제출비과세(종전+납세)"],
        ]);
        rows.extend(text(&[&["1", "01", "20000", "0", prepaid, "500"], &["", "가상갑"], &["", "2025-02"]]));
        rows.extend(text(&[&["", "총  계", "20000", "0", prepaid, "500"], &[""], &["", "1명"]]));
        sheet(SETTLEMENT, 2024, 0, rows)
    };
    let feb = [("A01", 1, 900, 10), ("A04", 2, 20_000, 430), ("A10", 3, 20_900, 440), ("A99", 3, 20_900, 440)];
    let feb = filed(false, 2, 3, &feb);
    let office = || Office { code: "A".into(), name: "가상상사".into() };
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    let mut last = db.load(office(), 2024, false, false).unwrap();
    let year = |y| (1..=12).map(|m| salary(y, m)).collect::<Vec<_>>();
    db.change(&mut last, Change::Import(Period::All, Batch { files: &year(2024)[..11], ..Default::default() }))
        .unwrap();
    assert_eq!(db.withheld("A", 2024).unwrap(), None, "한 달이라도 없으면 확인하지 않는다");
    db.change(&mut last, Change::Import(Period::All, Batch { files: &year(2024)[11..], ..Default::default() }))
        .unwrap();
    let prior = db.withheld("A", 2024).unwrap().unwrap();
    assert_eq!(prior, [("01".to_string(), 120)]);

    for (prepaid, prior, same, told) in [
        ("50", Some(&prior[..]), true, "더해 비교했습니다"),
        ("51", Some(&prior[..]), false, "급여대장은 -70원"),
        ("120", Some(&prior[..]), false, "급여대장은 -70원"),
        ("50", None, false, "2024년 급여대장 12개월"),
    ] {
        let mut b = db.load(office(), 2025, false, false).unwrap();
        let mut files = year(2025);
        files.push(report(prepaid));
        let batch = Batch { files: &files, empty_types: &[1, 2, 3, 4, 5, 6], ..Default::default() };
        db.change(&mut b, Change::Import(Period::All, batch)).unwrap();
        let c = compare(&b, &feb, prior).unwrap();
        assert_eq!(differing(&c).is_empty(), same, "{prepaid} {:?}", differing(&c));
        assert!(c.notes.iter().any(|n| n.contains(told)), "{prepaid} {:?}", c.notes);
        assert!(!same || c.notes.len() == 1, "{:?}", c.notes);
    }
}

#[test]
fn a_first_return_is_checked_against_the_filed_values_and_an_amended_one_against_the_corrected() {
    let (mut db, mut b) = filled(true, false);
    let first = filed(
        true,
        1,
        6,
        &[
            ("A01", 1, 5400, 60),
            ("A03", 1, 2100, 12),
            ("A04", 2, 12_000, -70),
            ("A10", 4, 19_500, 2),
            ("A99", 4, 19_500, 2),
        ],
    );
    let mut amended = first.clone();
    amended.amended = true;
    for (i, v) in [(0, 5500), (3, 19_600), (4, 19_600)] {
        amended.rows[i].values[1] = Ok(v);
    }
    assert_eq!(compare(&b, &first, None).unwrap().basis, "장부의 지금 값");
    let review = b.review("").unwrap().0;
    db.change(&mut b, Change::Close(Period::First, &review)).unwrap();

    db.change(&mut b, Change::Correct(Period::First)).unwrap();
    let mut jan = salary(2025, 1);
    for v in jan.rows.values_mut().flatten().map(|c| &mut c.1).filter(|v| *v == "1000") {
        *v = "1100".into();
    }
    let batch = Batch { files: &[jan], ..Default::default() };
    db.change(&mut b, Change::Import(Period::First, batch)).unwrap();
    let same = |b: &Book| {
        let (f, a) = (compare(b, &first, None).unwrap(), compare(b, &amended, None).unwrap());
        assert_eq!((f.basis, differing(&f)), ("마감한 당초 신고값", vec![]));
        assert_eq!((a.basis, differing(&a)), ("정정값", vec![]));
    };
    same(&b);
    let review = b.review("").unwrap().0;
    db.change(&mut b, Change::Confirm(&review)).unwrap();
    same(&b);
}

/// 6월 귀속 두 건: 6월에 600·700, 7월에 500을 지급
fn split_business(july: &str) -> Sheet {
    let line = |name: &str, paid: &str, pay: &str| {
        text(&[&[name, "800101-*******", "", "2025-06", paid, pay, "15", "1"]]).remove(0)
    };
    let mut rows =
        text(&[&["소득자명", "주민(외국인)등록번호", "", "귀속년월", "지급년월일", "지급액", "소득세", "지방소득세"]]);
    rows.extend([line("가상갑", "2025-06-30", "600"), line("가상을", "2025-06-30", "700")]);
    rows.push(line("가상병", "2025-07-10", july));
    sheet(BUSINESS, 2025, 0, rows)
}

// [PAY-D23]
#[test]
fn business_pay_split_across_halves_is_compared_where_it_was_paid_and_a_correction_keeps_the_filed_split() {
    let (mut db, mut b) = open(true, false);
    let mut files: Vec<_> = (1..=12).map(|m| salary(2025, m)).collect();
    files.extend([daily(2025), year_end("12000"), split_business("500")]);
    let batch = Batch { files: &files, empty_types: &[3, 4, 5, 6], ..Default::default() };
    db.change(&mut b, Change::Import(Period::All, batch)).unwrap();
    assert_eq!(b.ledger().v[6][18], Some(1800), "월별 줄은 귀속월 그대로");
    let business = |b: &Book, months: (u32, u32), amended: bool, pay: i64, tax: i64| {
        let mut f = filed(true, months.0, months.1, &[("A30", 9, pay, tax)]);
        f.amended = amended;
        compare(b, &f, None).unwrap().lines.iter().find(|l| l.code == "A30").unwrap().matches()
    };
    assert!(business(&b, (1, 6), false, 1300, 30) && business(&b, (7, 12), false, 500, 15));

    let review = b.review("").unwrap().0;
    db.change(&mut b, Change::Close(Period::First, &review)).unwrap();
    db.change(&mut b, Change::Correct(Period::First)).unwrap();
    let files = [split_business("400")];
    db.change(&mut b, Change::Import(Period::First, Batch { files: &files, ..Default::default() })).unwrap();
    assert!(business(&b, (7, 12), false, 500, 15) && business(&b, (7, 12), true, 400, 15));
    assert!(business(&b, (1, 6), false, 1300, 30) && business(&b, (1, 6), true, 1300, 30));
    let sheets = b.review("").unwrap().1;
    let cells = payroll::output::shift_cells(&sheets, &b.ledger().shifts());
    assert!(cells.iter().any(|&(s, r, c)| sheets[s].1[r][c] == ("1,700".into(), true)), "정정 줄도 칠한다");
}

#[test]
fn retirement_pay_goes_to_the_return_of_the_month_it_was_paid() {
    let (mut db, mut b) = open(true, false);
    // 가상갑은 6월까지만 급여가 있고 퇴직금은 7월에 받았다.
    let leaver = sheet(EXITS, 2025, 0, text(&[&["Code", "사원명", "퇴사일"], &["01", "가상갑", "2025-06-30"]]));
    let pay = |paid: &str| {
        let head: &[&str] = &["Code", "사원명", "귀속년월", "지급년월", "퇴직금", "소득세", "지방소득세"];
        sheet(RETIREMENT, 2025, 0, text(&[head, &["01", "가상갑", "2025-06", paid, "9000", "90", "9"]]))
    };
    let mut files: Vec<_> = (1..=6).map(|m| salary(2025, m)).collect();
    files.extend([leaver, pay("2025-07")]);
    let empty: Vec<u32> = (7..=12).collect();
    let batch = Batch { files: &files, empty_pay: &empty, empty_types: &[1, 2, 3, 6], ..Default::default() };
    db.change(&mut b, Change::Import(Period::All, batch)).unwrap();
    let rows = b.ledger().shift_rows(true);
    let seen: Vec<_> = rows.iter().map(|r| (r.text.as_str(), r.amounts)).collect();
    assert_eq!(
        seen,
        [
            ("가상갑 · 6월 퇴사 · 7월 지급 → 하반기 신고서", [Some(9000), Some(90), Some(9)]),
            ("퇴직소득 상반기 계 − 9,000", [Some(0); 3]),
            ("퇴직소득 하반기 계 + 9,000", [Some(9000), Some(90), Some(9)]),
        ]
    );
    let c = compare(&b, &filed(true, 7, 12, &[("A20", 1, 9000, 90)]), None).unwrap();
    assert!(c.lines.iter().find(|l| l.code == "A20").unwrap().matches());
    assert!(b.review("").is_ok());

    let files = [pay("2025-06")];
    db.change(&mut b, Change::Import(Period::All, Batch { files: &files, ..Default::default() })).unwrap();
    assert!(b.ledger().shifts().is_empty(), "다시 받은 지급월로 바뀐다");
}
