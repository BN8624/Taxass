use anyhow::Result;
use rust_xlsxwriter::Workbook;

pub fn book(opening: bool, names: &[Option<&str>], cover: bool) -> Result<Vec<u8>> {
    let mut book = Workbook::new();
    if cover {
        let s = book.add_worksheet();
        s.set_name("안내")?;
        s.write_string(0, 0, "회사명 : 예시회사")?;
    }
    for (i, company) in names.iter().enumerate() {
        let sheet = book.add_worksheet();
        sheet.set_name(format!("자료{}", i + 1))?;
        let code = if i == 0 { "108" } else { "112" };
        if let Some(name) = company {
            sheet.write_string(0, 0, format!("회사명 : {name}"))?;
        }
        if opening {
            sheet.write_string(0, 1, "년도 : 2026년")?;
            sheet.write_row(1, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
            sheet.write_row(2, 0, ["000001", "상점", code, "매출채권", "10"])?;
        } else {
            sheet.write_string(0, 1, "2026.01.01 ~ 2026.11.30")?;
            sheet.write_string(1, 0, format!("계정과목 : [{code}]매출채권"))?;
            sheet.write_row(2, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
            sheet.write_row(3, 0, ["", "전기이월", "", "", "10", "", "10"])?;
            sheet.write_row(4, 0, ["11-01", "판매", "000001", "상점", "100", "", "110"])?;
        }
    }
    Ok(book.save_to_buffer()?)
}
