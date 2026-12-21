use super::{Dates, RawBook, SheetLayout, label_value, period_field};
use anyhow::{Context, Result, ensure};

#[derive(PartialEq, Eq)]
pub(super) struct Scope<'a> {
    pub code: &'a str,
    pub term: u32,
    pub dates: Dates,
}

pub(super) fn scope<'a>(book: &'a RawBook, layouts: &[SheetLayout]) -> Result<Option<Scope<'a>>> {
    let tables = book.iter().zip(layouts).filter(|(_, l)| l.table);
    let mut found = None;
    let mut count = 0;
    for (sheet, _) in tables {
        count += 1;
        let Some(row) = sheet.rows.first() else { continue };
        let text = |i: usize| row.get(i).and_then(calamine::DataType::get_string);
        if text(1) != Some("Taxass 원장 v1") {
            continue;
        }
        let field = |i, label| text(i).and_then(label_value).filter(|(k, _)| *k == label).map(|(_, v)| v);
        let code = field(2, "업체코드").filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
        let term = field(3, "기수").and_then(|s| s.parse::<u32>().ok()).filter(|t| *t != 0);
        let dates = field(4, "회계기간").and_then(period_field);
        found = Some(Scope {
            code: code.context("직접 받은 파일에 올바른 업체코드가 없습니다.")?,
            term: term.context("직접 받은 파일에 올바른 기수가 없습니다.")?,
            dates: dates.context("직접 받은 파일에 올바른 회계기간이 없습니다.")?,
        });
    }
    ensure!(found.is_none() || count == 1, "직접 받은 파일의 자료 탭이 하나가 아닙니다.");
    Ok(found)
}
