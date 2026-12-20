use ledger::DirectReview;
use rust_xlsxwriter::Workbook;
use std::path::Path;

#[test]
fn direct_print_pair_keeps_fiscal_dates_accounts_and_closing_balances() -> anyhow::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct");
    for (suffix, from, to) in [("", "2026-01-01", "2026-12-31"), ("-9월말", "2026-10-01", "2027-09-30")] {
        let request =
            DirectReview { company: "가상상사".into(), start: from.parse()?, end: to.parse()?, cutoff: None };
        let paths = [dir.join(format!("가상상사-계정별원장{suffix}.xlsx")), dir.join("가상상사-초기이월.xlsx")];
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
    s.write_row(0, 0, ["회사명 : 가상상사", "년도 : 2026"])?;
    s.write_row(1, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
    s.write_row(2, 0, ["000007", "가상&상회", "10800", "외상매출금", "5000"])?;
    s.write_row(3, 0, ["000007", "가상&상회", "25300", "미지급금", "2000"])?;
    let report = ledger::review_files(vec![ledger, opening.save_to_buffer()?])?;
    let [gap] = report.unassigned.as_slice() else { panic!("{:?}", report.unassigned.len()) };
    assert_eq!(gap.name, "거래처 없음");
    assert_eq!((gap.transaction.debit, gap.transaction.credit), (0, 1000));
    assert_eq!(gap.transaction.date, report.period.start);
    assert!(report.coverage.iter().any(|c| c.contains("미지급금(1000원)")), "{:?}", report.coverage);
    assert_eq!(report.balances.values().copied().collect::<Vec<_>>(), [5500, 3400]);
    let credit = report.rows.iter().find(|r| !r.vendor.account.debit_normal()).unwrap();
    assert_eq!((credit.vendor.opening, credit.balance), (2000, 2400));
    report.check_output()?;
    Ok(())
}
