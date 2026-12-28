use super::{Book, Card};
use crate::import::{cell_text, count_money, won};
use crate::model::Period;
use anyhow::{Context, Result, bail, ensure};
use calamine::{Data, DataType, Reader, open_workbook_auto_from_rs};
use chrono::{Datelike, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

fn rows<const N: usize>(
    path: &Path,
    headers: [&str; N],
    mut visit: impl FnMut([&Data; N]) -> Result<()>,
) -> Result<()> {
    let label = path.file_name().unwrap_or_default().to_string_lossy();
    let mut bytes = vec![];
    crate::open_bounded(path, &label)?.read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= crate::MAX_FILE, "{label} 용량 초과");
    let mut book = open_workbook_auto_from_rs(Cursor::new(bytes)).with_context(|| format!("{label} 열기 실패"))?;
    let mut found = false;
    for name in book.sheet_names() {
        let range = book.worksheet_range(&name)?;
        for (i, row) in range.rows().take(30).enumerate() {
            let labels: Vec<_> = row.iter().map(|c| cell_text(c).replace(' ', "")).collect();
            let cols = headers.map(|h| labels.iter().position(|s| s == h));
            if cols.contains(&None) {
                continue;
            }
            ensure!(!found, "{label}에 같은 양식의 시트가 여러 개입니다. 원본 한 시트만 선택하세요.");
            found = true;
            let cols = cols.map(Option::unwrap);
            for (j, row) in range.rows().enumerate().skip(i + 1) {
                if row.iter().all(DataType::is_empty) {
                    continue;
                }
                visit(cols.map(|col| &row[col]))
                    .with_context(|| format!("{label} / {name} {}행", range.start().unwrap().0 as usize + j + 1))?;
            }
            break;
        }
    }
    ensure!(found, "{label}에서 필요한 열을 찾지 못했습니다. {}", headers.join(", "));
    Ok(())
}

fn card(cell: &Data) -> Result<String> {
    let raw = cell_text(cell);
    let name = raw.trim();
    ensure!(!name.is_empty(), "거래처명이 비어 있습니다.");
    Ok(match name {
        "KB카드" | "KB국민카드" => "국민카드",
        "농협NH카드" | "NH농협카드" => "농협카드",
        _ => name,
    }
    .into())
}

fn date(cell: &Data, year: i32) -> Result<NaiveDate> {
    if let Some(d) = cell.as_date() {
        return Ok(d);
    }
    let text = cell_text(cell).trim().replace(['.', '/'], "-");
    let text = if text.matches('-').count() == 1 { format!("{year}-{text}") } else { text };
    NaiveDate::parse_from_str(&text, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(&text, "%Y%m%d"))
        .with_context(|| format!("날짜를 확인하세요 ({text})."))
}

pub fn review(account: &Path, partners: &Path, purchases: &[PathBuf], month: NaiveDate) -> Result<Vec<Card>> {
    let end = Period::through_month_of(month)?.end;
    let mut books = BTreeMap::<String, Book>::new();
    let mut order = vec![];
    let mut total = 0;
    let mut opening = 0;
    rows(partners, ["거래처", "전기(월)이월", "차변", "대변", "잔액"], |[name, o, d, c, b]| {
        let name = card(name)?;
        if name.replace(' ', "") == "합계" {
            return Ok(());
        }
        ensure!(!cell_text(b).trim().is_empty(), "잔액이 비어 있습니다.");
        let totals = [won(o)?, won(d)?, won(c)?, won(b)?];
        count_money(&mut total, &totals)?;
        opening += totals[0];
        ensure!(!books.contains_key(&name), "{name} 거래처가 중복됩니다.");
        order.push(name.clone());
        books.insert(name, Book { totals: Some(totals), ..Default::default() });
        Ok(())
    })?;
    ensure!(!books.is_empty(), "거래처원장에 자료가 없습니다.");
    let mut carried = None;
    let mut last = None;
    rows(account, ["일자", "적요", "거래처", "차변", "대변"], |[day, note, name, d, c]| {
        let label = cell_text(note).replace(' ', "");
        if matches!(label.as_str(), "[월계]" | "[누계]" | "[일계]") {
            return Ok(());
        }
        let (d, c) = (won(d)?, won(c)?);
        count_money(&mut total, &[d, c])?;
        if label == "전기이월" {
            ensure!(carried.replace(d - c).is_none(), "전기이월이 중복됩니다.");
            return Ok(());
        }
        let date = date(day, end.year())?;
        ensure!(
            date.year() == end.year() && date <= end,
            "{date} 거래가 선택 기간을 벗어납니다. 마감월까지의 원장을 선택하세요."
        );
        last = Some(last.map_or(date, |prev: NaiveDate| prev.max(date)));
        let book = books.entry(card(name)?).or_default();
        book.adjustment |= d < 0 || c < 0;
        let entry = book.days.entry(date).or_default();
        entry[0] += d;
        entry[1] += c;
        Ok(())
    })?;
    ensure!(last.is_some_and(|d| d.month() == end.month()), "선택한 마감월의 계정별원장 거래가 없습니다.");
    ensure!(carried.unwrap_or_default() == opening, "계정별원장 전기이월과 거래처별 이월 합계가 다릅니다.");
    let mut seen = BTreeSet::new();
    for path in purchases {
        rows(
            path,
            ["거래일자", "카드사", "승인번호", "지급금액(A-B-C)", "지급예정일"],
            |[day, name, id, amount, due]| {
                let day = date(day, end.year())?;
                if day.year() != end.year() || day.month() != end.month() {
                    return Ok(());
                }
                let due = date(due, end.year())?;
                let name = card(name)?;
                ensure!(!cell_text(amount).trim().is_empty(), "지급금액이 없습니다.");
                let amount = won(amount)?;
                ensure!(
                    seen.insert((name.clone(), day, cell_text(id), amount, due)),
                    "{day} {name} 매입내역이 중복됩니다. 파일 기간을 확인하세요."
                );
                if due > end {
                    count_money(&mut total, &[amount])?;
                    *books.entry(name).or_default().scheduled.entry(day).or_default() += amount;
                }
                Ok(())
            },
        )?;
    }
    if !purchases.is_empty() && seen.is_empty() {
        bail!("매입내역에 선택한 달의 거래가 없습니다.");
    }
    let mut cards = vec![];
    for name in order {
        cards.push(books.remove(&name).unwrap().check(name, end, !purchases.is_empty()));
    }
    cards.extend(books.into_iter().map(|(name, book)| book.check(name, end, !purchases.is_empty())));
    Ok(cards)
}
