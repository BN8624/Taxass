#![allow(clippy::needless_range_loop)]
use chrono::NaiveDate;
use payroll::Ledger;
use payroll::review::{Employee, EmployeeMonth};
use payroll::tax::{Books, Income, Line, check, check_with, locate};

fn day(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}
fn line(account: &str, date: &str, memo: &str, debit: i64, credit: i64) -> Line {
    Line { account: account.into(), date: day(date), memo: memo.into(), debit, credit }
}
fn held(date: &str, memo: &str, credit: i64) -> Line {
    line("25400", date, memo, 0, credit)
}
fn paid(date: &str, memo: &str, debit: i64) -> Line {
    line("25400", date, memo, debit, 0)
}
fn books(lines: Vec<Line>) -> Books {
    Books::new(day("2025-01-01"), day("2026-12-31"), true, day("2026-12-24"), lines)
}
fn blank() -> Ledger {
    let mut db = payroll::filing::Store::open(std::path::Path::new(":memory:")).unwrap();
    let office = payroll::filing::Office { code: "1".into(), name: "가상상사".into() };
    db.load(office, 2026, true, false).unwrap().ledger().clone()
}
/// 1~3월 급여(소득세 10,000·지방세 1,000), 3월 퇴사 환급 -4,000·-400, 2월 사업소득 3,000·300
fn ledger() -> Ledger {
    let mut l = Ledger { year: 2026, semiannual: true, has_business: true, biz_records: 1, ..blank() };
    for m in 1..=3 {
        l.v[m][2..=12].fill(Some(0));
        l.v[m][2] = Some(2);
        l.v[m][3] = Some(1_000_000);
        l.v[m][5] = Some(10_000);
        l.v[m][6] = Some(1_000);
    }
    l.v[3][7..=10].copy_from_slice(&[Some(1), Some(500_000), Some(-4_000), Some(-400)]);
    l.v[2][17..=20].copy_from_slice(&[Some(1), Some(100_000), Some(3_000), Some(300)]);
    l
}
fn good() -> Vec<Line> {
    vec![
        held("2026-01-31", "1월분 연금예수", 90_000),
        held("2026-01-31", "1월분 갑근세예수", 10_000),
        held("2026-01-31", "1월분 지방소득세예수", 1_000),
        held("2026-02-28", "2월분 갑근세예수", 10_000),
        held("2026-02-28", "2월분 지방소득세예수", 1_000),
        held("2026-02-28", "자문 사업소득세예수", 3_000),
        held("2026-02-28", "자문 사업소득세예수", 300),
        held("2026-03-31", "3월분 갑근세예수", 10_000),
        held("2026-03-31", "3월분 지방소득세예수", 1_000),
        line("12000", "2026-03-31", "가상을 중도퇴사자 갑근세환급", 4_000, 0),
        line("12000", "2026-03-31", "가상을 중도퇴사자 지방소득세환급", 400, 0),
        line("12000", "2026-03-31", "카드매출", 77_000, 0),
    ]
}

#[test]
fn matching_books_report_nothing_even_when_a_memo_names_the_wrong_tax() {
    let b = books(good());
    assert!(b.lines.iter().all(|l| l.memo != "카드매출"));
    let r = check(&ledger(), &b);
    assert_eq!((r.diffs.len(), r.unsure.len(), r.compared), (0, 0, 8), "{r:?}");
    assert_eq!(r.refund.map(|x| (x.arose, x.left())), [(4_000, 4_000), (400, 400)]);
}

#[test]
fn a_company_that_nets_the_exit_refund_also_matches() {
    let mut lines = good();
    lines.truncate(7);
    lines.push(held("2026-03-31", "3월분 갑근세예수", 6_000));
    lines.push(held("2026-03-31", "3월분 지방소득세예수", 600));
    assert!(check(&ledger(), &books(lines)).diffs.is_empty());
}

#[test]
fn differences_point_at_the_right_cell() {
    let mut l = good();
    l[1].credit = 9_000;
    l[10].debit = 300;
    let r = check(&ledger(), &books(l));
    let got: Vec<_> = r.diffs.iter().map(|d| (d.income, d.month, d.tax, d.payroll, d.ledger)).collect();
    assert_eq!(got, [(Income::Salary, 1, 0, 10_000, 9_000), (Income::Exit, 3, 1, -400, -300)]);
    assert!(r.diffs[0].from.contains("1월분 갑근세예수"));

    let ledger = ledger();
    let sheets = payroll::output::preview(&payroll::output::review_bytes(&ledger, &ledger).unwrap()).unwrap();
    for (d, shown) in r.diffs.iter().zip(["10,000", "(400)"]) {
        let (s, row, col) = locate(&sheets, d).unwrap();
        assert_eq!(sheets[s].1[row][col].0, shown);
    }
}

#[test]
fn every_tax_cell_is_found_on_deferred_books_too() {
    for (deferred, semiannual) in [(false, true), (true, true), (false, false)] {
        let mut l = Ledger {
            year: 2026,
            semiannual,
            deferred,
            has_daily: true,
            has_business: true,
            has_other: true,
            day_records: 1,
            biz_records: 1,
            other_records: 1,
            ..blank()
        };
        for m in 0..=12usize {
            for c in 2..=24 {
                l.v[m][c] = Some((m * 100 + c) as i64 + 1_000);
            }
        }
        let sheets = payroll::output::preview(&payroll::output::review_bytes(&l, &l).unwrap()).unwrap();
        for (income, first) in
            [(Income::Salary, 5), (Income::Exit, 9), (Income::Daily, 15), (Income::Business, 19), (Income::Other, 23)]
        {
            for month in 1..=12u32 {
                for tax in 0..2 {
                    let payroll = l.v[month as usize][first + tax].unwrap();
                    let d = payroll::tax::Diff { income, month, tax, payroll, ledger: 0, from: String::new() };
                    let (s, row, col) = locate(&sheets, &d).unwrap();
                    assert_eq!(sheets[s].1[row][col].0, payroll::num(payroll), "{income:?} {month} {tax} {deferred}");
                }
            }
        }
    }
}

/// 지방세 전표의 적요를 `갑근세`로 적은 연말정산: 예수와 환급 두 줄을 함께 지방세로 옮겨야 두 칸이 맞는다.
#[test]
fn year_end_local_tax_written_as_income_tax_is_found_by_amount() {
    let mut l = ledger();
    for (k, v) in &mut l.extra {
        *v = match &**k {
            "E1" => Some(8_000),
            "F1" => Some(800),
            "E2" => Some(-20_000),
            "F2" => Some(-2_000),
            _ => *v,
        };
    }
    let year_end = |refund: i64| {
        let mut lines = good();
        lines.retain(|x| x.account == "25400" || !x.memo.contains("환급"));
        lines.extend([
            held("2026-02-28", "연말정산갑근세예수", 8_000),
            held("2026-02-28", "연말정산갑근세예수", 800),
            line("13700", "2026-02-28", "연말정산갑근세환급", 20_000, 0),
            line("13700", "2026-02-28", "연말정산갑근세환급", refund, 0),
            line("12000", "2026-03-31", "가상을 중도퇴사자 갑근세환급", 4_000, 0),
            line("12000", "2026-03-31", "가상을 중도퇴사자 지방소득세환급", 400, 0),
            paid("2026-03-09", "연말정산갑근세대체", 8_000),
            paid("2026-03-09", "1월분 갑근세대체", 12_000),
            paid("2026-03-09", "연말정산지방소득세대체", 800),
            paid("2026-03-09", "1월분 지방소득세대체", 1_200),
            line("13700", "2026-03-09", "연말정산갑근세대체", 0, 8_000),
            line("13700", "2026-03-09", "1월분 갑근세대체", 0, 12_000),
            line("13700", "2026-03-09", "연말정산지방소득세대체", 0, 800),
            line("13700", "2026-03-09", "1월분 갑근세대체", 0, 1_200),
        ]);
        check(&l, &books(lines))
    };
    let r = year_end(2_000);
    assert_eq!((r.diffs.len(), r.unsure.len(), r.missing), (0, 0, 0), "{r:?}");
    assert_eq!(r.refund.map(|x| (x.carried, x.arose, x.offset)), [(0, 24_000, 20_000), (0, 2_400, 2_000)]);

    // 1원이라도 다르면 옮기지 않고 다름으로 알린다.
    let r = year_end(2_001);
    assert!(r.diffs.iter().any(|d| d.income == Income::YearEnd), "{r:?}");
}

/// 이자를 줄 때마다 적요에 세금 말 없이 적은 원장: 지급한 달의 합계로 찾고, 맞지 않는 달만 남긴다.
#[test]
fn interest_withheld_many_times_a_month_is_found_by_the_monthly_total() {
    let payout = |month: u32, tax: i64| payroll::interest::Payout {
        kind: payroll::interest::PayoutKind::Corporate,
        name: "가상금융".into(),
        nonresident: false,
        year: 2026,
        month,
        paid: NaiveDate::from_ymd_opt(2026, month, 28).unwrap(),
        amounts: [tax * 4, tax, tax / 10, 0],
        income: "[122]".into(),
        uncertain: false,
    };
    let l = Ledger { payouts: vec![payout(1, 50_000), payout(2, 70_000), payout(3, 90_000)], ..ledger() };
    let with = |last: i64| {
        let mut lines = good();
        for (date, tax) in [
            ("2026-01-05", 11_110),
            ("2026-01-12", 18_890),
            ("2026-01-26", 20_000),
            ("2026-02-03", 33_330),
            ("2026-02-19", 36_670),
            ("2026-03-04", 41_110),
            ("2026-03-23", last),
        ] {
            lines.push(held(date, "10/2-26.1/1 52,000,000 이자", tax));
            lines.push(held(date, "10/2-26.1/1 52,000,000 이자", tax / 10));
        }
        // 이자와 상관없는 예수 줄이 섞인 달은 적요에 이자가 있는 줄만 더한다.
        lines.push(held("2026-02-11", "가상상사 보관금", 5_000));
        check(&l, &books(lines))
    };
    let r = with(48_890);
    assert_eq!(r.diffs, [], "{r:?}");
    assert_eq!(r.unsure.iter().map(|u| u.amount).collect::<Vec<_>>(), [5_000]);

    let r = with(48_900);
    let got: Vec<_> = r.diffs.iter().map(|d| (d.income, d.tax, d.payroll, d.ledger)).collect();
    assert_eq!(got, [(Income::Payout, 0, 210_000, 120_000), (Income::Payout, 1, 21_000, 12_000)]);
    assert!(r.unsure.iter().all(|u| u.amount == 5_000 || u.date >= day("2026-03-01")), "{r:?}");
}

#[test]
fn a_retirement_difference_never_lands_on_the_dividend_total() {
    let exit = |name: &str, month: u32, tax: i64| payroll::ledger::Exit {
        code: name.into(),
        name: name.into(),
        month: Some(month),
        reported_month: None,
        settled_month: None,
        employee: None,
        retirement: Some([1_000_000, tax, tax / 10]),
        payments: vec![],
    };
    let dividend = |name: &str| payroll::interest::Payout {
        kind: payroll::interest::PayoutKind::Dividend,
        name: name.into(),
        nonresident: false,
        year: 2026,
        month: 12,
        paid: day("2026-12-24"),
        amounts: [100_000, 14_000, 1_400, 0],
        income: "[151]".into(),
        uncertain: false,
    };
    // 익월지급 반기에서 12월 퇴사자는 `계`가 없다(둘이면 `월계`).
    type Case<'a> = (bool, bool, &'a [(&'a str, u32, i64)], &'a str);
    let cases: [Case; 6] = [
        (true, true, &[("가상갑", 12, 5_000)], "가상갑"),
        (true, true, &[("가상갑", 12, 5_000), ("가상을", 12, 7_000)], "월계"),
        (true, true, &[("가상갑", 3, 5_000), ("가상을", 12, 7_000)], "계"),
        (true, true, &[("가상갑", 3, 5_000)], "계"),
        (true, false, &[("가상갑", 12, 5_000)], "계"),
        (false, false, &[("가상갑", 12, 5_000)], "가상갑"),
    ];
    for (semiannual, deferred, people, want) in cases {
        let exits = people.iter().map(|(n, m, t)| exit(n, *m, *t)).collect();
        let payouts = vec![dividend("가상병"), dividend("가상정")];
        let l = Ledger { semiannual, deferred, exits, payouts, ..ledger() };
        let mut lines = good();
        lines.push(held("2026-12-24", "배당소득세예수", 28_000));
        lines.push(held("2026-12-24", "배당소득지방소득세예수", 2_800));
        let r = check(&l, &books(lines));
        let diffs: Vec<_> = r.diffs.iter().filter(|d| d.month == 0).collect();
        assert_eq!(
            diffs.iter().map(|d| (d.income, d.tax)).collect::<Vec<_>>(),
            [(Income::Retirement, 0), (Income::Retirement, 1)]
        );
        let sheets = payroll::output::preview(&payroll::output::review_bytes(&l, &l).unwrap()).unwrap();
        for d in diffs {
            let (s, row, col) = locate(&sheets, d).unwrap();
            let rows = &sheets[s].1;
            let dividends = rows.iter().position(|r| r.iter().any(|v| v.0 == "배당소득")).unwrap();
            assert!(row < dividends, "{semiannual} {deferred} {people:?}");
            assert!(rows[row].iter().any(|v| v.0 == want), "{semiannual} {deferred} {people:?} {:?}", rows[row]);
            if people.len() == 1 || want == "월계" {
                assert_eq!(rows[row][col].0, payroll::num(d.payroll));
            }
        }
    }
}

#[test]
fn months_not_entered_yet_are_not_differences_but_a_skipped_month_is() {
    let mut l = good();
    l.retain(|x| x.date < day("2026-03-01"));
    let r = check(&ledger(), &books(l));
    assert_eq!((r.diffs.len(), r.no_ledger.as_slice()), (0, [3].as_slice()));

    let mut l = good();
    l.retain(|x| x.date > day("2026-02-01"));
    let r = check(&ledger(), &books(l));
    assert_eq!(r.diffs.iter().map(|d| (d.month, d.ledger)).collect::<Vec<_>>(), [(1, 0), (1, 0)]);
    assert_eq!(check(&ledger(), &books(vec![])).no_ledger, [1, 2, 3]);
}

#[test]
fn tax_of_an_income_not_entered_yet_is_left_for_a_person() {
    let business = |date: &str, memo: &str| {
        let mut l = good();
        l.retain(|x| !x.memo.contains("사업소득세"));
        l.push(held(date, memo, 3_333));
        l
    };
    let mut l = Ledger { has_business: false, biz_records: 0, ..ledger() };
    l.v[2][17..=20].fill(None);
    for memo in ["자문 사업소득세예수", "일용직 소득세예수", "기타소득세예수"] {
        let r = check(&l, &books(business("2026-02-28", memo)));
        assert!(r.diffs.is_empty() && r.compared > 0, "{r:?}");
        assert_eq!(r.unsure.iter().map(|u| (u.memo.as_str(), u.amount)).collect::<Vec<_>>(), [(memo, 3_333)]);
    }
    let r = check(&l, &books(business("2026-01-10", "12월분 사업소득세예수")));
    assert!(r.unsure.is_empty(), "전년도 12월분은 이 해의 세금이 아니다: {r:?}");
    // 0원으로 확인한 소득은 다름으로 나오고 두 번 알리지 않는다.
    l.has_business = true;
    let r = check(&l, &books(business("2026-02-28", "자문 사업소득세예수")));
    assert_eq!((r.diffs.len(), r.diffs[0].ledger, r.unsure.len()), (1, 3_333, 0), "{r:?}");
}

#[test]
fn december_pay_entered_next_january_belongs_to_the_old_year() {
    let mut l = good();
    l.push(held("2026-01-10", "12월분 갑근세예수", 55_555));
    assert!(check(&ledger(), &books(l)).diffs.is_empty());
}

#[test]
fn memos_that_cannot_be_read_are_left_for_a_person() {
    let mut l = good();
    l.push(held("2026-02-28", "김가상", 700));
    let r = check(&ledger(), &books(l));
    assert_eq!((r.diffs.len(), r.unsure.len(), r.unsure[0].amount), (0, 1, 700));
}

#[test]
fn refunds_split_into_offset_and_received_with_what_came_from_last_year() {
    for advance in ["13400", "13700"] {
        refunds_split_in(advance);
    }
}
fn refunds_split_in(advance: &str) {
    let r = check(
        &ledger(),
        &books(vec![
            line(advance, "2025-11-30", "가상갑 중도퇴사자갑근세환급", 5_000, 0),
            paid("2026-01-10", "7-12월분 갑근세대체", 5_000),
            line(advance, "2026-01-10", "대체", 0, 5_000),
            line(advance, "2026-02-28", "연말정산 갑근세환급액", 100_000, 0),
            line(advance, "2026-02-28", "연말정산 지방소득세환급액", 10_000, 0),
            line(advance, "2026-03-13", "연말정산 갑근세환급", 0, 90_000),
            line(advance, "2026-04-01", "연말정산 지방소득세환급", 0, 6_000),
            line(advance, "2026-04-01", "연말정산 지방소득세환급", 0, 4_000),
            line("12000", "2026-04-05", "부가세환급", 0, 1_234),
        ]),
    );
    let [n, t] = r.refund;
    assert_eq!((n.carried, n.arose, n.offset, n.received, n.left()), (5_000, 100_000, 5_000, 90_000, 10_000));
    assert_eq!((t.carried, t.arose, t.offset, t.received, t.left()), (0, 10_000, 0, 10_000, 0));
    assert!(r.missing == 0 && r.unsure.is_empty());
}

#[test]
fn a_refund_older_than_the_books_counts_as_carried() {
    let mut b = books(vec![
        line("12000", "2025-11-30", "가상갑 중도퇴사 갑근세환급", 3_000, 0),
        paid("2026-01-10", "7-12월분 갑근세대체", 8_000),
        line("12000", "2026-01-10", "7-12월분 갑근세대체", 0, 8_000),
        paid("2026-01-10", "7-12월분 지방소득세대체", 700),
        line("12000", "2026-01-10", "7-12월분 지방소득세대체", 0, 700),
    ]);
    // 근거가 없는 금액을 세목마다 알린다. 기초잔액이 그 금액과 똑같을 때만 확인된 것으로 본다.
    for (opening, why) in [
        (None, Some("생긴 전표가 원장에 없음")),
        (Some(0), Some("기초잔액도 원장에 없음")),
        (Some(-10), Some("기초잔액도 원장에 없음")),
        (Some(9_999), Some("기초잔액 9,999원과도 다름")),
        (Some(5_700), None),
    ] {
        b.opening = opening;
        let r = check(&ledger(), &b);
        assert_eq!(r.refund.map(|x| (x.carried, x.offset, x.left())), [(8_000, 8_000, 0), (700, 700, 0)]);
        let told: Vec<_> = r.unsure.iter().map(|u| (u.amount, u.memo.contains(why.unwrap_or("?")))).collect();
        assert_eq!(told, if why.is_some() { vec![(5_000, true), (700, true)] } else { vec![] }, "{opening:?}");
        assert_eq!(r.missing, if why.is_some() { 5_700 } else { 0 });
    }
}

#[test]
fn an_old_refund_used_up_before_the_year_needs_no_ground() {
    let old = vec![
        line("12000", "2024-12-31", "가상갑 중도퇴사자갑근세환급액", 1_000, 0),
        paid("2025-01-09", "7-12월분 갑근세대체", 4_000),
        line("12000", "2025-01-09", "7-12월분 갑근세대체", 0, 4_000),
        line("12000", "2025-07-31", "가상을 중도퇴사자갑근세환급액", 6_000, 0),
        paid("2026-01-10", "7-12월분 갑근세대체", 6_000),
        line("12000", "2026-01-10", "7-12월분 갑근세대체", 0, 6_000),
    ];
    let mut b = books(old.clone());
    b.from = day("2024-10-01");
    b.opening = Some(3_500);
    let r = check(&ledger(), &b);
    assert_eq!((r.refund[0].carried, r.refund[0].offset, r.refund[0].left()), (6_000, 6_000, 0));
    assert!(r.missing == 0 && r.unsure.is_empty());

    let mut more = old;
    more.push(line("12000", "2026-01-10", "7-12월분 갑근세대체", 0, 500));
    let mut b = books(more);
    for (opening, missing) in [(3_000, 500), (500, 0), (3_500, 0)] {
        b.opening = Some(opening);
        let r = check(&ledger(), &b);
        assert_eq!((r.missing, r.refund[0].carried, r.refund[0].left()), (missing, 6_500, 0), "{opening}");
        assert_eq!(r.unsure.iter().filter(|u| u.memo.contains("전년도에서")).count(), usize::from(missing != 0));
    }
}

#[test]
fn year_end_settlement_and_retirement_compare_by_the_year() {
    let mut p = ledger();
    p.set_extra("E1", Some(2_000));
    p.set_extra("E2", Some(-12_000));
    p.set_extra("F1", Some(200));
    p.set_extra("F2", Some(-1_200));
    let mut l = good();
    l.push(line("13700", "2026-02-28", "연말정산갑근세환급", 12_000, 0));
    l.push(held("2026-02-28", "연말정산갑근세예수", 2_000));
    l.push(line("13700", "2026-02-28", "연말정산지방소득세환급", 900, 0));
    let r = check(&p, &books(l));
    let got: Vec<_> = r.diffs.iter().map(|d| (d.income, d.month, d.tax, d.payroll, d.ledger)).collect();
    assert_eq!(got, [(Income::YearEnd, 0, 1, -1_000, -900)]);
}

#[test]
fn tax_books_survive_reopening_and_go_with_the_book() {
    use payroll::filing::{Office, Store};
    let mut db = Store::open(std::path::Path::new(":memory:")).unwrap();
    db.load(Office { code: "1".into(), name: "가상상사".into() }, 2026, true, false).unwrap();
    assert_eq!(db.tax_books("1", 2026).unwrap(), None);
    let b = books(good());
    db.save_tax_books("1", 2026, &b).unwrap();
    assert_eq!(db.tax_books("1", 2026).unwrap(), Some(b));
    db.delete("1", 2026).unwrap();
    assert_eq!(db.tax_books("1", 2026).unwrap(), None);
}

#[test]
fn a_september_company_shows_which_term_covers_which_months() {
    let mut b = books(vec![]);
    assert_eq!(b.terms(2026), None);
    b.fiscal = Some((14, day("2026-01-01")));
    assert_eq!(b.terms(2026), None);
    b.fiscal = Some((14, day("2026-10-01")));
    assert_eq!(b.terms(2026).unwrap(), "13기 1~9월 · 14기 10~12월");
    b.fiscal = Some((13, day("2025-10-01")));
    assert_eq!(b.terms(2026).unwrap(), "13기 1~9월 · 14기 10~12월");
}

/// 급여 자료의 금액대로 넣되 적요에 세금 말이 없는 원장. 5명 급여, 일용직·사업소득, 4월 퇴사 환급 2명, 연말정산 환급.
fn staff() -> Ledger {
    let mut l = Ledger {
        year: 2026,
        semiannual: true,
        has_daily: true,
        has_business: true,
        day_records: 1,
        biz_records: 1,
        ..blank()
    };
    l.employees = (0..5)
        .map(|n| Employee {
            code: n.to_string(),
            name: ["가상갑", "가상을", "가상병", "가상정", "가상무"][n].into(),
            months: Default::default(),
            inferred_exit: None,
        })
        .collect();
    for m in 1..=6usize {
        l.v[m][2..=24].fill(Some(0));
        let mut sums = [0i64; 4];
        for (n, e) in l.employees.iter_mut().enumerate() {
            let left = n >= 3 && m >= 4;
            let income = match (left, m) {
                (true, 4) => -(41_230 + 7_770 * n as i64),
                (true, _) => continue,
                _ => 31_410 + 12_350 * n as i64 + 1_130 * m as i64,
            };
            let tax = [income, income / 100 * 10];
            e.months[m] = Some(EmployeeMonth { gross: 1, vehicle: 0, meal: 0, tax, annual: 0 });
            for t in 0..2 {
                sums[t + if left { 2 } else { 0 }] += tax[t];
            }
        }
        let m64 = m as i64;
        for (c, v) in [(5, sums[0]), (6, sums[1]), (9, sums[2]), (10, sums[3])] {
            l.v[m][c] = Some(v);
        }
        for (c, v) in [(15, 5_480 * m64), (16, 540 * m64), (19, 99_000 + 3_000 * m64), (20, 9_900 + 300 * m64)] {
            l.v[m][c] = Some(v);
        }
    }
    l.set_extra("E2", Some(-222_220));
    l.set_extra("F2", Some(-22_220));
    l
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Style {
    /// 칸마다 한 줄
    Cell,
    /// 소득세와 지방세를 한 줄로
    Both,
    /// 그 달의 모든 소득을 세목마다 한 줄로
    Month,
    /// 급여는 사람마다 한 줄
    Person,
    /// 급여와 퇴사 환급을 뺀 금액으로
    Net,
}
fn entries(l: &Ledger, style: Style, memo: &str, day: &str, next: usize) -> Vec<Line> {
    let mut out = vec![held("2026-01-31", "국민연금", 77_770)];
    let mut put = |m: usize, memo: &str, v: i64| match v {
        0 => {}
        1.. => out.push(held(&format!("2026-{:02}-{day}", m + next), memo, v)),
        _ => out.push(line("13700", &format!("2026-{:02}-{day}", m + next), memo, -v, 0)),
    };
    for m in 1..=6usize {
        let at = |c: usize| l.v[m][c].unwrap();
        for t in 0..2 {
            match style {
                Style::Cell => [5, 9, 15, 19].iter().for_each(|c| put(m, memo, at(c + t))),
                Style::Both if t == 0 => [5, 9, 15, 19].iter().for_each(|c| put(m, memo, at(*c) + at(c + 1))),
                Style::Both => {}
                Style::Month => {
                    put(m, memo, at(5 + t) + at(15 + t) + at(19 + t));
                    put(m, memo, at(9 + t));
                }
                Style::Person => {
                    for e in &l.employees {
                        put(m, &format!("{memo} {}", e.name), e.months[m].map_or(0, |x| x.tax[t]));
                    }
                    [15, 19].iter().for_each(|c| put(m, memo, at(c + t)));
                }
                Style::Net => {
                    put(m, memo, at(5 + t) + at(9 + t));
                    [15, 19].iter().for_each(|c| put(m, memo, at(c + t)));
                }
            }
        }
    }
    let settled = [l.extra("E2").unwrap(), l.extra("F2").unwrap()];
    match style {
        Style::Both => put(2, memo, settled[0] + settled[1]),
        _ => settled.iter().for_each(|v| put(2, memo, *v)),
    }
    out
}
const STYLES: [Style; 5] = [Style::Cell, Style::Both, Style::Month, Style::Person, Style::Net];

#[test]
fn amounts_find_the_entries_whatever_the_memo_says() {
    let l = staff();
    for style in STYLES {
        // 세금 말이 없음, 엉뚱한 세금 말, 빈 적요 / 그 달 말일, 다음 달 10일
        for memo in ["급여 지급", "", "예수", "갑근세", "사업소득세", "지방소득세"] {
            for (day, next) in [("28", 0), ("10", 1)] {
                let r = check(&l, &books(entries(&l, style, memo, day, next)));
                let what = format!("{style:?} {memo:?} {day}");
                assert!(r.diffs.is_empty() && r.no_ledger.is_empty(), "{what} {:?} {:?}", r.diffs, r.no_ledger);
                assert!(r.unsure.is_empty(), "{what} {:?}", r.unsure);
                if style != Style::Net {
                    let exit = |t: usize| -l.v[4][9 + t].unwrap();
                    assert_eq!(r.refund.map(|x| x.arose), [222_220 + exit(0), 22_220 + exit(1)], "{what}");
                }
            }
        }
    }
}

#[test]
fn a_wrong_or_missing_amount_still_shows_whatever_the_memo_says() {
    let l = staff();
    for style in STYLES {
        for memo in ["급여 지급", "갑근세"] {
            let good = entries(&l, style, memo, "28", 0);
            for i in (1..good.len()).filter(|i| good[*i].date < day("2026-06-01")) {
                let mut wrong = good.clone();
                if wrong[i].credit != 0 {
                    wrong[i].credit += 70
                } else {
                    wrong[i].debit += 70
                }
                let mut gone = good.clone();
                gone.remove(i);
                for (what, lines) in [("wrong", wrong), ("gone", gone)] {
                    let r = check(&l, &books(lines));
                    assert!(!r.diffs.is_empty(), "{style:?} {memo} {what} {:?}", good[i]);
                }
            }
        }
    }
}

#[test]
fn one_missing_person_leaves_only_that_amount() {
    let l = staff();
    let mut lines = entries(&l, Style::Person, "급여", "28", 0);
    let gone = l.employees[1].months[3].unwrap().tax[0];
    let i = lines.iter().position(|x| x.credit == gone).unwrap();
    lines.remove(i);
    let r = check(&l, &books(lines));
    let got: Vec<_> = r.diffs.iter().map(|d| (d.income, d.month, d.tax, d.payroll - d.ledger)).collect();
    assert_eq!(got, [(Income::Salary, 3, 0, gone)]);
}

#[test]
fn daily_workers_entered_one_by_one_are_added_up() {
    let mut l = staff();
    (l.v[1][15], l.v[1][16]) = (Some(12_340 + 5_670 + 8_910), Some(1_230 + 560 + 890));
    let mut lines = entries(&l, Style::Cell, "지급", "28", 0);
    lines.retain(|x| ![12_340 + 5_670 + 8_910, 1_230 + 560 + 890].contains(&x.credit));
    for v in [12_340, 1_230, 5_670, 560, 8_910, 890] {
        lines.push(held("2026-01-28", "노무비", v));
    }
    let r = check(&l, &books(lines));
    assert!(r.diffs.is_empty() && r.unsure.is_empty(), "{r:?}");
}

#[test]
fn refunds_are_followed_by_amount_when_memos_say_nothing() {
    let l = staff();
    let mut lines = entries(&l, Style::Cell, "지급", "28", 0);
    // 연말정산 환급은 통장으로, 4월 퇴사 환급은 5월 납부 때 충당
    lines.push(line("13700", "2026-03-15", "보통예금", 0, 222_220));
    lines.push(line("13700", "2026-03-15", "보통예금", 0, 22_220));
    for t in 0..2 {
        let v = -l.v[4][9 + t].unwrap();
        lines.push(line("25400", "2026-05-10", "납부", v, 0));
        lines.push(line("13700", "2026-05-10", "납부", 0, v));
    }
    let r = check(&l, &books(lines));
    for (t, x) in r.refund.iter().enumerate() {
        let exit = -l.v[4][9 + t].unwrap();
        let settled = [222_220, 22_220][t];
        assert_eq!((x.carried, x.arose, x.offset, x.received), (0, settled + exit, exit, settled), "{t}");
    }
    assert!(r.unsure.is_empty() && r.diffs.is_empty(), "{r:?}");
}

#[test]
fn last_years_book_finds_refunds_that_arose_last_year() {
    let mut before = staff();
    before.year = 2025;
    let mut lines: Vec<Line> = entries(&before, Style::Cell, "지급", "28", 0)
        .into_iter()
        .map(|mut x| {
            x.date = x.date - chrono::Months::new(12);
            x
        })
        .collect();
    lines.extend(entries(&staff(), Style::Cell, "지급", "28", 0));
    let r = check_with(&staff(), Some(&before), &books(lines.clone()));
    let exit = |t: usize| -before.v[4][9 + t].unwrap();
    assert_eq!(r.refund.map(|x| x.carried), [222_220 + exit(0), 22_220 + exit(1)]);
    assert_eq!(check(&staff(), &books(lines)).refund.map(|x| x.carried), [0, 0]);
}

#[test]
fn a_big_company_with_unrelated_receivables_is_neither_slow_nor_mismatched() {
    let mut l = staff();
    l.employees = (0..100)
        .map(|n: i64| {
            let mut e = Employee { code: n.to_string(), name: format!("가상{n:03}"), ..l.employees[0].clone() };
            for m in 1..=6usize {
                let income = 20_000 + (n * n * 370 + n * 1_130 + m as i64 * 770) / 10 * 10;
                e.months[m] =
                    Some(EmployeeMonth { gross: 1, vehicle: 0, meal: 0, tax: [income, income / 100 * 10], annual: 0 });
            }
            e
        })
        .collect();
    for m in 1..=6usize {
        for t in 0..2 {
            l.v[m][5 + t] = Some(l.employees.iter().map(|e| e.months[m].unwrap().tax[t]).sum());
            l.v[m][9 + t] = Some(0);
        }
    }
    let mut lines = entries(&l, Style::Person, "급여", "28", 0);
    let mut seed = 7i64;
    for n in 0..4_000 {
        seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648;
        let day = day("2025-01-01") + chrono::Days::new(n % 700);
        let won = seed % 3_000_000 + 1_000;
        let (debit, credit) = if n % 2 == 0 { (won, 0) } else { (0, won) };
        lines.push(Line { account: "12000".into(), date: day, memo: "가상거래처 외상".into(), debit, credit });
    }
    let begin = std::time::Instant::now();
    let r = check(&l, &books(lines.clone()));
    assert!(r.diffs.is_empty() && r.unsure.is_empty(), "{:?} {:?}", r.diffs, r.unsure);
    assert_eq!(r.refund.map(|x| (x.arose, x.offset, x.received)), [(222_220, 0, 0), (22_220, 0, 0)]);

    let i = lines.iter().position(|x| x.memo.contains("가상007")).unwrap();
    lines[i].credit += 10;
    let r = check(&l, &books(lines));
    assert_eq!(r.diffs.iter().map(|d| (d.income, d.month)).collect::<Vec<_>>(), [(Income::Salary, 1)], "{r:?}");
    eprintln!("took {:?}", begin.elapsed());
}

// [PAY-D30]
#[test]
fn tax_collected_after_settling_again_is_not_april_pay_only_when_proven_to_the_won() {
    let mut p = staff();
    // 2월 첫 정산 700, 다시 정산해 추가로 90,000·9,000
    p.employees[0].months[2].as_mut().unwrap().annual = 700;
    p.set_extra("E1", Some(700));
    let mut before = staff();
    before.year = 2025;
    let prepaid = 700 + before.employees[0].months[1..].iter().flatten().map(|m| m.tax[0]).sum::<i64>();
    let settled = |prepaid| {
        let each = vec![("0".to_string(), [prepaid, 90_000, 9_000])];
        Some(payroll::Settlement { people: 1, tax: 90_000, local: 9_000, each, ..Default::default() })
    };
    let run = |prepaid: i64, last: i64, prior: Option<&Ledger>| {
        let mut p = p.clone();
        p.settlement = settled(prepaid);
        let mut lines = Vec::new();
        for m in 1..=6 {
            for (c, tax) in [(5, "갑근세"), (6, "지방소득세"), (15, "일용 소득세"), (16, "일용 지방소득세")]
            {
                lines.push(held(&format!("2026-0{m}-28"), &format!("{m}월분 {tax}예수"), p.v[m][c].unwrap()));
            }
            for (c, tax) in [(19, "사업소득세"), (20, "사업 지방소득세")] {
                lines.push(held(&format!("2026-0{m}-28"), &format!("{m}월분 {tax}예수"), p.v[m][c].unwrap()));
            }
        }
        for (c, tax) in [(9, "갑근세"), (10, "지방소득세")] {
            lines.push(line("12000", "2026-04-28", &format!("중도퇴사 {tax}환급"), -p.v[4][c].unwrap(), 0));
        }
        lines.push(held("2026-02-28", "연말정산갑근세예수", 700));
        lines.push(line("13700", "2026-02-28", "연말정산갑근세환급", 222_220, 0));
        lines.push(line("13700", "2026-02-28", "연말정산지방소득세환급", 22_220, 0));
        for v in [60_000, 30_000, last] {
            lines.push(held("2026-04-10", "가상갑분갑근세예수", v));
        }
        check_with(&p, prior, &books(lines))
    };
    let r = run(prepaid, 9_000, Some(&before));
    assert!(r.diffs.is_empty() && r.unsure.is_empty(), "{r:?}");
    assert!(r.notes.len() == 1 && r.notes[0].contains("4/10 예수 99,000원"), "{:?}", r.notes);
    for (r, told) in [
        (run(prepaid, 9_001, Some(&before)), 0),
        (run(prepaid + 1, 9_000, Some(&before)), 0),
        (run(prepaid, 9_000, None), 1),
    ] {
        assert!(r.diffs.iter().any(|d| (d.income, d.month, d.tax) == (Income::Salary, 4, 0)), "{r:?}");
        assert_eq!(r.notes.len(), told, "{:?}", r.notes);
        assert!(r.notes.iter().all(|n| n.contains("2025년 급여대장")), "{:?}", r.notes);
    }
}

// [PAY-D32]
#[test]
fn tax_entered_as_recognized_bonus_is_told_apart_from_pay() {
    let bonus = |tax: i64, local: i64| {
        let mut lines = good();
        lines.push(held("2026-02-10", "인정상여소득세예수", tax));
        lines.push(held("2026-02-10", "인정상여지방소득세예수", local));
        lines.push(paid("2026-02-10", "인정상여소득세납부", tax));
        lines
    };
    let r = check(&ledger(), &books(bonus(90_000, 9_000)));
    assert!(r.diffs.is_empty() && r.unsure.is_empty(), "{r:?}");
    assert!(r.notes.len() == 1 && r.notes[0].contains("2/10 인정상여 예수(소득세 90,000원, 지방세 9,000원)"), "{r:?}");

    // 다른 줄이 틀리면 그 차이만 남는다
    let mut lines = bonus(90_000, 9_000);
    lines[3].credit = 9_990;
    let r = check(&ledger(), &books(lines));
    let got: Vec<_> = r.diffs.iter().map(|d| (d.income, d.month, d.tax, d.payroll, d.ledger)).collect();
    assert_eq!(got, [(Income::Salary, 2, 0, 10_000, 9_990)]);

    // 급여대장에 인정상여까지 넣은 업체는 함께 비교한다
    let mut l = ledger();
    l.v[2][5] = Some(100_000);
    l.v[2][6] = Some(10_000);
    let r = check(&l, &books(bonus(90_000, 9_000)));
    assert!(r.diffs.is_empty() && r.notes.is_empty(), "{r:?}");
}

#[test]
fn a_year_end_refund_of_someone_missing_from_this_years_payroll_explains_the_gap() {
    let mut p = ledger();
    for (k, v) in [("E1", 2_000), ("F1", 200)] {
        p.set_extra(k, Some(v));
    }
    p.employees = vec![staff().employees[0].clone()];
    let each = [("0", 2_000, 200), ("9", -500, -50)].map(|(c, t, l)| (c.to_string(), [0, t, l]));
    p.settlement =
        Some(payroll::Settlement { people: 2, tax: 1_500, local: 150, each: each.into(), ..Default::default() });
    let run = |tax: i64| {
        let mut l = good();
        l.push(held("2026-02-28", "연말정산갑근세예수", tax));
        l.push(held("2026-02-28", "연말정산지방소득세예수", 150));
        check(&p, &books(l))
    };
    let r = run(1_500);
    assert!(r.diffs.is_empty(), "{r:?}");
    assert!(r.notes.len() == 1 && r.notes[0].contains("1명의 연말정산 소득세 -500원, 지방세 -50원"), "{:?}", r.notes);
    let got: Vec<_> = run(1_499).diffs.iter().map(|d| (d.income, d.tax, d.payroll, d.ledger)).collect();
    assert_eq!(got, [(Income::YearEnd, 0, 2_000, 1_499)]);
}

#[test]
fn yearly_taxes_are_compared_even_without_monthly_postings() {
    for memo in ["연말정산", "퇴직", "배당"] {
        let mut l = blank();
        match memo {
            "연말정산" => {
                l.set_extra("E1", Some(2_000));
                l.set_extra("F1", Some(200));
            }
            "퇴직" => l.exits.push(payroll::Exit {
                code: "01".into(),
                name: "가상갑".into(),
                month: Some(2),
                reported_month: None,
                settled_month: None,
                employee: None,
                retirement: Some([100_000, 2_000, 200]),
                payments: vec![],
            }),
            _ => l.payouts.push(payroll::Payout {
                kind: payroll::PayoutKind::Dividend,
                name: "가상갑".into(),
                nonresident: false,
                year: 2026,
                month: 2,
                paid: day("2026-02-28"),
                amounts: [100_000, 2_000, 200, 0],
                income: String::new(),
                uncertain: false,
            }),
        }
        let lines = |amounts: [i64; 2]| {
            let names = ["소득세예수", "지방소득세예수"];
            let rows = names.iter().zip(amounts).filter(|(_, v)| *v != 0);
            books(rows.map(|(n, v)| held("2026-02-28", &format!("{memo} {n}"), v)).collect())
        };
        let r = check(&l, &lines([2_000, 200]));
        assert_eq!((r.compared, r.diffs.len(), r.unposted.len()), (2, 0, 0), "{memo} {r:?}");
        assert_eq!(check(&l, &lines([5_000, 500])).diffs.len(), 2, "{memo}");
        // 일부만 들어왔거나 아예 없으면 0원과 비교하지 않고 원장이 없다고 알린다.
        let r = check(&l, &lines([2_000, 0]));
        assert_eq!((r.compared, r.diffs.len(), r.unposted.len()), (1, 0, 1), "{memo} {r:?}");
        let r = check(&l, &books(vec![]));
        assert_eq!((r.compared, r.diffs.len(), r.unposted.len()), (0, 0, 2), "{memo} {r:?}");
        let r = check(&blank(), &lines([2_000, 200]));
        assert_eq!((r.compared, r.unsure.len()), (0, 2), "{memo} {r:?}");
    }
}
