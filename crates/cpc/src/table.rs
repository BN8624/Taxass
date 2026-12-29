//! 건별 자료 표를 읽고 결과를 엑셀로 쓴다.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto, open_workbook_auto_from_rs};
use chrono::NaiveDate;
use rust_xlsxwriter::Workbook;

use crate::parse::{Cell, DateOrder, parse_date};
use crate::run::{OUTPUT_HEADER, OUTPUT_SHEET, OutCell, Output};

/// 첫 행을 머리글로 쓰는 표. 모든 칸이 빈 행은 들어 있지 않다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    /// 머리글 위에 적힌 조회기간. 하나로 정해지지 않으면 None. [CPC-D02]
    pub period: Option<(NaiveDate, NaiveDate)>,
}

static EMPTY: Cell = Cell::Empty;

impl Table {
    pub fn cell<'a>(&self, row: &'a [Cell], col: usize) -> &'a Cell {
        row.get(col).unwrap_or(&EMPTY)
    }

    pub(crate) fn source_columns(&self) -> Result<(usize, usize), &'static str> {
        let find = |exact: &str, parts: &[&str]| {
            let keys = self.headers.iter().map(|h| crate::js::trim(h));
            keys.clone()
                .position(|k| k == exact)
                .or_else(|| keys.clone().position(|k| parts.iter().any(|p| k.contains(p))))
        };
        let date = find("전표일자", &["일자", "날짜"])
            .ok_or("날짜 열을 찾을 수 없습니다. 필요 열 이름: 전표일자 또는 일자/날짜 포함")?;
        let amount = find("합계", &["합계", "금액"])
            .ok_or("금액 열을 찾을 수 없습니다. 필요 열 이름: 합계 또는 합계/금액 포함")?;
        if date == amount {
            return Err("날짜와 금액을 구분하는 두 열이 필요합니다.");
        }
        Ok((date, amount))
    }

    /// 머리글 이름은 SheetJS `sheet_to_json`과 같게 붙인다: 빈 칸은 `__EMPTY`, 중복은 `_1`, `_2`…
    pub fn from_grid(grid: Vec<Vec<Cell>>) -> Self {
        let mut it = grid.into_iter();
        let Some(header_row) = it.next() else { return Self::default() };
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut headers = Vec::with_capacity(header_row.len());
        for cell in &header_row {
            let base = match cell {
                Cell::Empty => "__EMPTY".to_string(),
                Cell::Text(s) | Cell::Error(s) => s.clone(),
                Cell::Number(v) | Cell::Date(v) => format_number(*v),
                Cell::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
            };
            let name = match seen.get(&base).copied() {
                None => {
                    seen.insert(base.clone(), 1);
                    base
                }
                Some(mut counter) => {
                    let mut candidate;
                    loop {
                        candidate = format!("{base}_{counter}");
                        counter += 1;
                        if !seen.contains_key(&candidate) {
                            break;
                        }
                    }
                    seen.insert(base, counter);
                    seen.insert(candidate.clone(), 1);
                    candidate
                }
            };
            headers.push(name);
        }
        let rows = it.filter(|r| r.iter().any(|c| !c.is_empty())).collect();
        Self { headers, rows, period: None }
    }
}

fn format_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { format!("{}", v as i64) } else { v.to_string() }
}

fn to_cell(d: &Data) -> Cell {
    match d {
        Data::Empty => Cell::Empty,
        Data::Error(error) => Cell::Error(error.to_string()),
        Data::Int(i) => Cell::Number(*i as f64),
        Data::Float(f) => Cell::Number(*f),
        // 통합 문서의 기준일(1900·1904)을 반영한 날짜를 공통 일련번호로 바꾼다.
        Data::DateTime(dt) => {
            let epoch = chrono::NaiveDate::from_ymd_opt(1899, 12, 30).unwrap();
            Cell::Date(dt.as_datetime().map_or(f64::NAN, |date| (date.date() - epoch).num_days() as f64))
        }
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => Cell::Text(s.clone()),
        Data::Bool(b) => Cell::Bool(*b),
    }
}

/// `.xlsx`·`.xlsm`·`.xls`의 첫 시트를 읽는다.
pub fn read_first_sheet(path: &Path) -> Result<Table, String> {
    let mut wb = open_workbook_auto(path).map_err(|e| format!("엑셀 파일을 열 수 없습니다: {e}"))?;
    let name = wb.sheet_names().first().cloned().ok_or("엑셀에 시트가 없습니다.")?;
    let range = wb.worksheet_range(&name).map_err(|e| format!("시트를 읽을 수 없습니다: {e}"))?;
    let grid = range.rows().map(|r| r.iter().map(to_cell).collect()).collect();
    Ok(Table::from_grid(grid))
}

pub(crate) fn source_sheet(bytes: &[u8]) -> Result<Table, String> {
    let mut book =
        open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|e| format!("엑셀 파일을 열 수 없습니다: {e}"))?;
    let names = book.sheet_names();
    let single = names.len() == 1;
    let mut found = None;
    for name in &names {
        let range = book.worksheet_range(name).map_err(|e| format!("시트를 읽을 수 없습니다: {e}"))?;
        let mut rows = range.rows().map(|r| r.iter().map(to_cell).collect());
        let mut table = Table::from_grid(rows.next().into_iter().collect());
        if !single && table.source_columns().is_err() {
            continue;
        }
        if let Some((prev, _)) = found {
            return Err(format!("자료 시트가 둘 이상입니다({prev}, {name}). 한 시트만 담은 원본을 선택하세요."));
        }
        table.rows = rows.filter(|r: &Vec<Cell>| r.iter().any(|c| !c.is_empty())).collect();
        found = Some((name, table));
    }
    // 첫 줄이 머리글인 시트가 없을 때만 조회기간 같은 머리말 아래의 머리글을 찾는다.
    if found.as_ref().is_none_or(|(_, table)| table.source_columns().is_err()) {
        let mut below = vec![];
        for name in &names {
            let range = book.worksheet_range(name).map_err(|e| format!("시트를 읽을 수 없습니다: {e}"))?;
            let grid: Vec<Vec<Cell>> = range.rows().map(|r| r.iter().map(to_cell).collect()).collect();
            let head = (1..grid.len().min(PREFACE + 1))
                .find(|&i| Table::from_grid(vec![grid[i].clone()]).source_columns().is_ok());
            if let Some(i) = head {
                let period = preface_period(&grid[..i]);
                below.push((name, Table { period, ..Table::from_grid(grid[i..].to_vec()) }));
            }
        }
        if let [(a, _), (b, _), ..] = below.as_slice() {
            return Err(format!("자료 시트가 둘 이상입니다({a}, {b}). 한 시트만 담은 원본을 선택하세요."));
        }
        found = below.pop().or(found);
    }
    if let Some((_, table)) = &mut found
        && let Ok((date, _)) = table.source_columns()
        && uses_1904(bytes)
    {
        for cell in table.rows.iter_mut().filter_map(|r| r.get_mut(date)) {
            // 날짜 서식이 붙은 칸은 to_cell에서 이미 맞췄다. `YYYYMMDD` 숫자는 일련번호가 아니다.
            if let Cell::Number(v) = cell
                && *v < 10_000_000.0
            {
                *v += 1462.0;
            }
        }
    }
    found.map(|(_, table)| table).ok_or_else(|| "날짜·금액 열이 있는 자료 시트를 찾을 수 없습니다.".into())
}

/// 머리글 위로 볼 줄 수
const PREFACE: usize = 10;

fn preface_period(rows: &[Vec<Cell>]) -> Option<(NaiveDate, NaiveDate)> {
    static RANGE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        let day = r"([0-9]{4}\s*[./년-]\s*[0-9]{1,2}\s*[./월-]\s*[0-9]{1,2})\s*일?";
        regex::Regex::new(&format!(r"{day}\s*[~～]\s*{day}")).unwrap()
    });
    let read = |text: &str| {
        let plain: String = text.replace(['년', '월', '.', '/'], "-").split_whitespace().collect();
        parse_date(&Cell::Text(plain), DateOrder::Mdy)
    };
    let mut found = None;
    for row in rows {
        let text = |cell: &Cell| match cell {
            Cell::Date(_) => parse_date(cell, DateOrder::Mdy).map(|d| d.to_string()),
            Cell::Text(s) => Some(s.clone()),
            _ => None,
        };
        let line = row.iter().filter_map(text).collect::<Vec<_>>().join(" ");
        for hit in RANGE.captures_iter(&line) {
            let range = (read(&hit[1])?, read(&hit[2])?);
            if range.0 > range.1 || found.is_some_and(|old| old != range) {
                return None;
            }
            found = Some(range);
        }
    }
    found
}

/// 통합 문서가 1904 기준일을 쓰는지. calamine은 날짜 서식 없는 숫자에 기준일을 알려 주지 않는다.
fn uses_1904(bytes: &[u8]) -> bool {
    use std::io::Read;
    static FLAG: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"<(?:\w+:)?workbookPr\b[^>]*\bdate1904\s*=\s*["'](?:1|true)["']"#).unwrap()
    });
    if bytes.starts_with(b"PK") {
        let mut xml = String::new();
        return zip::ZipArchive::new(Cursor::new(bytes))
            .ok()
            .and_then(|mut z| z.by_name("xl/workbook.xml").ok()?.read_to_string(&mut xml).ok())
            .is_some_and(|_| FLAG.is_match(&xml));
    }
    let Ok(mut file) = cfb::CompoundFile::open(Cursor::new(bytes)) else { return false };
    let mut data = Vec::new();
    if !["Workbook", "Book"]
        .iter()
        .any(|name| file.open_stream(name).is_ok_and(|mut s| s.read_to_end(&mut data).is_ok()))
    {
        return false;
    }
    biff_1904(&data)
}

/// xls: 첫 묶음(통합 문서 정보)이 끝나기 전의 DATEMODE(0x0022) 레코드
fn biff_1904(mut data: &[u8]) -> bool {
    while let [a, b, c, d, rest @ ..] = data {
        let (kind, len) = (u16::from_le_bytes([*a, *b]), usize::from(u16::from_le_bytes([*c, *d])));
        match kind {
            0x0022 => return rest.first() == Some(&1),
            0x000A => return false,
            _ => data = rest.get(len..).unwrap_or_default(),
        }
    }
    false
}

/// 결과를 `매출자료 & 매입자료` 시트 하나짜리 엑셀로 저장한다.
pub fn write_output(path: &Path, out: &Output) -> Result<(), String> {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name(OUTPUT_SHEET).map_err(|e| e.to_string())?;
    for (c, h) in OUTPUT_HEADER.iter().enumerate() {
        ws.write_string(0, c as u16, *h).map_err(|e| e.to_string())?;
    }
    for (r, row) in out.rows.iter().enumerate() {
        let r = (r + 1) as u32;
        for (c, cell) in row.iter().enumerate() {
            let c = c as u16;
            match cell {
                OutCell::Int(v) => {
                    ws.write_number(r, c, *v as f64).map_err(|e| e.to_string())?;
                }
                OutCell::Text(s) if !s.is_empty() => {
                    ws.write_string(r, c, s).map_err(|e| e.to_string())?;
                }
                OutCell::Text(_) | OutCell::None => {}
            }
        }
    }
    wb.save(path).map_err(|e| format!("결과 엑셀을 저장할 수 없습니다: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Cell {
        Cell::Text(s.into())
    }

    #[test]
    fn excel_error_is_not_a_confirmed_zero_amount() {
        use crate::parse::parse_amount;
        assert!(parse_amount(&to_cell(&Data::Empty)).ok);
        assert!(!parse_amount(&to_cell(&Data::Error(calamine::CellErrorType::Value))).ok);
    }

    #[test]
    fn excel_date_respects_the_workbook_epoch() {
        use crate::parse::{DateOrder, parse_date};
        use calamine::{ExcelDateTime, ExcelDateTimeType};
        // 2024-01-05를 기준일이 다른 두 통합 문서에서 읽는다.
        for (serial, is_1904) in [(45296.75, false), (43834.75, true)] {
            let date = ExcelDateTime::new(serial, ExcelDateTimeType::DateTime, is_1904);
            let cell = to_cell(&Data::DateTime(date));
            assert_eq!(parse_date(&cell, DateOrder::Mdy).unwrap().to_string(), "2024-01-05");
        }
    }

    #[test]
    fn plain_serial_dates_follow_the_workbook_epoch() {
        use crate::parse::{DateOrder, parse_date};
        use std::io::{Read, Write};
        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.write_row(0, 0, ["전표일자", "합계"]).unwrap();
        for (r, date) in [43834.0, 20240105.0].into_iter().enumerate() {
            ws.write_row(r as u32 + 1, 0, [date, 10_000.0]).unwrap();
        }
        let date_cell = rust_xlsxwriter::Format::new().set_num_format("yyyy-mm-dd");
        ws.write_number_with_format(3, 0, 43834.0, &date_cell).unwrap();
        let plain = wb.save_to_buffer().unwrap();
        assert!(!uses_1904(&plain));
        let mut from = zip::ZipArchive::new(Cursor::new(plain)).unwrap();
        let mut to = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..from.len() {
            let mut part = from.by_index(i).unwrap();
            let name = part.name().unwrap().to_string();
            let mut body = Vec::new();
            part.read_to_end(&mut body).unwrap();
            if name == "xl/workbook.xml" {
                let xml = String::from_utf8(body).unwrap();
                body = xml.replacen("<workbookPr ", "<workbookPr date1904=\"1\" ", 1).into_bytes();
            }
            to.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            to.write_all(&body).unwrap();
        }
        let table = source_sheet(&to.finish().unwrap().into_inner()).unwrap();
        for row in &table.rows {
            assert_eq!(parse_date(&row[0], DateOrder::Mdy).unwrap().to_string(), "2024-01-05");
        }
        assert_eq!(table.rows[0][1], Cell::Number(10_000.0), "금액은 옮기지 않는다");
    }

    #[test]
    fn xls_epoch_record_is_read_from_the_workbook_part_only() {
        let bof = [0x09, 0x08, 2, 0, 0, 6];
        let mode = |v: u8| [0x22, 0, 2, 0, v, 0];
        let end = [0x0A, 0, 0, 0];
        assert!(biff_1904(&[&bof[..], &mode(1), &end].concat()));
        assert!(!biff_1904(&[&bof[..], &mode(0), &end].concat()));
        assert!(!biff_1904(&[&bof[..], &end, &mode(1)].concat()));
        assert!(!biff_1904(&[0x22, 0, 2]));
    }

    #[test]
    fn a_period_above_the_headers_is_read_only_when_it_is_certain() {
        let read = |preface: &[&[&str]]| {
            let mut wb = Workbook::new();
            let ws = wb.add_worksheet();
            for (r, row) in preface.iter().enumerate() {
                ws.write_row(r as u32, 0, row.iter().copied()).unwrap();
            }
            let r = preface.len() as u32;
            ws.write_row(r, 0, ["전표일자", "합계"]).unwrap();
            ws.write_row(r + 1, 0, ["2026-07-05", "1000"]).unwrap();
            source_sheet(&wb.save_to_buffer().unwrap()).unwrap()
        };
        let day = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let third = Some((day(7, 1), day(9, 30)));
        for title in [
            &["조회기간", "2026-07-01 ~ 2026-09-30"][..],
            &["조회기간: 2026년 7월 1일 ~ 2026년 9월 30일"],
            &["2026.07.01", "~", "2026.09.30"],
        ] {
            let table = read(&[&["매입매출장"], title]);
            assert_eq!((table.period, table.rows.len()), (third, 1), "{title:?}");
        }
        assert_eq!(read(&[]).period, None);
        for unsure in [
            &[&["출력일 2026-10-02"][..]][..],
            &[&["2026-07-01 ~ 2026-13-30"]],
            &[&["2026-09-30 ~ 2026-07-01"]],
            &[&["2026-07-01 ~ 2026-09-30"], &["2026-07-01 ~ 2026-12-31"]],
        ] {
            assert_eq!(read(unsure).period, None, "{unsure:?}");
        }
    }

    #[test]
    fn header_names_like_sheetjs() {
        let table = Table::from_grid(vec![
            vec![t("합계"), Cell::Empty, t("합계"), Cell::Empty, t("합계_1")],
            vec![Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty],
            vec![t("x")],
        ]);
        assert_eq!(table.headers, ["합계", "__EMPTY", "합계_1", "__EMPTY_1", "합계_1_1"]);
        assert_eq!(table.rows.len(), 1, "빈 행은 건너뛴다");
    }
}
