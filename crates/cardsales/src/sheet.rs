// 사이트 상세 엑셀(.xls)을 읽어 '신용카드 매출' 양식의 .xlsx로 옮겨 쓰는 모듈
use std::io::Cursor;
use std::path::{Path, PathBuf};

use crate::approval::ApprovalFormats;

use anyhow::{Context, Result, anyhow, bail};
use calamine::{Data, DataType, Range, Reader, Xls};
use rust_xlsxwriter::{Color, Format, FormatAlign, FormatBorder, IgnoreError, Workbook};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Approval {
    Known(String),
    Held { source_row: u32, raw: String },
}

impl From<&str> for Approval {
    fn from(value: &str) -> Self {
        Self::Known(value.to_owned())
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Record {
    pub trade_date: String,
    pub purchase_date: chrono::NaiveDate,
    pub approval_no: Approval,
    pub card_company: String,
    pub card_no: String,
    pub card_type: String,
    pub sales_amount: f64,
    pub fee: f64,
    pub payout: f64,
    pub pay_date: String,
}

/// 사이트 엑셀에서 읽을 열 (헤더 이름 기준으로 찾는다).
const COL_TRADE_DATE: &str = "거래일자";
const COL_APPROVAL: &str = "승인번호";
const COL_CARD_CO: &str = "카드사";
const COL_CARD_NO: &str = "카드번호";
const COL_CARD_TYPE: &str = "카드종류";
const COL_AMOUNT: &str = "매입금액";
const COL_FEE: &str = "수수료합계(B)";
const COL_PAYOUT: &str = "지급금액(A-B-C)";
const COL_PAY_DATE: &str = "지급예정일";

/// 사이트 .xls 파일 내용을 Record 목록으로 바꾼다.
pub fn parse_site_xls(bytes: &[u8]) -> Result<Vec<Record>> {
    let wb = Xls::new(Cursor::new(bytes)).context("사이트 엑셀을 열 수 없습니다")?;
    read_details(wb, Some(bytes))
}

pub fn parse_upload(bytes: &[u8]) -> Result<Vec<Record>> {
    if bytes.starts_with(b"PK") {
        read_details(calamine::Xlsx::new(Cursor::new(bytes))?, None)
    } else {
        parse_site_xls(bytes)
    }
}

fn read_details<'a, R: Reader<Cursor<&'a [u8]>>>(mut wb: R, source: Option<&'a [u8]>) -> Result<Vec<Record>>
where
    R::Error: std::error::Error + Send + Sync + 'static,
{
    let mut detail = None;
    let mut incomplete = None;
    for (index, name) in wb.sheet_names().into_iter().enumerate() {
        let range = wb.worksheet_range(&name)?;
        let Some(idx) = header_index(&range) else { continue };
        let labels: Vec<_> = range.rows().nth(idx).unwrap().iter().map(cell_text).collect();
        if REQUIRED.iter().all(|col| labels.iter().any(|label| label == col)) {
            if detail.replace((index, range)).is_some() {
                bail!("카드 상세 자료 시트가 둘 이상입니다");
            }
        } else {
            let col = |name: &str| labels.iter().position(|s| s == name);
            let looks_like_records = range.rows().skip(idx + 1).any(|row| {
                let get = |name| col(name).and_then(|i| row.get(i));
                get(COL_TRADE_DATE).is_some_and(|v| cell_date(v, COL_TRADE_DATE).is_ok())
                    || get("매입일자").is_some_and(|v| cell_date(v, "매입일자").is_ok())
                    || (get(COL_APPROVAL).is_some_and(|v| !cell_text(v).is_empty())
                        && get(COL_AMOUNT).is_some_and(|v| !cell_text(v).is_empty()))
            });
            if looks_like_records {
                let missing = REQUIRED.iter().find(|name| col(name).is_none()).unwrap();
                bail!("상세 자료 시트에 '{missing}' 열이 없습니다");
            }
            incomplete = Some((index, range));
        }
    }
    let (index, range) = detail.or(incomplete).context("사이트 엑셀에 카드 상세 자료 시트가 없습니다")?;
    records_with_styles(&range, source.map(|bytes| (bytes, index)))
}

pub(crate) fn cell_text(d: &Data) -> String {
    match d {
        Data::Empty => String::new(),
        Data::String(s) => s.trim().to_string(),
        Data::Float(f) if f.fract() == 0.0 => format!("{f:.0}"),
        other => other.to_string().trim().to_string(),
    }
}

pub(crate) fn required_number(d: &Data, column: &str, row: usize) -> Result<f64> {
    let number = match d {
        Data::Float(f) => Some(*f),
        Data::Int(i) => Some(*i as f64),
        Data::String(s) => {
            let t = s.trim();
            taxass_money::ungroup(t).and_then(|v| v.parse::<f64>().ok())
        }
        _ => None,
    };
    number.filter(|n| n.is_finite()).with_context(|| format!("상세 엑셀 {row}행 '{column}' 금액을 확인하세요"))
}

/// "20261103" 또는 "2026-11-03" → "2026-11-03".
pub fn normalize_date(s: &str) -> String {
    let t = s.trim();
    if t.len() == 8 && t.bytes().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &t[..4], &t[4..6], &t[6..])
    } else {
        t.replace(['.', '/'], "-")
    }
}

pub(crate) fn cell_date(value: &Data, column: &str) -> Result<chrono::NaiveDate> {
    match value {
        Data::DateTime(dt) if dt.is_datetime() => value.as_date(),
        Data::DateTimeIso(_) => value.as_date(),
        Data::String(_) | Data::Int(_) | Data::Float(_) => normalize_date(&cell_text(value)).parse().ok(),
        _ => None,
    }
    .with_context(|| format!("상세 엑셀의 '{column}' 값을 날짜로 읽을 수 없습니다"))
}

const REQUIRED: [&str; 10] = [
    COL_TRADE_DATE,
    "매입일자",
    COL_APPROVAL,
    COL_CARD_CO,
    COL_CARD_NO,
    COL_CARD_TYPE,
    COL_AMOUNT,
    COL_FEE,
    COL_PAYOUT,
    COL_PAY_DATE,
];

fn header_index(range: &Range<Data>) -> Option<usize> {
    let mut best = None;
    let mut best_count = 0;
    for (idx, row) in range.rows().enumerate() {
        let labels: Vec<_> = row.iter().map(cell_text).collect();
        let has = |name: &str| labels.iter().any(|s| s == name);
        let n = REQUIRED.iter().filter(|s| has(s)).count();
        if n == REQUIRED.len() {
            return Some(idx);
        }
        if n > best_count && (n >= REQUIRED.len() - 1 || (has(COL_APPROVAL) && has(COL_PAY_DATE))) {
            best = Some(idx);
            best_count = n;
        }
    }
    best
}

#[cfg(test)]
fn records_from_range(range: &Range<Data>) -> Result<Vec<Record>> {
    records_with_styles(range, None)
}

fn records_with_styles(range: &Range<Data>, source: Option<(&[u8], usize)>) -> Result<Vec<Record>> {
    let rows: Vec<&[Data]> = range.rows().collect();
    let header_idx = header_index(range).context("사이트 엑셀에서 헤더 줄을 찾지 못했습니다")?;
    let header: Vec<String> = rows[header_idx].iter().map(cell_text).collect();
    let col = |name: &str| -> Result<usize> {
        header.iter().position(|h| h == name).ok_or_else(|| anyhow!("사이트 엑셀에 '{name}' 열이 없습니다"))
    };
    let (c_trade, c_appr, c_co, c_no, c_type) =
        (col(COL_TRADE_DATE)?, col(COL_APPROVAL)?, col(COL_CARD_CO)?, col(COL_CARD_NO)?, col(COL_CARD_TYPE)?);
    let (c_amt, c_fee, c_pay, c_pdate) = (col(COL_AMOUNT)?, col(COL_FEE)?, col(COL_PAYOUT)?, col(COL_PAY_DATE)?);

    let c_purchase = col("매입일자")?;
    let empty = Data::Empty;
    let mut out = Vec::new();
    let (first_row, first_col) = range.start().context("사이트 엑셀에 자료가 없습니다")?;
    let formats = std::cell::LazyCell::new(|| {
        let (bytes, sheet) = source?;
        ApprovalFormats::read(bytes, sheet, first_col + c_appr as u32)
    });
    for (index, row) in rows.iter().enumerate().skip(header_idx + 1) {
        let source_row = first_row as usize + index + 1;
        let get = |i: usize| row.get(i).unwrap_or(&empty);
        if cell_text(get(c_appr)).trim().is_empty() && cell_text(get(c_trade)).trim().is_empty() {
            let blank = |i| cell_text(get(i)).trim().is_empty();
            let summary = row
                .iter()
                .map(cell_text)
                .find(|s| !s.trim().is_empty())
                .is_some_and(|s| matches!(s.replace(' ', "").as_str(), "합계" | "총계" | "소계" | "총합계"));
            if ![c_purchase, c_co, c_no, c_type, c_pdate].into_iter().all(blank)
                || (!summary && ![c_amt, c_fee, c_pay].into_iter().all(blank))
            {
                bail!("상세 엑셀 {source_row}행에 거래 정보가 있지만 거래일자와 승인번호가 없습니다.");
            }
            continue;
        }
        let amount = required_number(get(c_amt), COL_AMOUNT, source_row)?;
        if amount.fract() != 0.0 || amount.abs() >= (1u64 << 53) as f64 {
            bail!("상세 엑셀 {source_row}행의 매입금액을 원 단위로 확인할 수 없습니다");
        }
        out.push(Record {
            purchase_date: cell_date(get(c_purchase), "매입일자")?,
            trade_date: cell_date(get(c_trade), COL_TRADE_DATE)?.to_string(),
            approval_no: match get(c_appr) {
                Data::String(s) => Approval::Known(s.clone()),
                Data::Empty => Approval::Known(String::new()),
                value => {
                    let raw = if let Data::DateTime(dt) = value { dt.as_f64().to_string() } else { cell_text(value) };
                    let displayed = if matches!(value, Data::Float(_) | Data::Int(_)) {
                        formats.as_ref().and_then(|f| f.display(source_row as u32 - 1, &raw))
                    } else {
                        None
                    };
                    displayed.map_or(Approval::Held { source_row: source_row as u32, raw }, Approval::Known)
                }
            },
            card_company: cell_text(get(c_co)),
            card_no: cell_text(get(c_no)),
            card_type: cell_text(get(c_type)),
            sales_amount: amount,
            fee: required_number(get(c_fee), COL_FEE, source_row)?,
            payout: required_number(get(c_pay), COL_PAYOUT, source_row)?,
            pay_date: cell_date(get(c_pdate), COL_PAY_DATE)?.to_string(),
        });
    }
    Ok(out)
}

pub const SHEET_NAME: &str = "신용카드 매출";
const HEADERS: [&str; 9] =
    ["거래일자", "승인번호", "카드사", "카드번호", "카드종류", "매출금액", "수수료", "지급금액", "지급예정일자"];
/// 샘플 양식의 열 너비(문자 수).
const WIDTHS: [f64; 9] = [15.71, 20.71, 20.71, 35.71, 20.71, 20.71, 20.71, 20.71, 15.71];

/// Record 목록을 샘플 양식과 같은 모양의 .xlsx로 저장한다.
pub fn write_xlsx(path: &Path, records: &[Record]) -> Result<PathBuf> {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name(SHEET_NAME)?;

    let base = Format::new().set_font_name("돋움").set_font_size(11).set_border(FormatBorder::Thin);
    let header = base
        .clone()
        .set_background_color(Color::RGB(0x99CCFF))
        .set_align(FormatAlign::Center)
        .set_align(FormatAlign::VerticalCenter);
    let header_red = header.clone().set_font_color(Color::Red);
    let text = base.clone().set_num_format("@").set_align(FormatAlign::VerticalCenter);
    let held = text.clone().set_background_color(Color::RGB(0xFFE699));
    let center = text.clone().set_align(FormatAlign::Center);
    let amount = base.clone().set_num_format("#,##0_ ").set_align(FormatAlign::VerticalCenter);
    let signed = base.clone().set_num_format("#,##0_ ;[Red]\\-#,##0\\ ").set_align(FormatAlign::VerticalCenter);

    for (c, (h, w)) in HEADERS.iter().zip(WIDTHS).enumerate() {
        let c = c as u16;
        ws.set_column_width(c, w)?;
        let f = if matches!(*h, "거래일자" | "매출금액") { &header_red } else { &header };
        ws.write_string_with_format(0, c, *h, f)?;
    }
    ws.set_row_height(0, 25.5)?;

    for (i, r) in records.iter().enumerate() {
        let row = (i + 1) as u32;
        ws.write_string_with_format(row, 0, &r.trade_date, &center)?;
        match &r.approval_no {
            Approval::Known(number) => ws.write_string_with_format(row, 1, number, &text)?,
            Approval::Held { .. } => ws.write_blank(row, 1, &held)?,
        };
        ws.write_string_with_format(row, 2, &r.card_company, &text)?;
        ws.write_string_with_format(row, 3, &r.card_no, &text)?;
        ws.write_string_with_format(row, 4, &r.card_type, &text)?;
        ws.write_number_with_format(row, 5, r.sales_amount, &amount)?;
        ws.write_number_with_format(row, 6, r.fee, &signed)?;
        ws.write_number_with_format(row, 7, r.payout, &signed)?;
        ws.write_string_with_format(row, 8, &r.pay_date, &center)?;
        ws.set_row_height(row, 22.5)?;
    }
    if !records.is_empty() {
        // 승인번호처럼 숫자로 된 글자 칸에 엑셀이 경고 표시를 띄우지 않게 한다.
        ws.ignore_error_range(1, 0, records.len() as u32, 8, IgnoreError::NumberStoredAsText)?;
    }
    let mut held_rows = records
        .iter()
        .enumerate()
        .filter_map(|(index, r)| match &r.approval_no {
            Approval::Held { source_row, raw } => Some((index as u32 + 2, *source_row, raw)),
            Approval::Known(_) => None,
        })
        .peekable();
    if held_rows.peek().is_some() {
        let review = wb.add_worksheet();
        review.set_name("승인번호 확인")?;
        for (col, label) in ["결과 행", "받은 자료 행", "원본 값(표시 서식 미확인)"].iter().enumerate()
        {
            review.write_string_with_format(0, col as u16, *label, &header)?;
            review.set_column_width(col as u16, if col == 2 { 38 } else { 18 })?;
        }
        for (i, (output_row, source_row, raw)) in held_rows.enumerate() {
            let row = i as u32 + 1;
            review.write_number(row, 0, output_row)?;
            review.write_number(row, 1, source_row)?;
            review.write_string_with_format(row, 2, raw, &text)?;
        }
    }
    save_new(&mut wb, path, records.is_empty())
}

/// 임시 파일로 다 쓴 뒤 옮긴다. 같은 이름이 있으면 번호를 붙여 새 파일로 두고, 빈 결과면 만들지 않는다.
pub(crate) fn save_new(wb: &mut Workbook, path: &Path, empty: bool) -> Result<PathBuf> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    wb.save(temp.path())?;
    let mut target = path.to_owned();
    let mut suffix = 2u64;
    loop {
        match temp.persist_noclobber(&target) {
            Ok(_) => return Ok(target),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                if empty {
                    bail!("받은 내역이 없어 기존 파일을 덮어쓰지 않았습니다. 저장 폴더를 확인해 주세요");
                }
                temp = e.file;
                let mut name = path.file_stem().context("파일명이 없습니다.")?.to_owned();
                name.push(format!(" ({suffix}).xlsx"));
                target = path.with_file_name(name);
                suffix += 1;
            }
            Err(e) => return Err(e.error).with_context(|| format!("{} 저장 실패", target.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::{Xlsx, open_workbook};

    #[test]
    fn missing_trade_and_approval_cannot_hide_a_purchase() {
        let mut range = site_range();
        range.set_value((3, 1), Data::Empty);
        range.set_value((3, 3), Data::Empty);
        assert!(records_from_range(&range).is_err());
    }

    #[test]
    fn only_blank_and_total_rows_can_lack_both_identifiers() {
        let mut range = site_range();
        range.set_value((6, 0), Data::String("합 계".into()));
        range.set_value((6, 8), Data::Int(100));
        assert_eq!(records_from_range(&range).unwrap().len(), 2);
        range.set_value((6, 0), Data::Empty);
        assert!(records_from_range(&range).is_err());
    }

    fn site_range() -> Range<Data> {
        let rows: Vec<Vec<Data>> = vec![
            vec![Data::String("기간별 매입내역 조회 - 세부내역".into())],
            vec![Data::String("건수".into()), Data::String("2".into())],
            [
                "No.",
                "거래일자",
                "매입일자",
                "승인번호",
                "카드사",
                "제휴카드사",
                "카드번호",
                "카드종류",
                "매입금액",
                "가맹점수수료",
                "수수료포인트",
                "수수료포인트률",
                "기타수수료",
                "수수료합계(B)",
                "부가세대리납부금액(C)",
                "지급금액(A-B-C)",
                "지급예정일",
                "MPM QR결제여부",
            ]
            .iter()
            .map(|s| Data::String(s.to_string()))
            .collect(),
            vec![
                Data::String("1".into()),
                Data::String("2026-10-31".into()),
                Data::String("2026-11-01".into()),
                Data::String("00000101".into()),
                Data::String("가나카드".into()),
                Data::String("".into()),
                Data::String("1111-22*-*-*".into()),
                Data::String("신용카드".into()),
                Data::Float(15000.0),
                Data::Float(150.0),
                Data::Float(22.0),
                Data::Float(0.0),
                Data::Float(0.0),
                Data::Float(172.0),
                Data::Float(0.0),
                Data::Float(14828.0),
                Data::String("20261201".into()),
                Data::String("-".into()),
            ],
            vec![
                Data::String("2".into()),
                Data::String("2026-11-02".into()),
                Data::String("2026-11-03".into()),
                Data::String("00000202".into()),
                Data::String("다라카드".into()),
                Data::Empty,
                Data::String("3333-44*-*-*".into()),
                Data::String("체크카드".into()),
                Data::String("-12,200".into()),
                Data::Float(-140.0),
                Data::Float(0.0),
                Data::Float(0.0),
                Data::Float(0.0),
                Data::Float(-140.0),
                Data::Float(0.0),
                Data::Float(-12060.0),
                Data::String("20261104".into()),
                Data::String("-".into()),
            ],
            vec![Data::Empty; 18],
        ];
        let mut range = Range::new((0, 0), (rows.len() as u32 - 1, 17));
        for (r, row) in rows.into_iter().enumerate() {
            for (c, v) in row.into_iter().enumerate() {
                range.set_value((r as u32, c as u32), v);
            }
        }
        range
    }

    #[test]
    fn maps_site_columns_by_header_name() {
        let recs = records_from_range(&site_range()).unwrap();
        assert_eq!(recs.len(), 2);
        assert_eq!(
            recs[0],
            Record {
                purchase_date: "2026-11-01".parse().unwrap(),
                trade_date: "2026-10-31".into(),
                approval_no: "00000101".into(),
                card_company: "가나카드".into(),
                card_no: "1111-22*-*-*".into(),
                card_type: "신용카드".into(),
                sales_amount: 15000.0,
                fee: 172.0,
                payout: 14828.0,
                pay_date: "2026-12-01".into(),
            }
        );
        assert_eq!(recs[1].sales_amount, -12200.0);
        assert_eq!(recs[1].pay_date, "2026-11-04");
    }

    #[test]
    fn biff_date_cells_and_site_text_round_trip_to_final_xlsx() {
        let records = parse_site_xls(include_bytes!("../tests/fixtures/synthetic-dates.xls")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("result.xlsx");
        write_xlsx(&output, &records).unwrap();
        let mut wb: Xlsx<_> = open_workbook(&output).unwrap();
        let range = wb.worksheet_range(SHEET_NAME).unwrap();
        assert_eq!(range.height(), 3);
        for (row, trade, pay) in [(1, "2026-01-09", "2026-01-12"), (2, "2026-01-18", "2026-01-21")] {
            assert_eq!(range[(row, 0)], Data::String(trade.into()));
            assert_eq!(range[(row, 8)], Data::String(pay.into()));
        }
    }

    #[test]
    fn biff_approval_formats_survive_export_without_inventing_digits() {
        let records = parse_site_xls(include_bytes!("../tests/fixtures/synthetic-approval-formats.xls")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.xlsx");
        write_xlsx(&path, &records).unwrap();
        let mut wb: Xlsx<_> = open_workbook(&path).unwrap();
        let data = wb.worksheet_range(SHEET_NAME).unwrap();
        assert_eq!(data.height(), 5);
        for (r, expected) in ["00000101", "00000101", "101"].into_iter().enumerate() {
            assert_eq!(data[(r + 1, 1)], Data::String(expected.into()));
        }
        assert_eq!(data[(4, 1)], Data::Empty);
        assert_eq!(data[(4, 5)].as_i64(), Some(1000));
        let held = wb.worksheet_range("승인번호 확인").unwrap();
        assert_eq!(held.height(), 2);
        assert_eq!(held[(1, 0)].as_i64(), Some(5));
        assert_eq!(held[(1, 1)].as_i64(), Some(8));
        assert_eq!(held[(1, 2)], Data::String("101".to_owned()));
        drop(wb);
        let path = write_xlsx(&path, &records[..3]).unwrap();
        let wb: Xlsx<_> = open_workbook(&path).unwrap();
        assert_eq!(wb.sheet_names(), vec![SHEET_NAME.to_owned()]);
    }

    #[test]
    fn invalid_or_missing_dates_stop_transaction_import() {
        for (col, name) in [(1, COL_TRADE_DATE), (16, COL_PAY_DATE)] {
            for bad in [
                Data::Int(46031),
                Data::String("2026-02-30".into()),
                Data::String("-".into()),
                Data::String("202-60-1-09".into()),
                Data::Empty,
            ] {
                let mut range = site_range();
                range.set_value((3, col), bad);
                assert!(records_from_range(&range).unwrap_err().to_string().contains(name));
            }
        }
    }

    #[test]
    fn required_amounts_reject_blanks_and_non_numbers_by_source_row() {
        for (col, name) in [(8, COL_AMOUNT), (13, COL_FEE), (15, COL_PAYOUT)] {
            for value in [
                Data::Empty,
                Data::String(" ".into()),
                Data::String("-".into()),
                Data::String("x".into()),
                Data::String("NaN".into()),
            ] {
                let mut grid = site_range();
                grid.set_value((3, col), value);
                let error = records_from_range(&grid).unwrap_err().to_string();
                assert!(error.contains(name) && error.contains("4행"), "{error}");
            }
        }
        for zero in [Data::Int(0), Data::String("0".into())] {
            let mut grid = site_range();
            grid.set_value((3, 13), zero.clone());
            grid.set_value((3, 15), zero);
            let rows = records_from_range(&grid).unwrap();
            assert_eq!((rows[0].fee, rows[0].payout), (0.0, 0.0));
            assert_eq!((rows[1].fee, rows[1].payout), (-140.0, -12060.0));
        }
    }

    #[test]
    fn detail_xls_accepts_guides_but_not_two_data_sheets() {
        let one = parse_site_xls(include_bytes!("../tests/fixtures/synthetic-guides-and-detail.xls")).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!((one[0].sales_amount, one[0].fee, one[0].payout), (1000.0, 0.0, 1000.0));
        assert!(parse_site_xls(include_bytes!("../tests/fixtures/synthetic-two-details.xls")).is_err());
        assert!(
            parse_site_xls(include_bytes!("../tests/fixtures/synthetic-malformed-extra.xls"))
                .unwrap_err()
                .to_string()
                .contains(COL_PAYOUT)
        );
    }

    #[test]
    fn missing_column_is_an_error() {
        let mut range = site_range();
        range.set_value((2, 13), Data::String("수수료".into()));
        assert!(records_from_range(&range).unwrap_err().to_string().contains("수수료합계(B)"));
    }

    #[test]
    fn normalizes_dates() {
        assert_eq!(normalize_date("20261103"), "2026-11-03");
        assert_eq!(normalize_date("2026-11-03"), "2026-11-03");
        assert_eq!(normalize_date(" 2026.11.03 "), "2026-11-03");
        assert_eq!(normalize_date("-"), "-");
        assert_eq!(normalize_date(""), "");
    }

    #[test]
    fn empty_export_preserves_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.xlsx");
        write_xlsx(&path, &records_from_range(&site_range()).unwrap()).unwrap();
        let previous = std::fs::read(&path).unwrap();
        let result = write_xlsx(&path, &[]);
        let current = std::fs::read(&path).unwrap();
        assert!(result.is_err());
        assert_eq!(current, previous);
    }

    #[test]
    fn writes_template_shaped_xlsx() {
        let recs = records_from_range(&site_range()).unwrap();
        let dir = std::env::temp_dir().join(format!("card_sales_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.xlsx");
        write_xlsx(&path, &recs).unwrap();

        let mut wb: Xlsx<_> = open_workbook(&path).unwrap();
        assert_eq!(wb.sheet_names(), vec![SHEET_NAME.to_string()]);
        let range = wb.worksheet_range(SHEET_NAME).unwrap();
        let rows: Vec<Vec<String>> = range.rows().map(|r| r.iter().map(|c| c.to_string()).collect()).collect();
        assert_eq!(rows[0], HEADERS.map(String::from).to_vec());
        assert_eq!(
            rows[1],
            ["2026-10-31", "00000101", "가나카드", "1111-22*-*-*", "신용카드", "15000", "172", "14828", "2026-12-01"]
        );
        assert_eq!(rows.len(), 3);
        std::fs::remove_dir_all(&dir).ok();
    }
}
