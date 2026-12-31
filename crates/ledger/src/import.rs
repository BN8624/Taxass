// 거래처별 초기이월과 계정별 원장 엑셀을 읽어 거래처별 거래로 바꾼다
use crate::model::*;
use anyhow::{Context, Result, bail, ensure};
use calamine::{Data, DataType, Reader, open_workbook_auto_from_rs};
use chrono::{Datelike, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;

mod direct;

type Balances = BTreeMap<Account, i64>;

fn raw_book(bytes: Vec<u8>, label: &str) -> Result<RawBook> {
    let mut book =
        open_workbook_auto_from_rs(Cursor::new(bytes)).with_context(|| format!("{label} 엑셀을 열 수 없습니다."))?;
    book.sheet_names()
        .into_iter()
        .map(|name| {
            let range =
                book.worksheet_range(&name).with_context(|| format!("{label}의 {name} 탭을 읽을 수 없습니다."))?;
            let (row, _) = range.start().unwrap_or((0, 0));
            Ok(RawSheet { name, row_offset: row as usize, rows: range.rows().map(|row| row.to_vec()).collect() })
        })
        .collect()
}

pub(crate) fn compact(value: &str) -> String {
    value.chars().filter(|c| !c.is_whitespace()).collect()
}

pub fn cell_text(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        _ => cell.to_string(),
    }
}

pub(crate) fn label_value(raw: &str) -> Option<(&str, &str)> {
    raw.split_once([':', '：']).map(|(key, val)| (key.trim(), val.trim()))
}

#[derive(Default)]
struct CompanyCheck {
    // First positively identified contributing sheet, for an actionable conflict message.
    owner: Option<(String, String)>,
    unmarked: Vec<String>,
}

impl CompanyCheck {
    fn check_sheet(&mut self, file: &str, sheet: &RawSheet, layout: &SheetLayout, contributes: bool) -> Result<()> {
        let source = format!("{file} / {}", sheet.name);
        let mut marked = false;
        for cell in layout.fields(sheet) {
            let Some((key, value)) = cell.get_string().and_then(label_value) else { continue };
            if compact(key) != "회사명" || value.is_empty() {
                continue;
            }
            marked = true;
            if let Some((first, at)) = &self.owner {
                ensure!(
                    compact(first) == compact(value),
                    "데이터 탭의 회사명이 다릅니다: {at} ({first}), {source} ({value})."
                );
            } else {
                self.owner = Some((value.to_owned(), source.clone()));
            }
        }
        if !marked && contributes {
            self.unmarked.push(source);
        }
        Ok(())
    }
}

fn full_date(s: &str) -> Option<NaiveDate> {
    ["%Y-%m-%d", "%Y.%m.%d", "%Y/%m/%d", "%Y%m%d"]
        .iter()
        .find_map(|format| NaiveDate::parse_from_str(s.trim(), format).ok())
}

type Dates = (NaiveDate, NaiveDate);
pub(crate) fn period_field(raw: &str) -> Option<Dates> {
    let raw = label_value(raw)
        .filter(|(key, _)| matches!(compact(key).as_str(), "조회기간" | "기간"))
        .map_or(raw, |(_, v)| v);
    let (a, b) = raw.split_once(['~', '～'])?;
    Some((full_date(a)?, full_date(b)?))
}
pub(crate) fn year_field(raw: &str) -> Option<i32> {
    let (key, value) = label_value(raw)?;
    matches!(compact(key).as_str(), "년도" | "연도").then(|| value.trim_end_matches('년').trim().parse().ok()).flatten()
}

fn page_marker(value: &str) -> bool {
    let value = compact(value);
    let number = |s: &str| !s.is_empty() && s.len() <= 5 && s.bytes().all(|c| c.is_ascii_digit());
    let (page, labelled) = match label_value(&value) {
        Some(("쪽" | "페이지" | "Page" | "PAGE", v)) => (v, true),
        None => (value.as_str(), false),
        _ => return false,
    };
    page.split_once('/').map_or_else(|| labelled && number(page), |(n, total)| number(n) && number(total))
}
// The first preamble can span any number of lines. Later page preambles
// must lead into a repeated table header; ordinary postings remain body rows.
struct SheetLayout {
    titles: Vec<bool>,
    data: bool,
    table: bool,
}
impl SheetLayout {
    fn fields<'a>(&'a self, sheet: &'a RawSheet) -> impl Iterator<Item = &'a Data> {
        sheet.rows.iter().zip(&self.titles).filter(|(_, title)| **title).flat_map(|(r, _)| r)
    }
    fn new(sheet: &RawSheet, role: FileRole) -> Self {
        let mut titles = vec![false; sheet.rows.len()];
        let mut first = true;
        let mut date_col = None::<usize>;
        for (i, row) in sheet.rows.iter().enumerate() {
            let header = match role {
                FileRole::Ledger => Columns::from_header(row).is_some(),
                FileRole::Openings => opening_columns(row).is_some(),
            };
            if !header {
                continue;
            }
            if first {
                titles[..i].fill(true);
                first = false;
            } else {
                for j in (0..i).rev() {
                    if date_col.is_some_and(|idx| date(&sheet.rows[j][idx], 2000).is_some()) {
                        break;
                    }
                    if !sheet.rows[j].iter().all(|c| {
                        matches!(c, Data::Empty)
                            || c.get_string().is_some_and(|v| {
                                v.trim().is_empty()
                                    || page_marker(v)
                                    || period_field(v).is_some()
                                    || matches!(compact(v).as_str(), "계정별원장" | "거래처별초기이월")
                                    || label_value(v).is_some_and(|(k, _)| {
                                        matches!(compact(k).as_str(), "회사명" | "계정과목" | "년도" | "연도")
                                    })
                            })
                    }) {
                        break;
                    }
                    titles[j] = true;
                }
            }
            if matches!(role, FileRole::Ledger) {
                date_col = Columns::from_header(row).map(|c| c.date);
            }
        }
        let mut data = false;
        let mut ledger = None;
        let mut opening = None;
        for (r, title) in sheet.rows.iter().zip(&titles) {
            if *title {
                continue;
            }
            match role {
                FileRole::Ledger => {
                    if let Some(c) = Columns::from_header(r) {
                        ledger = Some(c);
                        continue;
                    }
                    if let Some(c) = ledger {
                        data |= date(&r[c.date], 2000).is_some() || compact(&cell_text(&r[c.memo])) == "전기이월";
                    }
                }
                FileRole::Openings => {
                    if let Some(c) = opening_columns(r) {
                        opening = Some(c);
                        continue;
                    }
                    if let Some((code, _, account, label, _)) = opening {
                        data |= !vendor_code(&r[code]).is_empty()
                            || !account_code(&cell_text(&r[account])).is_empty()
                            || !matches!(
                                compact(&cell_text(&r[label])).trim_matches(['[', ']']),
                                "" | "합계" | "소계" | "누계"
                            );
                    }
                }
            }
            if data {
                break;
            }
        }
        Self { titles, data, table: !first }
    }
}

fn consistent_field<T: Copy + Eq>(
    book: &RawBook,
    layouts: &[SheetLayout],
    select: impl Fn(&SheetLayout) -> bool,
    field: impl Fn(&str) -> Option<T>,
    describe: impl Fn(T) -> String,
    label: &str,
) -> Result<Option<T>> {
    let mut first: Option<(T, &str)> = None;
    for (sheet, layout) in book.iter().zip(layouts).filter(|(_, l)| select(l)) {
        for v in layout.fields(sheet).filter_map(|c| c.get_string().and_then(&field)) {
            if let Some((prev, name)) = first {
                ensure!(
                    v == prev,
                    "자료 탭의 {label}이 다릅니다: {name} ({}), {} ({}).",
                    describe(prev),
                    sheet.name,
                    describe(v)
                );
            } else {
                first = Some((v, &sheet.name))
            }
        }
    }
    Ok(first.map(|(v, _)| v))
}

fn date(cell: &Data, year: i32) -> Option<NaiveDate> {
    if let Some(s) = cell.get_string() {
        return full_date(s).or_else(|| {
            let (month, day) = s.trim().split_once(['-', '/', '.'])?;
            NaiveDate::from_ymd_opt(year, month.trim().parse().ok()?, day.trim().parse().ok()?)
        });
    }
    cell.as_date()
}

const EXCEL_INTEGER: i64 = 9_007_199_254_740_991;

pub(crate) fn won(cell: &Data) -> Result<i64> {
    let value = match cell {
        Data::Empty => Some(0),
        Data::Int(n) => Some(*n),
        Data::Float(f) if f.fract() == 0.0 && f.abs() <= EXCEL_INTEGER as f64 => Some(*f as i64),
        Data::String(s) if s.trim().is_empty() => Some(0),
        Data::String(s) => {
            let s = s.trim();
            if let Some(n) = s.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
                taxass_money::ungroup(n.trim()).and_then(|v| v.parse::<i64>().ok()).and_then(i64::checked_neg)
            } else {
                taxass_money::ungroup(s).and_then(|v| v.parse().ok())
            }
        }
        _ => None,
    };
    value
        .filter(|n| n.unsigned_abs() <= EXCEL_INTEGER as u64)
        .with_context(|| format!("정수 원화 금액을 읽을 수 없습니다 ({cell})."))
}

pub(crate) fn count_money(total: &mut u64, values: &[i64]) -> Result<()> {
    for value in values {
        *total += value.unsigned_abs();
        ensure!(*total <= EXCEL_INTEGER as u64, "원장 금액이 엑셀에서 정확히 표시할 수 있는 범위를 초과했습니다.");
    }
    Ok(())
}

pub(crate) fn account_code(raw: &str) -> String {
    let raw = compact(raw);
    // The opening balance export appends "00" to the three-digit ledger code.
    if raw.len() == 5 && raw.bytes().all(|c| c.is_ascii_digit()) && raw.ends_with("00") {
        raw[..3].to_owned()
    } else {
        raw
    }
}

#[derive(Clone, Debug)]
struct AccountLabel {
    code: String,
    name: String,
}

impl AccountLabel {
    fn key(&self) -> &str {
        if self.code.is_empty() { &self.name } else { &self.code }
    }

    fn heading(raw: &str) -> Self {
        let (code, name) = raw.trim_start().strip_prefix('[').and_then(|s| s.split_once(']')).unwrap_or(("", raw));
        Self { code: account_code(code), name: compact(name) }
    }

    fn account(&self, side: BalanceSide) -> Account {
        Account {
            code: self.code.clone(),
            name: if self.name.is_empty() { self.code.clone() } else { self.name.clone() },
            side,
        }
    }
}

fn vendor_code(c: &Data) -> String {
    let text = cell_text(c);
    let text = text.trim();
    if !text.is_empty() && text.bytes().all(|ch| ch.is_ascii_digit()) && text.len() < 6 {
        format!("{text:0>6}")
    } else {
        text.to_owned()
    }
}

type OpeningColumns = (usize, usize, usize, usize, usize);

fn opening_columns(row: &[Data]) -> Option<OpeningColumns> {
    let labels: Vec<_> = row.iter().map(|c| compact(&cell_text(c))).collect();
    let name = labels.iter().position(|s| s == "거래처명" || s == "거래처")?;
    let label = labels.iter().position(|s| s == "계정과목")?;
    let amount = labels.iter().position(|s| s == "금액" || s == "이월금액")?;
    let mut codes = labels.iter().enumerate().filter_map(|(i, s)| (s == "코드" || s.ends_with("코드")).then_some(i));
    Some((codes.next()?, name, codes.next()?, label, amount))
}

struct OpeningVendor {
    name: String,
    amount: i64,
    source: Location,
}

struct OpeningAccount {
    label: AccountLabel,
    vendors: BTreeMap<String, OpeningVendor>,
    total: i64,
}

type OpeningAccounts = BTreeMap<String, OpeningAccount>;

fn opening_balance(
    book: &RawBook,
    layouts: &[SheetLayout],
    magnitude: &mut u64,
    names: &mut CompanyCheck,
    file: &str,
) -> Result<OpeningAccounts> {
    let mut accounts = OpeningAccounts::new();
    let mut found = false;
    let mut empty_templates = Vec::new();
    for (sheet_index, (sheet, layout)) in book.iter().zip(layouts).enumerate() {
        let mut columns = None;
        let mut owner_checked = false;
        for (index, row) in sheet.rows.iter().enumerate() {
            if layout.titles[index] {
                continue;
            }
            if let Some(found_columns) = opening_columns(row) {
                columns = Some(found_columns);
                found = true;
                continue;
            }
            let Some((code_col, name_col, account_col, label_col, amount_col)) = columns else {
                continue;
            };
            let label = AccountLabel {
                name: compact(&cell_text(&row[label_col])),
                code: account_code(&cell_text(&row[account_col])),
            };
            let code = vendor_code(&row[code_col]);
            let name = cell_text(&row[name_col]);
            if label.code.is_empty()
                && code.is_empty()
                && matches!(label.name.trim_matches(['[', ']']), "" | "합계" | "소계" | "누계")
            {
                continue;
            }
            if !owner_checked {
                names.check_sheet(file, sheet, layout, true)?;
                owner_checked = true;
            }
            let row_num = index + sheet.row_offset + 1;
            ensure!(!label.key().is_empty(), "초기이월 {row_num}행의 계정과목을 확인하세요.");
            ensure!(!code.is_empty(), "초기이월 {row_num}행의 거래처 코드를 확인하세요.");
            let amount = won(&row[amount_col]).with_context(|| format!("초기이월 {row_num}행"))?;
            count_money(magnitude, &[amount])?;
            let group = accounts.entry(label.key().to_owned()).or_insert_with(|| OpeningAccount {
                label,
                vendors: BTreeMap::new(),
                total: 0,
            });
            let entry = OpeningVendor {
                name: name.trim().to_owned(),
                amount,
                source: Location { sheet: sheet_index, row: row_num },
            };
            ensure!(
                group.vendors.insert(code, entry).is_none(),
                "초기이월 {row_num}행에 동일 계정·거래처가 중복됩니다."
            );
            group.total += amount;
        }
        if !owner_checked
            && columns.is_some()
            && layout.fields(sheet).any(|v| v.get_string().and_then(year_field).is_some())
        {
            empty_templates.push((sheet, layout));
        }
    }
    // A genuine, empty yearly opening report may be the only positive company evidence.
    // Do not treat a cover or a stray empty sheet in a populated book as an identity source.
    if accounts.is_empty() {
        for (sheet, layout) in empty_templates {
            names.check_sheet(file, sheet, layout, false)?;
        }
    }
    ensure!(found, "거래처별 초기이월의 열 제목을 찾을 수 없습니다.");
    Ok(accounts)
}

#[derive(Clone, Copy)]
struct Columns {
    date: usize,
    memo: usize,
    code: usize,
    name: usize,
    debit: usize,
    credit: usize,
    balance: usize,
}

impl Columns {
    fn from_header(row: &[Data]) -> Option<Self> {
        let labels: Vec<_> = row.iter().map(|c| compact(&cell_text(c))).collect();
        let find = |options: &[&str]| labels.iter().position(|s| options.contains(&s.as_str()));
        Some(Self {
            date: find(&["날짜", "일자"])?,
            memo: find(&["적요란", "적요"])?,
            code: find(&["코드", "거래처코드"])?,
            name: find(&["거래처", "거래처명"])?,
            debit: find(&["차변"])?,
            credit: find(&["대변"])?,
            balance: find(&["잔액"])?,
        })
    }
}

struct Posted {
    transaction: Transaction,
    code: String,
    name: String,
    reported: i64,
}

struct Carry {
    debit: i64,
    credit: i64,
    balance: i64,
}

struct Section {
    label: Option<AccountLabel>,
    start: Location,
    carry: Option<Carry>,
    transactions: Vec<Posted>,
}

impl Section {
    fn opening(&self) -> i64 {
        self.carry.as_ref().map_or(0, |carry| carry.balance)
    }
}

fn location(book: &RawBook, source: Location) -> String {
    format!("원장 {} {}행", book[source.sheet].name, source.row)
}

fn scan_sections(
    book: &RawBook,
    year: i32,
    layouts: &[SheetLayout],
    magnitude: &mut u64,
    names: &mut CompanyCheck,
    file: &str,
) -> Result<Vec<Section>> {
    let mut sections = Vec::new();
    for (sheet_index, (sheet, layout)) in book.iter().zip(layouts).enumerate() {
        let previous_sections = sections.len();
        let mut columns = None;
        let mut heading = None::<AccountLabel>;
        let mut active = None::<Section>;
        for (index, row) in sheet.rows.iter().enumerate() {
            let source = Location { sheet: sheet_index, row: index + sheet.row_offset + 1 };
            let at = || location(book, source);
            if columns.is_none_or(|c: Columns| date(&row[c.date], year).is_none())
                && let Some(title) = row.iter().find_map(|c| {
                    let (key, value) = label_value(c.get_string()?)?;
                    (compact(key) == "계정과목").then_some(value)
                })
            {
                let label = AccountLabel::heading(title);
                ensure!(!label.key().is_empty(), "{}: 계정과목 제목을 읽을 수 없습니다.", at());
                if active
                    .as_ref()
                    .and_then(|section| section.label.as_ref())
                    .is_some_and(|current| current.key() == label.key())
                {
                    continue;
                }
                sections.extend(active.take());
                heading = Some(label);
                continue;
            }
            if layout.titles[index] {
                continue;
            }
            if let Some(header) = Columns::from_header(row) {
                columns = Some(header);
                continue;
            }
            let Some(cols) = columns else { continue };
            let memo = cell_text(&row[cols.memo]);
            let date_cell = &row[cols.date];
            let money = |column| won(&row[column]).with_context(at);
            if cell_text(date_cell).trim().is_empty() {
                let caption = compact(&memo);
                if caption == "전기이월" {
                    sections.extend(active.take());
                    active = Some(Section {
                        label: heading.take(),
                        start: source,
                        carry: Some(Carry {
                            debit: money(cols.debit)?,
                            credit: money(cols.credit)?,
                            balance: money(cols.balance)?,
                        }),
                        transactions: vec![],
                    });
                } else if !matches!(caption.trim_matches(['[', ']']), "계" | "월계" | "누계" | "합계" | "소계" | "총계")
                    && (money(cols.debit)? != 0 || money(cols.credit)? != 0)
                {
                    bail!("{}: 차변·대변 금액이 있지만 거래일이 비어 있습니다.", at());
                }
                continue;
            }
            let section = active.get_or_insert_with(|| Section {
                label: heading.take(),
                start: source,
                carry: None,
                transactions: vec![],
            });
            let day = date(date_cell, year).with_context(|| format!("{}: 거래일을 읽을 수 없습니다.", at()))?;
            ensure!(
                section.transactions.last().is_none_or(|previous| previous.transaction.date <= day),
                "{}: 원장 날짜가 역순입니다. 회계연도가 1월에 시작하지 않는 업체(예: 9월말 법인)는 '위하고에서 받기'로 대조하세요.",
                at()
            );
            let debit = money(cols.debit)?;
            let credit = money(cols.credit)?;
            count_money(magnitude, &[debit, credit])?;
            section.transactions.push(Posted {
                transaction: Transaction { date: day, memo, debit, credit, source },
                code: vendor_code(&row[cols.code]),
                name: cell_text(&row[cols.name]).trim().to_owned(),
                reported: money(cols.balance)?,
            });
        }
        sections.extend(active);
        if sections.len() != previous_sections {
            names.check_sheet(file, sheet, layout, true)?;
        }
    }
    ensure!(!sections.is_empty(), "계정별 원장의 열 제목과 계정 구간을 찾을 수 없습니다.");
    Ok(sections)
}

fn match_label(label: &AccountLabel, openings: &OpeningAccounts) -> Result<AccountLabel> {
    if let Some(opening) = openings.get(label.key())
        && label.name.is_empty()
    {
        return Ok(opening.label.clone());
    }
    if label.code.is_empty() && !openings.contains_key(label.key()) {
        let mut candidates = openings.values().filter(|entry| entry.label.name == label.name);
        if let Some(found) = candidates.next() {
            ensure!(
                candidates.next().is_none(),
                "계정과목 {}에 코드가 여러 개 있습니다. 원장에 계정 코드를 표시하세요.",
                label.name
            );
            return Ok(found.label.clone());
        }
    }
    Ok(label.clone())
}

fn section_labels(sections: &[Section], openings: &OpeningAccounts, book: &RawBook) -> Result<Vec<AccountLabel>> {
    let mut used = BTreeSet::new();
    let mut labels: Vec<_> = sections
        .iter()
        .map(|section| section.label.as_ref().map(|label| match_label(label, openings)).transpose())
        .collect::<Result<_>>()?;
    for (section, label) in sections.iter().zip(&labels) {
        if let Some(label) = label {
            ensure!(
                used.insert(label.key().to_owned()),
                "{}: 계정과목 {}의 원장 구간이 중복됩니다.",
                location(book, section.start),
                label.key()
            );
        }
    }
    for (section, label) in sections.iter().zip(&mut labels) {
        if label.is_some() {
            continue;
        }
        let mut candidates =
            openings.values().filter(|entry| !used.contains(entry.label.key()) && entry.total == section.opening());
        let first = candidates.next();
        let second = candidates.next();
        let Some(found) = first.filter(|_| second.is_none()) else {
            bail!(
                "{}: 계정명이 없는 구간을 초기이월 합계 {}원으로 특정할 수 없습니다. 계정과목이 표시된 원장을 넣으세요.",
                location(book, section.start),
                section.opening()
            );
        };
        used.insert(found.label.key().to_owned());
        *label = Some(found.label.clone());
    }
    Ok(labels.into_iter().map(Option::unwrap).collect())
}

fn balance_side(section: &Section, book: &RawBook) -> Result<BalanceSide> {
    let mut candidates = [BalanceSide::Debit, BalanceSide::Credit].to_vec();
    let mut running = section.opening();
    if let Some(carry) = &section.carry
        && (carry.debit != 0 || carry.credit != 0)
    {
        candidates.retain(|side| side.change(carry.debit, carry.credit) == carry.balance);
        ensure!(
            !candidates.is_empty(),
            "{}: 전기이월의 차변·대변과 잔액이 일치하지 않습니다.",
            location(book, section.start)
        );
    }
    for post in &section.transactions {
        let tx = &post.transaction;
        candidates.retain(|side| running + side.change(tx.debit, tx.credit) == post.reported);
        ensure!(
            !candidates.is_empty(),
            "{}: 차변·대변을 반영한 누적 잔액이 원장 잔액과 다릅니다.",
            location(book, tx.source)
        );
        running = post.reported;
    }
    match candidates.as_slice() {
        [side] => Ok(*side),
        [_, _] if section.opening() == 0 => Ok(BalanceSide::Debit),
        _ => bail!("{}: 기초이월의 차변·대변 방향을 원장에서 확인할 수 없습니다.", location(book, section.start)),
    }
}

struct LedgerReading {
    vendors: Vec<Vendor>,
    unassigned: Vec<Unassigned>,
    balances: Balances,
    latest: Option<NaiveDate>,
    ignored_after: usize,
    missing_accounts: Vec<String>,
    opening_gaps: Vec<String>,
}

pub(crate) const OPENING_GAP_MEMO: &str = "거래처별 초기이월 차액";

fn read_ledger(
    book: &RawBook,
    sections: Vec<Section>,
    period: &Period,
    mut openings: OpeningAccounts,
    direct: bool,
) -> Result<LedgerReading> {
    let labels = section_labels(&sections, &openings, book)?;
    let mut balances = Balances::new();
    let mut all_vendors = Vec::new();
    let mut unassigned = Vec::new();
    let mut latest = None::<NaiveDate>;
    let mut ignored_after = 0;
    let mut opening_gaps = Vec::new();

    for (section, label) in sections.into_iter().zip(labels) {
        let opening = openings.remove(label.key());
        let carry = section.opening();
        let account = label.account(balance_side(&section, book)?);
        // 도우미 ledgerAccount의 tot와 원장 전기이월 차액은 직접 받기에서 '거래처 없음' 한 줄로 둔다.
        let gap = carry - opening.as_ref().map_or(0, |record| record.total);
        if gap != 0 {
            ensure!(
                direct,
                "{}: 초기이월 합계와 원장 전기이월이 다릅니다. 같은 기수의 누적 원장과 초기이월 파일을 확인하세요.",
                account.name()
            );
            let (debit, credit) = account.opening_columns(gap);
            unassigned.push(Unassigned {
                account: account.clone(),
                transaction: Transaction {
                    date: period.start,
                    memo: OPENING_GAP_MEMO.into(),
                    debit,
                    credit,
                    source: section.start,
                },
                name: "거래처 없음".into(),
                balance: carry,
            });
            opening_gaps.push(format!("{}({}원)", account.name(), crate::output::comma(gap)));
        }
        let mut vendors = BTreeMap::new();
        if let Some(opening) = opening {
            for (code, entry) in opening.vendors {
                vendors.insert(
                    code.clone(),
                    Vendor {
                        account: account.clone(),
                        code,
                        name: entry.name,
                        opening: entry.amount,
                        opening_source: Some(entry.source),
                        transactions: vec![],
                    },
                );
            }
        }
        let mut balance = carry;
        let mut unassigned_total = gap;
        for post in section.transactions {
            let tx = post.transaction;
            ensure!(tx.date >= period.start, "{}: 검토 연도 이전 거래가 있습니다.", location(book, tx.source));
            latest = latest.max(Some(tx.date));
            if tx.date > period.end {
                ignored_after += 1;
                continue;
            }
            balance = post.reported;
            if post.code.is_empty() {
                unassigned_total += account.change(tx.debit, tx.credit);
                unassigned.push(Unassigned { account: account.clone(), transaction: tx, name: post.name, balance });
                continue;
            }
            let vendor = vendors.entry(post.code.clone()).or_insert_with(|| Vendor {
                account: account.clone(),
                code: post.code,
                name: String::new(),
                opening: 0,
                opening_source: None,
                transactions: vec![],
            });
            if vendor.name.is_empty() {
                vendor.name = post.name;
            }
            vendor.transactions.push(tx);
        }
        for vendor in vendors.values_mut().filter(|v| v.name.is_empty()) {
            vendor.name = "거래처명 없음".into();
        }
        let calculated: i64 = vendors
            .values()
            .map(|v| v.opening + v.transactions.iter().map(|t| account.change(t.debit, t.credit)).sum::<i64>())
            .sum();
        ensure!(
            calculated + unassigned_total == balance,
            "{} 거래처 잔액과 코드 없는 증감 합계가 계정 원장과 다릅니다.",
            account.name()
        );
        balances.insert(account, balance);
        all_vendors.extend(vendors.into_values());
    }

    let missing_accounts = openings
        .into_values()
        .filter(|account| account.vendors.values().any(|v| v.amount != 0))
        .map(|account| if account.label.name.is_empty() { account.label.code } else { account.label.name })
        .collect();
    Ok(LedgerReading {
        vendors: all_vendors,
        unassigned,
        balances,
        latest,
        ignored_after,
        missing_accounts,
        opening_gaps,
    })
}

#[derive(Clone, Copy)]
enum FileRole {
    Ledger,
    Openings,
}

fn file_role(book: &RawBook) -> Option<FileRole> {
    let (mut ledger, mut openings) = (false, false);
    for row in book.iter().flat_map(|sheet| &sheet.rows) {
        ledger |= Columns::from_header(row).is_some();
        openings |= opening_columns(row).is_some();
    }
    match (ledger, openings) {
        (true, false) => Some(FileRole::Ledger),
        (false, true) => Some(FileRole::Openings),
        _ => None,
    }
}

fn closing_period(declared: Option<(NaiveDate, NaiveDate)>, year: i32, sections: &[Section]) -> Result<Period> {
    let annual_end = NaiveDate::from_ymd_opt(year, 12, 31).context("검토 연도를 확인하세요.")?;

    // A shorter report explicitly selects a cutoff, including months with no activity.
    // A full-year report can be exported midyear, so its latest dated entry supplies the month.
    let declared_end = declared.map(|(_, end)| end).filter(|end| end.year() == year);
    let basis = match declared_end {
        Some(end) if end < annual_end => end,
        _ => sections
            .iter()
            .flat_map(|section| &section.transactions)
            .map(|post| post.transaction.date)
            .filter(|day| day.year() == year)
            .max()
            .or(declared_end)
            .context("계정별 원장에서 마감월을 읽을 수 없습니다.")?,
    };
    Period::through_month_of(basis)
}

fn legacy_helper_layout(book: &RawBook, sections: &[Section], start: NaiveDate, end: NaiveDate) -> bool {
    let [s] = book.as_slice() else { return false };
    let first = |i: usize| s.rows.get(i)?.first()?.get_string();
    first(0) == Some("계정별 원장")
        && first(1) == Some(format!("조회기간 : {start} ~ {end}").as_str())
        && first(2).is_some_and(|s| s.starts_with("회사명 : "))
        && sections.iter().flat_map(|section| &section.transactions).all(|p| {
            let i = p.transaction.source.row - 1 - s.row_offset;
            first(i) == Some(p.transaction.date.to_string().as_str())
        })
}

pub fn parse(files: [Vec<u8>; 2]) -> Result<Input> {
    parse_named(files, ["첫 번째 파일", "두 번째 파일"], None)
}

pub(crate) fn parse_named(
    files: [Vec<u8>; 2],
    names: [&str; 2],
    direct: Option<&crate::DirectReview>,
) -> Result<Input> {
    let [first, second] = files;
    let first = raw_book(first, names[0])?;
    let second = raw_book(second, names[1])?;
    let (ledger, openings, ledger_file, opening_file) = match (file_role(&first), file_role(&second)) {
        (Some(FileRole::Ledger), Some(FileRole::Openings)) => (first, second, names[0], names[1]),
        (Some(FileRole::Openings), Some(FileRole::Ledger)) => (second, first, names[1], names[0]),
        _ => bail!("거래처별 초기이월과 계정별 원장을 하나씩 넣으세요."),
    };
    let ledger_layout: Vec<_> = ledger.iter().map(|s| SheetLayout::new(s, FileRole::Ledger)).collect();
    let opening_layout: Vec<_> = openings.iter().map(|s| SheetLayout::new(s, FileRole::Openings)).collect();
    let has_postings = ledger_layout.iter().any(|l| l.data);
    let declared = consistent_field(
        &ledger,
        &ledger_layout,
        |l| l.data || (!has_postings && l.table),
        period_field,
        |(a, b)| format!("{a} ~ {b}"),
        "조회기간",
    )?;
    let has_openings = opening_layout.iter().any(|l| l.data);
    let opening_year = consistent_field(
        &openings,
        &opening_layout,
        |l| l.data || (!has_openings && l.table),
        year_field,
        |y| format!("{y}년"),
        "이월 연도",
    )?;
    let scope = direct::scope(&ledger, &ledger_layout)?;
    let opening_scope = direct::scope(&openings, &opening_layout)?;
    ensure!(
        scope == opening_scope,
        "원장과 초기이월의 업체코드·기수·회계기간 정보가 다릅니다. 같은 기수의 두 파일을 다시 받으세요."
    );
    if let Some(request) = direct {
        let scope = scope.as_ref().context("업체코드와 기수를 확인할 수 없습니다. 두 파일을 다시 받으세요.")?;
        ensure!(
            scope.code == request.company_code
                && scope.term == request.gisu
                && scope.dates == (request.start, request.end),
            "선택한 업체코드·기수·회계기간과 받은 파일이 다릅니다."
        );
    }
    let year = if let Some(scope) = &scope {
        let (start, end) = scope.dates;
        ensure!(declared == Some((start, end)), "원장 조회기간이 기수의 전체 회계기간과 다릅니다.");
        ensure!(opening_year.is_some_and(|y| y == start.year() || y == end.year()), "초기이월 연도가 기수와 다릅니다.");
        start.year()
    } else {
        let year = opening_year
            .or_else(|| declared.map(|(start, _)| start.year()))
            .context("초기이월과 원장에서 검토 연도를 읽을 수 없습니다.")?;
        if let Some((start, _)) = declared {
            ensure!(start.year() == year, "초기이월 연도({year}년)와 계정별 원장 연도({}년)가 다릅니다.", start.year());
        }
        year
    };
    let mut ownership = CompanyCheck::default();
    let mut magnitude = 0;
    let opening_accounts = opening_balance(&openings, &opening_layout, &mut magnitude, &mut ownership, opening_file)?;
    let sections = scan_sections(&ledger, year, &ledger_layout, &mut magnitude, &mut ownership, ledger_file)?;
    let (company_name, _) = ownership.owner.context("데이터 탭에서 회사명을 찾을 수 없습니다.")?;
    let term = match direct {
        Some(request) => {
            ensure!(
                compact(&company_name) == compact(&request.company),
                "선택한 업체와 받은 원장의 회사명이 다릅니다."
            );
            Some((request.start, request.end, request.cutoff))
        }
        None => match declared {
            Some((start, end))
                if scope.is_some()
                    || (start.day() == 1
                        && start.checked_add_months(chrono::Months::new(12)) == end.succ_opt()
                        && legacy_helper_layout(&ledger, &sections, start, end)) =>
            {
                Some((start, end, None))
            }
            Some((start, end)) if (start.month(), start.day()) != (1, 1) => {
                ensure!(
                    !legacy_helper_layout(&ledger, &sections, start, end),
                    "이 원장에는 전체 기수를 확인할 정보가 없습니다. 도우미 0.11.6으로 다시 받으세요."
                );
                bail!(
                    "원장 조회기간이 누적 검토기간을 포함하지 않습니다. 기수 시작일부터 받은 파일을 넣거나 '위하고에서 받기'를 사용하세요."
                )
            }
            _ => None,
        },
    };
    let period = if let Some((start, end, cutoff)) = term {
        ensure!(start <= end && (end - start).num_days() < 366, "위하고 회계기간을 확인하세요.");
        let latest = sections.iter().flat_map(|s| &s.transactions).map(|post| post.transaction.date).max();
        ensure!(latest.is_none_or(|day| day <= end), "기수 종료일 이후 거래가 있습니다.");
        let basis = cutoff.or(latest).unwrap_or(end);
        ensure!((start..=end).contains(&basis), "마감월이 회계기간을 벗어났습니다.");
        Period { start, end: Period::through_month_of(basis)?.end.min(end) }
    } else {
        closing_period(declared, year, &sections)?
    };
    let reading = read_ledger(&ledger, sections, &period, opening_accounts, direct.is_some())?;
    let mut coverage = Vec::new();
    match declared {
        Some((start, end)) if start > period.start || end < period.end => {
            coverage.push(format!("원장 조회기간 {start} ~ {end}이 누적 검토기간을 모두 포함하지 않습니다."));
        }
        None => coverage.push("원장 조회기간 표시를 찾을 수 없어 마감 자료 범위를 확인해야 합니다.".into()),
        _ => {}
    }
    if reading.ignored_after > 0 {
        coverage.push(format!("기준일 이후 거래 {}건은 기말 잔액에서 제외했습니다.", reading.ignored_after));
    }
    if !reading.opening_gaps.is_empty() {
        coverage.push(format!(
            "거래처별 초기이월 합계가 원장 전기이월과 달라 차액을 '거래처 없음'으로 두었습니다. {}",
            reading.opening_gaps.join(", ")
        ));
    }
    if !reading.missing_accounts.is_empty() {
        coverage.push(format!(
            "초기이월에만 있는 계정은 계정별 원장이 필요합니다. {}",
            reading.missing_accounts.join(", ")
        ));
    }
    Ok(Input {
        company: company_name,
        unmarked_sheets: ownership.unmarked,
        period,
        latest: reading.latest,
        coverage,
        vendors: reading.vendors,
        unassigned: reading.unassigned,
        account_balances: reading.balances,
        ledger,
        openings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_xlsxwriter::Workbook;

    #[test]
    fn grouped_won_requires_thousands() {
        assert!(won(&Data::String("1,0,00".into())).is_err());
        assert_eq!(won(&Data::String("(1,000)".into())).unwrap(), -1000);
    }
    #[test]
    fn reads_other_accounts_and_reports_transactions_without_a_vendor_code() -> Result<()> {
        let mut ledger = Workbook::new();
        let sheet = ledger.add_worksheet();
        sheet.write_string(0, 0, "2026.01.01 ~ 2026.11.30")?;
        sheet.write_string(1, 0, "회사명 : 대조업체")?;
        sheet.write_string(1, 6, "계정과목 : [112] 공사미수금")?;
        sheet.write_row(2, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
        sheet.write_row(3, 0, ["11-01", "공사 대금", "000002", "공사업체"])?;
        sheet.write_number(3, 4, 150)?;
        sheet.write_number(3, 6, 150)?;
        sheet.write_string(5, 1, "전기이월")?;
        sheet.write_number(5, 5, 50)?;
        sheet.write_number(5, 6, 50)?;
        sheet.write_row(6, 0, ["02-01", "지급", "000001", "이월 거래처"])?;
        sheet.write_number(6, 4, 50)?;
        sheet.write_row(7, 0, ["11-04", "발생", "000002", "공사업체"])?;
        sheet.write_number(7, 5, 230)?;
        sheet.write_number(7, 6, 230)?;
        sheet.write_row(8, 0, ["11-15", "이월 거래처 지급"])?;
        sheet.write_number(8, 4, 70)?;
        sheet.write_number(8, 6, 160)?;

        let mut openings = Workbook::new();
        let sheet = openings.add_worksheet();
        sheet.write_string(0, 2, "년도 : 2026년")?;
        sheet.write_row(1, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
        sheet.write_row(2, 0, ["000001", "이월 거래처", "98700", "기타보증금"])?;
        sheet.write_number(2, 4, 50)?;

        let input = parse([ledger.save_to_buffer()?, openings.save_to_buffer()?])?;
        let accounts: Vec<_> = input
            .account_balances
            .iter()
            .map(|(account, balance)| (account.key(), account.name(), account.side, *balance))
            .collect();
        assert_eq!(
            accounts,
            [("112", "공사미수금", BalanceSide::Debit, 150), ("987", "기타보증금", BalanceSide::Credit, 160),]
        );
        let [unassigned] = input.unassigned.as_slice() else {
            panic!("expected one code-less posting");
        };
        assert_eq!(unassigned.account.key(), "987");
        assert_eq!(unassigned.transaction.source.row, 9);
        assert_eq!(unassigned.transaction.debit, 70);
        assert_eq!(unassigned.balance, 160);
        let report = crate::output::Report::from(input);
        let supplier = report.rows.iter().find(|row| row.vendor.account.key() == "987").unwrap();
        assert_eq!(supplier.balance, 230);
        Ok(())
    }

    #[test]
    fn missing_date_on_last_posting_is_not_a_subtotal() -> Result<()> {
        let [_, openings] = crate::fixture::books("가상상사")?;
        let mut ledger = Workbook::new();
        let sheet = ledger.add_worksheet();
        sheet.write_string(0, 0, "2026.01.01 ~ 2026.11.30")?;
        sheet.write_string(1, 6, "계정과목 : [112] 공사미수금")?;
        sheet.write_row(2, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
        sheet.write_row(3, 0, ["11-01", "판매", "000001", "가상상사", "100", "", "100"])?;
        sheet.write_row(4, 0, ["", "[ 월 계 ]", "", "", "100", "", "100"])?;
        parse([ledger.save_to_buffer()?, openings.clone()])?;
        ledger.worksheet_from_index(0)?.write_row(5, 0, ["", "판매", "000001", "가상상사", "200", "", "300"])?;
        let error = parse([ledger.save_to_buffer()?, openings]).err().unwrap();
        assert!(error.to_string().contains("6행"));
        Ok(())
    }

    #[test]
    fn excel_date_cells_give_the_same_postings_as_text_dates() -> Result<()> {
        let [_, openings] = crate::fixture::books("가상상사")?;
        let days: [NaiveDate; 2] = ["2026-01-31".parse()?, "2026-11-01".parse()?];
        for typed in [false, true] {
            let mut ledger = Workbook::new();
            let sheet = ledger.add_worksheet();
            sheet.write_string(0, 0, "2026.01.01 ~ 2026.11.30")?;
            sheet.write_string(1, 6, "계정과목 : [112] 공사미수금")?;
            sheet.write_row(2, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
            for (row, (day, balance)) in (3..).zip(days.into_iter().zip(["100", "200"])) {
                sheet.write_row(row, 0, ["", "판매", "000001", "가상상사", "100", "", balance])?;
                if typed {
                    let serial = (day - "1899-12-30".parse::<NaiveDate>()?).num_days() as f64;
                    let format = rust_xlsxwriter::Format::new().set_num_format("mm-dd");
                    sheet.write_number_with_format(row, 0, serial, &format)?;
                } else {
                    sheet.write_string(row, 0, day.format("%m-%d").to_string())?;
                }
            }
            let input = parse([ledger.save_to_buffer()?, openings.clone()])?;
            let read: Vec<_> = input.vendors.iter().flat_map(|v| &v.transactions).map(|t| t.date).collect();
            assert_eq!(read, days, "날짜형 {typed}");
            assert_eq!(*input.account_balances.values().next().unwrap(), 200);
        }
        Ok(())
    }

    #[test]
    fn names_both_years_when_the_files_disagree() -> Result<()> {
        let [ledger, _] = crate::fixture::books("검증 거래처")?;
        let mut openings = Workbook::new();
        let sheet = openings.add_worksheet();
        sheet.write_string(0, 0, "년도 : 2025년")?;
        sheet.write_row(1, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
        let error = parse([ledger, openings.save_to_buffer()?]).err().unwrap();
        assert_eq!(error.to_string(), "초기이월 연도(2025년)와 계정별 원장 연도(2026년)가 다릅니다.");
        Ok(())
    }

    #[test]
    fn direct_uses_corresponding_data_headers_not_an_example_tab() -> Result<()> {
        let mut book = Workbook::new();
        book.add_worksheet().set_name("안내")?.write_string(0, 0, "1999.01.01 ~ 1999.01.31")?;
        let sheet = book.add_worksheet();
        sheet.write_string(0, 0, "2026.10.01 ~ 2027.09.30")?.write_row(
            0,
            1,
            ["Taxass 원장 v1", "업체코드 : 7000001", "기수 : 16", "회계기간 : 2026-10-01 ~ 2027-09-30"],
        )?;
        sheet.write_string(1, 0, "회사명 : 가상상사")?;
        sheet.write_string(1, 6, "계정과목 : [112] 미수금")?;
        sheet.write_row(2, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
        sheet.write_row(3, 0, ["2027-02-01", "판매", "000001", "가상거래처", "700", "", "700"])?;
        let mut opening = Workbook::new();
        let sheet = opening.add_worksheet();
        sheet.write_string(0, 0, "거래처별 초기이월")?.write_row(
            0,
            1,
            ["Taxass 원장 v1", "업체코드 : 7000001", "기수 : 16", "회계기간 : 2026-10-01 ~ 2027-09-30"],
        )?;
        sheet.write_row(1, 0, ["회사명 : 가상상사", "년도 : 2027년"])?;
        sheet.write_row(2, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
        let request = crate::DirectReview {
            company: "가상상사".into(),
            company_code: "7000001".into(),
            gisu: 16,
            start: "2026-10-01".parse()?,
            end: "2027-09-30".parse()?,
            cutoff: None,
        };
        let input = parse_named([book.save_to_buffer()?, opening.save_to_buffer()?], ["원장", "이월"], Some(&request))?;
        assert_eq!(input.period.start, request.start);
        assert_eq!(input.period.end.to_string(), "2027-02-28");
        assert_eq!(*input.account_balances.values().next().unwrap(), 700);
        Ok(())
    }

    #[test]
    fn year_to_date_keeps_opening_and_ignores_later_settlement() -> Result<()> {
        let mut ledger = Workbook::new();
        let sheet = ledger.add_worksheet();
        sheet.write_string(0, 0, "2026.01.01 ~ 2026.12.31")?;
        sheet.write_string(1, 0, "회사명 : 대조업체")?;
        sheet.write_string(1, 6, "계정과목 : [108] 외상매출금")?;
        sheet.write_row(2, 0, ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"])?;
        sheet.write_string(3, 1, "전기이월")?;
        sheet.write_number(3, 4, 50)?;
        sheet.write_number(3, 6, 50)?;
        sheet.write_row(4, 0, ["02-01", "[품명] 판매", "000012", "대조상대"])?;
        sheet.write_number(4, 4, 90)?;
        sheet.write_number(4, 6, 140)?;
        sheet.write_row(5, 0, ["07-01", "수금", "000012", "대조상대"])?;
        sheet.write_number(5, 5, 140)?;
        sheet.write_number(5, 6, 0)?;

        let mut openings = Workbook::new();
        let sheet = openings.add_worksheet();
        sheet.write_string(0, 0, "회사명 : 대조업체")?;
        sheet.write_string(0, 2, "년도 : 2026년")?;
        sheet.write_row(1, 0, ["코드", "거래처명", "코드", "계정과목", "금액"])?;
        sheet.write_row(2, 0, ["000012", "대조상대", "10800", "외상매출금"])?;
        sheet.write_number(2, 4, 50)?;
        let ledger_bytes = ledger.save_to_buffer()?;
        let opening_bytes = openings.save_to_buffer()?;
        let automatic = parse([opening_bytes.clone(), ledger_bytes])?;
        assert_eq!(automatic.period.end.to_string(), "2026-07-31");
        assert_eq!(*automatic.account_balances.values().next().unwrap(), 0);
        let sheet = ledger.worksheet_from_index(0)?;
        sheet.write_string(0, 0, "2026.01.01 ~ 2026.06.30")?;
        let half = parse([ledger.save_to_buffer()?, opening_bytes])?;
        assert_eq!(half.period.end.to_string(), "2026-06-30");
        assert_eq!(*half.account_balances.values().next().unwrap(), 140);
        assert_eq!(half.vendors.len(), 1);
        assert_eq!(half.vendors[0].transactions.len(), 1);
        assert!(half.coverage.iter().any(|message| message.contains("이후 거래 1건")));
        Ok(())
    }
}
