//! 급여 표 오른쪽(양식 Y열부터)의 사람 목록: 퇴직소득, 이자소득, 배당소득, 법인원천. 위에서 아래로 두 줄씩 띄운다. [PAY-D09] [PAY-D18]

use std::collections::BTreeMap;

use super::*;

/// 목록 하나를 가리키는 번호(0 퇴직소득, 1 이자소득, 2 배당소득, 3 법인원천)
const LISTS: usize = 4;

/// 명단의 순서가 바뀌어도 같은 사람·같은 월계·같은 반기 계를 찾는 열쇠
#[derive(Clone, Hash, Eq, PartialEq)]
pub(super) enum Key {
    /// (구간, 귀속월, 사람)
    Person(usize, i64, String),
    Month(usize, i64),
    /// 구간(반기)의 계
    Half(usize),
}

#[derive(Clone)]
pub(super) enum MonthLabel {
    Number(i64),
    Text(String),
}

#[derive(Clone)]
pub(super) struct Line {
    pub(super) list: usize,
    pub(super) key: Key,
    pub(super) month: Option<MonthLabel>,
    pub(super) name: String,
}

struct Person {
    span: usize,
    month: i64,
    label: MonthLabel,
    id: String,
    name: String,
    amounts: [Option<i64>; 4],
}

struct List {
    title: &'static str,
    labels: [&'static str; 6],
    people: Vec<Person>,
}

impl List {
    fn has_farm(&self) -> bool {
        self.people.iter().any(|p| p.amounts[3].unwrap_or(0) != 0)
    }

    fn keys(&self) -> impl Iterator<Item = Key> + '_ {
        self.people.iter().map(|p| Key::Person(p.span, p.month, p.id.clone()))
    }
}

const FARM_LABEL: &str = "농특세";

#[derive(Default)]
pub(super) struct Lists {
    /// 양식 행 → 목록의 줄
    pub(super) lines: BTreeMap<usize, Line>,
    /// 목록마다 정정에서 새로 생긴 사람의 빨간 줄을 둘 첫 행
    pub(super) spare: [usize; LISTS],
    extra: [usize; LISTS],
    farm: [bool; LISTS],
    widths: [f64; 7],
}

/// 구간마다 계를 붙이는지. 퇴직소득은 급여 귀속월의 경계, 나머지는 지급일의 반기로 나눈다.
fn spans(layout: Layout, list: usize) -> Vec<bool> {
    if !layout.semiannual {
        vec![false]
    } else if list == 0 && layout.groups[0].tail().is_none() {
        vec![true, true]
    } else {
        vec![true, true, false]
    }
}

fn lists(ledger: &Ledger, layout: Layout) -> [List; LISTS] {
    let exits = ledger.exits.iter().map(|x| {
        let id =
            if x.code.trim().is_empty() { format!("이름:{}", x.name) } else { format!("코드:{}", x.code.trim()) };
        let span = match x.month {
            // 퇴사월을 모르는 사람은 모든 계 뒤에 둔다.
            None => usize::MAX,
            Some(_) if !layout.semiannual => 0,
            Some(m) => usize::from(layout.groups[0].halves.half(m as usize)) - 1,
        };
        let [pay, tax, local] = x.retirement.map_or([None; 3], |v| v.map(Some));
        Person {
            span,
            month: x.month.map_or(0, i64::from),
            label: x.month.map_or(MonthLabel::Text("?".into()), |m| MonthLabel::Number(i64::from(m))),
            id,
            name: x.name.clone(),
            amounts: [pay, tax, local, None],
        }
    });
    let retirement = List {
        title: "퇴직소득",
        labels: ["월", "성명", "인원수", "퇴직소득", "퇴직소득세", "퇴직지방세"],
        people: exits.collect(),
    };
    let payouts = |kind: PayoutKind, title, tax| {
        // 이름이 같은 다른 사람은 나온 순서로 가른다(식별번호는 장부에 없다).
        let mut seen: HashMap<(usize, i64, String), usize> = HashMap::new();
        let people = ledger.payouts.iter().filter(|p| p.kind == kind).map(|p| {
            let span = if layout.semiannual { p.half(ledger.year) } else { 0 };
            let month = i64::from(p.year) * 100 + i64::from(p.month);
            let name = p.label();
            let nth = seen.entry((span, month, name.clone())).or_default();
            *nth += 1;
            Person {
                span,
                month,
                label: if p.year == ledger.year {
                    MonthLabel::Number(i64::from(p.month))
                } else {
                    MonthLabel::Text(format!("{}-{:02}", p.year, p.month))
                },
                id: format!("{name}/{nth}"),
                name,
                amounts: p.amounts.map(Some),
            }
        });
        List { title, labels: ["월", "성명", "인원수", "지급액", tax, "지방세"], people: people.collect() }
    };
    [
        retirement,
        payouts(PayoutKind::Interest, "이자소득", "소득세"),
        payouts(PayoutKind::Dividend, "배당소득", "소득세"),
        payouts(PayoutKind::Corporate, "법인원천", "법인세"),
    ]
}

impl Lists {
    /// `other`는 정정 대조에서 나란히 놓을 다른 쪽 장부다. 그쪽에만 있는 사람의 자리와 농특세 열을 미리 마련한다.
    pub(super) fn new(ledger: &Ledger, other: Option<&Ledger>, layout: Layout) -> Self {
        let mut out = Self::default();
        let mine = lists(ledger, layout);
        let theirs = other.map(|o| lists(o, layout));
        for i in 0..LISTS {
            out.farm[i] = mine[i].has_farm();
            if let Some(theirs) = &theirs {
                let have: std::collections::HashSet<Key> = mine[i].keys().collect();
                out.farm[i] |= theirs[i].has_farm();
                out.extra[i] = theirs[i].keys().filter(|k| !have.contains(k)).count();
            }
        }
        out
    }

    pub(super) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub(super) fn last_col(&self) -> usize {
        if self.farm.contains(&true) { EXIT_LAST_COL } else { EXIT_LAST_COL - 1 }
    }

    pub(super) fn text_width(&self, i: usize) -> f64 {
        self.widths[i]
    }

    fn fit(&mut self, i: usize, text: &str) {
        self.widths[i] = self.widths[i].max(text_width(text));
    }
}

fn put_text(grid: &mut Element, offset: usize, row: usize, value: &str) {
    let c = exit_col(offset);
    *cell(grid, &format!("{c}{row}")) = text_cell(&c, row, value);
}

impl Writer {
    /// 목록들을 쓰고 마지막 행을 돌려준다(목록이 없으면 0).
    pub(super) fn people_rows(&mut self, grid: &mut Element, ledger: &Ledger, layout: Layout) -> usize {
        let (mut title, mut last) = (EXIT_TITLE_ROW, 0);
        for (i, list) in lists(ledger, layout).into_iter().enumerate() {
            if list.people.is_empty() && self.lists.extra[i] == 0 {
                continue;
            }
            if last == 0 {
                // Template rows carry spans up to X; the lists widen them.
                for row in grid.elements_mut().filter(|e| e.local() == "row") {
                    row.remove_attr("spans");
                }
            }
            let farm = self.lists.farm[i];
            put_text(grid, 0, title, list.title);
            for (c, label) in list.labels.into_iter().chain(farm.then_some(FARM_LABEL)).enumerate() {
                put_text(grid, c, title + 1, label);
                cell(grid, &format!("{}{}", exit_col(c), title + 1)).set_attr("s", 1);
                self.lists.fit(c, label);
            }
            let mut row = title + 2;
            let spans = spans(layout, i);
            for (span, half_total) in spans.iter().copied().enumerate() {
                let mut months: Vec<i64> = list.people.iter().filter(|p| p.span == span).map(|p| p.month).collect();
                months.sort_unstable();
                months.dedup();
                let mut half_people = Vec::new();
                for m in months {
                    let mut month_people = Vec::new();
                    for p in list.people.iter().filter(|p| p.span == span && p.month == m) {
                        self.person_row(grid, i, row, p, farm);
                        month_people.push(row);
                        row += 1;
                    }
                    if month_people.len() >= 2 {
                        self.subtotal_row(grid, i, row, Key::Month(span, m), "월계", &month_people);
                        row += 1;
                    }
                    half_people.extend(month_people);
                }
                if half_total && !half_people.is_empty() {
                    self.subtotal_row(grid, i, row, Key::Half(span), "계", &half_people);
                    row += 1;
                }
            }
            for p in list.people.iter().filter(|p| p.span >= spans.len()) {
                self.person_row(grid, i, row, p, farm);
                row += 1;
            }
            self.lists.spare[i] = row;
            row += self.lists.extra[i];
            last = row - 1;
            title = row + 2;
        }
        last
    }

    fn person_row(&mut self, grid: &mut Element, list: usize, row: usize, p: &Person, farm: bool) {
        let key = Key::Person(p.span, p.month, p.id.clone());
        self.lists.lines.insert(row, Line { list, key, month: Some(p.label.clone()), name: p.name.clone() });
        match &p.label {
            MonthLabel::Number(m) => self.put(grid, &format!("{}{row}", exit_col(0)), Some(*m), None),
            MonthLabel::Text(t) => {
                put_text(grid, 0, row, t);
                self.lists.fit(0, t);
            }
        }
        put_text(grid, 1, row, &p.name);
        self.lists.fit(1, &p.name);
        self.amount_cells(grid, row, p.amounts.map(|v| v.map(|n| (n, None))), farm);
    }

    fn subtotal_row(&mut self, grid: &mut Element, list: usize, row: usize, key: Key, label: &str, people: &[usize]) {
        let farm = self.lists.farm[list];
        self.lists.lines.insert(row, Line { list, key, month: None, name: label.into() });
        put_text(grid, 1, row, label);
        let count = format!("{}{row}", exit_col(2));
        self.put(grid, &count, Some(people.len() as i64), None);
        // 인원도 금액처럼 회계 서식(0은 -)으로 둔다. 정정값(빨간 윗줄)도 이 서식을 따른다.
        cell(grid, &count).set_attr("s", AMOUNT_STYLE);
        let sums = std::array::from_fn(|k| {
            let refs: Vec<String> = people.iter().map(|r| format!("{}{r}", exit_col(3 + k))).collect();
            refs.iter().any(|x| self.get(x).is_some()).then(|| {
                let val = refs.iter().map(|x| self.get(x).unwrap_or(0)).sum();
                (val, Some(format!("SUM({})", refs.join(","))))
            })
        });
        self.amount_cells(grid, row, sums, farm);
    }

    /// 금액 칸은 값이 없어도 표와 같은 회계 서식(양식의 4번 스타일: 쉼표, 0은 -)을 둔다.
    fn amount_cells(&mut self, grid: &mut Element, row: usize, values: [Option<(i64, Option<String>)>; 4], farm: bool) {
        for (k, v) in values.into_iter().enumerate().take(if farm { 4 } else { 3 }) {
            let address = format!("{}{row}", exit_col(3 + k));
            if let Some((val, formula)) = v {
                self.put(grid, &address, Some(val), formula.as_deref());
            }
            cell(grid, &address).set_attr("s", AMOUNT_STYLE);
        }
    }
}
