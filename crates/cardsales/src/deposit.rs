// 기간별 입금내역 세부내역 엑셀을 읽어 '통장 엑셀업로드' 양식으로 쓴다.
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use calamine::{Data, Range, Reader, Xls, Xlsx};
use chrono::NaiveDate;
use rust_xlsxwriter::{Color, Format, FormatAlign, FormatBorder, Workbook};

use crate::sheet::{cell_date, cell_text, required_number, save_new};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Deposit {
    pub date: NaiveDate,
    pub card: String,
    pub amount: i64,
    /// 매출건수. 사이트 요약과 맞출 때만 쓴다.
    pub sales: Option<i64>,
    /// 가맹점번호·계좌까지 포함한 원본 행(번호 제외). 겹친 날이 같은 자료인지 가릴 때만 쓴다.
    source: Vec<String>,
}

const DATE: &str = "입금일자";
const CARD: &str = "카드사";
const PAID: &str = "실입금";

pub(crate) fn parse(bytes: &[u8]) -> Result<Vec<Deposit>> {
    if bytes.starts_with(b"PK") { read(Xlsx::new(Cursor::new(bytes))?) } else { read(Xls::new(Cursor::new(bytes))?) }
}

fn read<'a, R: Reader<Cursor<&'a [u8]>>>(mut wb: R) -> Result<Vec<Deposit>>
where
    R::Error: std::error::Error + Send + Sync + 'static,
{
    let mut found = None;
    for name in wb.sheet_names() {
        let range = wb.worksheet_range(&name)?;
        if let Some(header) = header(&range) {
            ensure!(found.replace((range, header)).is_none(), "입금내역 시트가 둘 이상입니다");
        }
    }
    let (range, header) = found.with_context(|| format!("'{DATE}'·'{CARD}'·'{PAID}' 열이 없습니다"))?;
    deposits(&range, header)
}

fn header(range: &Range<Data>) -> Option<usize> {
    range.rows().position(|row| [DATE, CARD, PAID].iter().all(|name| row.iter().any(|c| cell_text(c) == *name)))
}

fn deposits(range: &Range<Data>, header: usize) -> Result<Vec<Deposit>> {
    let labels: Vec<_> = range.rows().nth(header).unwrap().iter().map(cell_text).collect();
    let col = |name: &str| labels.iter().position(|s| s == name).unwrap();
    let (date, card, paid) = (col(DATE), col(CARD), col(PAID));
    let sales = labels.iter().position(|s| s == "매출건수");
    let number = labels.iter().position(|s| s == "No.");
    let mut out = Vec::new();
    for (i, row) in range.rows().enumerate().skip(header + 1) {
        let source: Vec<_> =
            row.iter().enumerate().filter(|(c, _)| Some(*c) != number).map(|(_, v)| cell_text(v)).collect();
        if source.iter().all(String::is_empty) {
            continue;
        }
        let line = i + 1 + range.start().map_or(0, |s| s.0 as usize);
        let card = cell_text(&row[card]);
        ensure!(!card.is_empty(), "{line}행 카드사가 비었습니다");
        out.push(Deposit {
            date: cell_date(&row[date], DATE).with_context(|| format!("{line}행"))?,
            card,
            amount: won(&row[paid], PAID, line)?,
            sales: sales.map(|c| won(&row[c], "매출건수", line)).transpose()?,
            source,
        });
    }
    // 사이트가 표 위에 적는 건수(행 수)와 합계(실입금 합). 다르면 빠지거나 고친 자료다.
    let total = |name: &str| {
        range.rows().enumerate().take(header).find_map(|(i, row)| {
            let at = row.iter().position(|c| cell_text(c) == name)?;
            Some(won(row.get(at + 1)?, name, i + 1))
        })
    };
    let (Some(count), Some(sum)) = (total("건수"), total("합계")) else {
        bail!("표 위의 건수와 합계를 찾지 못했습니다");
    };
    let (count, sum) = (count?, sum?);
    let paid: i64 = out.iter().map(|d| d.amount).sum();
    ensure!(
        count == out.len() as i64 && sum == paid,
        "표 위의 건수·합계({count}건 {sum}원)와 내역({}건 {paid}원)이 다릅니다",
        out.len()
    );
    Ok(out)
}

fn won(cell: &Data, name: &str, line: usize) -> Result<i64> {
    let n = required_number(cell, name, line)?;
    ensure!(n.fract() == 0. && n.abs() < (1u64 << 53) as f64, "{line}행 '{name}' 원 단위 금액을 확인하세요");
    Ok(n as i64)
}

/// 사용자가 준 통장 업로드 양식(2026-12-29)과 같은 칸·모양. 출금액과 잔액은 비운다.
pub(crate) fn write(path: &Path, rows: &[Deposit]) -> Result<PathBuf> {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Sheet1")?;
    let base = Format::new().set_font_name("맑은 고딕").set_font_size(11).set_align(FormatAlign::VerticalCenter);
    let gray = Color::RGB(0xC0C0C0);
    let title = base
        .clone()
        .set_font_size(20)
        .set_background_color(gray)
        .set_align(FormatAlign::Left)
        .set_border_left(FormatBorder::Medium)
        .set_border_top(FormatBorder::Medium)
        .set_border_bottom(FormatBorder::Medium);
    let cell = base.set_border(FormatBorder::Thin);
    let text = cell.clone().set_align(FormatAlign::Center);
    let header = text.clone().set_background_color(gray);
    let amount = cell.clone().set_num_format("#,##0_ ");
    let balance = cell.set_num_format("#,##0_ ;[Red]\\-#,##0\\ ");
    for (c, w) in [11.0, 25.62, 15.62, 15.62, 15.62].into_iter().enumerate() {
        ws.set_column_width(c as u16, w)?;
    }
    ws.merge_range(0, 0, 0, 4, "통장 엑셀업로드", &title)?;
    ws.set_row_height(0, 30)?;
    for (c, name) in ["거래일자", "적요", "입금액", "출금액", "잔액"].into_iter().enumerate() {
        ws.write_string_with_format(1, c as u16, name, &header)?;
    }
    ws.set_row_height(1, 16.5)?;
    for (row, d) in (2..).zip(rows) {
        ws.write_string_with_format(row, 0, d.date.to_string(), &text)?;
        ws.write_string_with_format(row, 1, &d.card, &text)?;
        ws.write_number_with_format(row, 2, d.amount as f64, &amount)?;
        ws.write_blank(row, 3, &amount)?;
        ws.write_blank(row, 4, &balance)?;
        ws.set_row_height(row, 16.5)?;
    }
    save_new(&mut wb, path, rows.is_empty())
}
