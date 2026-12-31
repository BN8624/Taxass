// 제로페이에서 받은 결제내역 파일(엑셀·HTML·CSV)을 읽고 기간을 확인해, 업체별 내역을 엑셀 한 파일로 합치는 모듈
use std::{
    collections::BTreeMap,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use calamine::{Data, DataType, Reader, open_workbook_auto_from_rs};
use chrono::NaiveDate;
use encoding_rs::{EUC_KR, UTF_16BE, UTF_16LE};
use rust_xlsxwriter::{Color, Format, Workbook, Worksheet};
use scraper::{Html, Selector};
use sha2::{Digest, Sha256};

use crate::state::{Job, Period, Status, output_path};

struct Table {
    headers: Vec<String>,
    rows: Vec<Vec<Data>>,
}

fn label(value: &Data) -> String {
    value.to_string().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn key(value: &str) -> String {
    value.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect()
}

fn date_column(headers: &[String]) -> Option<usize> {
    // 취소 거래의 원승인일보다 조회 기준인 거래일을 먼저 쓴다.
    ["거래일", "결제일", "승인일", "이용일"]
        .iter()
        .find_map(|prefix| headers.iter().position(|h| matches!(key(h).strip_prefix(prefix), Some("" | "시" | "자"))))
}

fn transaction_date(cell: &Data) -> Option<NaiveDate> {
    if matches!(cell, Data::DateTime(_) | Data::DateTimeIso(_)) {
        return cell.as_date();
    }
    let text = label(cell);
    let day = text.split([' ', 'T']).next()?;
    ["%Y-%m-%d", "%Y.%m.%d", "%Y/%m/%d", "%Y%m%d"].iter().find_map(|format| NaiveDate::parse_from_str(day, format).ok())
}

fn recognizable(rows: &[Vec<Data>]) -> Option<usize> {
    rows.iter().take(30).position(|row| {
        let fields: Vec<_> = row.iter().map(|cell| key(&label(cell))).collect();
        let transaction =
            fields.iter().any(|s| ["금액", "번호", "가맹점", "결제수단", "거래상태"].iter().any(|k| s.contains(k)));
        transaction && date_column(&fields).is_some()
    })
}

fn read_text(bytes: &[u8]) -> Result<String> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(text.trim_start_matches('\u{feff}').to_owned());
    }
    let (encoding, input) = match bytes {
        [0xff, 0xfe, rest @ ..] => (UTF_16LE, rest),
        [0xfe, 0xff, rest @ ..] => (UTF_16BE, rest),
        _ => (EUC_KR, bytes),
    };
    Ok(encoding
        .decode_without_bom_handling_and_without_replacement(input)
        .context("파일의 문자 인코딩을 확인할 수 없습니다.")?
        .into_owned())
}

fn read_rows(bytes: &[u8]) -> Result<Vec<Vec<Data>>> {
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) {
        let mut book = open_workbook_auto_from_rs(Cursor::new(bytes))?;
        let mut found = None;
        for name in book.sheet_names() {
            let range = book.worksheet_range(&name).with_context(|| format!("시트 '{name}' 판독 실패"))?;
            let rows: Vec<_> = range.rows().map(<[Data]>::to_vec).collect();
            if recognizable(&rows).is_some() {
                if let Some((first, _)) = found {
                    bail!(
                        "결제내역 표가 '{first}', '{name}' 등 여러 시트에 있습니다. 중복·누락을 피하려면 원본을 확인하세요."
                    );
                }
                found = Some((name, rows));
            }
        }
        return found.map(|(_, rows)| rows).context("엑셀 파일에서 결제내역 표를 찾지 못했습니다.");
    }

    let text = read_text(bytes)?;
    if text.trim_start().starts_with('{') {
        return crate::reply::Reply::parse(&text)?.table();
    }
    if text.trim_start().starts_with('<') {
        let page = Html::parse_document(&text);
        let table = Selector::parse("table").expect("static selector");
        let row = Selector::parse("tr").expect("static selector");
        let mut found = None;
        for table in page.select(&table) {
            let rows: Vec<Vec<Data>> = table
                .select(&row)
                .filter(|row| {
                    row.ancestors().filter_map(scraper::ElementRef::wrap).find(|el| el.value().name() == "table")
                        == Some(table)
                })
                .map(|row| {
                    row.children()
                        .filter_map(scraper::ElementRef::wrap)
                        .filter(|cell| matches!(cell.value().name(), "td" | "th"))
                        .map(|cell| Data::String(cell.text().collect::<String>().trim().into()))
                        .collect()
                })
                .collect();
            if recognizable(&rows).is_some() {
                ensure!(found.is_none(), "다운로드된 페이지에 결제내역 표가 여러 개 있습니다. 원본을 확인하세요.");
                found = Some(rows);
            }
        }
        return found.context("다운로드된 페이지에서 결제내역 표를 찾지 못했습니다.");
    }

    for delimiter in *b",\t;" {
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(delimiter)
            .has_headers(false)
            .flexible(true)
            .from_reader(text.as_bytes());
        let rows = reader
            .records()
            .map(|record| {
                record.map(|fields| fields.iter().map(|field| Data::String(field.trim().into())).collect::<Vec<_>>())
            })
            .collect::<Result<Vec<_>, _>>()?;
        if recognizable(&rows).is_some() {
            return Ok(rows);
        }
    }
    bail!("다운로드 파일에서 결제내역 열을 찾지 못했습니다.")
}

fn status_column(headers: &[String]) -> Option<usize> {
    headers.iter().position(|h| matches!(key(h).as_str(), "결제상태" | "거래상태"))
}

fn is_refund(row: &[Data], status: Option<usize>) -> bool {
    status.and_then(|i| row.get(i)).is_some_and(|cell| key(&label(cell)) == "환불")
}

/// 결제완료가 아닌 남은 행의 상태 글자. 부분환불처럼 금액의 뜻을 모르는 행을 정상으로 보지 않는다. [ZERO-D01]
fn unknown_status(row: &[Data], status: Option<usize>) -> Option<String> {
    let text = status.and_then(|i| row.get(i)).map(label).unwrap_or_default();
    match key(&text).as_str() {
        "결제완료" => None,
        "" => Some("상태 없음".into()),
        _ => Some(text),
    }
}

fn describe(unknown: &BTreeMap<String, usize>) -> String {
    let each: Vec<_> = unknown.iter().map(|(status, count)| format!("{status} {count}건")).collect();
    format!("{}건({})", unknown.values().sum::<usize>(), each.join(", "))
}

fn check_business(headers: &[String], rows: &[Vec<Data>], expected: Option<&str>) -> Result<()> {
    let mut columns =
        headers.iter().enumerate().filter(|(_, h)| matches!(key(h).as_str(), "사업자등록번호" | "사업자번호"));
    let Some((col, _)) = columns.next() else {
        ensure!(expected.is_none(), "사업자등록번호 열을 확인할 수 없습니다.");
        return Ok(());
    };
    ensure!(columns.next().is_none(), "사업자등록번호 열이 중복됩니다.");
    let mut first = None;
    for row in rows {
        let number = row.get(col).map(label).unwrap_or_default().replace(['-', ' '], "");
        ensure!(
            number.len() == 10 && number.bytes().all(|b| b.is_ascii_digit()),
            "거래의 사업자등록번호를 확인하세요."
        );
        ensure!(first.get_or_insert_with(|| number.clone()) == &number, "서로 다른 사업자의 거래가 섞여 있습니다.");
        if let Some(id) = expected {
            ensure!(id.get(..10) == Some(number.as_str()), "연결한 사업자와 파일의 사업자등록번호가 다릅니다.");
        }
    }
    Ok(())
}

fn read_bytes(bytes: &[u8], period: Option<Period>, expected: Option<&str>) -> Result<Table> {
    let mut rows = read_rows(bytes)?;
    let header_row = recognizable(&rows).context("결제내역 열을 확인할 수 없습니다.")?;
    if let Some(period) = period {
        for cell in rows[..header_row].iter().flatten().map(label) {
            let Some((start, end)) = cell.split_once('~') else {
                continue;
            };
            let (Ok(start), Ok(end)) = (start.trim().parse(), end.trim().parse()) else {
                continue;
            };
            ensure!(
                period == (Period { from: start, to: end }),
                "파일의 조회 기간({start} ~ {end})이 요청한 기간과 다릅니다."
            );
        }
    }
    let width = rows.iter().skip(header_row).map(Vec::len).max().unwrap_or(0);
    let mut headers: Vec<_> = rows[header_row].iter().map(label).collect();
    headers.resize(width, String::new());
    let original_headers = headers.clone();
    let mut keys = std::collections::HashSet::new();
    for (i, header) in headers.iter_mut().enumerate() {
        if header.is_empty() {
            *header = format!("원본 열 {}", i + 1);
        }
        if !keys.insert(key(header)) {
            *header = format!("{header} (원본 열 {})", i + 1);
        }
    }
    let mut rows: Vec<_> = rows
        .split_off(header_row + 1)
        .into_iter()
        .filter(|row| {
            let values: Vec<_> = row.iter().map(label).collect();
            let first = values.iter().find(|s| !s.is_empty()).map(String::as_str);
            !matches!(
                first,
                None | Some(
                    "합계" | "총합계" | "소계" | "총계" | "조회된 내역이 없습니다." | "조회된 데이터가 없습니다."
                )
            ) && !values.iter().zip(&headers).all(|(value, header)| key(value) == key(header))
        })
        .collect();
    ensure!(!rows.is_empty(), "다운로드 파일에 결제내역 행이 없습니다. 조회 결과를 확인해 주세요.");
    check_business(&original_headers, &rows, expected)?;
    let date_col = date_column(&headers).context("거래일 열을 찾지 못했습니다.")?;
    let amount_col = ["결제(취소)금액", "결제금액", "거래금액", "승인금액", "금액"]
        .iter()
        .find_map(|alias| headers.iter().position(|h| key(h) == *alias))
        .context("필수 결제금액 열을 찾지 못했습니다.")?;
    let status_col = status_column(&headers);
    for row in &mut rows {
        if let Some(period) = period {
            let date = row.get(date_col).and_then(transaction_date).context("거래일을 읽을 수 없습니다.")?;
            ensure!((period.from..=period.to).contains(&date), "요청한 기간 밖의 거래가 들어 있습니다.");
        }
        if !is_refund(row, status_col) {
            let cell = row.get_mut(amount_col).context("필수 결제금액 칸이 없습니다.")?;
            match cell {
                Data::Int(_) => {}
                Data::Float(number) if number.is_finite() => {}
                Data::String(text) => {
                    let number = parse_money(text).context("필수 결제금액이 비어 있거나 숫자가 아닙니다.")?;
                    *cell = Data::Float(number);
                }
                _ => bail!("필수 결제금액이 비어 있거나 숫자가 아닙니다."),
            }
        }
        for (i, value) in row.iter_mut().enumerate() {
            let header = key(&headers[i]);
            if (header.ends_with("금액") || header.ends_with("수수료") || header.ends_with("환급금"))
                && let Data::String(text) = value
                && let Some(number) = parse_money(text)
            {
                *value = Data::Float(number);
            }
        }
    }
    Ok(Table { headers, rows })
}

fn parse_money(text: &str) -> Option<f64> {
    taxass_money::ungroup(text.trim())?.parse::<f64>().ok().filter(|v| v.is_finite())
}

pub fn validate_period(path: &Path, period: Period) -> Result<[u8; 32]> {
    validate_business(path, period, None)
}

pub fn validate_business(path: &Path, period: Period, expected: Option<&str>) -> Result<[u8; 32]> {
    let bytes = fs::read(path)?;
    read_bytes(&bytes, Some(period), expected)?;
    Ok(Sha256::digest(&bytes).into())
}

#[cfg(test)]
fn read(path: &Path, period: Option<Period>) -> Result<Table> {
    read_bytes(&fs::read(path)?, period, None)
}

fn write_cell(sheet: &mut Worksheet, row: u32, col: u16, cell: &Data, date: &Format) -> Result<()> {
    match cell {
        Data::Int(value) => {
            sheet.write_number(row, col, *value as f64)?;
        }
        Data::Float(value) => {
            sheet.write_number(row, col, *value)?;
        }
        Data::Bool(value) => {
            sheet.write_boolean(row, col, *value)?;
        }
        Data::DateTime(value) if value.as_datetime().is_some() => {
            sheet.write_datetime_with_format(row, col, value.as_datetime().unwrap(), date)?;
        }
        Data::Empty => {}
        _ => {
            sheet.write_string(row, col, cell.to_string())?;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct SourceChanged(pub usize);

impl std::fmt::Display for SourceChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}번째 구간 원본이 바뀌었거나 읽을 수 없습니다. 해당 구간을 다시 받으세요.", self.0 + 1)
    }
}

impl std::error::Error for SourceChanged {}

#[derive(Debug)]
pub struct Merged {
    pub path: PathBuf,
    /// 합친 파일에 남긴, 결제완료인지 알 수 없는 거래(`2건(부분환불 2건)`)
    pub unknown: Option<String>,
}

pub fn merge(job: &Job) -> Result<Merged> {
    merge_checked(job, None)
}

pub fn merge_checked(job: &Job, businesses: Option<&BTreeMap<uuid::Uuid, String>>) -> Result<Merged> {
    ensure!(job.segments.iter().all(|segment| segment.status.done()), "처리되지 않은 조회 구간이 있습니다.");
    let mut headers = vec!["상호".to_string()];
    let mut tables = Vec::new();
    let mut excluded_refunds = vec![0; job.segments.len()];
    let mut unknown = vec![BTreeMap::new(); job.segments.len()];
    for (index, segment) in job.segments.iter().enumerate() {
        if let Status::File(path) = &segment.status {
            let bytes = fs::read(path).context(SourceChanged(index))?;
            let receipt = segment.source_digest.context(SourceChanged(index))?;
            if <[u8; 32]>::from(Sha256::digest(&bytes)) != receipt {
                return Err(SourceChanged(index).into());
            }
            let expected = businesses
                .map(|map| map.get(&segment.shop_id).map(String::as_str).context("등록된 사업장 연결을 확인하세요."))
                .transpose()?;
            let table = read_bytes(&bytes, Some(segment.period), expected).context(SourceChanged(index)).with_context(
                || format!("{} {} ~ {} 원본 파일 확인 실패", segment.shop_name, segment.period.from, segment.period.to),
            )?;
            let mapping: Vec<_> = table
                .headers
                .iter()
                .map(|name| {
                    if let Some(i) =
                        headers.iter().enumerate().skip(1).find_map(|(i, h)| (key(h) == key(name)).then_some(i))
                    {
                        return i;
                    }
                    let original = if key(name) == key("상호") { "원본 상호" } else { name };
                    if let Some(i) = headers.iter().position(|h| key(h) == key(original)) {
                        return i;
                    }
                    headers.push(original.to_owned());
                    headers.len() - 1
                })
                .collect();
            let status = status_column(&table.headers);
            let original_rows = table.rows.len();
            let rows = table.rows.into_iter().filter(|row| !is_refund(row, status)).collect::<Vec<_>>();
            excluded_refunds[index] = original_rows - rows.len();
            for text in rows.iter().filter_map(|row| unknown_status(row, status)) {
                *unknown[index].entry(text).or_insert(0) += 1;
            }
            tables.push((segment, rows, mapping));
        }
    }
    ensure!(headers.len() <= 16_384, "엑셀 열 제한을 초과했습니다.");

    let mut book = Workbook::new();
    let head = Format::new().set_bold().set_background_color(Color::RGB(0x193C37)).set_font_color(Color::White);
    let date = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss");
    let alert = Format::new().set_bold().set_font_color(Color::RGB(0xC00000));
    let sheet = book.add_worksheet();
    sheet.set_name("결제내역")?.set_freeze_panes(1, 1)?;
    for (col, name) in headers.iter().enumerate() {
        sheet.write_string_with_format(0, col as u16, name, &head)?;
        sheet.set_column_width(col as u16, if col == 0 { 23 } else { 18 })?;
    }
    let mut row = 1u32;
    for (segment, rows, mapping) in tables {
        for values in rows {
            ensure!(row < 1_048_576, "엑셀 한 시트의 최대 거래 행 수를 초과했습니다.");
            sheet.write_string(row, 0, &segment.shop_name)?;
            for (cell, &col) in values.iter().zip(&mapping) {
                write_cell(sheet, row, col as u16, cell, &date)?;
            }
            row += 1;
        }
    }
    sheet.autofilter(0, 0, row - 1, (headers.len() - 1) as u16)?;

    let coverage = book.add_worksheet();
    coverage.set_name("조회 범위")?.set_freeze_panes(1, 0)?;
    for (col, name) in ["상호", "시작일", "종료일", "조회 결과", "환불 제외 내역"].iter().enumerate()
    {
        coverage.write_string_with_format(0, col as u16, *name, &head)?.set_column_width(col as u16, 24)?;
    }
    for (i, segment) in job.segments.iter().enumerate() {
        let row = u32::try_from(i + 1)?;
        coverage.write_string(row, 0, &segment.shop_name)?;
        coverage.write_string(row, 1, segment.period.from.to_string())?;
        coverage.write_string(row, 2, segment.period.to.to_string())?;
        coverage.write_string(
            row,
            3,
            match &segment.status {
                Status::Empty => "내역 없음",
                file if file.uncounted() => "다운로드 완료 · 파일 건수 미대조",
                _ => "다운로드 완료",
            },
        )?;
        if matches!(&segment.status, Status::File(_)) {
            let refunds = format!("환불 {}건 제외", excluded_refunds[i]);
            if unknown[i].is_empty() {
                coverage.write_string(row, 4, refunds)?;
            } else {
                let text = format!("{refunds}, 확인 필요 {}", describe(&unknown[i]));
                coverage.write_string_with_format(row, 4, text, &alert)?;
            }
        }
    }
    let mut temp = tempfile::NamedTempFile::new_in(&job.folder)?;
    book.save(temp.path())?;
    temp.as_file().sync_all()?;
    let mut copy = 1;
    let path = loop {
        let path = output_path(job, copy);
        match temp.persist_noclobber(&path) {
            Ok(_) => break path,
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => temp = error.file,
            Err(error) => return Err(error.into()),
        }
        copy += 1;
    };
    let mut all = BTreeMap::new();
    for (status, count) in unknown.into_iter().flatten() {
        *all.entry(status).or_insert(0) += count;
    }
    Ok(Merged { path, unknown: (!all.is_empty()).then(|| describe(&all)) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Period, Shop};
    use uuid::Uuid;

    #[test]
    fn mixed_businesses_cannot_be_verified_or_merged() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("source.csv");
        let period = Period::from_months("2026-01", "2026-01")?;
        let shop = Shop { id: Uuid::new_v4(), name: "가상".into(), secret: None, portal_key: None };
        let mut job = Job::new(period, d.path().into(), &[shop])?;
        fs::write(
            &path,
            "거래일,사업자등록번호,결제금액,거래상태\n2026-01-01,000-00-00000,100,결제완료\n2026-01-02,0000000001,200,환불\n",
        )?;
        assert!(validate_period(&path, period).is_err());
        witness(&mut job, 0, &path)?;
        assert!(merge(&job).is_err());
        fs::write(&path, "거래일,사업자등록번호,결제금액\n2026-01-01,000-00-00000,100\n")?;
        validate_business(&path, period, Some("00000000000000"))?;
        assert!(validate_business(&path, period, Some("00000000010000")).is_err());
        witness(&mut job, 0, &path)?;
        let wrong = BTreeMap::from([(job.segments[0].shop_id, "00000000010000".into())]);
        assert!(merge_checked(&job, Some(&wrong)).is_err());
        fs::write(&path, "거래일,결제금액\n2026-01-01,100\n")?;
        assert!(validate_business(&path, period, Some("00000000000000")).is_err());
        Ok(())
    }

    fn witness(job: &mut Job, index: usize, path: &Path) -> Result<()> {
        job.segments[index].source_digest = Some(Sha256::digest(fs::read(path)?).into());
        job.segments[index].status = Status::File(path.to_owned());
        Ok(())
    }

    /// [ZERO-D02] 서버 응답 원본도 포털 엑셀과 같은 결과가 되고, 합치기 전에 건수·합계를 다시 본다.
    #[test]
    fn a_direct_reply_merges_like_the_portal_workbook() -> Result<()> {
        use crate::reply::tests::{reply, row};
        let dir = tempfile::tempdir()?;
        let shop = Shop { id: Uuid::new_v4(), name: "가상 상점".into(), secret: None, portal_key: None };
        let mut job =
            Job::new(Period { from: "2026-04-01".parse()?, to: "2026-06-30".parse()? }, dir.path().into(), &[shop])?;
        let period = job.segments[0].period;
        let value = reply(vec![row("1", "결제완료", 14500), row("2", "환불", 300), row("3", "취소완료", 200)]);
        let json = dir.path().join("source.json");
        fs::write(&json, value.to_string())?;
        let html = dir.path().join("source.xls");
        let line = |id: &str, state: &str, amount: &str, fee: &str| {
            format!(
                "<tr><td>2026-04-15<span> 09:05:03</span></td><td>000-00-00000</td><td>가상 &amp; 매장</td><td>{id}</td><td>가상 상품권<br>(가상은행)</td><td>{state}</td><td>{amount}</td><td></td><td>{fee}</td><td>2026-04-16</td><td><button></button></td></tr>"
            )
        };
        let heads = [
            "거래일시",
            "사업자등록번호",
            "가맹점명",
            "거래고유번호",
            "결제구분(결제수단)",
            "결제상태",
            "결제(취소)금액",
            "즉시환급금",
            "수수료",
            "정산일",
            "비고",
        ]
        .map(|h| format!("<th>{h}</th>"))
        .concat();
        fs::write(
            &html,
            format!(
                "<html><table><tr><th>2026-04-01 ~ 2026-06-30</th></tr><tr>{heads}</tr>{}{}{}</table></html>",
                line("1", "결제완료", "14,500", "10"),
                line("2", "환불", "300", "10"),
                line("3", "취소완료", "-200", "-10")
            ),
        )?;
        let mut results = Vec::new();
        for source in [&html, &json] {
            validate_period(source, period)?;
            witness(&mut job, 0, source)?;
            let merged = merge(&job)?;
            assert_eq!(merged.unknown.as_deref(), Some("1건(취소완료 1건)"));
            let mut book = calamine::open_workbook_auto(merged.path)?;
            results.push(["결제내역", "조회 범위"].map(|name| book.worksheet_range(name).unwrap()));
        }
        assert_eq!(results[0][0][(1, 7)], Data::Float(14500.0));
        assert_eq!(results[0][0], results[1][0]);
        let [manual, direct] = [&results[0][1], &results[1][1]];
        assert_eq!(
            [&manual[(1, 3)], &direct[(1, 3)]].map(|c| c.to_string()),
            ["다운로드 완료 · 파일 건수 미대조", "다운로드 완료"]
        );
        assert_eq!(manual[(1, 4)], direct[(1, 4)]);
        assert!(validate_period(&json, Period { from: period.from, to: "2026-05-31".parse()? }).is_err());
        let mut short = value;
        short["rows"].as_array_mut().unwrap().pop();
        fs::write(&json, short.to_string())?;
        assert!(validate_period(&json, period).unwrap_err().to_string().contains("받은 거래는 2건"));
        Ok(())
    }

    #[test]
    fn merges_both_shops_by_header_and_keeps_transaction_types() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let shops = ["A 상점", "B 상점"].map(|name| Shop {
            id: Uuid::new_v4(),
            name: name.into(),
            secret: None,
            portal_key: None,
        });
        let mut job =
            Job::new(Period { from: "2026-01-01".parse()?, to: "2026-06-30".parse()? }, dir.path().into(), &shops)?;
        let csv = dir.path().join("sample.csv");
        fs::write(&csv, "제로페이 결제내역\n거래번호,거래일,결제금액\n000002,2026-04-12,14500\n")?;
        let xlsx = dir.path().join("source.xlsx");
        let mut book = Workbook::new();
        let sheet = book.add_worksheet();
        sheet.write_row(0, 0, ["결제금액", "거래번호", "거래일"])?;
        sheet.write_number(1, 0, 3100)?;
        sheet.write_string(1, 1, "000001")?;
        sheet.write_string(1, 2, "2026-03-01")?;
        book.save(&xlsx)?;
        witness(&mut job, 0, &xlsx)?;
        job.segments[1].status = Status::Empty;
        job.segments[2].status = Status::Empty;
        witness(&mut job, 3, &csv)?;
        let result = merge(&job)?;
        assert_eq!(result.unknown.as_deref(), Some("2건(상태 없음 2건)"));
        let mut book = calamine::open_workbook_auto(result.path)?;
        let result = book.worksheet_range("결제내역")?;
        assert_eq!(result.height(), 3);
        assert_eq!(result[(1, 0)], Data::String("A 상점".into()));
        assert_eq!(result[(2, 0)], Data::String("B 상점".into()));
        assert_eq!(result[(1, 1)], Data::Float(3100.0));
        assert_eq!(result[(2, 2)], Data::String("000002".into()));
        let coverage = book.worksheet_range("조회 범위")?;
        assert_eq!(coverage.height(), 5);
        assert_eq!(coverage[(1, 4)], Data::String("환불 0건 제외, 확인 필요 1건(상태 없음 1건)".into()));
        assert_eq!(coverage[(2, 3)], Data::String("내역 없음".into()));
        Ok(())
    }

    #[test]
    fn leaves_refund_rows_out_of_the_merged_sheet() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let shops = [Shop { id: Uuid::new_v4(), name: "A 상점".into(), secret: None, portal_key: None }];
        let mut job =
            Job::new(Period { from: "2026-01-01".parse()?, to: "2026-03-31".parse()? }, dir.path().into(), &shops)?;
        let csv = dir.path().join("refund.csv");
        fs::write(
            &csv,
            "거래일시,결제상태,결제(취소)금액\n2026-01-05 10:00:00,결제완료,5000\n2026-02-07 11:00:00,환불,3000\n",
        )?;
        witness(&mut job, 0, &csv)?;
        let result = merge(&job)?;
        assert_eq!(result.unknown, None);
        let mut book = calamine::open_workbook_auto(result.path)?;
        let result = book.worksheet_range("결제내역")?;
        assert_eq!(result.height(), 2);
        assert_eq!(result[(1, 2)], Data::String("결제완료".into()));
        assert_eq!(result[(1, 3)], Data::Float(5000.0));
        assert_eq!(book.worksheet_range("조회 범위")?[(1, 4)], Data::String("환불 1건 제외".into()));
        Ok(())
    }

    /// [ZERO-D01]
    #[test]
    fn rows_neither_paid_nor_refunded_stay_and_are_reported() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let shops = [Shop { id: Uuid::new_v4(), name: "A 상점".into(), secret: None, portal_key: None }];
        let mut job =
            Job::new(Period { from: "2026-01-01".parse()?, to: "2026-06-30".parse()? }, dir.path().into(), &shops)?;
        let head = "거래일시,결제상태,결제(취소)금액";
        let first = dir.path().join("first.csv");
        fs::write(
            &first,
            format!(
                "{head}\n2026-01-05,결제 완료,5000\n2026-01-06,부분환불,3000\n2026-01-07,,700\n2026-01-08,환불,900\n"
            ),
        )?;
        let second = dir.path().join("second.csv");
        fs::write(&second, format!("{head}\n2026-04-05,부분환불,400\n"))?;
        witness(&mut job, 0, &first)?;
        witness(&mut job, 1, &second)?;
        let merged = merge(&job)?;
        assert_eq!(merged.unknown.as_deref(), Some("3건(부분환불 2건, 상태 없음 1건)"));
        let mut book = calamine::open_workbook_auto(merged.path)?;
        let rows = book.worksheet_range("결제내역")?;
        let amounts: Vec<_> = rows.rows().skip(1).map(|row| row[3].clone()).collect();
        assert_eq!(amounts, [5000.0, 3000.0, 700.0, 400.0].map(Data::Float));
        let coverage = book.worksheet_range("조회 범위")?;
        assert_eq!(coverage[(1, 4)], Data::String("환불 1건 제외, 확인 필요 2건(부분환불 1건, 상태 없음 1건)".into()));
        assert_eq!(coverage[(2, 4)], Data::String("환불 0건 제외, 확인 필요 1건(부분환불 1건)".into()));
        Ok(())
    }

    #[test]
    fn required_payment_amount_is_numeric_or_export_is_refused() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let period = Period::from_months("2026-01", "2026-01")?;
        let shop = Shop { id: Uuid::nil(), name: String::new(), secret: None, portal_key: None };
        let mut job = Job::new(period, dir.path().into(), &[shop])?;
        let path = dir.path().join("segment.csv");
        let header = "거래일,수수료,결제(취소)금액";
        fs::write(&path, format!("{header}\n2026-01-02,,0\n2026-01-03,,-100\n"))?;
        witness(&mut job, 0, &path)?;
        let output = merge(&job)?.path;
        let old = fs::read(&output)?;
        let rows = calamine::open_workbook_auto(&output)?.worksheet_range("결제내역")?;
        assert_eq!(rows[(1, 3)], Data::Float(0.0));
        assert_eq!(rows[(2, 3)], Data::Float(-100.0));
        for body in ["2026-01-02,,", "2026-01-02,", "2026-01-02,,-", "2026-01-02,,?", "2026-01-02,,NaN"] {
            fs::write(&path, format!("{header}\n{body}\n"))?;
            assert!(validate_period(&path, period).is_err(), "{body}");
            witness(&mut job, 0, &path)?;
            assert!(merge(&job).is_err());
            assert_eq!(fs::read(&output)?, old);
        }
        Ok(())
    }

    /// [ZERO-D04]
    #[test]
    fn receiving_the_same_shop_and_period_again_keeps_the_earlier_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let period = Period::from_months("2026-01", "2026-01")?;
        let shop = Shop { id: Uuid::new_v4(), name: "가상 상점".into(), secret: None, portal_key: None };
        let mut saved = Vec::new();
        for amount in [10, 20, 30] {
            let mut job = Job::new(period, dir.path().into(), std::slice::from_ref(&shop))?;
            let path = dir.path().join("segment.csv");
            fs::write(&path, format!("거래일,결제금액\n2026-01-02,{amount}\n"))?;
            witness(&mut job, 0, &path)?;
            saved.push((merge(&job)?.path, f64::from(amount)));
        }
        let names: Vec<_> = saved.iter().map(|(path, _)| path.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["", " (2)", " (3)"].map(|n| format!("제로페이_2026-01-01_2026-01-31_가상 상점{n}.xlsx")));
        for (path, amount) in &saved {
            let rows = calamine::open_workbook_auto(path)?.worksheet_range("결제내역")?;
            assert_eq!(rows[(1, 2)], Data::Float(*amount));
        }
        assert_eq!(fs::read_dir(dir.path())?.count(), 4);
        Ok(())
    }

    #[test]
    fn replaced_segment_with_same_period_cannot_overwrite_output() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let period = Period::from_months("2026-01", "2026-01")?;
        let shop = Shop { id: Uuid::nil(), name: String::new(), secret: None, portal_key: None };
        let mut job = Job::new(period, dir.path().into(), &[shop])?;
        let path = dir.path().join("segment.csv");
        fs::write(&path, "거래일,결제금액\n2026-01-02,10\n")?;
        job.segments[0].source_digest = Some(validate_period(&path, period)?);
        job.segments[0].status = Status::File(path.clone());
        let output = merge(&job)?.path;
        let old = fs::read(&output)?;
        fs::write(&path, "거래일,결제금액\n2026-01-02,20\n")?;
        let err = merge(&job).expect_err("교체된 구간은 저장하지 않아야 합니다");
        assert_eq!(err.downcast_ref::<SourceChanged>().map(|failure| failure.0), Some(0));
        assert_eq!(fs::read(&output)?, old);
        Ok(())
    }

    #[test]
    fn separates_export_columns_and_checks_transaction_dates() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let period = Period::from_months("2026-01", "2026-01")?;
        for sep in ["\t", ";", ","] {
            fs::write(file.path(), format!("거래일{sep}결제금액\n2026-01-31{sep}100\n"))?;
            let table = read(file.path(), Some(period))?;
            assert_eq!(table.headers, ["거래일", "결제금액"]);
            assert_eq!(table.rows[0][1], Data::Float(100.0));
            fs::write(file.path(), format!("거래일{sep}결제금액\n2026-02-01{sep}100\n"))?;
            assert!(validate_period(file.path(), period).is_err());
        }
        Ok(())
    }

    #[test]
    fn checks_approval_and_use_dates() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let period = Period::from_months("2026-01", "2026-01")?;
        for header in ["승인일", "이용일시", "거래일자", "결제일"] {
            fs::write(file.path(), format!("{header},결제금액\n2026-01-01,100\n"))?;
            validate_period(file.path(), period)?;
            for date in ["2026-02-01", "20260201", "확인불가", ""] {
                fs::write(file.path(), format!("{header},결제금액\n{date},100\n"))?;
                assert!(validate_period(file.path(), period).is_err(), "{header} {date}");
            }
        }
        Ok(())
    }

    #[test]
    fn excel_date_cells_are_checked_and_merged_as_the_same_moment() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let period = Period::from_months("2026-01", "2026-01")?;
        let shop = Shop { id: Uuid::new_v4(), name: "가상".into(), secret: None, portal_key: None };
        let mut job = Job::new(period, dir.path().into(), &[shop])?;
        let path = dir.path().join("input.xlsx");
        let save = |day: &str| -> Result<_> {
            let at = day.parse::<NaiveDate>()?.and_hms_opt(23, 59, 0).unwrap();
            let mut book = Workbook::new();
            let sheet = book.add_worksheet();
            sheet.write_row(0, 0, ["거래일시", "결제금액"])?;
            sheet.write_datetime_with_format(1, 0, at, &Format::new().set_num_format("yyyy-mm-dd hh:mm"))?;
            sheet.write_number(1, 1, 1000)?;
            book.save(&path)?;
            Ok(at)
        };
        for outside in ["2025-12-31", "2026-02-01"] {
            save(outside)?;
            let error = validate_period(&path, period).unwrap_err().to_string();
            assert!(error.contains("기간 밖"), "{error}");
        }
        let at = save("2026-01-31")?;
        validate_period(&path, period)?;
        witness(&mut job, 0, &path)?;
        let mut book = calamine::open_workbook_auto(merge(&job)?.path)?;
        let merged = book.worksheet_range("결제내역")?;
        assert_eq!(merged.height(), 2);
        assert!(merged.rows().nth(1).unwrap().iter().any(|c| c.as_datetime() == Some(at)), "{merged:?}");
        Ok(())
    }

    #[test]
    fn merge_does_not_lose_or_double_count_a_second_transaction_sheet() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let p = Period::from_months("2026-01", "2026-01")?;
        let shop = Shop { id: Uuid::new_v4(), name: "가상".into(), secret: None, portal_key: None };
        let mut job = Job::new(p, dir.path().into(), &[shop])?;
        let path = dir.path().join("input.xlsx");
        let mut wb = Workbook::new();
        wb.add_worksheet().write_string(0, 0, "안내")?;
        for (name, amount) in [("매출A", 1000), ("매출B", 2000)] {
            let sheet = wb.add_worksheet();
            sheet.set_name(name)?;
            sheet.write_row(0, 0, ["거래일", "결제금액"])?;
            sheet.write_string(1, 0, "2026-01-03")?;
            sheet.write_number(1, 1, amount)?;
            wb.save(&path)?;
            witness(&mut job, 0, &path)?;
            if name == "매출A" {
                assert_eq!(merge(&job)?.path, output_path(&job, 1));
            } else {
                let old = fs::read(output_path(&job, 1))?;
                let err = merge(&job).expect_err("여러 거래표를 확인하지 않고 다운로드 완료");
                assert!(format!("{err:#}").contains("매출B"));
                assert_eq!(fs::read(output_path(&job, 1))?, old);
                assert!(!output_path(&job, 2).exists());
            }
        }
        Ok(())
    }

    #[test]
    fn html_merge_requires_one_transaction_table_and_preserves_previous_output() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let period = Period::from_months("2026-01", "2026-01")?;
        let shop = Shop { id: Uuid::new_v4(), name: "가상".into(), secret: None, portal_key: None };
        let mut job = Job::new(period, dir.path().into(), &[shop])?;
        let source = dir.path().join("sample.xls");
        let table = |amount| {
            format!(
                "<table><tr><th>거래일</th><th>결제금액</th></tr><tr><td>2026-01-03</td><td>{amount}</td></tr></table>"
            )
        };
        let guide = "<table><tr><td>안내</td></tr></table>";
        fs::write(&source, format!("<html>{guide}<table><tr><td>{}</td></tr></table></html>", table(1000)))?;
        witness(&mut job, 0, &source)?;
        let output = merge(&job)?.path;
        let saved = fs::read(&output)?;
        let mut book = calamine::open_workbook_auto(&output)?;
        let rows = book.worksheet_range("결제내역")?;
        assert_eq!(rows.height(), 2);
        assert_eq!(rows[(1, 2)], Data::Float(1000.0));
        let coverage = book.worksheet_range("조회 범위")?;
        assert_eq!(coverage[(1, 3)], Data::String("다운로드 완료 · 파일 건수 미대조".into()));
        assert!(!Status::File("1-a.json".into()).uncounted(), "자동 조회는 건수를 대조한다");
        fs::write(&source, format!("<html>{guide}{}{}</html>", table(1000), table(2000)))?;
        assert!(validate_period(&source, period).is_err());
        witness(&mut job, 0, &source)?;
        assert!(merge(&job).is_err());
        assert_eq!(fs::read(output)?, saved);
        Ok(())
    }

    #[test]
    fn rejects_missing_transactions_after_filtering() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let period = Period::from_months("2026-01", "2026-01")?;
        for body in ["", "합계,0", "조회된 내역이 없습니다."] {
            fs::write(file.path(), format!("거래일,결제금액\n{body}\n"))?;
            assert!(validate_period(file.path(), period).is_err());
        }
        Ok(())
    }

    #[test]
    fn does_not_treat_html_login_as_a_transaction_export() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        fs::write(file.path(), "<html><title>로그인</title><table><tr><td>비밀번호</td></tr></table></html>")?;
        assert!(read(file.path(), None).is_err());
        Ok(())
    }

    #[test]
    fn reads_portal_xls_and_rejects_the_wrong_export_period() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let period = Period { from: "2026-11-01".parse()?, to: "2026-12-09".parse()? };
        let fixture = dir.path().join("source.xls");
        fs::write(
            &fixture,
            concat!(
                "<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><table>",
                "<tr><th colspan=\"3\">결제내역조회</th></tr>",
                "<tr><th colspan=\"3\">2026-11-01 ~ 2026-12-09</th></tr>",
                "<tr><th>거래일시</th><th>거래고유번호</th><th>결제(취소)금액</th></tr>",
                "<tr><td>2026-11-21 (09:11:12)</td><td>000004</td><td>-1,500</td></tr>",
                "</table></html>",
            ),
        )?;
        let actual = std::env::var_os("ZEROPAY_VERIFY_EXPORT").map(PathBuf::from);
        let source = actual.as_ref().unwrap_or(&fixture);
        validate_period(source, period)?;
        assert!(validate_period(source, Period { to: "2026-12-08".parse()?, ..period }).is_err());
        let shop = Shop { id: Uuid::new_v4(), name: "검증용 상호".into(), secret: None, portal_key: None };
        let mut job = Job::new(period, dir.path().into(), &[shop])?;
        witness(&mut job, 0, source)?;
        let combined = merge(&job)?;
        let mut book = calamine::open_workbook_auto(combined.path)?;
        let result = book.worksheet_range("결제내역")?;
        assert_eq!(result[(1, 0)], Data::String("검증용 상호".into()));
        assert!(result.height() > 1);
        if actual.is_none() {
            assert_eq!(result[(1, 2)], Data::String("000004".into()));
            assert_eq!(result[(1, 3)], Data::Float(-1500.0));
        }
        Ok(())
    }
}
