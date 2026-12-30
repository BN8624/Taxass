//! 회계 원장(예수금·가지급금·미수금)과 급여 장부의 세금을 맞춰 본다. 장부 값은 바꾸지 않는다. [PAY-D22]
//!
//! 전표는 급여 자료의 금액대로 입력하지만 적요는 업체마다 다르다. 그래서 적요는 첫 자리만 정하고, 맞지 않는 칸은
//! 급여 자료의 금액(칸 합계, 합쳐 적은 금액, 사람별 금액)과 똑같은 줄을 찾아 채운다(`fill`, 사용자 2026-12-24).
//! 금액이 똑같을 때만 옮긴다. 비슷한 금액은 짐작하지 않고 다른 칸이나 `unsure`로 둔다.

use crate::ledger::{Ledger, same_code};
use crate::num;
use crate::output::Sheets;
use chrono::{Datelike, NaiveDate};
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// 예수금
pub const WITHHELD: &str = "25400";
/// 환급이 쌓이는 계정: 가지급금(업체에 따라 134 또는 137, 사용자 2026-12-29), 미수금(사용자 2026-12-24)
pub const REFUNDS: [&str; 3] = ["13400", "13700", "12000"];
pub const TAX_NAMES: [&str; 2] = ["소득세", "지방세"];

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub account: String,
    pub date: NaiveDate,
    pub memo: String,
    pub debit: i64,
    pub credit: i64,
}

/// 한 해 표에 쓰는 원장 줄. 적요를 못 알아봐도 금액으로 찾으므로 카드 미수금만 빼고 모두 담는다.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Books {
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// 위하고 합계잔액시산표와 잔액이 같은지. false면 빠진 줄이 있을 수 있다.
    pub verified: bool,
    pub received: NaiveDate,
    /// 받을 때 열려 있던 회계기간의 (기수, 첫날)
    #[serde(default)]
    pub fiscal: Option<(i32, NaiveDate)>,
    /// `from` 앞에서 넘어온 가지급금·미수금 잔액의 합. 세금 말고 다른 돈도 섞여 있다. 모르면 None.
    #[serde(default)]
    pub opening: Option<i64>,
    pub lines: Vec<Line>,
}

impl Books {
    pub fn new(from: NaiveDate, to: NaiveDate, verified: bool, received: NaiveDate, all: Vec<Line>) -> Self {
        let mut lines: Vec<Line> = all
            .into_iter()
            .filter(|l| l.account == WITHHELD || is_tax(&l.memo) || !flat(&l.memo).contains("카드"))
            .collect();
        lines.sort_by_key(|l| l.date);
        Self { from, to, verified, received, fiscal: None, opening: None, lines }
    }

    /// 한 해가 두 기수에 걸치면 `13기 1~9월 · 14기 10~12월`. 12월 법인은 None.
    pub fn terms(&self, year: i32) -> Option<String> {
        let (gisu, start) = self.fiscal?;
        let first = start.month();
        if first == 1 {
            return None;
        }
        let later = gisu + year - start.year();
        let span = |a: u32, b: u32| if a == b { a.to_string() } else { format!("{a}~{b}") };
        Some(format!("{}기 {}월 · {later}기 {}월", later - 1, span(1, first - 1), span(first, 12)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Income {
    Salary,
    Exit,
    Daily,
    Business,
    Other,
    YearEnd,
    Retirement,
    Payout,
}

impl Income {
    pub fn label(self) -> &'static str {
        match self {
            Income::Salary => "급여",
            Income::Exit => "중도퇴사",
            Income::Daily => "일용직",
            Income::Business => "사업소득",
            Income::Other => "기타소득",
            Income::YearEnd => "연말정산",
            Income::Retirement => "퇴직소득",
            Income::Payout => "이자배당소득",
        }
    }

    /// 표에서 이 묶음의 머리글
    fn heading(self) -> Option<&'static str> {
        match self {
            Income::Salary | Income::YearEnd => Some("급여대장"),
            Income::Payout => None,
            i => Some(i.label()),
        }
    }
}

/// 원장과 다른 칸. month 0은 1년 합계(연말정산·퇴직소득·이자배당소득)다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub income: Income,
    pub month: u32,
    /// 0 소득세, 1 지방세
    pub tax: usize,
    pub payroll: i64,
    pub ledger: i64,
    /// 비교에 쓴 원장 줄(없으면 빈 글자)
    pub from: String,
}

impl Diff {
    pub fn label(&self) -> String {
        let when = if self.month == 0 { String::new() } else { format!("{}월 ", self.month) };
        format!("{when}{} {}", self.income.label(), TAX_NAMES[self.tax])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsure {
    pub date: NaiveDate,
    pub account: &'static str,
    pub memo: String,
    pub amount: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Refund {
    pub carried: i64,
    pub arose: i64,
    pub offset: i64,
    pub received: i64,
}

impl Refund {
    pub fn left(self) -> i64 {
        self.carried + self.arose - self.offset - self.received
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub diffs: Vec<Diff>,
    pub unsure: Vec<Unsure>,
    /// 원장과 맞춰 본 칸 수(양쪽이 모두 0인 칸은 세지 않는다)
    pub compared: usize,
    /// 장부에는 세금이 있지만 원장에 아직 전표가 없는 달
    pub no_ledger: Vec<u32>,
    /// 달마다의 전표가 하나도 없는 원장에서, 장부에는 있지만 전표를 찾지 못해 0원과 비교하지 않은 연간 세금
    pub unposted: Vec<String>,
    /// 소득세, 지방세
    pub refund: [Refund; 2],
    /// 넘어온 환급 가운데 발생 전표도, 금액이 같은 기초잔액도 없어 쓴 금액으로 거꾸로 셈한 금액(국세+지방세).
    /// 신고서와는 맞추지 않는다: 원천징수이행상황신고서에는 지방세가 없다(사용자 2026-12-24).
    pub missing: i64,
    /// 급여대장에 없어도 연말정산현황으로 맞음이 확인된 금액, 전년도 장부가 있어야 확인되는 금액 [PAY-D30], 비교하지 않은 인정상여 [PAY-D32]
    pub notes: Vec<String>,
}

fn flat(memo: &str) -> String {
    memo.chars().filter(|c| !c.is_whitespace()).collect()
}

fn has(memo: &str, words: &[&str]) -> bool {
    words.iter().any(|w| memo.contains(w))
}

/// 원천징수한 세금을 적은 적요인지
fn is_tax(memo: &str) -> bool {
    let m = flat(memo);
    has(&m, &["갑근", "소득세", "지방세", "주민세", "원천세", "근로세"])
        && !has(
            &m,
            &[
                "법인세",
                "법인지방",
                "법인소득",
                "종합소득",
                "종소세",
                "부가세",
                "부가가치",
                "양도소득",
                "재산세",
                "자동차세",
            ],
        )
}

fn is_local(memo: &str) -> usize {
    usize::from(has(&flat(memo), &["지방", "주민세"]))
}

fn income(memo: &str) -> Income {
    let m = flat(memo);
    let table: [(&[&str], Income); 8] = [
        (&["중도퇴", "중도정산"], Income::Exit),
        (&["연말정산"], Income::YearEnd),
        (&["퇴직"], Income::Retirement),
        (&["이자", "배당"], Income::Payout),
        (&["일용"], Income::Daily),
        (&["사업"], Income::Business),
        (&["기타"], Income::Other),
        (&[], Income::Salary),
    ];
    table.iter().find(|(words, _)| words.is_empty() || has(&m, words)).map_or(Income::Salary, |(_, i)| *i)
}

/// 전표가 가리키는 귀속월. 적요에 월이 없거나 여러 달이면 전표 날짜의 달이고, `lag`이면 20일까지의 전표는 앞달이다
/// (다음 달 지급일에 적는 업체). 다른 해의 달이면 None.
fn month_of(line: &Line, year: i32, lag: bool) -> Option<u32> {
    static MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[^\d~\-/.])(\d{1,2})월").unwrap());
    let written =
        MONTH.captures(&flat(&line.memo)).and_then(|c| c[1].parse::<u32>().ok()).filter(|m| (1..=12).contains(m));
    let written = match written {
        None if lag && line.date.day() <= 20 => (line.date.month() + 10) % 12 + 1,
        m => m.unwrap_or(line.date.month()),
    };
    // 12월분을 다음 해 초에, 1월분을 전년 말에 적은 전표
    let owner = match (written, line.date.month()) {
        (10.., 1..=3) => line.date.year() - 1,
        (1..=2, 11..) => line.date.year() + 1,
        _ => line.date.year(),
    };
    (owner == year).then_some(written)
}

type Key = (Income, u32, usize);

#[derive(Default, Clone)]
struct Slot {
    payroll: i64,
    /// `payroll` 가운데 퇴사자 환급. 급여 예수금과 따로 적기도 하고 뺀 금액으로 적기도 한다.
    exit: i64,
    /// (원장 줄, 그 줄에서 이 칸에 해당하는 금액)
    items: Vec<(usize, i64)>,
}

impl Slot {
    fn ledger(&self) -> i64 {
        self.items.iter().map(|i| i.1).sum()
    }
    fn gap(&self) -> i64 {
        self.ledger() - self.payroll
    }
    fn has(&self, positive: bool) -> bool {
        self.items.iter().any(|i| (i.1 > 0) == positive)
    }
    /// 아직 찾아야 할 금액: 모자란 전부, 퇴사 환급을 뺀 급여, 퇴사 환급. 없으면 0.
    fn wants(&self) -> [i64; 3] {
        if self.gap() == 0 {
            return [0; 3];
        }
        let split = |v: i64| if self.exit != 0 && !self.has(v > 0) { v } else { 0 };
        [-self.gap(), split(self.payroll - self.exit), split(self.exit)]
    }
}

fn yearly(kind: Income) -> bool {
    matches!(kind, Income::YearEnd | Income::Retirement | Income::Payout)
}

/// 원장 줄을 칸에 놓은 결과
#[derive(Clone)]
struct Placed {
    slots: BTreeMap<Key, Slot>,
    /// 아직 자리가 없는 줄(적요를 못 알아본 줄 포함)
    free: Vec<usize>,
    /// 원장 줄마다 급여 칸에 더하는 금액(예수는 양수, 환급 발생은 음수)
    value: Vec<i64>,
    /// 적요로 본 줄의 달. 올해가 아니면 None.
    month: Vec<Option<u32>>,
}

impl Placed {
    /// 줄의 달과 칸의 달이 얼마나 떨어졌는지. 한 달 넘게 떨어진 줄은 금액이 같아도 쓰지 않는다.
    fn far(&self, books: &Books, year: i32, i: usize, k: Key) -> Option<u32> {
        if k.1 == 0 {
            return (books.lines[i].date.year() == year).then_some(0);
        }
        self.month[i].map(|m| m.abs_diff(k.1)).filter(|d| *d <= 1)
    }

    /// 줄들을 칸들에 순서대로 나눠 넣는다. 줄의 합과 칸이 찾는 금액의 합이 같아야 한다.
    fn put(&mut self, lines: &[usize], cells: &[(Key, i64)]) {
        self.free.retain(|i| !lines.contains(i));
        let mut rest: Vec<(usize, i64)> = lines.iter().map(|i| (*i, self.value[*i])).collect();
        for (k, want) in cells {
            let mut want = *want;
            while want != 0 && !rest.is_empty() {
                let (i, v) = rest[0];
                let part = if v.abs() <= want.abs() { v } else { want };
                self.slots.get_mut(k).unwrap().items.push((i, part));
                want -= part;
                rest[0].1 -= part;
                if rest[0].1 == 0 {
                    rest.remove(0);
                }
            }
        }
    }

    fn wrong(&self) -> usize {
        self.slots.values().filter(|s| s.gap() != 0).count()
    }

    /// 적요가 틀린 줄: 다른 칸으로 옮겨 두 칸이 모두 맞아떨어질 때만 옮긴다. 소득세와 지방세(또는 여러 소득)를 한 줄에
    /// 적었으면 원장이 빈 칸의 몫을 떼어 준다.
    /// 같은 날 두 줄(연말정산의 예수와 환급처럼)을 함께 옮겨야 소득세와 지방세가 모두 맞는 것도 옮긴다.
    fn settle(&mut self, books: &Books) -> bool {
        let keys: Vec<Key> = self.slots.keys().copied().collect();
        for a in &keys {
            let gap = self.slots[a].gap();
            if gap == 0 {
                continue;
            }
            let near = |b: &&Key| *b != a && self.slots[*b].gap() == -gap;
            if let Some(i) = self.slots[a].items.iter().position(|v| v.1 == gap) {
                let same = keys.iter().filter(near).find(|b| b.1 == a.1);
                let other = keys.iter().filter(near).find(|b| b.1 != 0 && a.1 != 0 && b.1.abs_diff(a.1) == 1);
                if let Some(b) = same.or(other) {
                    let item = self.slots.get_mut(a).unwrap().items.remove(i);
                    self.slots.get_mut(b).unwrap().items.push(item);
                    return true;
                }
            }
            let other = (a.0, a.1, 1 - a.2);
            if self.slots.get(&other).is_some_and(|b| b.gap() == -gap) {
                let items = &self.slots[a].items;
                let date = |n: usize| books.lines[items[n].0].date;
                let pair = (0..items.len())
                    .flat_map(|x| (x + 1..items.len()).map(move |y| (x, y)))
                    .find(|&(x, y)| items[x].1 + items[y].1 == gap && date(x) == date(y));
                if let Some((x, y)) = pair {
                    let from = &mut self.slots.get_mut(a).unwrap().items;
                    let moved = [from.remove(y), from.remove(x)];
                    self.slots.get_mut(&other).unwrap().items.extend(moved);
                    return true;
                }
            }
            let empty: Vec<Key> = keys
                .iter()
                .filter(|b| b.1 == a.1 && (b.0 == a.0 || b.2 == a.2) && *b != a)
                .filter(|b| self.slots[*b].items.is_empty() && self.slots[*b].payroll != 0)
                .copied()
                .collect();
            let takers = match empty.iter().find(|b| self.slots[*b].payroll == gap) {
                Some(b) => vec![*b],
                None if empty.iter().map(|b| self.slots[b].payroll).sum::<i64>() == gap => empty,
                None => continue,
            };
            let Some(i) = self.slots[a].items.iter().position(|v| v.1 > gap && gap > 0) else { continue };
            let line = self.slots[a].items[i].0;
            self.slots.get_mut(a).unwrap().items[i].1 -= gap;
            for b in takers {
                let slot = self.slots.get_mut(&b).unwrap();
                slot.items.push((line, slot.payroll));
            }
            return true;
        }
        false
    }

    /// 한 줄의 금액이 한 칸과 같은 것. 가까운 달부터 본다.
    fn single(&mut self, books: &Books, year: i32) -> bool {
        for far in 0..=1 {
            for k in self.slots.keys().copied().collect::<Vec<_>>() {
                for want in self.slots[&k].wants().into_iter().filter(|w| *w != 0) {
                    let fits = |i: &&usize| self.value[**i] == want && self.far(books, year, **i, k) == Some(far);
                    let same_tax = |i: &&usize| is_local(&books.lines[**i].memo) == k.2;
                    let hit = self.free.iter().filter(fits).find(same_tax).or(self.free.iter().find(fits)).copied();
                    if let Some(i) = hit {
                        self.put(&[i], &[(k, want)]);
                        return true;
                    }
                }
            }
        }
        false
    }

    /// 소득세와 지방세, 또는 그 달의 여러 소득을 합친 금액과 같은 것. 한 줄이거나 같은 날 적은 줄의 합이다.
    fn combined(&mut self, books: &Books, year: i32) -> bool {
        let mut bundles: Vec<Vec<usize>> = self.free.iter().map(|i| vec![*i]).collect();
        let mut days: BTreeMap<(NaiveDate, &str), Vec<usize>> = BTreeMap::new();
        let mut memos: BTreeMap<(NaiveDate, &str, String), Vec<usize>> = BTreeMap::new();
        for &i in &self.free {
            let l = &books.lines[i];
            days.entry((l.date, &l.account)).or_default().push(i);
            memos.entry((l.date, &l.account, flat(&l.memo))).or_default().push(i);
        }
        bundles.extend(memos.into_values().chain(days.into_values()).filter(|b| b.len() > 1));
        let open: Vec<(Key, [i64; 3])> =
            self.slots.iter().map(|(k, s)| (*k, s.wants())).filter(|(_, w)| w[0] != 0).collect();
        let mut targets: Vec<Vec<(Key, i64)>> = Vec::new();
        for (k, w) in &open {
            targets.extend(w.iter().filter(|w| **w != 0).map(|w| vec![(*k, *w)]));
            if let Some((other, v)) = open.iter().find(|(o, _)| k.2 == 0 && *o == (k.0, k.1, 1)) {
                targets.extend((0..3).filter(|j| w[*j] != 0 && v[*j] != 0).map(|j| vec![(*k, w[j]), (*other, v[j])]));
            }
        }
        for m in 1..=12 {
            let month: Vec<(Key, i64)> = open.iter().filter(|(k, _)| k.1 == m).map(|(k, w)| (*k, w[0])).collect();
            targets.extend((0..2).map(|t| month.iter().filter(|(k, _)| k.2 == t).copied().collect()));
            targets.push(month);
        }
        for far in 0..=1 {
            for target in targets.iter().filter(|t| !t.is_empty()) {
                let positive = target[0].1 > 0;
                if target.iter().any(|t| (t.1 > 0) != positive) {
                    continue;
                }
                let sum: i64 = target.iter().map(|t| t.1).sum();
                let hit = bundles.iter().find(|b| {
                    b.iter().map(|i| self.value[*i]).sum::<i64>() == sum
                        && b.iter().all(|i| self.far(books, year, *i, target[0].0) == Some(far))
                });
                if let Some(b) = hit.cloned() {
                    self.put(&b, target);
                    return true;
                }
            }
        }
        false
    }

    /// 사람별로 적은 것. 절반 넘게 찾으면 나머지가 없어도 놓아, 빠진 사람의 금액만 차이로 남긴다.
    fn people(&mut self, l: &Ledger, books: &Books) -> bool {
        for k in self.slots.keys().copied().collect::<Vec<_>>() {
            let (kind, month, t) = k;
            let each: Vec<(&str, i64)> = match kind {
                Income::Salary => l
                    .employees
                    .iter()
                    .filter_map(|e| Some((e.name.as_str(), e.months[month as usize]?.tax[t])))
                    .collect(),
                Income::Retirement => {
                    l.exits.iter().filter_map(|e| Some((e.name.as_str(), e.retirement?[1 + t]))).collect()
                }
                Income::Payout => l.payouts.iter().map(|p| (p.name.as_str(), p.amounts[1 + t])).collect(),
                _ => continue,
            };
            for positive in [true, false] {
                let needs: Vec<_> = each.iter().filter(|(_, v)| *v != 0 && (*v > 0) == positive).collect();
                if self.slots[&k].gap() == 0 || self.slots[&k].has(positive) || needs.len() < 2 {
                    continue;
                }
                let mut found: Vec<usize> = Vec::new();
                for (name, v) in &needs {
                    let best = self
                        .free
                        .iter()
                        .filter(|i| self.value[**i] == *v && !found.contains(i))
                        .filter_map(|i| Some((self.far(books, l.year, *i, k)?, *i)))
                        .min_by_key(|(far, i)| {
                            let memo = flat(&books.lines[*i].memo);
                            (name.is_empty() || !memo.contains(&flat(name)), *far, *i)
                        });
                    found.extend(best.map(|b| b.1));
                }
                if found.len() >= 2 && found.len() * 2 > needs.len() {
                    let sum = found.iter().map(|i| self.value[*i]).sum();
                    self.put(&found, &[(k, sum)]);
                    return true;
                }
            }
        }
        false
    }

    /// 이자·배당을 줄 때마다 적어 줄이 많은 것. 지급한 달의 남은 예수 줄(없으면 적요에 이자·배당이 있는 줄)을 모두 더해
    /// 그 달 소득세+지방세와 똑같으면 놓는다. 맞지 않는 달은 그 달만 차이로 남는다.
    fn payout_months(&mut self, l: &Ledger, books: &Books) -> bool {
        let keys = [0, 1].map(|t| (Income::Payout, 0, t));
        if keys.iter().all(|k| self.slots.get(k).is_none_or(|s| s.gap() == 0)) {
            return false;
        }
        for m in 1..=12 {
            let paid = l.payouts.iter().filter(|p| p.paid.year() == l.year && p.paid.month() == m);
            let taxes = paid.fold([0; 2], |a, p| [a[0] + p.amounts[1], a[1] + p.amounts[2]]);
            let all: Vec<usize> = (self.free.iter().copied())
                .filter(|i| {
                    let x = &books.lines[*i];
                    x.account == WITHHELD && self.value[*i] > 0 && x.date.year() == l.year && x.date.month() == m
                })
                .collect();
            let named: Vec<usize> =
                all.iter().copied().filter(|i| has(&flat(&books.lines[*i].memo), &["이자", "배당"])).collect();
            let sum = |lines: &Vec<usize>| lines.iter().map(|i| self.value[*i]).sum::<i64>();
            let hit = [all, named].into_iter().find(|b| !b.is_empty() && sum(b) == taxes[0] + taxes[1]);
            if let Some(lines) = hit {
                self.put(&lines, &[(keys[0], taxes[0]), (keys[1], taxes[1])]);
                return true;
            }
        }
        false
    }

    /// 같은 날 줄 가운데 몇 줄의 합이 칸과 같은 것(사람별 금액이 남지 않는 일용직·사업·기타소득 등). 우연히 맞는 것을
    /// 막으려고 줄 수를 제한하고, 답이 하나이며 소득세와 지방세가 함께 맞을 때만 쓴다.
    fn some_lines(&mut self, books: &Books, year: i32) -> bool {
        const MOST: usize = 10;
        for k in self.slots.keys().filter(|k| k.2 == 0).copied().collect::<Vec<_>>() {
            let local = (k.0, k.1, 1);
            let Some(other) = self.slots.get(&local) else { continue };
            for (a, b) in self.slots[&k].wants().into_iter().zip(other.wants()) {
                if a == 0 || b == 0 || (a > 0) != (b > 0) {
                    continue;
                }
                let mut days: BTreeMap<(NaiveDate, &str), Vec<usize>> = BTreeMap::new();
                for &i in &self.free {
                    if (self.value[i] > 0) == (a > 0) && self.far(books, year, i, k).is_some() {
                        days.entry((books.lines[i].date, &books.lines[i].account)).or_default().push(i);
                    }
                }
                for lines in days.into_values().filter(|d| (3..=MOST).contains(&d.len())) {
                    let pick = |want: i64| -> Option<Vec<usize>> {
                        let mut answers: Vec<(Vec<i64>, Vec<usize>)> = Vec::new();
                        for mask in 1u32..1 << lines.len() {
                            let set: Vec<usize> =
                                (0..lines.len()).filter(|n| mask >> n & 1 == 1).map(|n| lines[n]).collect();
                            let mut values: Vec<i64> = set.iter().map(|i| self.value[*i]).collect();
                            if values.iter().sum::<i64>() == want {
                                values.sort_unstable();
                                if answers.iter().all(|x| x.0 != values) {
                                    answers.push((values, set));
                                }
                            }
                        }
                        (answers.len() == 1).then(|| answers.remove(0).1)
                    };
                    let (Some(x), Some(y)) = (pick(a), pick(b)) else { continue };
                    if x.iter().any(|i| y.contains(i)) {
                        continue;
                    }
                    self.put(&x, &[(k, a)]);
                    self.put(&y, &[(local, b)]);
                    return true;
                }
            }
        }
        false
    }

    /// 적요대로 놓아도 맞지 않는 칸의 줄은 적요를 버리고 금액으로 다시 놓는다. 자리를 못 찾은 줄은 적요의 칸으로
    /// 되돌리고, 맞는 칸이 늘 때만 바꾼다.
    fn retry(&mut self, l: &Ledger, books: &Books) {
        let mut next = self.clone();
        let settled: Vec<usize> =
            self.slots.values().filter(|s| s.gap() == 0).flat_map(|s| s.items.iter().map(|i| i.0)).collect();
        let mut back: BTreeMap<usize, Key> = BTreeMap::new();
        for (k, slot) in next.slots.iter_mut().filter(|(_, s)| s.gap() != 0) {
            let loose = slot.items.iter().map(|i| i.0).filter(|i| !settled.contains(i));
            back.extend(loose.map(|i| (i, *k)));
        }
        for slot in next.slots.values_mut() {
            slot.items.retain(|i| !back.contains_key(&i.0));
        }
        next.free.extend(back.keys());
        next.free.sort_unstable();
        next.fill(l, books);
        for (i, k) in back {
            if next.free.contains(&i) {
                next.free.retain(|f| *f != i);
                next.slots.get_mut(&k).unwrap().items.push((i, next.value[i]));
            }
        }
        if next.wrong() < self.wrong() {
            *self = next;
        }
    }

    fn fill(&mut self, l: &Ledger, books: &Books) {
        while self.settle(books)
            || self.single(books, l.year)
            || self.combined(books, l.year)
            || self.people(l, books)
            || self.some_lines(books, l.year)
            || self.payout_months(l, books)
        {}
    }
}

/// 급여 자료에 값이 있는 칸. 받지 않은 자료의 칸은 만들지 않는다.
fn cells(l: &Ledger, books: &Books) -> BTreeMap<Key, Slot> {
    let mut slots = BTreeMap::new();
    let covered = |m: u32| NaiveDate::from_ymd_opt(l.year, m, 1).is_some_and(|d| d >= books.from && d <= books.to);
    for m in (1..=12u32).filter(|m| covered(*m)) {
        let row = &l.v[m as usize];
        for (kind, c, given) in [
            (Income::Salary, 5, row[5].is_some()),
            (Income::Daily, 15, l.has_daily),
            (Income::Business, 19, l.has_business),
            (Income::Other, 23, l.has_other),
        ] {
            for t in (0..2).filter(|_| given) {
                let exit = if kind == Income::Salary { row[9 + t].unwrap_or(0) } else { 0 };
                let payroll = row[c + t].unwrap_or(0) + exit;
                slots.insert((kind, m, t), Slot { payroll, exit, items: vec![] });
            }
        }
    }
    let year_end = [("E1", "E2"), ("F1", "F2")].map(|(a, b)| match (l.extra(a), l.extra(b)) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
    });
    let retired = l.exits.iter().any(|e| e.retirement.is_some());
    for (t, settled) in year_end.into_iter().enumerate() {
        let left = retired.then(|| l.exits.iter().filter_map(|e| e.retirement).map(|r| r[1 + t]).sum::<i64>());
        let paid = (!l.payouts.is_empty()).then(|| l.payouts.iter().map(|p| p.amounts[1 + t]).sum::<i64>());
        for (kind, v) in [(Income::YearEnd, settled), (Income::Retirement, left), (Income::Payout, paid)] {
            if let Some(payroll) = v {
                slots.insert((kind, 0, t), Slot { payroll, ..Default::default() });
            }
        }
    }
    slots
}

fn place(l: &Ledger, books: &Books, lag: bool, skip: &[usize]) -> Placed {
    let mut p = Placed {
        slots: cells(l, books),
        free: vec![],
        value: vec![0; books.lines.len()],
        month: books.lines.iter().map(|x| month_of(x, l.year, lag)).collect(),
    };
    for (i, line) in books.lines.iter().enumerate().filter(|(i, _)| !skip.contains(i)) {
        let (tax, held) = (is_tax(&line.memo), line.account == WITHHELD);
        let amount = if held { line.credit } else { -line.debit };
        if amount == 0 || !tax && !unclear(&line.memo) {
            continue;
        }
        p.value[i] = amount;
        let kind = income(&line.memo);
        // 1년에 한두 번 있는 소득은 달을 다르게 적기 쉬워 1년 합계로 본다.
        let month = if yearly(kind) { (line.date.year() == l.year).then_some(0) } else { p.month[i] };
        let readable = tax && (held || matches!(kind, Income::Exit | Income::YearEnd));
        // 퇴사자 환급은 급여와 합쳐 본다.
        let kind = if kind == Income::Exit { Income::Salary } else { kind };
        match month.and_then(|m| p.slots.get_mut(&(kind, m, is_local(&line.memo)))) {
            Some(slot) if readable => slot.items.push((i, amount)),
            _ => p.free.push(i),
        }
    }
    p.fill(l, books);
    if p.wrong() > 0 {
        p.retry(l, books);
    }
    p
}

/// 월이 없는 전표를 날짜의 달로 볼지 앞달로 볼지는 더 잘 맞는 쪽으로 정한다. 같으면 익월지급 여부를 따른다.
fn best(l: &Ledger, books: &Books, skip: &[usize]) -> Placed {
    let (now, before) = (place(l, books, false, skip), place(l, books, true, skip));
    let later = if l.deferred { before.wrong() <= now.wrong() } else { before.wrong() < now.wrong() };
    if later { before } else { now }
}

/// 적요에 인정상여라고 적은 예수 전표들. 급여대장에 없는 소득이라 급여 세금과 비교하지 않고 알리기만 한다.
/// 급여대장에 넣은 업체도 있으므로 빼서 맞던 칸이 틀어지면 쓰지 않는다. [PAY-D32]
fn bonuses(l: &Ledger, books: &Books, notes: &mut Vec<String>) -> Vec<usize> {
    let mut days: BTreeMap<NaiveDate, Vec<usize>> = BTreeMap::new();
    for (i, x) in books.lines.iter().enumerate() {
        let taken = x.account == WITHHELD && x.credit != 0 && x.date.year() == l.year;
        if taken && is_tax(&x.memo) && flat(&x.memo).contains("인정상여") {
            days.entry(x.date).or_default().push(i);
        }
    }
    let mut skip = Vec::new();
    for (date, lines) in days {
        let next = [&skip[..], &lines].concat();
        if best(l, books, &next).wrong() > best(l, books, &skip).wrong() {
            continue;
        }
        let mut sums = [0; 2];
        for i in &lines {
            sums[is_local(&books.lines[*i].memo)] += books.lines[*i].credit;
        }
        notes.push(format!(
            "{}/{} 인정상여 예수(소득세 {}원, 지방세 {}원)는 급여대장에 없는 세금이라 비교하지 않았습니다.",
            date.month(),
            date.day(),
            num(sums[0]),
            num(sums[1])
        ));
        skip = next;
    }
    skip
}

/// 연말정산을 다시 한 사람에게 추가로 받은 세금(소득세+지방세)과 금액이 똑같은 예수 전표들과 알림. 급여대장에는 없는 돈이다.
/// 한 줄이거나 같은 날 줄의 합이다. 빼서 맞던 칸이 틀어지면 쓰지 않는다. [PAY-D30]
/// `skip`은 이미 뺀 줄이고, 더 뺀 줄을 붙여 돌려준다.
fn settled_again(
    l: &Ledger,
    prior: Option<&Ledger>,
    books: &Books,
    mut skip: Vec<usize>,
    notes: &mut Vec<String>,
) -> Vec<usize> {
    let mut days: BTreeMap<NaiveDate, Vec<usize>> = BTreeMap::new();
    let mut memos: BTreeMap<(NaiveDate, String), Vec<usize>> = BTreeMap::new();
    let mut bundles = Vec::new();
    for (i, x) in books.lines.iter().enumerate() {
        let taken = x.account == WITHHELD && x.credit > 0 && x.date.year() == l.year;
        if taken && is_tax(&x.memo) && !skip.contains(&i) {
            bundles.push(vec![i]);
            memos.entry((x.date, flat(&x.memo))).or_default().push(i);
            days.entry(x.date).or_default().push(i);
        }
    }
    bundles.extend(memos.into_values().chain(days.into_values()));
    for (code, [prepaid, tax, local]) in l.settlement.iter().flat_map(|s| &s.each) {
        let (first, more) = (l.first_settled(code), tax + local);
        if first == 0 || first == *tax || more <= 0 {
            continue;
        }
        let paid = prior.map(|p| p.employees.iter().find(|e| same_code(&e.code, code)).map_or(0, |e| e.withheld()));
        if paid.is_some_and(|w| w + first != *prepaid) {
            continue;
        }
        let same = |b: &&Vec<usize>| {
            b.iter().map(|i| books.lines[*i].credit).sum::<i64>() == more && !b.iter().any(|i| skip.contains(i))
        };
        let Some(found) = bundles.iter().find(same) else { continue };
        let next = [&skip[..], found].concat();
        if best(l, books, &next).wrong() > best(l, books, &skip).wrong() {
            continue;
        }
        let date = books.lines[found[0]].date;
        let when = format!("{}/{} 예수 {}원", date.month(), date.day(), num(more));
        if paid.is_none() {
            notes.push(format!(
                "{when}은 연말정산을 다시 한 사람의 추가 세금과 같습니다. {}년 급여대장이 장부에 있어야 확인됩니다.",
                l.year - 1
            ));
            continue;
        }
        notes.push(format!(
            "{when}은 연말정산을 다시 한 1명의 추가 세금(소득세 {}원, 지방세 {}원)과 같아 급여 세금에서 뺐습니다.",
            num(*tax),
            num(*local)
        ));
        skip = next;
    }
    skip
}

/// 전년도 연말정산현황에는 있고 올해 급여대장에는 없는 사람 수와 그 소득세·지방세 [PAY-D30]
fn absent(l: &Ledger) -> (usize, [i64; 2]) {
    let mut out = (0, [0; 2]);
    let each = l.settlement.iter().flat_map(|s| &s.each);
    for (_, [_, tax, local]) in each.filter(|(code, _)| !l.employees.iter().any(|e| same_code(&e.code, code))) {
        out.0 += usize::from(*tax != 0 || *local != 0);
        out.1[0] += tax;
        out.1[1] += local;
    }
    out
}

pub fn check(l: &Ledger, books: &Books) -> Report {
    check_with(l, None, books)
}

/// `prior`는 전년도 급여 장부. 있으면 전년도에 생긴 환급도 금액으로 찾는다.
pub fn check_with(l: &Ledger, prior: Option<&Ledger>, books: &Books) -> Report {
    let mut out = Report::default();
    let account = |code: &str| match code {
        WITHHELD => "예수금",
        "13400" | "13700" => "가지급금",
        _ => "미수금",
    };
    let prior = prior.filter(|p| p.year == l.year - 1);
    let skip = bonuses(l, books, &mut out.notes);
    let skip = settled_again(l, prior, books, skip, &mut out.notes);
    let Placed { mut slots, free, value, month } = best(l, books, &skip);
    // 가지급금·미수금 줄이 놓인 세목. 적요가 아니라 맞은 칸을 따른다.
    let mut arose: BTreeMap<usize, [i64; 2]> = BTreeMap::new();
    let mut learn = |slots: &BTreeMap<Key, Slot>| {
        for (k, slot) in slots {
            for (i, part) in slot.items.iter().filter(|(i, _)| books.lines[*i].account != WITHHELD) {
                arose.entry(*i).or_default()[k.2] -= part;
            }
        }
    };
    learn(&slots);
    if let Some(p) = prior {
        learn(&best(p, books, &[]).slots);
    }
    for i in &free {
        let line = &books.lines[*i];
        // 장부에 그 소득의 자료가 없어 놓을 칸이 없는 세금도 빠뜨리지 않고 알린다. 급여는 아직 넣지 않은 달일 수 있어 뺀다.
        let kind = income(&line.memo);
        let absent = match kind {
            Income::Daily => !l.has_daily,
            Income::Business => !l.has_business,
            Income::Other => !l.has_other,
            k => yearly(k),
        };
        // 1월에 적은 전년도 12월분처럼 다른 해의 세금은 알리지 않는다.
        let unread = !is_tax(&line.memo) || (absent && (yearly(kind) || month[*i].is_some()));
        if line.account == WITHHELD && line.date.year() == l.year && unread {
            let (date, memo) = (line.date, line.memo.trim().into());
            out.unsure.push(Unsure { date, account: "예수금", memo, amount: value[*i] });
        }
    }
    refunds(l.year, books, &arose, &mut out, &account);

    let written = free.iter().filter(|i| {
        let line = &books.lines[**i];
        line.account == WITHHELD && is_tax(&line.memo) && !yearly(income(&line.memo))
    });
    let recorded = slots
        .iter()
        .filter(|(_, s)| s.items.iter().any(|(i, _)| books.lines[*i].account == WITHHELD))
        .map(|(k, _)| k.1)
        .chain(written.filter_map(|i| month[*i]))
        .max()
        .unwrap_or(0);
    for m in 1..=12u32 {
        let row = &l.v[m as usize];
        let placed = slots.keys().any(|k| k.1 == m);
        if m > recorded || !placed {
            let given = [(5, true), (15, l.has_daily), (19, l.has_business), (23, l.has_other)];
            if given.iter().any(|(c, g)| *g && (0..2).any(|t| row[c + t].unwrap_or(0) != 0)) {
                out.no_ledger.push(m);
            }
            slots.retain(|k, _| k.1 != m);
        }
    }
    // 달마다의 전표가 없어도 연말정산·퇴직·이자배당 전표가 있으면 그 칸은 비교한다.
    if recorded == 0 {
        slots.retain(|&(income, _, tax), slot| {
            if slot.items.is_empty() && slot.payroll != 0 {
                out.unposted.push(format!("{} {}", income.label(), TAX_NAMES[tax]));
            }
            !slot.items.is_empty()
        });
    }
    let (gone, left) = absent(l);
    let mut explained = Vec::new();
    for ((kind, month, tax), slot) in slots {
        if slot.payroll == 0 && slot.ledger() == 0 {
            continue;
        }
        out.compared += 1;
        if slot.gap() == 0 {
            continue;
        }
        if kind == Income::YearEnd && slot.gap() == left[tax] {
            explained.push(format!("{} {}원", TAX_NAMES[tax], num(left[tax])));
            continue;
        }
        let row = &l.v[month as usize];
        let exit = slot.exit;
        let salary: i64 = slot.items.iter().map(|i| i.1).filter(|v| *v > 0).sum();
        // 급여 예수가 맞고 환급만 다르면 퇴사 칸을 짚는다.
        let (income, payroll) = match kind {
            Income::Salary if exit != 0 && row[5 + tax] == Some(salary) => (Income::Exit, exit),
            k => (k, slot.payroll - exit),
        };
        const SHOWN: usize = 12;
        let mut from: Vec<String> = slot
            .items
            .iter()
            .take(SHOWN)
            .map(|(i, _)| {
                let x = &books.lines[*i];
                format!("{}/{} {} · {}", x.date.month(), x.date.day(), account(&x.account), x.memo.trim())
            })
            .collect();
        if slot.items.len() > SHOWN {
            from.push(format!("외 {}건", slot.items.len() - SHOWN));
        }
        out.diffs.push(Diff { income, month, tax, payroll, ledger: payroll + slot.gap(), from: from.join("\n") });
    }
    if !explained.is_empty() {
        out.notes.push(format!(
            "연말정산 세금은 올해 급여대장에 없는 {gone}명의 연말정산 {}을 더하면 원장과 같습니다.",
            explained.join(", ")
        ));
    }
    out.diffs.sort_by_key(|d| (if d.month == 0 { 13 } else { d.month }, d.income, d.tax));
    out.unsure.sort_by_key(|u| u.date);
    out
}

/// 세금 낱말이 없는 예수금 줄 가운데 사람이 볼 것. 4대보험과 흔한 급여 공제는 뺀다.
fn unclear(memo: &str) -> bool {
    let m = flat(memo);
    !has(
        &m,
        &[
            "연금",
            "의보",
            "건강",
            "요양",
            "고용",
            "보험",
            "학자금",
            "노조",
            "조합비",
            "상조",
            "가불",
            "압류",
            "사우회",
            "기숙",
            "식대",
            "전기이월",
        ],
    )
}

/// 지방세는 소득세의 10%이고 사람마다 10원 아래를 버려 조금 모자란다.
fn tenth(income: i64, local: i64) -> bool {
    local * 100 >= income * 9 && local * 10 <= income
}

fn refunds(
    year: i32,
    books: &Books,
    arose: &BTreeMap<usize, [i64; 2]>,
    out: &mut Report,
    account: &impl Fn(&str) -> &'static str,
) {
    // (전표, 세목, 발생·충당·받음)
    let mut moves: Vec<(&Line, usize, Refund)> = Vec::new();
    let mut unsure = |l: &Line, amount: i64| {
        if l.date.year() == year {
            out.unsure.push(Unsure { date: l.date, account: account(&l.account), memo: l.memo.trim().into(), amount });
        }
    };
    // 같은 날 같은 금액의 예수금 차변(세금 납부). 한 줄은 한 번만 짝짓고, 세금이라고 적은 줄부터 짝짓는다.
    let mut paid: Vec<&Line> = books
        .lines
        .iter()
        .filter(|l| l.account == WITHHELD && l.debit != 0 && (is_tax(&l.memo) || unclear(&l.memo)))
        .collect();
    paid.sort_by_key(|l| !is_tax(&l.memo));
    let given: Vec<(usize, &Line)> = books
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| REFUNDS.contains(&l.account.as_str()) && l.debit == 0 && l.credit != 0)
        .collect();
    let mut mates: BTreeMap<usize, &Line> = BTreeMap::new();
    for (i, l) in &given {
        let known = is_tax(&l.memo);
        let pair = paid.iter().position(|p| {
            let same_tax = !known || !is_tax(&p.memo) || is_local(&p.memo) == is_local(&l.memo);
            p.date == l.date && p.debit == l.credit && same_tax && (known || unclear(&l.memo))
        });
        if let Some(n) = pair {
            mates.insert(*i, paid.remove(n));
        }
    }
    // 한쪽 적요의 세목이 틀린 짝. 세목은 아래에서 같은 날 다른 충당 줄과의 비율(지방세는 소득세의 10%)로 정한다.
    let mut crossed: Vec<usize> = Vec::new();
    for (i, l) in given.iter().filter(|(_, l)| is_tax(&l.memo)) {
        if mates.contains_key(i) {
            continue;
        }
        if let Some(n) = paid.iter().position(|p| p.date == l.date && p.debit == l.credit && is_tax(&p.memo)) {
            mates.insert(*i, paid.remove(n));
            crossed.push(*i);
        }
    }
    // 쓰기 전까지 생긴 환급. 같은 날이면 생긴 줄부터 본다.
    let mut order: Vec<usize> =
        (0..books.lines.len()).filter(|i| REFUNDS.contains(&books.lines[*i].account.as_str())).collect();
    order.sort_by_key(|i| (books.lines[*i].date, books.lines[*i].debit == 0));
    let mut left = [0i64; 2];
    let mut each: [Vec<i64>; 2] = Default::default();
    for i in order {
        let l = &books.lines[i];
        let m = flat(&l.memo);
        if l.debit != 0 {
            let taxes = match arose.get(&i) {
                Some(t) => *t,
                None if is_tax(&l.memo) => {
                    let mut t = [0; 2];
                    t[is_local(&l.memo)] = l.debit;
                    t
                }
                None => {
                    if m.contains("연말정산") && !has(&m, &["보험", "의보", "건강", "연금", "요양"]) {
                        unsure(l, l.debit);
                    }
                    continue;
                }
            };
            for (t, v) in taxes.into_iter().enumerate().filter(|(_, v)| *v != 0) {
                moves.push((l, t, Refund { arose: v, ..Default::default() }));
                left[t] += v;
                each[t].push(v);
            }
            continue;
        }
        if l.credit == 0 {
            continue;
        }
        let written = [Some(l), mates.get(&i).copied()].into_iter().flatten().find(|x| is_tax(&x.memo));
        // 적요에 세목이 없으면 금액으로 정한다: 남은 환급과 같거나, 생긴 환급 한 건과 같은 쪽
        let by_amount = {
            let whole: Vec<usize> = (0..2).filter(|t| left[*t] == l.credit).collect();
            let one: Vec<usize> = (0..2).filter(|t| left[*t] >= l.credit && each[*t].contains(&l.credit)).collect();
            [whole, one].into_iter().find(|v| v.len() == 1).map(|v| v[0])
        };
        let mut push = |t: usize, r: Refund| {
            left[t] = (left[t] - r.offset - r.received).max(0);
            moves.push((l, t, r));
        };
        if mates.contains_key(&i) {
            let twin = |other: &(usize, &Line)| other.0 != i && other.1.date == l.date && mates.contains_key(&other.0);
            let pair = given
                .iter()
                .filter(|o| twin(o))
                .find_map(|(_, o)| (tenth(l.credit, o.credit).then_some(0)).or(tenth(o.credit, l.credit).then_some(1)));
            let written = written.map(|x| is_local(&x.memo));
            let tax = if crossed.contains(&i) { pair.or(written) } else { written.or(pair) };
            match tax.or(by_amount) {
                Some(t) => push(t, Refund { offset: l.credit, ..Default::default() }),
                None => unsure(l, l.credit),
            }
        } else if is_tax(&l.memo) {
            let t = is_local(&l.memo);
            if has(&m, &["대체", "충당", "상계"]) {
                push(t, Refund { offset: l.credit, ..Default::default() });
            } else if has(&m, &["환급", "입금"]) {
                push(t, Refund { received: l.credit, ..Default::default() });
            } else {
                unsure(l, l.credit);
            }
        } else if let Some(t) = by_amount.filter(|_| unclear(&l.memo)) {
            push(t, Refund { received: l.credit, ..Default::default() });
        } else if left.iter().all(|v| *v > 0) && left[0] + left[1] == l.credit {
            for (t, received) in left.into_iter().enumerate() {
                moves.push((l, t, Refund { received, ..Default::default() }));
            }
            left = [0; 2];
        }
    }
    let mut short: Vec<(&Line, usize, i64)> = Vec::new();
    let mut spent = 0i64;
    for (t, r) in out.refund.iter_mut().enumerate() {
        let (mut run, mut low, mut before) = (0i64, 0i64, 0i64);
        // 앞선 해에 이미 다 쓴 환급은 근거가 없어도 그 해에 넘어온 금액에 영향이 없다. 그 해에 더 모자란 만큼만 알린다.
        let mut floor = 0i64;
        let mut first = None;
        for (l, _, m) in moves.iter().filter(|(l, tax, _)| *tax == t && l.date.year() <= year) {
            run += m.arose - m.offset - m.received;
            low = low.min(run);
            if l.date.year() == year && low < floor {
                first.get_or_insert(*l);
            }
            if l.date.year() < year {
                (before, floor) = (run, low);
            } else {
                r.arose += m.arose;
                r.offset += m.offset;
                r.received += m.received;
            }
        }
        // 쓴 것이 생긴 것보다 많으면 받은 원장보다 앞에서 생긴 환급이다.
        r.carried = before - low;
        spent -= floor;
        short.extend(first.map(|l| (l, t, floor - low)));
    }
    let missing: i64 = short.iter().map(|s| s.2).sum();
    if missing == 0 || [missing, missing + spent].map(Some).contains(&books.opening) {
        return;
    }
    out.missing = missing;
    for (l, t, amount) in short {
        let why = match books.opening {
            None => "생긴 전표가 원장에 없음".to_string(),
            Some(v) if v <= 0 => "생긴 전표도 기초잔액도 원장에 없음".to_string(),
            Some(v) => format!("생긴 전표가 없고 기초잔액 {}원과도 다름", num(v)),
        };
        let memo = format!("전년도에서 넘어온 {} 환급 · {why}", ["국세", "지방세"][t]);
        out.unsure.push(Unsure { date: l.date, account: account(&l.account), memo, amount });
    }
}

/// 다른 칸이 결과 표(미리보기)의 어디인지: (시트, 행, 열). 표에 없는 묶음이면 None.
/// 정정 중에는 한 달이 두 줄이라 비교한 금액이 적힌 줄을 고른다.
pub fn locate(sheets: &Sheets, d: &Diff) -> Option<(usize, usize, usize)> {
    let heading = d.income.heading()?;
    let shown = if d.payroll < 0 { format!("({})", num(-d.payroll)) } else { num(d.payroll) };
    let text = |rows: &crate::output::Preview, r: usize, c: usize| -> String {
        rows.get(r)
            .and_then(|row| row.get(c))
            .map(|v| v.0.trim().trim_end_matches(" *").to_string())
            .unwrap_or_default()
    };
    sheets.iter().enumerate().find_map(|(s, (_, rows))| {
        if d.income == Income::Retirement {
            let name = ["퇴직소득세", "퇴직지방세"][d.tax];
            let (r, c) = rows
                .iter()
                .enumerate()
                .find_map(|(r, row)| row.iter().position(|v| v.0.trim() == name).map(|c| (r, c)))?;
            // 아래에 이어지는 이자·배당·법인원천 표에도 `계`가 있다. 익월지급 반기의 12월 퇴사자에게는 `계`가 없다.
            let next = |i: &usize| rows[*i].iter().any(|v| ["이자소득", "배당소득", "법인원천"].contains(&v.0.trim()));
            let end = (r + 1..rows.len()).find(next).unwrap_or(rows.len());
            let filled: Vec<usize> = (r + 1..end).filter(|i| !text(rows, *i, c).is_empty()).collect();
            let total = |i: &&usize| rows[**i].iter().any(|v| v.0.trim() == "계");
            let same = |i: &&usize| text(rows, **i, c) == shown;
            let hit = filled.iter().find(|i| total(i) && same(i)).or(filled.iter().rfind(same));
            return hit.or(filled.iter().find(total)).or(filled.first()).map(|i| (s, *i, c));
        }
        let head = rows.iter().position(|row| row.iter().any(|v| v.0.trim() == heading))?;
        let first = rows[head].iter().position(|v| v.0.trim() == heading)?;
        let column = (first..rows[head].len()).find(|c| text(rows, head, *c) == TAX_NAMES[d.tax])?;
        if d.income == Income::YearEnd {
            return (head >= 2).then_some((s, 2, column));
        }
        let months = (0..=first).rev().find(|c| text(rows, head, *c) == "월")?;
        let label = d.month.to_string();
        let row = (head + 1..rows.len()).find(|r| text(rows, *r, months) == label)?;
        let near = [row, row + 1, row.saturating_sub(1)];
        let hit = near.into_iter().find(|r| {
            text(rows, *r, column) == shown && (text(rows, *r, months) == label || text(rows, *r, months).is_empty())
        });
        Some((s, hit.unwrap_or(row), column))
    })
}
