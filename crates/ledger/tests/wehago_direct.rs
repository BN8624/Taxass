use ledger::DirectReview;
use rust_xlsxwriter::Workbook;
use std::path::Path;

#[test]
fn direct_print_pair_keeps_fiscal_dates_accounts_and_closing_balances() -> anyhow::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct");
    for (suffix, from, to) in [("", "2026-01-01", "2026-12-31"), ("-9월말", "2026-10-01", "2027-09-30")] {
        let request = DirectReview {
            company: "가상상사".into(),
            company_code: "7000001".into(),
            gisu: 45,
            start: from.parse()?,
            end: to.parse()?,
            cutoff: None,
        };
        let paths = [
            dir.join(format!("가상상사-계정별원장{suffix}.xlsx")),
            dir.join(format!("가상상사-초기이월{suffix}.xlsx")),
        ];
        let report = ledger::review_direct_paths(&paths, &request)?;
        assert_eq!(report.company, "가상상사");
        assert_eq!(report.period.start.to_string(), from);
        assert_eq!(report.period.end.to_string(), to);
        assert!(report.coverage.is_empty(), "{:?}", report.coverage);
        assert_eq!(report.rows.len(), 2);
        let rows = ledger::selected(&report, &["108:000007".into(), "253:000007".into()])?;
        let debit = rows.iter().find(|r| r.vendor.account.debit_normal()).unwrap();
        let credit = rows.iter().find(|r| !r.vendor.account.debit_normal()).unwrap();
        assert_eq!((debit.vendor.opening, debit.balance), (5000, 5500));
        assert_eq!((credit.vendor.opening, credit.balance), (3000, 3400));
        assert_eq!(debit.vendor.transactions.len(), 2);
        assert_eq!(debit.vendor.transactions[0].date.to_string(), from);
        assert_eq!(debit.vendor.transactions[1].date.to_string(), to);
        assert_eq!(credit.vendor.name, "가상&상회");
        report.check_output()?;
        let again = ledger::review_paths(&paths)?;
        assert_eq!(again.period.label(), report.period.label(), "같은 파일을 엑셀로 넣어도 같은 기간");
        assert_eq!(again.balances, report.balances);
        assert_eq!(again.coverage, report.coverage);
        let early = DirectReview { cutoff: Some("2026-11-30".parse()?), ..request.clone() };
        let nov = ledger::review_direct_paths(&paths, &early)?;
        assert_eq!(nov.period.end.to_string(), "2026-11-30");
        assert_eq!(nov.balances.values().copied().collect::<Vec<_>>(), [5700, 3000]);
        assert_eq!(nov.coverage.len(), 1);
        let wrong = DirectReview { company: "다른가상업체".into(), ..request };
        assert!(ledger::review_direct_paths(&paths, &wrong).is_err());
    }
    Ok(())
}

#[test]
fn print_export_and_direct_pair_give_identical_reviews() -> anyhow::Result<()> {
    let mut book = Workbook::new();
    book.add_worksheet().set_name("안내")?.write_string(0, 0, "1999.01.01 ~ 1999.01.31")?;
    let s = book.add_worksheet();
    let header = ["일자", "적요", "거래처코드", "거래처명", "차변", "대변", "잔액"];
    s.write_string(0, 0, "2026.01.01 ~ 2026.12.31")?;
    s.write_string(1, 0, "회사명 : 가상상사")?;
    s.write_string(1, 6, "계정과목 : [108]외상매출금")?;
    s.write_row(2, 0, header)?;
    s.write_row(3, 0, ["", "전기이월", "", "", "5000", "", "5000"])?;
    s.write_row(4, 0, ["01-01", "매출", "000007", "가상&상회", "700", "", "5700"])?;
    s.write_row(5, 0, ["", "[ 월     계 ]", "", "", "700", "", ""])?;
    s.write_row(6, 0, ["12-31", "입금", "000007", "가상&상회", "", "200", "5500"])?;
    s.write_row(7, 0, ["", "[ 누     계 ]", "", "", "5700", "200", ""])?;
    s.write_string(8, 6, "계정과목 : [253]미지급금")?;
    s.write_row(9, 0, header)?;
    s.write_row(10, 0, ["", "전기이월", "", "", "", "3000", "3000"])?;
    s.write_row(11, 0, ["12-31", "구입", "000007", "가상&상회", "", "400", "3400"])?;
    let mut opening = Workbook::new();
    let s = opening.add_worksheet();
    s.write_row(0, 0, ["회사명 : 가상상사", "연도 : 2026년"])?;
    s.write_row(1, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
    s.write_row(2, 0, ["000007", "가상&상회", "10800", "외상매출금", "5000"])?;
    s.write_row(3, 0, ["000007", "가상&상회", "25300", "미지급금", "3000"])?;
    let printed = ledger::review_files(vec![book.save_to_buffer()?, opening.save_to_buffer()?])?;
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct");
    let direct = ledger::review_direct_paths(
        &[dir.join("가상상사-계정별원장.xlsx"), dir.join("가상상사-초기이월.xlsx")],
        &DirectReview {
            company: "가상상사".into(),
            company_code: "7000001".into(),
            gisu: 45,
            start: "2026-01-01".parse()?,
            end: "2026-12-31".parse()?,
            cutoff: None,
        },
    )?;
    assert_eq!(printed.period.label(), direct.period.label());
    assert_eq!(printed.balances, direct.balances);
    assert_eq!(printed.coverage, direct.coverage);
    assert_eq!(printed.rows.len(), direct.rows.len());
    for (a, b) in printed.rows.iter().zip(&direct.rows) {
        assert_eq!(a.vendor.key(), b.vendor.key());
        assert_eq!(a.vendor.opening, b.vendor.opening);
        assert_eq!((a.category, a.balance, a.buckets), (b.category, b.balance, b.buckets));
        assert_eq!(a.reason, b.reason);
    }
    let keys = ["108:000007".into(), "253:000007".into()];
    assert_eq!(ledger::print_page(&printed, &keys)?, ledger::print_page(&direct, &keys)?);
    Ok(())
}

#[test]
fn partial_vendor_openings_leave_the_gap_as_one_line_without_a_vendor() -> anyhow::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct");
    let ledger = std::fs::read(dir.join("가상상사-계정별원장.xlsx"))?;
    let mut opening = Workbook::new();
    let s = opening.add_worksheet();
    s.write_row(
        0,
        0,
        [
            "거래처별 초기이월",
            "Taxass 원장 v1",
            "업체코드 : 7000001",
            "기수 : 45",
            "회계기간 : 2026-01-01 ~ 2026-12-31",
        ],
    )?;
    s.write_row(1, 0, ["회사명 : 가상상사", "년도 : 2026"])?;
    s.write_row(2, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
    s.write_row(3, 0, ["000007", "가상&상회", "10800", "외상매출금", "5000"])?;
    s.write_row(4, 0, ["000007", "가상&상회", "25300", "미지급금", "2000"])?;
    let opening = opening.save_to_buffer()?;
    assert!(
        ledger::review_files(vec![ledger.clone(), opening.clone()]).is_err(),
        "수동 원장은 오래된 이월과 구분할 수 없다"
    );
    let path = std::env::temp_dir().join(format!("taxass-test-vendor-gap-{}.xlsx", std::process::id()));
    std::fs::write(&path, opening)?;
    let report = ledger::review_direct_paths(
        &[dir.join("가상상사-계정별원장.xlsx"), path.clone()],
        &DirectReview {
            company: "가상상사".into(),
            company_code: "7000001".into(),
            gisu: 45,
            start: "2026-01-01".parse()?,
            end: "2026-12-31".parse()?,
            cutoff: None,
        },
    )?;
    let [gap] = report.unassigned.as_slice() else { panic!("{:?}", report.unassigned.len()) };
    assert_eq!(gap.name, "거래처 없음");
    assert_eq!((gap.transaction.debit, gap.transaction.credit), (0, 1000));
    assert_eq!(gap.transaction.date, report.period.start);
    assert!(report.coverage.iter().any(|c| c.contains("미지급금(1,000원)")), "{:?}", report.coverage);
    assert_eq!(report.balances.values().copied().collect::<Vec<_>>(), [5500, 3400]);
    let credit = report.rows.iter().find(|r| !r.vendor.account.debit_normal()).unwrap();
    assert_eq!((credit.vendor.opening, credit.balance), (2000, 2400));
    report.check_output()?;
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn manual_partial_period_or_different_openings_cannot_produce_balances() -> anyhow::Result<()> {
    fn pair(period: &str, carry: i64, initial: i64) -> anyhow::Result<Vec<Vec<u8>>> {
        let mut w = Workbook::new();
        let s = w.add_worksheet();
        s.write_row(0, 0, ["회사명 : 가상", period])?;
        s.write_string(1, 0, "계정과목 : [108]외상매출금")?;
        s.write_row(2, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
        s.write_row(3, 0, ["", "전기이월"])?;
        s.write_number(3, 4, carry as f64)?.write_number(3, 6, carry as f64)?;
        s.write_row(4, 0, ["03-15", "매출", "7", "갑", "200", ""])?;
        s.write_number(4, 6, (carry + 200) as f64)?;
        let mut o = Workbook::new();
        let s = o.add_worksheet();
        s.write_row(0, 0, ["회사명 : 가상", "년도 : 2026"])?;
        s.write_row(1, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
        s.write_row(2, 0, ["7", "갑", "10800", "외상매출금"])?;
        s.write_number(2, 4, initial as f64)?;
        Ok(vec![w.save_to_buffer()?, o.save_to_buffer()?])
    }
    for (period, carry, initial, reason) in [
        ("2026.03.01 ~ 2026.03.31", 400, 400, "누적 검토기간"),
        ("2026.03.01 ~ 2026.06.30", 1500, 1000, "누적 검토기간"),
        ("2026.01.01 ~ 2026.06.30", 1000, 800, "초기이월"),
    ] {
        let e = ledger::review_files(pair(period, carry, initial)?).err().expect("불완전한 입력이 통과함");
        assert!(e.to_string().contains(reason), "{e}");
        assert!(!e.to_string().contains("도우미 0.11.6"), "{e}");
    }
    let r = ledger::review_files(pair("2026.01.01 ~ 2026.06.30", 400, 400)?)?;
    assert_eq!(r.period.end.to_string(), "2026-06-30");
    assert_eq!(r.rows[0].balance, 600);
    Ok(())
}

#[test]
fn coverage_survives_selected_workbook_and_print() -> anyhow::Result<()> {
    use calamine::{Reader, open_workbook_auto_from_rs};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct");
    let mut r = ledger::review_paths(&[dir.join("가상상사-계정별원장.xlsx"), dir.join("가상상사-초기이월.xlsx")])?;
    r.coverage = vec!["시산표 <대조> 확인 필요".into(), "이월 차액 100원".into()];
    let keys = ["108:000007".into()];
    let (bytes, _) = ledger::ledger_xlsx(&r, &keys)?;
    let mut w = open_workbook_auto_from_rs(std::io::Cursor::new(bytes))?;
    let first = w.worksheet_range_at(0).unwrap()?;
    let cells = first.cells().map(|(_, _, v)| v.to_string()).collect::<Vec<_>>().join(" ");
    for note in &r.coverage {
        assert!(cells.contains(note), "{cells}");
    }
    let html = ledger::print_page(&r, &keys)?;
    assert!(html.contains("시산표 &lt;대조&gt; 확인 필요") && html.contains("이월 차액 100원"));
    Ok(())
}

// Match the extension's two workbook headers and use the desktop's two file entry points.
fn helper_books(start: &str, end: &str, postings: bool, helper_opening: bool) -> anyhow::Result<[Workbook; 2]> {
    let mut w = Workbook::new();
    let s = w.add_worksheet();
    let term = if start == "2026-10-20" { 1 } else { 16 };
    let fields = [
        "Taxass 원장 v1".to_owned(),
        "업체코드 : 7000001".into(),
        format!("기수 : {term}"),
        format!("회계기간 : {start} ~ {end}"),
    ];
    s.write_string(0, 0, "계정별 원장")?.write_row(0, 1, fields.clone())?;
    s.write_string(1, 0, format!("조회기간 : {start} ~ {end}"))?;
    s.write_string(2, 0, "회사명 : 가상")?;
    s.write_string(3, 0, "계정과목 : [108]외상매출금")?;
    s.write_row(4, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
    s.write_row(5, 0, ["", "전기이월", "", "", "5000", "0", "5000"])?;
    if postings {
        s.write_row(6, 0, ["2026-10-21", "매출", "7", "갑", "700", "0", "5700"])?;
        s.write_row(7, 0, ["2026-11-04", "입금", "7", "갑", "0", "200", "5500"])?;
    }
    let mut o = Workbook::new();
    let s = o.add_worksheet();
    s.write_string(0, 0, if helper_opening { "거래처별 초기이월" } else { "수동 이월표" })?;
    if helper_opening {
        s.write_row(0, 1, fields)?;
    }
    s.write_row(1, 0, ["회사명 : 가상", "년도 : 2026"])?;
    s.write_row(2, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
    s.write_row(3, 0, ["7", "갑", "10800", "외상매출금", "5000"])?;
    Ok([w, o])
}

fn compare_reopened_helper(
    start: &str,
    end: &str,
    postings: bool,
    expected_end: &str,
    expected_buckets: [i64; 4],
) -> anyhow::Result<()> {
    let mut books = helper_books(start, end, postings, true)?;
    let paths = ["ledger", "opening"].map(|kind| {
        std::env::temp_dir().join(format!("taxass-reopen-{}-{start}-{end}-{postings}-{kind}.xlsx", std::process::id()))
    });
    for (book, path) in books.iter_mut().zip(&paths) {
        book.save(path)?;
    }
    let request = DirectReview {
        company: "가상".into(),
        company_code: "7000001".into(),
        gisu: if start == "2026-10-20" { 1 } else { 16 },
        start: start.parse()?,
        end: end.parse()?,
        cutoff: None,
    };
    let direct = ledger::review_direct_paths(&paths, &request);
    let reopened = ledger::review_paths(&paths);
    for path in &paths {
        std::fs::remove_file(path)?;
    }
    for report in [direct?, reopened?] {
        assert_eq!(report.period.start, request.start);
        assert_eq!(report.period.end.to_string(), expected_end);
        let [row] = report.rows.as_slice() else { panic!("한 거래처여야 함") };
        assert_eq!(row.balance, expected_buckets.iter().sum::<i64>());
        assert_eq!(row.buckets, expected_buckets);
    }
    Ok(())
}

#[test]
fn reopened_helper_fiscal_year_uses_last_posting_month_and_same_buckets() -> anyhow::Result<()> {
    compare_reopened_helper("2026-10-01", "2027-09-30", true, "2026-11-30", [5000, 0, 700, -200])
}

#[test]
fn reopened_helper_short_first_term_uses_last_posting_month() -> anyhow::Result<()> {
    compare_reopened_helper("2026-10-20", "2026-12-31", true, "2026-11-30", [5000, 0, 700, -200])
}

#[test]
fn reopened_helper_without_postings_uses_fiscal_end() -> anyhow::Result<()> {
    for (start, end) in [("2026-10-01", "2027-09-30"), ("2026-10-20", "2026-12-31")] {
        compare_reopened_helper(start, end, false, end, [5000, 0, 0, 0])?;
    }
    Ok(())
}

#[test]
fn a_short_manual_range_needs_more_than_a_helper_looking_ledger() -> anyhow::Result<()> {
    let [mut w, mut o] = helper_books("2026-10-20", "2026-12-31", true, false)?;
    let e = ledger::review_files(vec![w.save_to_buffer()?, o.save_to_buffer()?]).err().expect("부분 원장이 통과함");
    assert!(e.to_string().contains("업체코드·기수"), "{e}");
    Ok(())
}

#[test]
fn direct_rejects_prior_year_openings_even_if_the_total_matches() -> anyhow::Result<()> {
    let [mut w, mut o] = helper_books("2026-01-01", "2026-12-31", true, true)?;
    w.worksheet_from_index(0)?.write_string(7, 2, "8")?.write_string(7, 3, "을")?;
    let request = DirectReview {
        company: "가상".into(),
        company_code: "7000001".into(),
        gisu: 16,
        start: "2026-01-01".parse()?,
        end: "2026-12-31".parse()?,
        cutoff: None,
    };
    let paths =
        ["w", "o"].map(|k| std::env::temp_dir().join(format!("taxass-audit-a1-{}-{k}.xlsx", std::process::id())));
    w.save(&paths[0])?;
    let balances = |report: &ledger::Report| {
        report.rows.iter().map(|r| (r.vendor.name.clone(), r.balance)).collect::<std::collections::BTreeMap<_, _>>()
    };
    o.worksheet_from_index(0)?.write_string(3, 4, "3000")?.write_row(
        4,
        0,
        ["8", "을", "10800", "외상매출금", "2000"],
    )?;
    o.save(&paths[1])?;
    let correct = ledger::review_direct_paths(&paths, &request)?;
    assert_eq!(balances(&correct), [("갑".into(), 3700), ("을".into(), 1800)].into());
    correct.check_output()?;
    o.worksheet_from_index(0)?
        .write_string(1, 1, "년도 : 2025")?
        .write_string(3, 4, "1000")?
        .write_string(4, 4, "4000")?;
    o.save(&paths[1])?;
    let mixed = ledger::review_direct_paths(&paths, &request);
    let manual = ledger::review_paths(&paths);
    for path in paths {
        std::fs::remove_file(path)?;
    }
    assert!(mixed.is_err(), "이전 연도 초기이월로 저장 가능한 대조가 만들어짐");
    assert!(manual.is_err());
    Ok(())
}

#[test]
fn reimported_helper_needs_matching_company_term_and_entire_query() -> anyhow::Result<()> {
    let short = "2026-10-20";
    let end = "2026-12-31";
    let pair = |column: u16, value: &str| -> anyhow::Result<_> {
        let [mut w, mut o] = helper_books(short, end, true, true)?;
        o.worksheet_from_index(0)?.write_string(0, column, value)?;
        Ok(vec![w.save_to_buffer()?, o.save_to_buffer()?])
    };
    for (column, value) in [(2, "업체코드 : 7000002"), (3, "기수 : 2"), (4, "회계기간 : 2026-01-01 ~ 2026-12-31")]
    {
        assert!(ledger::review_files(pair(column, value)?).is_err());
    }
    let [mut w, mut o] = helper_books(short, end, true, true)?;
    w.worksheet_from_index(0)?.write_string(1, 0, "조회기간 : 2026-10-21 ~ 2026-11-30")?;
    assert!(ledger::review_files(vec![w.save_to_buffer()?, o.save_to_buffer()?]).is_err());
    Ok(())
}

#[test]
fn only_legacy_short_helper_reimports_need_the_new_helper() -> anyhow::Result<()> {
    let legacy = |start: &str, end: &str| -> anyhow::Result<_> {
        let [mut w, mut o] = helper_books(start, end, true, true)?;
        for book in [&mut w, &mut o] {
            for column in 1..=4 {
                book.worksheet_from_index(0)?.clear_cell(0, column);
            }
        }
        Ok(vec![w.save_to_buffer()?, o.save_to_buffer()?])
    };
    let error = ledger::review_files(legacy("2026-10-20", "2026-12-31")?).err().expect("기수가 없는 짧은 원장");
    assert!(error.to_string().contains("도우미 0.11.6으로 다시 받으세요"), "{error}");
    let full = ledger::review_files(legacy("2026-10-01", "2027-09-30")?)?;
    assert_eq!(full.period.start.to_string(), "2026-10-01");
    assert_eq!(full.period.end.to_string(), "2026-11-30");
    Ok(())
}

#[test]
fn selected_company_code_term_and_range_must_match_both_files() -> anyhow::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct");
    let pair = [dir.join("가상상사-계정별원장-9월말.xlsx"), dir.join("가상상사-초기이월-9월말.xlsx")];
    let correct = DirectReview {
        company: "가상상사".into(),
        company_code: "7000001".into(),
        gisu: 45,
        start: "2026-10-01".parse()?,
        end: "2027-09-30".parse()?,
        cutoff: None,
    };
    let good = ledger::review_direct_paths(&pair, &correct)?;
    good.check_output()?;
    for request in [
        DirectReview { company_code: "7000002".into(), ..correct.clone() },
        DirectReview { gisu: 44, ..correct.clone() },
        DirectReview { end: "2027-06-30".parse()?, ..correct },
    ] {
        assert!(ledger::review_direct_paths(&pair, &request).is_err());
    }
    let start = "2026-10-01";
    let end = "2027-09-30";
    let request = DirectReview {
        company: "가상".into(),
        company_code: "7000001".into(),
        gisu: 16,
        start: start.parse()?,
        end: end.parse()?,
        cutoff: Some("2026-11-30".parse()?),
    };
    let paths =
        ["w", "o"].map(|k| std::env::temp_dir().join(format!("taxass-a1-boundary-{}-{k}.xlsx", std::process::id())));
    for (row, col, value) in [(1, 0, "조회기간 : 2026-10-20 ~ 2026-12-31"), (6, 0, "2026-09-30"), (7, 0, "2027-10-01")]
    {
        let [mut w, mut o] = helper_books(start, end, true, true)?;
        w.worksheet_from_index(0)?.write_string(row, col, value)?;
        w.save(&paths[0])?;
        o.save(&paths[1])?;
        assert!(ledger::review_direct_paths(&paths, &request).is_err(), "{value}");
        assert!(ledger::review_paths(&paths).is_err(), "{value}");
    }
    for path in paths {
        std::fs::remove_file(path)?;
    }
    Ok(())
}
