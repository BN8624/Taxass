//! 건별 자료 표를 읽고 결과를 엑셀로 쓴다.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto, open_workbook_auto_from_rs};
use rust_xlsxwriter::Workbook;

use crate::parse::Cell;
use crate::run::{OUTPUT_HEADER, OUTPUT_SHEET, OutCell, Output};

/// 첫 행을 머리글로 쓰는 표. 모든 칸이 빈 행은 들어 있지 않다.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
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
        Self { headers, rows }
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
    for name in names {
        let range = book.worksheet_range(&name).map_err(|e| format!("시트를 읽을 수 없습니다: {e}"))?;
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
    found.map(|(_, table)| table).ok_or_else(|| "날짜·금액 열이 있는 자료 시트를 찾을 수 없습니다.".into())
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
