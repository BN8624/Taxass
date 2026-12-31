use super::{Book, Card};
use crate::import::{cell_text, compact, count_money, label_value, period_field, won, year_field};
use crate::model::Period;
use anyhow::{Context, Result, bail, ensure};
use calamine::{Data, DataType, Reader, open_workbook_auto_from_rs};
use chrono::{Datelike, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Origin {
    company: Option<String>,
    number: Option<String>,
    period: bool,
}

impl Origin {
    fn read(&mut self, row: &[Data], expected: &Period) -> Result<()> {
        let values = row.iter().map(cell_text).collect::<Vec<_>>();
        for (i, text) in values.iter().enumerate() {
            let (key, value) = label_value(text).unwrap_or((text, ""));
            let value = if value.is_empty() {
                values.iter().skip(i + 1).find(|s| !s.trim().is_empty()).map_or("", String::as_str)
            } else {
                value
            };
            match compact(key).as_str() {
                "회사명" | "업체명" | "상호" | "상호명" if !value.trim().is_empty() => {
                    let name = compact(value);
                    ensure!(
                        self.company.as_ref().is_none_or(|old| old == &name),
                        "원장에 서로 다른 회사명이 있습니다."
                    );
                    self.company = Some(name);
                }
                "사업자등록번호" | "사업자번호" if !value.trim().is_empty() => {
                    let id = compact(value).replace('-', "");
                    ensure!(
                        self.number.as_ref().is_none_or(|old| old == &id),
                        "원장에 서로 다른 사업자번호가 있습니다."
                    );
                    if id.len() == 10 && id.bytes().all(|b| b.is_ascii_digit()) {
                        self.number = Some(id);
                    }
                }
                "연도" | "년도" => {
                    let year = year_field(text).or_else(|| value.trim().trim_end_matches('년').parse().ok());
                    ensure!(year == Some(expected.end.year()), "원장 연도가 선택한 연도와 다릅니다.");
                }
                _ => {}
            }
            let period = period_field(text).or_else(|| {
                if matches!(compact(key).as_str(), "조회기간" | "기간") { period_field(value) } else { None }
            });
            if let Some((start, end)) = period {
                ensure!(
                    start == expected.start && end == expected.end,
                    "원장 기간 {start} ~ {end}이 선택한 기간 {}과 다릅니다.",
                    expected.label()
                );
                self.period = true;
            } else if matches!(compact(key).as_str(), "조회기간" | "기간")
                && !value.is_empty()
                && value.contains(['~', '～'])
            {
                bail!("원장 조회기간을 읽을 수 없습니다.");
            }
        }
        Ok(())
    }
    fn agrees(&self, other: &Self) -> Result<bool> {
        let same_number = self.number.as_ref().zip(other.number.as_ref());
        let same_name = self.company.as_ref().zip(other.company.as_ref());
        ensure!(same_number.is_none_or(|(a, b)| a == b), "계정별원장과 거래처원장의 사업자번호가 다릅니다.");
        ensure!(same_name.is_none_or(|(a, b)| a == b), "계정별원장과 거래처원장의 회사명이 다릅니다.");
        Ok((same_number.is_some() || same_name.is_some()) && self.period && other.period)
    }
}

fn rows<const N: usize>(
    path: &Path,
    headers: [&str; N],
    scope: Option<(&Period, &mut Origin)>,
    mut visit: impl FnMut([&Data; N]) -> Result<()>,
) -> Result<()> {
    rows_with(path, headers, [], scope, |cells, []| visit(cells))
}

/// `extra`는 없어도 되는 열이다.
fn rows_with<const N: usize, const M: usize>(
    path: &Path,
    headers: [&str; N],
    extra: [&str; M],
    scope: Option<(&Period, &mut Origin)>,
    mut visit: impl FnMut([&Data; N], [Option<&Data>; M]) -> Result<()>,
) -> Result<()> {
    let label = path.file_name().unwrap_or_default().to_string_lossy();
    let mut bytes = vec![];
    crate::open_bounded(path, &label)?.read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= crate::MAX_FILE, "{label} 용량 초과");
    let mut book = open_workbook_auto_from_rs(Cursor::new(bytes)).with_context(|| format!("{label} 열기 실패"))?;
    let mut scope = scope;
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
            if let Some((period, origin)) = scope.take() {
                for title in range.rows().take(i) {
                    origin.read(title, period).with_context(|| format!("{label} / {name}"))?;
                }
            }
            let cols = cols.map(Option::unwrap);
            let extra = extra.map(|h| labels.iter().position(|s| s == h));
            for (j, row) in range.rows().enumerate().skip(i + 1) {
                if row.iter().all(DataType::is_empty) {
                    continue;
                }
                visit(cols.map(|col| &row[col]), extra.map(|col| col.map(|i| &row[i])))
                    .with_context(|| format!("{label} / {name} {}행", range.start().unwrap().0 as usize + j + 1))?;
            }
            break;
        }
    }
    ensure!(found, "{label}에서 필요한 열을 찾지 못했습니다. {}", headers.join(", "));
    Ok(())
}

const ACCOUNT: [&str; 5] = ["일자", "적요", "거래처", "차변", "대변"];
const PARTNERS: [&str; 5] = ["거래처", "전기(월)이월", "차변", "대변", "잔액"];
const PURCHASES: [&str; 5] = ["거래일자", "카드사", "승인번호", "지급금액(A-B-C)", "지급예정일"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Account,
    Partners,
    Purchases,
}

/// 끌어다 놓은 엑셀이 어느 자료인지 열 이름으로 가린다. 내용은 쓰는 쪽에서 다시 읽고 확인한다.
pub fn kind(path: &Path) -> Result<Kind> {
    let label = path.file_name().unwrap_or_default().to_string_lossy();
    let mut bytes = vec![];
    crate::open_bounded(path, &label)?.read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= crate::MAX_FILE, "{label} 용량 초과");
    let mut book = open_workbook_auto_from_rs(Cursor::new(bytes)).with_context(|| format!("{label} 열기 실패"))?;
    for name in book.sheet_names() {
        for row in book.worksheet_range(&name)?.rows().take(30) {
            let labels: Vec<_> = row.iter().map(|c| cell_text(c).replace(' ', "")).collect();
            for (kind, headers) in [(Kind::Account, ACCOUNT), (Kind::Partners, PARTNERS), (Kind::Purchases, PURCHASES)]
            {
                if headers.iter().all(|h| labels.iter().any(|l| l == h)) {
                    return Ok(kind);
                }
            }
        }
    }
    bail!("{label}은 계정별원장·거래처원장·매입내역 엑셀이 아닙니다.")
}

fn card(cell: &Data) -> Result<String> {
    canonical(&cell_text(cell))
}

/// 매입내역의 카드사 이름을 원장과 같은 이름으로 바꾼다.
pub fn company(raw: &str) -> Result<String> {
    canonical(raw)
}

fn canonical(raw: &str) -> Result<String> {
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
    parse_date(cell, year, None)
}

fn parse_date(cell: &Data, year: i32, trade_month: Option<u32>) -> Result<NaiveDate> {
    if let Some(d) = cell.as_date() {
        return Ok(d);
    }
    let text = cell_text(cell).trim().replace(['.', '/'], "-");
    let text = if text.matches('-').count() == 1 {
        let month = text.split_once('-').unwrap().0.parse::<u32>()?;
        let year = year + i32::from(trade_month.is_some_and(|m| month < m));
        format!("{year}-{text}")
    } else {
        text
    };
    NaiveDate::parse_from_str(&text, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(&text, "%Y%m%d"))
        .with_context(|| format!("날짜를 확인하세요 ({text})."))
}

pub fn review(account: &Path, partners: &Path, purchases: &[PathBuf], month: NaiveDate) -> Result<Vec<Card>> {
    Ok(review_files(account, partners, purchases, month)?.cards)
}

pub fn review_files(account: &Path, partners: &Path, purchases: &[PathBuf], month: NaiveDate) -> Result<super::Review> {
    let (ledgers, bought) = sources([account, partners], purchases)?;
    let period = Period::through_month_of(month)?;
    let end = period.end;
    let mut partner = Origin::default();
    let mut account_origin = Origin::default();
    let (mut books, order, opening, mut total) = partner_books(partners, &period, &mut partner)?;
    let mut carried = None;
    let mut last = None;
    rows(account, ACCOUNT, Some((&period, &mut account_origin)), |[day, note, name, d, c]| {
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
    let verified = account_origin.agrees(&partner)?;
    let mut cards = finish(books, order, end, purchases, total)?;
    if !verified {
        for c in &mut cards {
            c.issues.push(
                "원장에 업체 또는 조회 기간 표시가 부족합니다. 같은 업체의 연초부터 마감월까지 자료인지 확인하세요."
                    .into(),
            );
            if c.status == super::Status::Matched {
                c.status = super::Status::Check;
            }
        }
    }
    // 읽는 사이에 바뀐 파일이면 어느 내용으로 대조했는지 알 수 없다.
    ledgers.check()?;
    bought.check()?;
    let company = partner.company.or(account_origin.company);
    Ok(super::Review { company, cards, unassigned: vec![], ledgers, purchases: bought })
}

fn sources(ledgers: [&Path; 2], purchases: &[PathBuf]) -> Result<(crate::Sources, crate::Sources)> {
    Ok((crate::Sources::of(ledgers)?, crate::Sources::of(purchases.iter().map(PathBuf::as_path))?))
}

type Books = BTreeMap<String, Book>;

fn finish(
    mut books: Books,
    order: Vec<String>,
    end: NaiveDate,
    purchases: &[PathBuf],
    mut total: u64,
) -> Result<Vec<Card>> {
    let mut seen = BTreeSet::new();
    let mut bought = vec![];
    for path in purchases {
        rows_with(
            path,
            PURCHASES,
            ["매입일자", "카드번호"],
            None,
            |[day, name, id, amount, due], [buy, number]| {
                let day = date(day, end.year())?;
                if day.year() != end.year() || day.month() != end.month() {
                    return Ok(());
                }
                let due = parse_date(due, day.year(), Some(day.month()))?;
                let name = card(name)?;
                ensure!(!cell_text(amount).trim().is_empty(), "지급금액이 없습니다.");
                let amount = won(amount)?;
                ensure!(
                    seen.insert((name.clone(), day, cell_text(id), amount, due)),
                    "{day} {name} 매입내역이 중복됩니다. 파일 기간을 확인하세요."
                );
                let filled = |cell: &Data| Some(cell_text(cell)).filter(|text| !text.trim().is_empty());
                let buy = match buy.filter(|cell| filled(cell).is_some()) {
                    Some(cell) => Some(parse_date(cell, day.year(), Some(day.month()))?),
                    None => None,
                };
                bought.push(super::Purchase {
                    company: name,
                    trade: day,
                    bought: buy,
                    due,
                    approval: filled(id),
                    card: number.and_then(filled),
                    amount,
                });
                Ok(())
            },
        )?;
    }
    for row in &bought {
        let cancel = super::late_cancel(row, &bought, end);
        if row.due <= end && !matches!(cancel, super::Cancel::Late(_)) {
            continue;
        }
        count_money(&mut total, &[row.amount])?;
        let book = books.entry(row.company.clone()).or_default();
        match cancel {
            super::Cancel::Late(late) => book.late.push(late),
            other => {
                book.unsure |= other == super::Cancel::Unsure;
                *book.scheduled.entry(row.trade).or_default() += row.amount;
            }
        }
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

pub fn review_direct(
    paths: &[PathBuf],
    request: &crate::DirectReview,
    account_code: &str,
    purchases: &[PathBuf],
) -> Result<super::Review> {
    let [first, second] = paths else {
        bail!("계정별원장과 거래처별 초기이월이 모두 필요합니다.")
    };
    let (ledgers, bought) = sources([first, second], purchases)?;
    let read = |path: &Path| -> Result<Vec<u8>> {
        let mut data = vec![];
        crate::open_bounded(path, &path.display().to_string())?.read_to_end(&mut data)?;
        ensure!(data.len() <= crate::MAX_FILE, "원장 파일 용량 초과");
        Ok(data)
    };
    let input = crate::import::parse_named(
        [read(first)?, read(second)?],
        ["위하고 원장 자료 1", "위하고 원장 자료 2"],
        Some(request),
    )?;
    let end = request.cutoff.context("마감월을 선택하세요.")?;
    ensure!(end == input.period.end, "마감월 말일이 회계기간과 맞지 않습니다.");
    let expected = crate::import::account_code(account_code);
    ensure!(
        input.account_balances.len() == 1
            && input.account_balances.keys().all(|a| a.key() == expected && a.debit_normal()),
        "선택한 미수금 계정과 수신한 원장이 다릅니다."
    );
    ensure!(!input.vendors.is_empty() || !input.unassigned.is_empty(), "마감일까지 거래처별 자료가 없습니다.");
    let mut total = 0;
    for row in &input.unassigned {
        count_money(&mut total, &[row.transaction.debit, row.transaction.credit])?;
    }
    split_vendors(&input.vendors)?;
    let mut books = Books::new();
    let mut order = vec![];
    for vendor in input.vendors {
        let name = canonical(&vendor.name)?;
        let book = books.entry(name.clone()).or_default();
        let (mut debit, mut credit) = (0, 0);
        count_money(&mut total, &[vendor.opening])?;
        for tx in vendor.transactions {
            count_money(&mut total, &[tx.debit, tx.credit])?;
            debit += tx.debit;
            credit += tx.credit;
            book.adjustment |= tx.debit < 0 || tx.credit < 0;
            let day = book.days.entry(tx.date).or_default();
            day[0] += tx.debit;
            day[1] += tx.credit;
        }

        order.push(name);
        book.totals = Some([vendor.opening, debit, credit, vendor.opening + debit - credit]);
    }
    let cards = finish(books, order, end, purchases, total)?;
    ledgers.check()?;
    bought.check()?;
    let company = Some(request.company.clone());
    Ok(super::Review { company, cards, unassigned: input.unassigned, ledgers, purchases: bought })
}

/// 카드사 하나가 코드 여러 개로 나뉘면 합치거나 나눠 대조하지 않고 고칠 코드를 알린다(사용자 2026-12-30,
/// "대부분 코드가 잘못 들어간거라 안내만 해주면 돼").
fn split_vendors(vendors: &[crate::model::Vendor]) -> Result<()> {
    let mut names = BTreeMap::<String, Vec<&crate::model::Vendor>>::new();
    for vendor in vendors {
        names.entry(canonical(&vendor.name)?).or_default().push(vendor);
    }
    let line = |v: &crate::model::Vendor| {
        let mut text = format!("· [{}] {} 전표 {}건", v.code, v.name, v.transactions.len());
        let days = v.transactions.iter().map(|t| t.date);
        if let (Some(first), Some(last)) = (days.clone().min(), days.max()) {
            text.push_str(&format!(" ({} ~ {})", first.format("%m-%d"), last.format("%m-%d")));
        }
        if v.opening != 0 {
            text.push_str(" · 초기이월 있음");
        }
        text
    };
    if let Some(unnamed) = names.get("거래처명 없음") {
        bail!(
            "거래처명이 없는 코드가 있어 대조하지 않았습니다.\n{}\n위하고에서 거래처를 확인해 고친 뒤 '원장 다시 받기'를 누르세요.",
            unnamed.iter().map(|v| line(v)).collect::<Vec<_>>().join("\n")
        );
    }
    let split = names.values().filter(|v| v.len() > 1).flatten().map(|v| line(v)).collect::<Vec<_>>();
    ensure!(
        split.is_empty(),
        "같은 카드사가 거래처 코드 여러 개로 나뉘어 있어 대조하지 않았습니다. 코드가 잘못 들어간 전표가 있는지 확인하세요.\n{}\n위하고에서 전표와 초기이월의 거래처 코드를 하나로 고친 뒤 '원장 다시 받기'를 누르세요.",
        split.join("\n")
    );
    Ok(())
}

fn partner_books(partners: &Path, period: &Period, origin: &mut Origin) -> Result<(Books, Vec<String>, i64, u64)> {
    let mut books = BTreeMap::<String, Book>::new();
    let mut order = vec![];
    let mut total = 0;
    let mut opening = 0;
    rows(partners, PARTNERS, Some((period, origin)), |[name, o, d, c, b]| {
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
    Ok((books, order, opening, total))
}

pub fn partner_balances(path: &Path, month: NaiveDate) -> Result<Vec<(String, i64)>> {
    Ok(partner_ledger(path, month)?.balances)
}

pub struct PartnerLedger {
    pub company: Option<String>,
    pub balances: Vec<(String, i64)>,
    pub source: crate::Sources,
}

pub fn partner_ledger(path: &Path, month: NaiveDate) -> Result<PartnerLedger> {
    let source = crate::Sources::of([path])?;
    let mut origin = Origin::default();
    let (books, order, _, _) = partner_books(path, &Period::through_month_of(month)?, &mut origin)?;
    let balances = order
        .into_iter()
        .map(|name| {
            let [o, d, c, b] = books[&name].totals.unwrap();
            ensure!(o + d - c == b, "{name} 거래처원장의 이월·차변·대변과 잔액이 다릅니다.");
            Ok((name, b))
        })
        .collect::<Result<_>>()?;
    source.check()?;
    Ok(PartnerLedger { company: origin.company, balances, source })
}

/// balances가 None이면 원장 없이 카드사별 지급예정액만 모은다. 이때 Status는 자료에 확인할 것이 있는지만 뜻한다.
pub fn compare_payouts<'a>(
    balances: Option<&[(String, i64)]>,
    month: NaiveDate,
    purchases: impl IntoIterator<Item = (&'a str, NaiveDate, NaiveDate, i64)>,
    late: impl IntoIterator<Item = (&'a str, super::LateCancel)>,
    warning: Option<&str>,
) -> Result<Vec<Card>> {
    let end = Period::through_month_of(month)?.end;
    let start = end.with_day(1).unwrap();
    let mut amounts = BTreeMap::<String, super::Daily>::new();
    let mut total = 0;
    let mut found = false;
    for (name, trade, due, net) in purchases {
        if !(start..=end).contains(&trade) {
            continue;
        }
        found = true;
        if due > end {
            count_money(&mut total, &[net])?;
            *amounts.entry(canonical(name)?).or_default().entry(trade).or_default() += net;
        }
    }
    let mut cancels = BTreeMap::<String, Vec<super::LateCancel>>::new();
    for (name, cancel) in late {
        cancels.entry(canonical(name)?).or_default().push(cancel);
    }
    ensure!(found, "저장된 자료에 선택한 달의 거래가 없습니다.");
    ensure!(balances.is_none_or(|b| !b.is_empty()), "대조할 원장이 없습니다.");
    let mut order = Vec::new();
    let mut ledger = BTreeMap::new();
    for (name, value) in balances.unwrap_or_default() {
        let name = canonical(name)?;
        count_money(&mut total, &[*value])?;
        ensure!(ledger.insert(name.clone(), *value).is_none(), "중복된 거래처입니다. {name}");
        order.push(name);
    }
    let known: BTreeSet<_> = amounts.keys().chain(cancels.keys()).cloned().collect();
    order.extend(known.into_iter().filter(|name| !ledger.contains_key(name)));
    Ok(order
        .into_iter()
        .map(|name| {
            let daily = amounts.remove(&name).unwrap_or_default();
            let sum = daily.values().sum::<i64>();
            let balance = ledger.get(&name).copied();
            let mut issues = vec![];
            if let Some(reason) = warning {
                issues.push(reason.to_owned());
            }
            let status = match balance {
                None if balances.is_some() => {
                    issues.push("원장에 없는 카드사입니다.".into());
                    super::Status::NoLedger
                }
                Some(n) if n != sum => {
                    issues.push(format!("지급예정액과 원장 잔액 차이 {}원", sum - n));
                    super::Status::Difference
                }
                _ if warning.is_some() => super::Status::Check,
                _ => super::Status::Matched,
            };
            Card {
                late_cancels: cancels.remove(&name).unwrap_or_default(),
                name,
                balance,
                scheduled: Some(daily),
                issues,
                status,
                forward: None,
                reverse: None,
                payments: vec![],
            }
        })
        .collect())
}
