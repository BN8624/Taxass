// Synthetic account/opening workbooks. Leaf names in diagnostics must work in either input order.
use anyhow::Result;
use ledger::{Report, ledger_xlsx, print_page, review_files};
use rust_xlsxwriter::Workbook;

#[path = "support/company_books.rs"]
mod company_books;
use company_books::book;

fn review(ledger: &[Option<&str>], opening: &[Option<&str>], cover: bool) -> Result<Report> {
    review_files(vec![book(true, opening, cover)?, book(false, ledger, cover)?])
}

#[test]
fn refuses_mixed_companies_in_either_data_workbook() -> Result<()> {
    let aa = [Some("갑"), Some("갑")];
    let ab = [Some("갑"), Some("을")];
    for (l, o) in [(&ab, &aa), (&aa, &ab)] {
        let reason = review(l, o, false).err().expect("다른 회사의 탭을 합쳐서는 안 됩니다").to_string();
        assert!(reason.contains("자료2") && reason.contains("회사"), "{reason}");
    }
    Ok(())
}

#[test]
fn unlabeled_tab_can_be_previewed_but_not_output_without_confirmation() -> Result<()> {
    let aa = [Some("갑"), Some("갑")];
    let an = [Some("갑"), None];
    for (l, o) in [(&aa, &an), (&an, &aa)] {
        let mut report = review(l, o, false)?;
        assert_eq!(report.company, "갑");
        assert_eq!(report.rows.iter().map(|r| r.balance).sum::<i64>(), 220);
        let keys = vec!["112:000001".to_owned()];
        assert!(ledger_xlsx(&report, &keys).is_err(), "미확인 자료 엑셀 저장");
        assert!(print_page(&report, &keys).is_err(), "미확인 자료 인쇄");
        assert_eq!(report.unmarked_sheets().len(), 1);
        report.confirm_company()?;
        assert!(ledger_xlsx(&report, &keys)?.0.starts_with(b"PK"));
        assert!(print_page(&report, &keys)?.contains("갑"));
    }
    Ok(())
}

#[test]
fn a_cover_is_neither_a_data_company_nor_a_confirmation_requirement() -> Result<()> {
    let aa = [Some("갑"), Some("갑")];
    let report = review(&aa, &aa, true)?;
    assert_eq!(report.company, "갑");
    let keys = vec!["112:000001".to_owned()];
    assert!(ledger_xlsx(&report, &keys).is_ok());
    assert!(print_page(&report, &keys).is_ok());
    assert!(review(&[None, None], &[None, None], true).is_err());
    Ok(())
}

#[test]
fn zero_opening_template_can_identify_an_unmarked_ledger_after_confirmation() -> Result<()> {
    let mut opening = Workbook::new();
    let sheet = opening.add_worksheet();
    sheet.write_string(0, 0, "회사명 : 갑")?;
    sheet.write_string(0, 1, "년도 : 2026년")?;
    sheet.write_row(1, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
    let mut ledger = Workbook::new();
    let sheet = ledger.add_worksheet();
    sheet.write_string(0, 0, "2026.01.01 ~ 2026.11.30")?;
    sheet.write_string(1, 0, "계정과목 : [108]매출채권")?;
    sheet.write_row(2, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
    sheet.write_row(3, 0, ["11-01", "판매", "000001", "상점", "100", "", "100"])?;
    let report = review_files(vec![opening.save_to_buffer()?, ledger.save_to_buffer()?])?;
    assert_eq!(report.company, "갑");
    assert!(report.needs_company_confirmation());
    assert_eq!(report.unmarked_sheets().len(), 1);
    Ok(())
}

#[test]
fn approval_is_bound_to_the_original_pair_even_after_a_save_dialog() -> Result<()> {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("taxass-ledger-source-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let (ledger, opening) = (dir.join("계정원장.xlsx"), dir.join("이월명세.xlsx"));
    let aa = [Some("갑"), Some("갑")];
    let an = [Some("갑"), None];
    let mut bytes = book(false, &an, false)?;
    let mut changed = book(false, &[None, Some("갑")], false)?;
    let size = bytes.len().max(changed.len());
    bytes.resize(size, 0);
    changed.resize(size, 0);
    fs::write(&ledger, &bytes)?;
    fs::write(&opening, book(true, &aa, false)?)?;
    let paths = [&opening, &ledger];
    let mut report = ledger::review_paths(&paths)?;
    assert_eq!(report.unmarked_sheets(), ["계정원장.xlsx / 자료2"]);
    let keys = vec!["112:000001".to_owned()];
    let mtime = fs::metadata(&ledger)?.modified()?;
    report.confirm_company()?;
    assert!(report.check_output().is_ok());
    // The save dialog may remain open while Excel replaces the source.
    fs::write(&ledger, changed)?;
    fs::File::options().write(true).open(&ledger)?.set_modified(mtime)?;
    assert!(report.check_output().is_err());
    assert!(ledger_xlsx(&report, &keys).is_err());
    assert!(print_page(&report, &keys).is_err());
    // Restoring the file doesn't revive an approval already revoked.
    fs::write(&ledger, bytes)?;
    assert!(report.confirm_company().is_err());
    let mut fresh = ledger::review_paths(&paths)?;
    assert!(fresh.needs_company_confirmation());
    fresh.confirm_company()?;
    assert!(print_page(&fresh, &keys)?.contains("갑"));
    fs::write(&opening, book(true, &[Some("갑"), Some("을")], false)?)?;
    let msg = ledger::review_paths(&paths).err().expect("다른 회사 초기이월 거절").to_string();
    assert!(msg.contains("이월명세.xlsx") && msg.contains("자료2"), "{msg}");
    fs::remove_dir_all(dir)?;
    Ok(())
}
