use anyhow::Result;
use ledger::review_files;
use rust_xlsxwriter::Workbook;

const A: &str = "회사명 : 갑";
const B: &str = "회사명 : 을";
const NOV: &str = "2026.01.01 ~ 2026.11.30";
const JAN: &str = "2026.01.01 ~ 2026.01.31";
const COLS: [&str; 7] = ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"];
const OPEN: [&str; 5] = ["코드", "거래처명", "코드", "계정과목", "금액"];

fn ledger(sheets: &[(&str, &str)], repeated: Option<&str>, cover: bool) -> Result<Vec<u8>> {
    let mut w = Workbook::new();
    if cover {
        w.add_worksheet().set_name("안내")?.write_string(0, 0, JAN)?;
    }
    for (i, (company, period)) in sheets.iter().enumerate() {
        let s = w.add_worksheet();
        s.set_name(format!("거래{}", i + 1))?;
        s.write_string(0, 0, "계정별 원장")?;
        s.write_string(1, 0, *period)?;
        s.write_string(12, 0, *company)?;
        s.write_string(13, 0, format!("계정과목 : [{}] 채권", 108 + i))?;
        s.write_row(14, 0, COLS)?;
        s.write_row(15, 0, ["01-01", "회사명 : 적요속 상호", "000001", "상점", "20", "", "20"])?;
        if let Some(name) = repeated {
            s.write_string(16, 0, name)?;
            s.write_string(16, 6, "쪽 : 2 / 3")?;
            s.write_row(17, 0, COLS)?;
        }
        s.write_row(18, 0, ["11-01", "대금", "000001", "상점", "200", "", "220"])?;
    }
    Ok(w.save_to_buffer()?)
}
fn openings(name: &str, cover: bool, repeated: Option<&str>) -> Result<Vec<u8>> {
    let mut w = Workbook::new();
    if cover {
        w.add_worksheet().set_name("예시")?.write_string(0, 0, "연도 : 1999년")?;
    }
    let s = w.add_worksheet();
    s.set_name("이월자료")?;
    s.write_string(0, 0, "거래처별 초기이월")?;
    s.write_string(1, 0, "년도 : 2026년")?;
    s.write_string(12, 0, name)?;
    s.write_row(13, 0, OPEN)?;
    s.write_row(14, 0, ["000001", "상점", "108", "채권", "0"])?;
    if let Some(n) = repeated {
        s.write_string(15, 0, n)?;
        s.write_string(15, 4, "2 / 3")?;
        s.write_row(16, 0, OPEN)?;
        s.write_row(17, 0, ["000002", "회사명 : 거래처명", "108", "채권", "0"])?;
    }
    Ok(w.save_to_buffer()?)
}
#[test]
fn data_tabs_set_the_closing_date_and_opening_year() -> Result<()> {
    let r = review_files(vec![ledger(&[(A, NOV)], Some(A), true)?, openings(A, true, Some(A))?])?;
    assert_eq!(r.company, "갑");
    assert!(!r.needs_company_confirmation());
    assert_eq!(r.period.end.to_string(), "2026-11-30");
    assert_eq!(r.balances.values().sum::<i64>(), 220);
    Ok(())
}
#[test]
fn conflicting_declared_periods_name_both_data_tabs_and_ranges() -> Result<()> {
    let msg = review_files(vec![ledger(&[(A, NOV), (A, JAN)], None, false)?, openings(A, false, None)?])
        .err()
        .expect("기간 불일치")
        .to_string();
    for key in ["거래1", "거래2", "2026-01-31", "2026-11-30"] {
        assert!(msg.contains(key), "{msg}");
    }
    Ok(())
}
#[test]
fn different_companies_in_first_or_repeated_page_headers_block_both_workbooks() -> Result<()> {
    for (l, o) in [
        (ledger(&[(B, NOV)], None, false)?, openings(A, false, None)?),
        (ledger(&[(A, NOV)], Some(B), false)?, openings(A, false, None)?),
        (ledger(&[(A, NOV)], None, false)?, openings(A, false, Some(B))?),
    ] {
        let err = review_files(vec![l, o]).err().expect("회사 정보 충돌").to_string();
        assert!(err.contains("갑") && err.contains("을") && err.contains("회사"), "{err}");
    }
    Ok(())
}
