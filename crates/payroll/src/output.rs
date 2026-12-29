//! 원본 양식의 XML을 채운다. 신고 주기별 표와 인쇄 결정은 [PAY-D01], [PAY-D04], [PAY-D08], [PAY-D09].

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::LazyLock;

use std::ops::RangeInclusive;

use regex::Regex;

use crate::interest::PayoutKind;
use crate::ledger::{Halves, Ledger};
use crate::source::{INTEREST, Sheet, col_index, col_name, num};
use crate::xml::{self, Element, Node};

mod filing;
mod people;
mod shifts;
pub use filing::{Preview, Sheets, preview};
pub use shifts::shift_cells;

/// 작성 안내에서 실물과 대조할 사원 줄의 제목
pub const REVIEW_KEY: &str = "확인할 사원";
/// 작성 안내에서 자료를 확인할 점(앱 요약 화면에도 같은 줄을 보인다)
pub const CHECK_KEY: &str = "확인 사항";

const TEMPLATE: &[u8] = include_bytes!("../assets/template.xlsx");
/// 트레이 1용 DEVMODE는 기종 전용이다. 다른 프린터에서는 기본 급지 설정이 적용될 수 있다.
/// 설정 안의 문자열은 프린터·트레이·글꼴 이름과 윈도우 계정명 USER뿐이다.
const PRINTER_SETTINGS: &[u8] = include_bytes!("../assets/printer-konica-tray1.bin");
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAIN_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const WORKSHEET_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";

/// 모든 달(반기)이 채워져야 합계를 내는 열. 나머지는 빈칸을 0으로 보고 더한다.
fn missing(c: usize) -> bool {
    matches!(c, 2 | 4..=7 | 9..=24)
}

fn col(c: usize) -> String {
    col_name(c as u32)
}

/// `XmlConvert.ToString(double)`과 같은 최소 표기
fn fmt_width(w: f64) -> String {
    format!("{w}")
}

/// 양식의 회계 서식 스타일 번호(numFmt 41: 쉼표, 0은 -)
const AMOUNT_STYLE: u32 = 4;
/// 양식에서 인원수 열(B·G·M·Q·U의 월·반기·총계 행)만 쓰는 스타일 번호
const COUNT_STYLE: usize = 3;
/// 회계 서식(쉼표, 0은 -). 금액 열과 표 아래 인원 칸이 이미 쓰는 서식이다.
const ACCOUNTING_FORMAT: u32 = 176;
/// 양식이 쓰던 엑셀 기본 회계 서식(음수는 앞에 "-")
const TEMPLATE_ACCOUNTING_FORMAT: &str = "41";
/// [PAY-D15]
const ACCOUNTING_CODE: &str = r#"_-* #,##0_)_-;_-* (#,##0)_-;_-* "-"_)_-;_-@_-"#;

/// 급여 열의 마지막(L열). 그 다음부터 일용직·사업소득·기타소득 열이다.
const SALARY_LAST_COL: usize = 12;
/// 반기 신고에서 전년도 귀속분(익월지급 급여의 전년도 12월, 사업·기타소득의 전년도 이전 귀속분)을 적는 행(머리글 위)
const PRIOR_DECEMBER_ROW: usize = 4;

// [PAY-D09] 2026-12-21 user layout: the exit list sits right of the other-income groups (template Y~AD),
// title on row 4, header on row 5 next to the table header, people from row 6.
// [PAY-D18] The interest, dividend and corporate lists follow below it (`people`), with a 7th column for the farm tax.
const EXIT_FIRST_COL: usize = 25;
const EXIT_LAST_COL: usize = EXIT_FIRST_COL + 6;
const EXIT_TITLE_ROW: usize = 4;
const EXIT_HEADER_ROW: usize = 5;

/// 사람 목록의 양식 열: 0 월, 1 성명, 2 인원수, 3 지급액, 4 소득세, 5 지방세, 6 농특세
fn exit_col(offset: usize) -> String {
    col(EXIT_FIRST_COL + offset)
}

/// 반기 신고 표에서 한 묶음의 행. 행은 귀속월이고, 계는 원천징수이행상황신고(지급 1~6월분·7~12월분)에 맞춰
/// `halves`에서 끊는다: 7행부터 상반기 계 앞의 달, 계, 하반기 계 앞의 달, 계, (11월에서 끊으면) 20행 12월, 21행 총계.
/// `prior`면 4행에 전년도 귀속분을 둔다(계·총계에 넣지 않음, 연말정산 대조용).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Rows {
    halves: Halves,
    prior: bool,
}

impl Rows {
    /// 양식 그대로(귀속월 = 지급월): 1~6, 계, 7~12, 계, 총계
    const TEMPLATE: Rows = Rows { halves: Halves::SAME_MONTH, prior: false };

    fn month(self, m: usize) -> usize {
        let h = self.halves;
        if m <= h.first {
            m + 6
        } else if m <= h.second {
            m + 7
        } else {
            20
        }
    }

    /// 두 반기 계: (계 행, 귀속월)
    fn sums(self) -> [(usize, RangeInclusive<usize>); 2] {
        let h = self.halves;
        [(h.first + 7, 1..=h.first), (h.second + 8, h.first + 1..=h.second)]
    }

    /// 계 뒤에 따로 두는 12월 행(하반기 계가 11월에서 끝날 때, 다음 해 상반기 신고분)
    fn tail(self) -> Option<usize> {
        (self.halves.second < 12).then_some(20)
    }

    /// 총계(21행)에 더하는 행: 두 계와 계 뒤 12월
    fn totals(self) -> Vec<usize> {
        self.sums().into_iter().map(|(end, _)| end).chain(self.tail()).collect()
    }

    /// 월 열(A열 또는 넣은 월 열)의 행 이름. 4행 12(전년도), 5행 "월", 계 행 "계", 21행 "총계".
    fn label(self, row: usize) -> Option<String> {
        let label = match row {
            PRIOR_DECEMBER_ROW if self.prior => "12".to_string(),
            5 => "월".to_string(),
            21 => "총계".to_string(),
            _ if self.totals()[..2].contains(&row) => "계".to_string(),
            _ => (1..=12).find(|&m| self.month(m) == row)?.to_string(),
        };
        Some(label)
    }

    /// 작성 안내용 행 순서(예: "4행 전년도, 1~5, 계, 6~11, 계, 12, 총계")
    fn describe(self) -> String {
        let h = self.halves;
        let mut parts: Vec<String> = Vec::new();
        if self.prior {
            parts.push("4행 전년도".into());
        }
        parts.push(format!("1~{}", h.first));
        parts.push("계".into());
        parts.push(format!("{}~{}", h.first + 1, h.second));
        parts.push("계".into());
        if self.tail().is_some() {
            parts.push("12".into());
        }
        parts.push("총계".into());
        parts.join(", ")
    }
}

/// 결과 시트의 행 배치. 반기 신고는 양식(반기별)에 묶음마다 `Rows`, 월별 신고는 반기 소계(13·20행)를 빼고
/// 모든 열이 7~18행 귀속 1~12월이다(지급 시기와 상관없음).
#[derive(Clone, Copy)]
struct Layout {
    semiannual: bool,
    salary: bool,
    /// 익월지급(반기 신고만): 급여 열(A~L)은 4행 전년도 12월, 1~5, 계, 6~11, 계, 12, 총계
    deferred: bool,
    /// 반기 신고에서 급여·일용직·사업소득·기타소득 묶음의 행. 일용직은 늘 귀속 = 지급이고, 급여 귀속월에 맞춰
    /// 신고하는 업체만 급여와 같은 행을 쓴다(`Ledger::daily_follows`, [PAY-D19]). 사업·기타소득은
    /// 귀속과 지급이 다른 건이 있으면 지급일로 계 경계를 정한다(`PaidLater::halves`).
    groups: [Rows; 4],
}

/// 일용직·사업소득·기타소득 묶음의 첫 열(원래 양식 기준)
const GROUP_FIRST_COLS: [usize; 3] = [13, 17, 21];
const GROUP_NAMES: [&str; 3] = ["일용직", "사업소득", "기타소득"];

impl Layout {
    fn of(ledger: &Ledger) -> Self {
        Self::with(ledger, ledger.has_salary())
    }

    fn with(ledger: &Ledger, salary: bool) -> Self {
        let s = ledger.semiannual;
        let deferred = s && ledger.deferred && salary;
        let pay = |on: bool| if on { Rows { halves: Halves::NEXT_MONTH, prior: true } } else { Rows::TEMPLATE };
        let (rows, daily) = (pay(deferred), pay(ledger.daily_follows_pay()));
        let income = |i: usize| match &ledger.paid_later[i] {
            Some(p) => Rows { halves: p.halves, prior: ledger.v[0][GROUP_FIRST_COLS[i + 1]].is_some() },
            None => Rows::TEMPLATE,
        };
        Layout { semiannual: s, salary, deferred, groups: [rows, daily, income(0), income(1)] }
    }

    /// 열(c)이 속한 묶음의 행(반기 신고)
    fn rows_of(self, c: usize) -> Rows {
        self.groups[match c {
            ..=SALARY_LAST_COL => 0,
            13..=16 => 1,
            17..=20 => 2,
            _ => 3,
        }]
    }

    /// 앞에 월 열을 넣을 묶음: (원래 첫 열, 그 묶음의 행). 보이는 묶음 가운데 계 경계가 왼쪽 묶음
    /// (처음은 급여 A열)과 다른 곳에 넣는다. 4행만 다르면 넣지 않고, 4행을 쓰는 묶음이 있으면 A열과 월 열 모두
    /// 4행에 이름(12)을 적는다.
    fn month_columns(self, ledger: &Ledger) -> Vec<(usize, Rows)> {
        let mut out = Vec::new();
        if !self.semiannual {
            return out;
        }
        let mut left = self.groups[0];
        for (g, &first) in GROUP_FIRST_COLS.iter().enumerate() {
            if !group_visible(ledger, g) {
                continue;
            }
            let here = self.groups[g + 1];
            if here.halves != left.halves {
                out.push((first, Rows { halves: here.halves, prior: self.groups.iter().any(|g| g.prior) }));
            }
            left = here;
        }
        out
    }

    /// 열(c)에서 귀속월의 행
    fn month_row_in(self, m: usize, c: usize) -> usize {
        if self.semiannual { self.rows_of(c).month(m) } else { self.month_row(m) }
    }

    /// 양식(반기별)의 행 번호를 이 시트의 행 번호로
    fn row(self, half_row: usize) -> usize {
        if self.semiannual || half_row < 13 {
            half_row
        } else if half_row < 20 {
            half_row - 1
        } else {
            half_row - 2
        }
    }

    fn month_row(self, m: usize) -> usize {
        self.row(if m <= 6 { m + 6 } else { m + 7 })
    }

    /// 월별 신고용으로 양식의 반기 소계 행(13·20행)을 지우고 아래 행을 당긴다.
    fn shape(self, ws: &mut Element) {
        if self.semiannual {
            return;
        }
        let grid = ws.child_mut("sheetData").expect("sheetData");
        grid.children.retain(|n| !matches!(n, Node::Element(e) if e.local() == "row" && matches!(row_no(e), 13 | 20)));
        for row in grid.elements_mut().filter(|e| e.local() == "row") {
            let dest = self.row(row_no(row) as usize);
            row.set_attr("r", dest);
            for c in row.elements_mut().filter(|e| e.local() == "c") {
                let name = col_name(col_index(c.attr("r").unwrap_or("")));
                c.set_attr("r", format!("{name}{dest}"));
            }
        }
    }
}

/// 묶음(0 일용직, 1 사업소득, 2 기타소득)의 열이 결과에 보이는지. "자료 없음"으로 확인만 한 묶음도
/// has_* 가 켜지므로 실제 건수나 금액이 있어야 보인다.
fn group_visible(ledger: &Ledger, g: usize) -> bool {
    let (on, records) = match g {
        0 => (ledger.has_daily, ledger.day_records),
        1 => (ledger.has_business, ledger.biz_records),
        _ => (ledger.has_other, ledger.other_records),
    };
    let first = 13 + 4 * g;
    on && (records > 0 || ledger.v.iter().any(|m| m[first..first + 4].iter().any(|v| v.unwrap_or(0) != 0)))
}

/// 월 열을 넣은 뒤 원래 열(c)의 열 이름
fn final_col(c: usize, inserted: &[(usize, Rows)]) -> String {
    col(c + inserted.iter().filter(|(f, _)| *f <= c).count())
}

#[derive(Default)]
struct Writer {
    /// 이 시트에 넣은 값(열 너비 계산과 합계에 쓴다)
    numbers: HashMap<String, Option<i64>>,
    /// 퇴직소득·이자·배당·법인원천 목록의 줄(정정 대조에 쓴다)
    lists: people::Lists,
    /// 작성 중인 표에서 미입력 달을 0으로 합산하지 않는다.
    incomplete: bool,
}

/// `name` 자식 요소를 잠시 꺼낸다(돌려놓을 위치와 함께).
fn take_child(parent: &mut Element, name: &str) -> (usize, Element) {
    let pos = parent.position(name).unwrap_or_else(|| panic!("양식에 {name}이 없습니다"));
    let Node::Element(e) = std::mem::replace(&mut parent.children[pos], Node::Text(String::new())) else {
        unreachable!()
    };
    (pos, e)
}

fn row_no(e: &Element) -> u32 {
    e.attr("r").and_then(|r| r.parse().ok()).unwrap_or(0)
}

/// 주소의 셀 요소. 행·셀이 없으면 순서에 맞는 자리에 만든다.
fn cell<'a>(grid: &'a mut Element, address: &str) -> &'a mut Element {
    let c = col_index(address);
    let r: u32 = address.trim_start_matches(|ch: char| ch.is_alphabetic()).parse().expect("셀 주소");
    let row_pos =
        grid.children.iter().position(|n| matches!(n, Node::Element(e) if e.local() == "row" && row_no(e) == r));
    let row_pos = match row_pos {
        Some(p) => p,
        None => {
            let new_row = Node::Element(Element::new("row").with_attr("r", r));
            match grid
                .children
                .iter()
                .position(|n| matches!(n, Node::Element(e) if e.local() == "row" && row_no(e) > r))
            {
                Some(after) => {
                    grid.children.insert(after, new_row);
                    after
                }
                None => {
                    grid.children.push(new_row);
                    grid.children.len() - 1
                }
            }
        }
    };
    let Node::Element(row) = &mut grid.children[row_pos] else { unreachable!() };
    let cell_pos = row
        .children
        .iter()
        .position(|n| matches!(n, Node::Element(e) if e.local() == "c" && e.attr("r") == Some(address)));
    let cell_pos = match cell_pos {
        Some(p) => p,
        None => {
            let new_cell = Node::Element(Element::new("c").with_attr("r", address));
            let after = row.children.iter().position(
                |n| matches!(n, Node::Element(e) if e.local() == "c" && col_index(e.attr("r").unwrap_or("")) > c),
            );
            match after {
                Some(p) => {
                    row.children.insert(p, new_cell);
                    p
                }
                None => {
                    row.children.push(new_cell);
                    row.children.len() - 1
                }
            }
        }
    };
    let Node::Element(cell) = &mut row.children[cell_pos] else { unreachable!() };
    cell
}

impl Writer {
    /// 값과 수식을 넣는다. 값 없이 수식만 있으면 문자열 결과(빈칸)로 둔다.
    fn put(&mut self, grid: &mut Element, a: &str, val: Option<i64>, formula: Option<&str>) {
        let c = cell(grid, a);
        c.remove_nodes();
        if formula.is_some() && val.is_none() {
            c.set_attr("t", "str");
        } else {
            c.remove_attr("t");
        }
        if let Some(f) = formula {
            c.push(Element::new("f").with_text(f));
        }
        if let Some(v) = val {
            c.push(Element::new("v").with_text(&v.to_string()));
        } else if formula.is_some() {
            c.push(Element::new("v").with_text(""));
        }
        self.numbers.insert(a.to_string(), val);
    }

    fn get(&self, a: &str) -> Option<i64> {
        self.numbers.get(a).copied().flatten()
    }

    /// 합계. `required`개 이상 채워졌을 때만 값을 내고, 수식도 같은 조건을 건다(0이면 조건 없음).
    fn sum(&mut self, grid: &mut Element, dest: &str, args: &str, refs: &[String], required: usize) {
        let count = refs.iter().filter(|x| self.get(x).is_some()).count();
        let val = (count >= required).then(|| refs.iter().map(|x| self.get(x).unwrap_or(0)).sum());
        let sum = format!("SUM({args})");
        let f = if required == 0 { sum } else { format!("IF(COUNT({args})={required},{sum},\"\")") };
        self.put(grid, dest, val, Some(&f));
    }

    /// 월 칸 하나. 급여 소득세·지방세(E·F)는 월 세목 합계에서 퇴사 환급(I·J)을 뺀 수식이다.
    fn month_cell(&mut self, grid: &mut Element, ledger: &Ledger, m: usize, c: usize, row: usize) {
        let mut formula = None;
        if (c == 5 || c == 6)
            && let Some(net) = ledger.net[m][c - 5]
        {
            let exit_cell = format!("{}{row}", col(c + 4));
            formula = Some(format!("IF(ISNUMBER({exit_cell}),{net}-{exit_cell},\"\")"));
        }
        self.put(grid, &format!("{}{row}", col(c)), ledger.v[m][c], formula.as_deref());
    }

    /// 반기 신고의 4행(전년도 귀속분, 계·총계 제외)과 A열 월 이름. 급여는 익월지급일 때 전년도 12월 급여대장,
    /// 사업·기타소득은 전년도 이전 귀속분이다. D4(신고서)는 비운다.
    fn prior_rows(&mut self, grid: &mut Element, ledger: &Ledger, layout: Layout) {
        let row = PRIOR_DECEMBER_ROW;
        for (g, cols) in [1..=SALARY_LAST_COL, 13..=16, 17..=20, 21..=24].into_iter().enumerate() {
            if !layout.groups[g].prior {
                continue;
            }
            for c in cols.clone() {
                if c != 1 && c != 4 {
                    self.month_cell(grid, ledger, 0, c, row);
                }
                copy_style(grid, c, 7, row);
            }
        }
        let salary = layout.groups[0];
        if layout.groups.iter().any(|g| g.prior) {
            self.put(grid, &format!("A{row}"), Some(12), None);
            copy_style(grid, 1, 7, row);
        }
        if salary.halves != Halves::SAME_MONTH {
            for r in 7..=20 {
                match salary.label(r).as_deref().map(|t| (t, t.parse::<i64>())) {
                    Some((_, Ok(n))) => self.put(grid, &format!("A{r}"), Some(n), None),
                    Some((t, Err(_))) => set_text(grid, &format!("A{r}"), t),
                    None => {}
                }
            }
        }
    }

    fn report_value(&mut self, grid: &mut Element, row: usize, reported: i64) {
        let dest = format!("D{row}");
        if self.incomplete {
            let pay = format!("C{row}");
            let untaxed = format!("L{row}");
            let ready = self.get(&pay).is_some() && self.get(&untaxed).is_some();
            let f = format!("IF(COUNT({pay},{untaxed})=2,{pay}-{untaxed},\"\")");
            self.put(grid, &dest, ready.then_some(reported), Some(&f));
        } else {
            self.put(grid, &dest, Some(reported), Some(&format!("C{row}-L{row}")));
        }
    }

    /// 반기 신고의 한 열 합계: 두 반기 계(`Rows::sums`)와 21행 총계(두 계 + 계 뒤 12월, 4행 제외).
    /// 신고서(D)는 계 행과 계 뒤 12월 행에 지급액(C)−미제출비과세(L). 반기 금액을 직접 보완했으면(D13·D20) 그 값을 둔다.
    fn half_sums(&mut self, grid: &mut Element, ledger: &Ledger, c: usize, rows: Rows, total: usize) {
        let a = col(c);
        let sums = rows.sums();
        if c == 4 {
            for ((end, months), key) in sums.iter().zip(["D13", "D20"]) {
                if ledger.extra(key).is_none() {
                    let reported: i64 =
                        months.clone().map(|m| ledger.v[m][3].unwrap_or(0) - ledger.v[m][12].unwrap_or(0)).sum();
                    self.report_value(grid, *end, reported);
                }
            }
            if let Some(t) = rows.tail() {
                let december = ledger.v[12][3].unwrap_or(0) - ledger.v[12][12].unwrap_or(0);
                self.report_value(grid, t, december);
            }
            // 양식에서 반기 계였던 D13이 이 배치에서 월 행이면 비운다.
            if !rows.totals().contains(&13) {
                self.put(grid, "D13", None, None);
            }
        } else {
            for (end, months) in sums {
                let refs: Vec<String> = months.clone().map(|m| format!("{a}{}", rows.month(m))).collect();
                let args = format!("{}:{}", refs[0], refs[refs.len() - 1]);
                let required = if missing(c) || self.incomplete { months.count() } else { 0 };
                self.sum(grid, &format!("{a}{end}"), &args, &refs, required);
            }
        }
        let ends: Vec<String> = rows.totals().iter().map(|r| format!("{a}{r}")).collect();
        self.sum(grid, &format!("{a}{total}"), &ends.join(","), &ends, ends.len());
    }

    fn fill(&mut self, worksheet: &mut Element, ledger: &Ledger, layout: Layout) {
        self.incomplete = layout.salary && (1..=12).any(|m| ledger.v[m][3].is_none());
        let (grid_pos, mut grid) = take_child(worksheet, "sheetData");
        let r = |half_row: usize| layout.row(half_row);
        for m in 1..=12 {
            for c in 2..=24 {
                if c == 4 {
                    continue;
                }
                let row = layout.month_row_in(m, c);
                self.month_cell(&mut grid, ledger, m, c, row);
            }
        }
        if layout.semiannual {
            self.prior_rows(&mut grid, ledger, layout);
        }
        for (key, value) in &ledger.extra {
            // 반기 신고서 금액(D13·D20)은 반기 신고에만 있다.
            let half_row: usize = key.trim_start_matches(|ch: char| ch.is_alphabetic()).parse().expect("셀 주소");
            if !layout.semiannual && (half_row == 13 || half_row == 20) {
                continue;
            }
            // 급여 반기 계 행(익월지급이면 12행·19행)
            let sums = layout.groups[0].sums();
            let half_row = match half_row {
                13 => sums[0].0,
                20 => sums[1].0,
                other => other,
            };
            let a = col(col_index(key) as usize);
            self.put(&mut grid, &format!("{a}{}", r(half_row)), *value, None);
        }
        for c in ["E", "F"] {
            self.sum(&mut grid, &format!("{c}3"), &format!("{c}1:{c}2"), &[format!("{c}1"), format!("{c}2")], 2);
        }
        let total = r(21);
        // 일부 달만 입력된 경우에도 D열 계의 계산 캐시는 C·L열 계를 모두 만든 뒤 판단한다.
        for c in (2..=24).filter(|&c| c != 4).chain([4]) {
            let a = col(c);
            if layout.semiannual {
                self.half_sums(&mut grid, ledger, c, layout.rows_of(c), total);
            } else {
                // 월별 신고: 신고서 금액은 매월 지급액에서 미제출비과세를 뺀 값이다.
                if c == 4 {
                    for m in 1..=12 {
                        let row = layout.month_row(m);
                        let reported = ledger.v[m][3].unwrap_or(0) - ledger.v[m][12].unwrap_or(0);
                        self.report_value(&mut grid, row, reported);
                    }
                }
                let refs: Vec<String> = (1..=12).map(|m| format!("{a}{}", layout.month_row(m))).collect();
                let args = format!("{}:{}", refs[0], refs[11]);
                self.sum(
                    &mut grid,
                    &format!("{a}{total}"),
                    &args,
                    &refs,
                    if missing(c) || self.incomplete { 12 } else { 0 },
                );
            }
        }
        if !ledger.employer.is_empty() {
            // 업체명: A열 너비를 이름에 맞춘다(아래 열 너비). 아주 길면 빈 B1로 넘쳐 보인다.
            let a1 = cell(&mut grid, "A1");
            *a1 = text_cell("A", 1, &ledger.employer);
        }
        let l_total = self.get(&format!("L{total}"));
        let (r23, r26, r27) = (r(23), r(26), r(27));
        self.put(&mut grid, &format!("D{r26}"), l_total, Some(&format!("L{total}")));
        self.put(&mut grid, &format!("H{r26}"), l_total, Some(&format!("L{total}")));
        for a in ["B", "C", "D", "E", "F", "G", "H", "I", "J"] {
            let refs: Vec<String> = (21..=26).map(|i| format!("{a}{}", r(i))).collect();
            let args = format!("{a}{total}:{a}{r26}");
            let sum_all: i64 = refs.iter().map(|x| self.get(x).unwrap_or(0)).sum();
            if a == "H" || a == "D" {
                let additions = if a == "H" { format!(",K{r23}") } else { String::new() };
                let ready =
                    self.get(&format!("{a}{total}")).is_some() && (a == "D" || self.get(&format!("H{r23}")).is_some());
                let test = if a == "H" { format!("COUNT(H{total},H{r23})=2") } else { format!("ISNUMBER(D{total})") };
                let f = format!("IF({test},SUM({args}{additions}),\"\")");
                self.put(&mut grid, &format!("{a}{r27}"), ready.then_some(sum_all), Some(&f));
            } else {
                let needed: Vec<String> = if a == "I" || a == "J" {
                    vec![format!("{a}{total}"), format!("{a}{r23}")]
                } else {
                    vec![format!("{a}{total}")]
                };
                let ready = needed.iter().all(|x| self.get(x).is_some());
                let f = format!("IF(COUNT({})={},SUM({args}),\"\")", needed.join(","), needed.len());
                self.put(&mut grid, &format!("{a}{r27}"), ready.then_some(sum_all), Some(&f));
            }
        }
        let last_row = self.people_rows(&mut grid, ledger, layout);
        let listed = last_row > 0;
        if !layout.salary && !listed {
            let hide = r(22)..=r(27);
            for row in grid.elements_mut().filter(|e| e.local() == "row" && hide.contains(&(row_no(e) as usize))) {
                row.set_attr("hidden", "1");
            }
        }
        worksheet.children[grid_pos] = Node::Element(grid);
        if let Some(d) = worksheet.child_mut("dimension") {
            let last_col = if listed { col(self.lists.last_col()) } else { col(24) };
            d.set_attr("ref", format!("A1:{last_col}{}", last_row.max(r27)));
        }

        let numbers = &self.numbers;
        let columns = worksheet.child_mut("cols").expect("cols");
        let original: Vec<Element> = columns.elements().cloned().collect();
        columns.remove_nodes();
        let last_col = if listed { self.lists.last_col() } else { 24 };
        for c in 1..=last_col {
            let source = original.iter().find(|e| {
                let min: usize = e.attr("min").and_then(|v| v.parse().ok()).unwrap_or(0);
                let max: usize = e.attr("max").and_then(|v| v.parse().ok()).unwrap_or(0);
                min <= c && max >= c
            });
            let mut col_el = source.cloned().unwrap_or_else(|| Element::new("col"));
            let mut width: f64 = source.and_then(|s| s.attr("width")).and_then(|w| w.parse().ok()).unwrap_or(8.5);
            if c == 11 || c == 12 {
                width = width.max(17.0);
            }
            if c == 1 && !ledger.employer.is_empty() {
                width = width.max(text_width(&ledger.employer).min(EMPLOYER_MAX_WIDTH));
            }
            if c >= EXIT_FIRST_COL {
                let i = c - EXIT_FIRST_COL;
                width = if i == 0 { 6.0 } else { 8.5 };
                width = width.max(self.lists.text_width(i));
                col_el = Element::new("col");
            } else if (c >= GROUP_FIRST_COLS[0] && !group_visible(ledger, (c - GROUP_FIRST_COLS[0]) / 4))
                || ((2..=SALARY_LAST_COL).contains(&c) && !layout.salary)
            {
                col_el.set_attr("hidden", "1");
            }
            for (key, value) in numbers {
                if let Some(v) = value
                    && col_index(key) as usize == c
                {
                    width = width.max((num(*v).chars().count() + 4) as f64);
                }
            }
            col_el.set_attr("min", c);
            col_el.set_attr("max", c);
            col_el.set_attr("width", fmt_width(width));
            col_el.set_attr("customWidth", 1);
            columns.push(col_el);
        }
    }
}

/// 업체명에 맞춰 넓히는 A열의 최대 너비
const EMPLOYER_MAX_WIDTH: f64 = 24.0;

/// 맑은 고딕 11pt에서 글자가 차지하는 열 너비(한글 등 전각 2, 나머지 1)와 여백.
fn text_width(text: &str) -> f64 {
    let chars: usize = text.chars().map(|ch| if ch as u32 >= 0x1100 { 2 } else { 1 }).sum();
    chars as f64 + 0.75
}

/// 급여 열(A~L) 다음, 일용직·사업소득·기타소득 열(M~X)이 시작하는 열 번호
const OTHER_INCOME_FIRST_COL: usize = 13;
// [PAY-D08] 2026-12-21 user decision: salary, other income and the exit list are separate sheets,
// each made only when it has values. The other-income sheet keeps the A month labels, then M~X from B.
pub const OTHER_SHEET: &str = "일용·사업·기타";
const EXIT_SHEET: &str = "퇴직소득";
/// 이자배당소득이 있을 때의 이름 [PAY-D18]
const EXIT_INTEREST_SHEET: &str = "퇴직·이자배당";

/// 다른 소득 시트가 급여 A열(월)을 두는지. 첫 묶음 앞에 월 열을 넣었으면 그 월 열이 A열이 된다.
fn other_keeps_a(ledger: &Ledger, inserted: &[(usize, Rows)]) -> bool {
    let first = (0..3).find(|&g| group_visible(ledger, g)).map(|g| GROUP_FIRST_COLS[g]);
    !inserted.iter().any(|&(f, _)| Some(f) == first)
}

/// 다른 소득 시트에서 양식 열(c)의 열 이름(`inserted`는 c 앞까지 넣은 월 열)
fn other_sheet_col(c: usize, inserted: &[(usize, Rows)], keep_a: bool) -> String {
    col(c + inserted.iter().filter(|(f, _)| *f <= c).count() + usize::from(keep_a) - (OTHER_INCOME_FIRST_COL - 1))
}
/// 결과 인쇄 배율(%). 급여 표가 A4 가로 한 쪽에 들어가는 배율로 모든 결과에 같게 쓴다.
const PRINT_SCALE: i64 = 66;

/// 열 너비(글자 수)를 포인트로. 맑은 고딕 11pt의 숫자 폭은 8픽셀 안팎이지만 PC·글꼴에 따라
/// 넓어질 수 있어, 9픽셀로 넉넉히 잡는다(픽셀 = 너비×9+5, 1픽셀 = 0.75pt).
fn col_points(width: f64) -> f64 {
    (width * 9.0 + 5.0).trunc() * 0.75
}

// [PAY-D08]
const ROOMY_ROW_HEIGHT: f64 = 33.0;

/// 시트마다 A4 가로 한 쪽, 고정 배율. 6행부터 행 높이를 넉넉히 둔다.
fn print_setup(ws: &mut Element) {
    if let Some(d) = ws.child_mut("sheetData") {
        let mut half = false;
        for row in d.elements_mut().filter(|r| r.local() == "row") {
            let n = row_no(row) as usize;
            if n < 6 {
                half = false;
                continue;
            }
            if std::mem::take(&mut half) {
                row.set_attr("ht", fmt_width(ROOMY_ROW_HEIGHT / 2.0));
            } else if row.attr("customHeight").is_some() {
                row.set_attr("ht", fmt_width(ROOMY_ROW_HEIGHT / 2.0));
                half = true;
            } else {
                row.set_attr("ht", fmt_width(ROOMY_ROW_HEIGHT));
            }
            row.set_attr("customHeight", 1);
        }
    }
    let wide: f64 = ws
        .child("cols")
        .map(|cols| {
            cols.elements()
                .filter(|c| c.attr("hidden") != Some("1"))
                .filter_map(|c| c.attr("width")?.parse().ok())
                .map(col_points)
                .sum()
        })
        .unwrap_or(0.0);
    let default_height: f64 =
        ws.child("sheetFormatPr").and_then(|f| f.attr("defaultRowHeight")).and_then(|h| h.parse().ok()).unwrap_or(16.5);
    let tall = ws
        .child("sheetData")
        .map(|d| {
            let rows: Vec<&Element> = d.children_named("row").collect();
            let last = rows.iter().map(|r| row_no(r)).max().unwrap_or(0) as usize;
            let ht = |n: usize| {
                rows.iter()
                    .find(|r| row_no(r) as usize == n)
                    .and_then(|r| r.attr("ht"))
                    .and_then(|h| h.parse().ok())
                    .unwrap_or(default_height)
            };
            // 엑셀은 행별로 높이를 인쇄 화소 단위로 올림한다.
            (1..last + 1).map(|n| ht(n) + 0.6).sum::<f64>()
        })
        .unwrap_or(0.0);
    // [PAY-D08]
    let need = PRINT_SCALE as f64 / 100.0 + 0.01;
    let inches = |room: f64, used: f64, most: f64| {
        (((room - used * need) / 2.0 / 72.0).clamp(0.25, most) * 100.0).floor() / 100.0
    };
    let side = inches(841.9, wide, 0.7);
    let vertical = inches(595.3, tall, 0.6);
    if let Some(m) = ws.child_mut("pageMargins") {
        m.set_attr("left", side);
        m.set_attr("right", side);
        m.set_attr("top", vertical);
        m.set_attr("bottom", vertical);
        for edge in ["header", "footer"] {
            m.set_attr(edge, 0.2);
        }
    }
    let fit = ((841.9 - side * 144.0) / wide.max(1.0)).min((595.3 - vertical * 144.0) / tall.max(1.0));
    let scale = PRINT_SCALE.min((fit * 100.0).floor() as i64 - 1).clamp(10, 100);
    let setup = ws.child_mut("pageSetup").expect("양식에 인쇄 설정이 없습니다");
    setup.set_attr("paperSize", 9);
    setup.set_attr("orientation", "landscape");
    setup.remove_attr("fitToWidth");
    setup.remove_attr("fitToHeight");
    setup.set_attr("scale", scale);
    setup.remove_attr("pageOrder");
}

/// 남길 열(결과 열 번호, 순서대로)만 두고 A열부터 다시 붙인다. 수식·병합·열 너비·크기도 따라간다.
/// 칸이 하나도 남지 않은 행과 그 행에 걸친 병합은 뺀다.
fn slice_columns(ws: &mut Element, keep: &[usize]) {
    let map: HashMap<u32, u32> = keep.iter().enumerate().map(|(i, &c)| (c as u32, i as u32 + 1)).collect();
    let moved = |s: &str| {
        RE_CELL_REF
            .replace_all(s, |c: &regex::Captures| {
                let name = map.get(&col_index(&c[2])).map_or_else(|| c[2].to_string(), |&n| col_name(n));
                format!("{}{name}{}{}", &c[1], &c[3], &c[4])
            })
            .into_owned()
    };
    let mut last_row = 1;
    if let Some(grid) = ws.child_mut("sheetData") {
        for row in grid.elements_mut().filter(|e| e.local() == "row") {
            row.remove_attr("spans");
            row.children.retain(|n| match n {
                Node::Element(c) if c.local() == "c" => map.contains_key(&col_index(c.attr("r").unwrap_or(""))),
                _ => true,
            });
            for c in row.elements_mut().filter(|e| e.local() == "c") {
                let address = moved(c.attr("r").unwrap_or(""));
                c.set_attr("r", address);
                if let Some(f) = c.child_mut("f") {
                    let text = moved(&f.text());
                    f.remove_nodes();
                    f.children.push(Node::Text(text));
                    if let Some(r) = f.attr("ref").map(moved) {
                        f.set_attr("ref", r);
                    }
                }
            }
        }
        grid.children.retain(|n| !matches!(n, Node::Element(e) if e.local() == "row" && e.elements().next().is_none()));
        last_row = grid.children_named("row").map(row_no).max().unwrap_or(1);
    }
    let rows: std::collections::HashSet<u32> =
        ws.child("sheetData").map(|g| g.children_named("row").map(row_no).collect()).unwrap_or_default();
    if let Some(merges) = ws.child_mut("mergeCells") {
        merges.children.retain(|n| match n {
            Node::Element(m) => {
                let r = m.attr("ref").unwrap_or("");
                let ends: Vec<&str> = r.split(':').collect();
                let start_row: u32 = ends[0].trim_start_matches(|ch: char| ch.is_alphabetic()).parse().unwrap_or(0);
                ends.iter().all(|e| map.contains_key(&col_index(e))) && rows.contains(&start_row)
            }
            Node::Text(_) => true,
        });
        for m in merges.elements_mut() {
            if let Some(r) = m.attr("ref").map(moved) {
                m.set_attr("ref", r);
            }
        }
        let count = merges.elements().count();
        merges.set_attr("count", count);
    }
    if ws.child("mergeCells").is_some_and(|m| m.elements().next().is_none()) {
        let p = ws.position("mergeCells").expect("mergeCells");
        ws.children.remove(p);
    }
    if let Some(cols) = ws.child_mut("cols") {
        let mut out: Vec<Element> = Vec::new();
        for c in cols.elements() {
            let min: u32 = c.attr("min").and_then(|v| v.parse().ok()).unwrap_or(0);
            let max: u32 = c.attr("max").and_then(|v| v.parse().ok()).unwrap_or(min);
            for i in min..=max {
                if let Some(&n) = map.get(&i) {
                    let mut e = c.clone();
                    e.set_attr("min", n);
                    e.set_attr("max", n);
                    out.push(e);
                }
            }
        }
        out.sort_by_key(|e| e.attr("min").and_then(|v| v.parse::<u32>().ok()));
        cols.remove_nodes();
        for e in out {
            cols.push(e);
        }
    }
    if let Some(d) = ws.child_mut("dimension") {
        d.set_attr("ref", format!("A1:{}{last_row}", col_name(keep.len() as u32)));
    }
}

/// 틀 고정(A열)을 푼다. 퇴직소득 시트는 월 이름표가 필요 없다.
fn unfreeze(ws: &mut Element) {
    if let Some(view) = ws.child_mut("sheetViews").and_then(|v| v.child_mut("sheetView")) {
        view.children.retain(|n| !matches!(n, Node::Element(e) if e.local() == "pane"));
        for sel in view.elements_mut() {
            sel.remove_attr("pane");
        }
    }
}

static RE_CELL_REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\$?)([A-Z]{1,3})(\$?)(\d+)\b").unwrap());

/// 주소의 열이 `from` 이상이면 한 칸 오른쪽으로
fn shift_ref(address: &str, from: u32) -> String {
    RE_CELL_REF
        .replace_all(address, |c: &regex::Captures| {
            let idx = col_index(&c[2]);
            let name = if idx >= from { col_name(idx + 1) } else { c[2].to_string() };
            format!("{}{name}{}{}", &c[1], &c[3], &c[4])
        })
        .into_owned()
}

/// `from`열 앞에 월 열을 넣는다. `from`열부터 오른쪽(값·수식·병합·열 너비)은 한 칸씩 밀린다.
/// 그 묶음의 행이 왼쪽(급여 A열 또는 앞 묶음)과 다를 때 쓰고, 행 이름은 그 묶음의 `Rows`를 따른다.
fn insert_month_column(ws: &mut Element, from: usize, rows: Rows) {
    let from = from as u32;
    let mut labels: HashMap<usize, Option<String>> = HashMap::new();
    let grid = ws.child_mut("sheetData").expect("sheetData");
    for row in grid.elements_mut().filter(|e| e.local() == "row") {
        row.remove_attr("spans");
        for c in row.elements_mut().filter(|e| e.local() == "c") {
            let address = c.attr("r").unwrap_or("").to_string();
            if col_index(&address) >= from {
                c.set_attr("r", shift_ref(&address, from));
            }
            if let Some(f) = c.child_mut("f") {
                let shifted = shift_ref(&f.text(), from);
                f.remove_nodes();
                f.children.push(Node::Text(shifted));
                if let Some(r) = f.attr("ref").map(|r| shift_ref(r, from)) {
                    f.set_attr("ref", r);
                }
            }
        }
    }
    // 월 열: 양식 A열(반기별)과 같은 서식. 4행은 양식에 서식이 없어 7행(1월)을 따른다.
    let first_row = if rows.prior { PRIOR_DECEMBER_ROW } else { 5 };
    for r in first_row..=21usize {
        let source = if r == PRIOR_DECEMBER_ROW { 7 } else { r };
        let style = cell(grid, &format!("A{source}")).attr("s").map(String::from);
        labels.insert(r, style);
    }
    let name = col_name(from);
    for r in first_row..=21usize {
        let address = format!("{name}{r}");
        let label = rows.label(r);
        let c = cell(grid, &address);
        if let Some(Some(style)) = labels.get(&r) {
            c.set_attr("s", style);
        }
        match label {
            Some(text) if text.parse::<i64>().is_ok() => {
                c.remove_attr("t");
                c.push(Element::new("v").with_text(&text));
            }
            Some(text) => set_text(grid, &address, &text),
            None => {}
        }
    }
    if let Some(merges) = ws.child_mut("mergeCells") {
        for m in merges.elements_mut() {
            if let Some(r) = m.attr("ref").map(|r| shift_ref(r, from)) {
                m.set_attr("ref", r);
            }
        }
        merges.push(Element::new("mergeCell").with_attr("ref", format!("{name}5:{name}6")));
        let count = merges.elements().count();
        merges.set_attr("count", count);
    }
    if let Some(cols) = ws.child_mut("cols") {
        let mut first = None;
        for c in cols.elements_mut() {
            let min: u32 = c.attr("min").and_then(|v| v.parse().ok()).unwrap_or(0);
            if min == 1 {
                first = Some(c.clone());
            }
            if min >= from {
                c.set_attr("min", min + 1);
                let max: u32 = c.attr("max").and_then(|v| v.parse().ok()).unwrap_or(min);
                c.set_attr("max", max + 1);
            }
        }
        let mut month = first.unwrap_or_else(|| Element::new("col").with_attr("width", 9));
        month.set_attr("min", from);
        month.set_attr("max", from);
        month.set_attr("width", 6);
        month.set_attr("customWidth", 1);
        month.remove_attr("hidden");
        let pos = cols
            .children
            .iter()
            .position(
                |n| matches!(n, Node::Element(e) if e.attr("min").and_then(|v| v.parse::<u32>().ok()) > Some(from)),
            )
            .unwrap_or(cols.children.len());
        cols.children.insert(pos, Node::Element(month));
    }
    if let Some(d) = ws.child_mut("dimension")
        && let Some(r) = d.attr("ref").map(|r| shift_ref(r, from))
    {
        d.set_attr("ref", r);
    }
}

/// 4행처럼 양식에 서식이 없는 칸은 같은 열의 다른 행(7행, 1월) 서식을 따른다.
fn copy_style(grid: &mut Element, c: usize, from_row: usize, to_row: usize) {
    let style = cell(grid, &format!("{}{from_row}", col(c))).attr("s").map(String::from);
    if let Some(style) = style {
        cell(grid, &format!("{}{to_row}", col(c))).set_attr("s", style);
    }
}

fn set_text(grid: &mut Element, address: &str, text: &str) {
    let c = cell(grid, address);
    c.remove_nodes();
    c.set_attr("t", "inlineStr");
    c.push(Element::new("is").with_child(Element::new("t").with_text(text)));
}

fn text_cell(c: &str, row: usize, text: &str) -> Element {
    Element::new("c")
        .with_attr("r", format!("{c}{row}"))
        .with_attr("t", "inlineStr")
        .with_child(Element::new("is").with_child(Element::new("t").with_text(text)))
}

/// 결과 시트 이름: 반기 신고면 반기별, 월별 신고면 월별
pub fn sheet_name(ledger: &Ledger) -> &'static str {
    if ledger.semiannual { "반기별" } else { "월별" }
}

/// 작성 안내용 행 설명(예: "4행 전년도 귀속분, 7~11행 1~5월, 12행 계(1~5월), …, 21행 총계(귀속 1~12월)")
fn rows_text(rows: Rows) -> String {
    let (a, b) = (rows.halves.first, rows.halves.second);
    let mut parts: Vec<String> = Vec::new();
    if rows.prior {
        parts.push("4행 전년도 귀속분".into());
    }
    parts.push(format!("7~{}행 1~{a}월", a + 6));
    parts.push(format!("{}행 계(1~{a}월)", a + 7));
    parts.push(format!("{}~{}행 {}~{b}월", a + 8, b + 7, a + 1));
    parts.push(format!("{}행 계({}~{b}월)", b + 8, a + 1));
    if let Some(t) = rows.tail() {
        parts.push(format!("{t}행 12월"));
    }
    parts.push("21행 총계(귀속 1~12월)".into());
    parts.join(", ")
}

pub fn guide_lines(ledger: &Ledger) -> Vec<(String, String)> {
    let mut lines: Vec<(String, String)> = Vec::new();
    let mut line = |k: &str, v: String| lines.push((k.to_string(), v));
    let count = |has: bool, n: i64| if has { format!("{n}건") } else { "미입력".to_string() };
    let layout = Layout::of(ledger);
    let sheet = sheet_name(ledger);
    // 표는 귀속월 기준이다. 귀속과 지급이 늘 같은 자료는 원본 문구(지급월) 그대로 둔다.
    let month_kind = if ledger.paid_later.iter().any(Option::is_some) { "귀속월" } else { "지급월" };
    line("집계 기준", format!("{sheet} 시트의 월별 내역과 합계는 선택한 원천 자료로 작성했습니다."));
    if layout.deferred {
        line(
            "지급 시기",
            "익월지급(귀속월 다음 달에 급여 지급). 급여(A~L열)는 귀속월 기준입니다: 4행 전년도 12월, 7~11행 1~5월, 12행 계(1~5월), 13~18행 6~11월, 19행 계(6~11월), 20행 12월, 21행 총계(1~12월). 4행은 계·총계에 넣지 않습니다. 상반기 원천징수이행상황신고(지급 1~6월)는 4행과 12행, 하반기(지급 7~12월)는 19행을 더해 봅니다. 연말정산은 21행(귀속 1~12월)입니다.".into(),
        );
    }
    let month_columns = layout.month_columns(ledger);
    if ledger.daily_follows_pay() && group_visible(ledger, 0) {
        let keep_a = other_keeps_a(ledger, &month_columns);
        let at = |c| other_sheet_col(c, &month_columns, keep_a);
        line(
            "일용직 신고",
            format!(
                "일용직({OTHER_SHEET} 시트 {}~{}열)은 지급월 그대로 두고 급여 귀속월과 같은 달끼리 함께 신고하도록 묶었습니다: {}. 4행은 계·총계에 넣지 않습니다. 상반기 신고는 4행과 12행, 하반기 신고는 19행을 봅니다. 20행(12월)은 다음 해 상반기에 신고합니다. 전년도 12월 일용직을 전년도 하반기에 이미 신고했으면 4행은 더하지 마세요.",
                at(13),
                at(16),
                rows_text(layout.groups[1])
            ),
        );
        if ledger.v[0][13].is_none() {
            line(
                CHECK_KEY,
                "전년도 12월 일용직이 없어 4행이 비어 있습니다. 자료를 넣거나 없음을 확인한 뒤 상반기 신고에 쓰세요."
                    .into(),
            );
        }
    }
    for (g, &first) in GROUP_FIRST_COLS.iter().enumerate().skip(1) {
        let name = GROUP_NAMES[g];
        if !layout.semiannual {
            if let Some(people) = ledger.v[0][first] {
                line(
                    CHECK_KEY,
                    format!(
                        "{name}의 전년도 이전 귀속분({people}명, {}원)은 이 해 귀속이 아니어서 월별 표에 넣지 않았습니다.",
                        num(ledger.v[0][first + 1].unwrap_or(0))
                    ),
                );
            }
            continue;
        }
        let Some(p) = &ledger.paid_later[g - 1] else { continue };
        let rows = layout.groups[g + 1];
        let keep_a = other_keeps_a(ledger, &month_columns);
        let cols = format!(
            "{}~{}",
            other_sheet_col(first, &month_columns, keep_a),
            other_sheet_col(first + 3, &month_columns, keep_a)
        );
        let [(end1, _), (end2, _)] = rows.sums();
        let prior = if rows.prior { "4행과 " } else { "" };
        let tail = match (rows.tail(), p.next_january) {
            (None, _) => String::new(),
            (Some(t), 0) => format!(
                " 자료에 다음 해 1월 지급분이 없습니다. 12월 귀속분을 다음 해 1월에 지급했다면 1월~다음 해 1월 지급분으로 내려받아야 {t}행(12월)에 들어갑니다."
            ),
            (Some(t), n) => format!(" 다음 해 1월 지급분 {n}건은 {t}행(12월, 다음 해 상반기 신고분)에 넣었습니다."),
        };
        line(
            &format!("{name} 귀속월"),
            format!(
                "귀속년월과 지급월이 다른 건이 {}건 있어 {OTHER_SHEET} 시트 {name}({cols}열)도 귀속월로 놓고, 반기 계는 원천징수이행상황신고(지급 1~6월분·7~12월분)에 맞춰 끊었습니다: {}. {}인원은 귀속월별로 셉니다. 상반기 신고는 {prior}{end1}행, 하반기 신고는 {end2}행입니다.{tail}",
                p.differing,
                rows_text(rows),
                if rows.prior { "4행은 계·총계에 넣지 않으며 " } else { "" },
            ),
        );
        for x in &p.crossing {
            line(
                CHECK_KEY,
                format!(
                    "{name} {}-{:02} 귀속·{} 지급({}원)은 지급 반기와 놓인 행(귀속월)의 반기가 다릅니다. 신고서에 적을 금액은 표 아래 ‘귀속과 다른 반기에 지급한 건’을 보세요.",
                    x.year,
                    x.month,
                    x.paid,
                    num(x.amount)
                ),
            );
        }
    }
    if !month_columns.is_empty() {
        let parts: Vec<String> = month_columns
            .iter()
            .map(|&(first, rows)| {
                let groups: Vec<&str> = GROUP_FIRST_COLS
                    .iter()
                    .enumerate()
                    .filter(|&(g, &f)| {
                        let next = month_columns.iter().map(|&(x, _)| x).find(|&x| x > first).unwrap_or(usize::MAX);
                        f >= first && f < next && group_visible(ledger, g)
                    })
                    .map(|(g, _)| GROUP_NAMES[g])
                    .collect();
                let kind = rows.describe();
                let before = month_columns.iter().filter(|&&(x, _)| x < first).count();
                let label = other_sheet_col(first, &month_columns[..before], other_keeps_a(ledger, &month_columns));
                format!("{label}열은 {}({kind})", groups.join("·"))
            })
            .collect();
        line(
            "월 열",
            format!(
                "{OTHER_SHEET} 시트에서 행의 월이 왼쪽과 다른 묶음 앞에 월 열을 넣었습니다. {}의 월입니다.",
                parts.join(", ")
            ),
        );
    }
    // 급여 없는 달로 0을 넣은 달은 급여대장이 없으므로 세지 않고 따로 적는다.
    let unfilled: Vec<_> = (1..=12).filter(|&m| ledger.v[m][3].is_none()).map(|m| format!("{m}월")).collect();
    let monthly = match ledger.no_pay.len() {
        _ if !layout.salary => "월별 급여대장 받지 않음(급여 열 숨김)".to_string(),
        n if !unfilled.is_empty() => format!(
            "월별 급여대장 {}개(급여 없음 {n}개월, 미입력 {})",
            12usize.saturating_sub(n + unfilled.len()),
            unfilled.join("·")
        ),
        0 => "월별 급여대장 12개".to_string(),
        12 => "월별 급여대장 없음(1~12월 급여 없음)".to_string(),
        n => {
            let list: Vec<String> = ledger.no_pay.iter().map(|m| format!("{m}월")).collect();
            format!("월별 급여대장 {}개(급여 없는 달 {})", 12 - n, list.join("·"))
        }
    };
    line(
        "입력 내역",
        format!(
            "{}년 {monthly}{} · 일용직 {} · 사업소득 {} · 기타소득 {}{}",
            ledger.year,
            if layout.deferred && ledger.has_prior_december() {
                format!(" + {}년 12월", ledger.year - 1)
            } else {
                String::new()
            },
            count(ledger.has_daily, ledger.day_records),
            count(ledger.has_business, ledger.biz_records),
            count(ledger.has_other, ledger.other_records),
            if ledger.payouts.is_empty() {
                String::new()
            } else {
                format!(" · 이자배당소득 {}줄", ledger.payouts.len())
            }
        ),
    );
    if layout.salary {
        line("급여 인원", "지급액계가 양수인 사원코드를 월별로 셉니다. 지급액이 0원인 무급 육아휴직자는 제외하며 공제 내역은 그대로 반영합니다.".into());
        if ledger.exits_given {
            line(
                "중도퇴사 기준",
                format!(
                    "중도퇴사자 목록(연말정산현황의 정산년월{})에 있는 사원만 중도퇴사로 봅니다. 12월 퇴사자도 다른 달과 같습니다. 목록에 없는 사원은 급여대장에서 빠졌거나 마지막 달에 환급이 있어도 퇴사로 보지 않고, 아래 확인 사항에 적습니다.",
                    if ledger.pays_next_month() {
                        ", 익월지급이라 한 달 앞 귀속월로 봄. 급여대장에 정산한 달까지 있으면 그 달"
                    } else {
                        ""
                    }
                ),
            );
            line("인원과 급여", "퇴사월에 사원의 해당 연도 누적 지급액을 집계합니다.".into());
            line("급여 세액", "퇴사월의 일반 소득세·지방소득세를 모두 I·J열에 옮깁니다. E·F열과 더하면 급여대장 월별 세목 합계와 같습니다.".into());
        } else {
            line("중도퇴사 추정", "12월 전 마지막 등재 이후 연말까지 다시 나타나지 않은 사원을 포함합니다. 12월은 일반 세목에 음수 환급이 있는 경우만 포함합니다.".into());
            line("인원과 급여", "퇴사 추정월에 사원의 해당 연도 누적 지급액을 집계합니다. 휴직·재입사나 12월 퇴사는 급여대장만으로 확정하기 어렵습니다.".into());
            line("급여 세액", "퇴사 추정월에 발생한 일반 소득세·지방소득세의 음수분을 I·J열에 배분합니다. E·F열과 더하면 급여대장 월별 세목 합계와 같습니다.".into());
        }
        line("연말정산", "급여대장의 별도 연말정산 세액은 E1:F2에 양수·음수로 나누며 E3:F3에 합산합니다.".into());
        if let Some(s) = &ledger.settlement {
            line(
                "전년도 연말정산",
                format!(
                    "D1은 전년도 연말정산현황(계속근무자 {}명)의 총급여입니다. 차감소득세 {}원, 차감지방소득세 {}원.",
                    s.people,
                    num(s.tax),
                    num(s.local)
                ),
            );
        }
    }
    line(
        "일용직·사업소득",
        format!(
            "{}별로 소득자를 한 번씩 셉니다. 일용직은 과세 지급액, 사업소득은 원천의 지급액을 사용합니다.",
            month_kind
        ),
    );
    let keep_a = other_keeps_a(ledger, &month_columns);
    let other: Vec<String> = (21..=24).map(|c| other_sheet_col(c, &month_columns, keep_a)).collect();
    line(
        "기타소득",
        format!(
            "{OTHER_SHEET} 시트 {}열 인원은 같은 달 중복을 제거합니다. {}열은 필요경비 차감 전 지급금액, {}·{}열은 소득/법인세와 지방소득세입니다.",
            other[0], other[1], other[2], other[3]
        ),
    );
    let (r22, r23, r26, r27) = (layout.row(22), layout.row(23), layout.row(26), layout.row(27));
    if layout.salary {
        line(
        "제출·미제출 비과세",
        "K열은 식대, L열은 자가운전 또는 자가운전보조비입니다. 월 지급액계에 이미 포함된 수당을 항목별로 집계합니다."
            .into(),
    );
        if layout.deferred {
            line("신고서 계산액", "12행 계(1~5월)·19행 계(6~11월)·20행 12월에 지급액(C)에서 미제출비과세(L)를 뺀 값을 D열에 표시합니다. 상반기 신고서와 대조할 때는 4행(전년도 12월)을 직접 더하세요. 12월(귀속)분은 다음 해 상반기에 신고하지만 연간 대조(27행)를 위해 D20에 넣었습니다.".into());
        } else if layout.semiannual {
            line("신고서 계산액", "상·하반기 소계에서 지급액(C)에서 미제출비과세(L)를 뺀 값을 D13·D20에 표시합니다. 월별 행의 D열은 비워 둡니다. 반기 금액을 직접 보완했다면 그 값을 우선합니다.".into());
        } else {
            line("신고서 계산액", "월마다 지급액(C)에서 미제출비과세(L)를 뺀 값을 D열에 표시합니다.".into());
        }
        line(
            "중도퇴사 금액",
            "H열은 해당 사원의 누적 지급액에서 같은 기간 자가운전보조비를 뺀 금액입니다. 식대는 포함합니다.".into(),
        );
        line(
            "연말 대조",
            format!(
                "H{r22}(계속제비)의 기본값은 연말 계속근무자로 분류된 사원의 연간 식대입니다. H{r23}은 같은 사원의 누적 지급액에서 식대와 자가운전을 뺀 연말 급여입니다."
            ),
        );
        line(
            "최종 대조",
            format!(
                "{r26}행(미비)에 연간 미제출비과세를 한 번 가산합니다. {r27}행은 급여대장(C), 신고 계산액 대조(D), 퇴사·연말 급여 대조(H)의 최종 합계입니다."
            ),
        );
    }
    line(
        "연인원",
        format!(
            "반기·연간 인원은 월별 인원의 합입니다. 같은 소득자가 여러 달에 걸쳐 지급받으면 각 {month_kind}에 포함됩니다."
        ),
    );
    for note in &ledger.notes {
        line(CHECK_KEY, note.clone());
    }
    // 전년도 12월 줄(4행)은 익월지급 결과에만 있다.
    let prior_leavers = ledger.v[0][7].unwrap_or(0);
    if layout.deferred && prior_leavers > 0 {
        line(
            CHECK_KEY,
            format!(
                "전년도 12월 급여대장에서 올해 대장에 다시 나오지 않고 환급이 있는 {prior_leavers}명을 4행 중도퇴사(G·I·J열)로 보았습니다. 누적 지급액(H4)은 전년도 자료가 없어 비워 두었습니다."
            ),
        );
    }
    if !ledger.exits.is_empty() {
        let at = |i: usize| col(i + 1);
        let (month, name, count) = (at(0), at(1), at(2));
        let amounts = format!("{}·{}·{}", at(3), at(4), at(5));
        let totals = if layout.deferred {
            format!(
                "같은 달 퇴사자가 둘 이상이면 월계, 퇴사자가 있는 반기마다 계를 붙이고 {count}열에 인원을 적습니다. 반기 계는 급여 표처럼 1~5월·6~11월로 묶고 12월은 계 없이 따로 둡니다."
            )
        } else if layout.semiannual {
            format!(
                "같은 달 퇴사자가 둘 이상이면 월계, 퇴사자가 있는 반기마다 계를 붙이고 {count}열에 인원을 적습니다."
            )
        } else {
            format!("같은 달 퇴사자가 둘 이상이면 월계를 붙이고 {count}열에 인원을 적습니다.")
        };
        let retirement = if ledger.exits.iter().any(|x| x.retirement.is_some()) {
            format!("퇴직소득 자료의 퇴직금·퇴직소득세·퇴직지방소득세를 {amounts}열에 적었습니다.")
        } else {
            format!("퇴직금·퇴직소득세·퇴직지방소득세({amounts}열)는 퇴직소득 자료를 넣으면 채웁니다.")
        };
        line(
            "중도퇴사자",
            format!(
                "중도퇴사자 목록 {}명을 사원코드로 급여대장과 맞춰 {} 시트 {month}~{}열 {EXIT_HEADER_ROW}행(머리글 월·성명·인원수·퇴직소득·퇴직소득세·퇴직지방세) 아래 {}행부터 퇴사월({month}열)과 성명({name}열)으로 적었습니다. 퇴사월은 급여대장의 마지막 등재월(중도퇴사 정산월)이고 줄마다 적습니다. {totals} {retirement}",
                ledger.exits.len(),
                exit_sheet(ledger),
                at(5),
                EXIT_HEADER_ROW + 1
            ),
        );
    }
    interest_guide(ledger, &mut line);
    // 원본에 없는 줄: 급여대장 실물과 대조할 사원(맨 끝에 붙여 원본 줄의 위치는 그대로 둔다)
    for note in ledger.review_notes([r22, r23]) {
        line(REVIEW_KEY, note);
    }
    lines
}

fn exit_sheet(ledger: &Ledger) -> &'static str {
    if ledger.payouts.is_empty() { EXIT_SHEET } else { EXIT_INTEREST_SHEET }
}

// [PAY-D18]
fn interest_guide(ledger: &Ledger, line: &mut impl FnMut(&str, String)) {
    if ledger.payouts.is_empty() {
        return;
    }
    let half = if ledger.semiannual {
        " 반기 계는 원천징수이행상황신고처럼 지급일(1~6월·7~12월)로 묶고, 다음 해 1월 지급분은 계 없이 맨 뒤에 둡니다."
    } else {
        ""
    };
    line(
        INTEREST,
        format!(
            "{EXIT_INTEREST_SHEET} 시트에 이자소득·배당소득·법인원천을 따로 적었습니다. 소득구분 코드 111~127은 이자, 151~167은 배당이고, 소득자가 법인이면 법인원천(원천징수이행상황신고서 A80)입니다. 비거주자는 이름 뒤에 (비거주)를 붙였습니다. 월은 귀속월이고 이 해가 아니면 연도까지 적습니다. 같은 달 같은 사람의 지급은 한 줄로 더합니다.{half}"
        ),
    );
    for p in &ledger.payouts {
        let what = format!("{INTEREST} {}-{:02} 귀속 {}({}원)", p.year, p.month, p.label(), num(p.amounts[0]));
        if p.kind == PayoutKind::Unknown {
            line(
                CHECK_KEY,
                format!(
                    "{what}: 소득구분 ‘{}’이 이자인지 배당인지 알 수 없어 표에 넣지 않았습니다. 직접 확인해 더하세요.",
                    p.income
                ),
            );
        } else if p.uncertain {
            line(
                CHECK_KEY,
                format!("{what}: 법인인지 확실하지 않아 개인으로 넣었습니다. 법인이면 법인원천(A80)으로 옮겨 보세요."),
            );
        }
    }
}

fn guide_sheet(ledger: &Ledger) -> Element {
    let mut rows = Element::new("sheetData");
    for (i, (k, v)) in guide_lines(ledger).iter().enumerate() {
        let i = i + 1;
        rows.push(
            Element::new("row")
                .with_attr("r", i)
                .with_attr("ht", 24)
                .with_attr("customHeight", 1)
                .with_child(text_cell("A", i, k))
                .with_child(text_cell("B", i, v)),
        );
    }
    let cols = Element::new("cols")
        .with_child(
            Element::new("col")
                .with_attr("min", 1)
                .with_attr("max", 1)
                .with_attr("width", 23)
                .with_attr("customWidth", 1),
        )
        .with_child(
            Element::new("col")
                .with_attr("min", 2)
                .with_attr("max", 2)
                .with_attr("width", 125)
                .with_attr("customWidth", 1),
        );
    Element::new("worksheet").with_attr("xmlns", MAIN_NS).with_child(cols).with_child(rows)
}

/// 통합 문서에서 n번째 결과 시트의 관계 id(첫 시트는 양식 그대로)
fn sheet_rel(n: usize) -> String {
    if n == 1 { "rId1".into() } else { format!("rSheet{n}") }
}

/// 문서 속성의 시트 목록(결과 시트들, 작성 안내)
fn app_properties(sheets: &[&str]) -> Vec<u8> {
    let n = sheets.len() + 1;
    let titles: String =
        sheets.iter().chain(["작성 안내"].iter()).map(|s| format!("<vt:lpstr>{s}</vt:lpstr>")).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n\
         <Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\" \
         xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\">\
         <Application>Microsoft Excel</Application><DocSecurity>0</DocSecurity><ScaleCrop>false</ScaleCrop>\
         <HeadingPairs><vt:vector size=\"2\" baseType=\"variant\"><vt:variant><vt:lpstr>워크시트</vt:lpstr></vt:variant>\
         <vt:variant><vt:i4>{n}</vt:i4></vt:variant></vt:vector></HeadingPairs>\
         <TitlesOfParts><vt:vector size=\"{n}\" baseType=\"lpstr\">{titles}</vt:vector></TitlesOfParts>\
         <LinksUpToDate>false</LinksUpToDate><SharedDoc>false</SharedDoc><HyperlinksChanged>false</HyperlinksChanged>\
         <AppVersion>16.0300</AppVersion></Properties>"
    )
    .into_bytes()
}

pub fn workbook_bytes(ledger: &Ledger) -> Result<Vec<u8>, String> {
    build_bytes(ledger, None)
}

/// 마감한 칸만 당초 신고값으로 되돌린 원본과 현재 집계를 같은 양식에 겹쳐 놓는다.
/// 작성 중인 자료도 미리 볼 수 있다. 익월지급의 전년도 자료 확인은 저장 단계에서 강제한다.
pub fn review_bytes(ledger: &Ledger, original: &Ledger) -> Result<Vec<u8>, String> {
    build_bytes(ledger, Some(original))
}

fn build_bytes(ledger: &Ledger, original: Option<&Ledger>) -> Result<Vec<u8>, String> {
    if let Some(old) = original
        && (old.year != ledger.year
            || old.employer != ledger.employer
            || old.pays_next_month() != ledger.pays_next_month()
            || old.daily_follows != ledger.daily_follows
            || old.semiannual != ledger.semiannual)
    {
        return Err("같은 업체·연도와 같은 신고·지급 방식의 자료만 비교할 수 있습니다.".into());
    }
    if ledger.deferred {
        if !ledger.semiannual {
            return Err("익월지급은 반기 신고에서만 집계합니다.".into());
        }
        if ledger.needs_prior_december() && original.is_none() {
            return Err(prior_december_missing(ledger));
        }
    }
    let mut template = zip::ZipArchive::new(std::io::Cursor::new(TEMPLATE)).map_err(|e| e.to_string())?;
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..template.len() {
        let mut f = template.by_index(i).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        let name = f.name().map_err(|e| e.to_string())?.to_string();
        parts.push((name, bytes));
    }
    let part = |name: &str| -> Result<Element, String> {
        let bytes = &parts.iter().find(|(n, _)| n == name).ok_or_else(|| format!("양식에 {name}이 없습니다."))?.1;
        xml::parse(bytes)
    };

    let (base, corrected) = match original.filter(|old| *old != ledger) {
        Some(old) => (old, Some(ledger)),
        None => (ledger, None),
    };
    let display;
    let base = if let Some(new) = corrected {
        // 한쪽에만 있는 소득 묶음도 열을 숨기지 않는다.
        let mut d = Ledger {
            has_daily: base.has_daily || new.has_daily,
            has_business: base.has_business || new.has_business,
            has_other: base.has_other || new.has_other,
            ..base.clone()
        };
        for g in 0..3 {
            if group_visible(new, g) && !group_visible(&d, g) {
                *[&mut d.day_records, &mut d.biz_records, &mut d.other_records][g] = 1;
            }
        }
        display = d;
        &display
    } else {
        base
    };
    let layout = Layout::with(base, base.has_salary() || ledger.has_salary());
    let name = sheet_name(base);
    let mut sheet = part("xl/worksheets/sheet1.xml")?;
    layout.shape(&mut sheet);
    let mut writer = Writer { lists: people::Lists::new(base, corrected, layout), ..Default::default() };
    writer.fill(&mut sheet, base, layout);
    let mut styles = part("xl/styles.xml")?;
    dash_zero_counts(&mut styles)?;
    let mut guide = guide_sheet(ledger);
    let mut changes = filing::Changes::default();
    if let Some(new) = corrected {
        let mut fixed = Writer { lists: people::Lists::new(new, Some(base), layout), ..Default::default() };
        let mut template = part("xl/worksheets/sheet1.xml")?;
        Layout::of(new).shape(&mut template);
        fixed.fill(&mut template, new, Layout::of(new));
        changes.compare(&mut sheet, base, &writer, new, &fixed)?;
    }
    let month_columns = layout.month_columns(base);
    for &(first, rows) in month_columns.iter().rev() {
        insert_month_column(&mut sheet, first, rows);
    }
    let inserted = month_columns.len();
    let review = if changes.is_empty() { None } else { Some(filing::styles_for_review(&mut styles)?) };
    let render = |ws: &mut Element, part: filing::Changes| -> Result<Vec<usize>, String> {
        match &review {
            Some(r) => part.render(ws, r, layout, &month_columns),
            None => Ok(vec![]),
        }
    };
    let shifted = ledger.shifts();
    let notice = if shifted.is_empty() { None } else { Some(shifts::Styles::new(&mut styles)?) };
    let has_other = (0..3).any(|g| group_visible(base, g));
    let exit_cols = EXIT_FIRST_COL..=EXIT_LAST_COL;
    let has_exits = !writer.lists.is_empty() || !changes.part(exit_cols.clone()).is_empty();
    let has_salary = layout.salary || (!has_other && !has_exits);
    let mut sheets: Vec<(String, Element)> = Vec::new();
    let (mut salary_rows, mut other_rows) = (vec![], vec![]);
    if has_salary {
        let mut ws = sheet.clone();
        salary_rows = render(&mut ws, changes.part(1..=SALARY_LAST_COL))?;
        slice_columns(&mut ws, &(1..=SALARY_LAST_COL).collect::<Vec<_>>());
        sheets.push((name.to_string(), ws));
    }
    if has_other {
        let mut ws = sheet.clone();
        other_rows = render(&mut ws, changes.part(OTHER_INCOME_FIRST_COL..=24))?;
        // 총계 아래(계속제비~계)는 급여 표에만 있다.
        let total = filing::dest(&other_rows, layout.row(21));
        if let Some(grid) = ws.child_mut("sheetData") {
            grid.children
                .retain(|n| !matches!(n, Node::Element(e) if e.local() == "row" && row_no(e) as usize > total));
        }
        let keep_a = other_keeps_a(base, &month_columns);
        let keep: Vec<usize> =
            std::iter::once(1).filter(|_| keep_a).chain(OTHER_INCOME_FIRST_COL..=24 + inserted).collect();
        slice_columns(&mut ws, &keep);
        if !keep_a && !base.employer.is_empty() {
            let grid = ws.child_mut("sheetData").expect("sheetData");
            *cell(grid, "A1") = text_cell("A", 1, &base.employer);
        }
        if let Some(n) = &notice {
            n.paint(&mut ws, &shifted, layout, &month_columns, keep_a, &other_rows);
            n.table(&mut ws, &ledger.shift_rows(false), corrected.is_some());
        }
        sheets.push((OTHER_SHEET.to_string(), ws));
    }
    if has_exits {
        let mut ws = sheet.clone();
        render(&mut ws, changes.part(exit_cols))?;
        let first = EXIT_FIRST_COL + inserted;
        slice_columns(&mut ws, &(first..=writer.lists.last_col() + inserted).collect::<Vec<_>>());
        unfreeze(&mut ws);
        if !base.employer.is_empty() {
            let grid = ws.child_mut("sheetData").expect("sheetData");
            *cell(grid, "A1") = text_cell("A", 1, &base.employer);
        }
        if let Some(n) = &notice {
            n.table(&mut ws, &ledger.shift_rows(true), corrected.is_some());
        }
        let interest = !ledger.payouts.is_empty() || !base.payouts.is_empty();
        sheets.push((if interest { EXIT_INTEREST_SHEET } else { EXIT_SHEET }.to_string(), ws));
    }
    if review.is_some() {
        filing::update_guide(&mut guide, &salary_rows, &other_rows);
    }
    let mut wb = part("xl/workbook.xml")?;
    let r_prefix = wb
        .attrs
        .iter()
        .find(|(k, v)| k.starts_with("xmlns:") && v == REL_NS)
        .map(|(k, _)| k.trim_start_matches("xmlns:").to_string())
        .unwrap_or_else(|| "r".into());
    let list = wb.child_mut("sheets").ok_or("양식 통합 문서에 시트 목록이 없습니다.")?;
    list.children.retain(|n| !matches!(n, Node::Element(e) if e.local() == "sheet"));
    // The first sheet keeps the template's ids (sheetId 3, rId1 -> sheet1.xml) so the original-tool parity holds.
    for (i, (sheet_name, _)) in sheets.iter().enumerate() {
        list.push(
            Element::new("sheet")
                .with_attr("name", sheet_name)
                .with_attr("sheetId", i + 3)
                .with_attr(&format!("{r_prefix}:id"), sheet_rel(i + 1)),
        );
    }
    list.push(
        Element::new("sheet")
            .with_attr("name", "작성 안내")
            .with_attr("sheetId", 90)
            .with_attr(&format!("{r_prefix}:id"), "rGuide"),
    );
    if let Some(calc) = wb.child_mut("calcPr") {
        calc.set_attr("calcMode", "auto");
        calc.set_attr("fullCalcOnLoad", "1");
    }
    let mut rels = part("xl/_rels/workbook.xml.rels")?;
    rels.children
        .retain(|n| !matches!(n, Node::Element(e) if e.attr("Target").is_some_and(|t| t.starts_with("worksheets/"))));
    let mut ct = part("[Content_Types].xml")?;
    ct.children.retain(
        |n| !matches!(n, Node::Element(e) if e.attr("PartName").is_some_and(|t| t.starts_with("/xl/worksheets/"))),
    );
    let mut replaced: Vec<(String, Vec<u8>)> = Vec::new();
    for (i, (_, ws)) in sheets.iter_mut().enumerate() {
        let n = i + 1;
        print_setup(ws);
        if let Some(view) = ws.child_mut("sheetViews").and_then(|v| v.child_mut("sheetView"))
            && i > 0
        {
            view.remove_attr("tabSelected");
        }
        let sheet_rels = tray_relationship(ws, n)?;
        rels.push(
            Element::new("Relationship")
                .with_attr("Id", sheet_rel(n))
                .with_attr("Type", format!("{REL_NS}/worksheet"))
                .with_attr("Target", format!("worksheets/sheet{n}.xml")),
        );
        ct.push(
            Element::new("Override")
                .with_attr("PartName", format!("/xl/worksheets/sheet{n}.xml"))
                .with_attr("ContentType", WORKSHEET_TYPE),
        );
        replaced.push((format!("xl/printerSettings/printerSettings{n}.bin"), PRINTER_SETTINGS.to_vec()));
        replaced.push((format!("xl/worksheets/_rels/sheet{n}.xml.rels"), xml::write(&sheet_rels)));
        replaced.push((format!("xl/worksheets/sheet{n}.xml"), xml::write(ws)));
    }
    rels.push(
        Element::new("Relationship")
            .with_attr("Id", "rGuide")
            .with_attr("Type", format!("{REL_NS}/worksheet"))
            .with_attr("Target", "worksheets/guide.xml"),
    );
    ct.push(
        Element::new("Override")
            .with_attr("PartName", "/xl/worksheets/guide.xml")
            .with_attr("ContentType", WORKSHEET_TYPE),
    );
    tray_type(&mut ct);
    let names: Vec<&str> = sheets.iter().map(|(n, _)| n.as_str()).collect();
    replaced.extend([
        ("xl/styles.xml".to_string(), xml::write(&styles)),
        ("docProps/app.xml".to_string(), app_properties(&names)),
        ("xl/workbook.xml".to_string(), xml::write(&wb)),
        ("xl/_rels/workbook.xml.rels".to_string(), xml::write(&rels)),
        ("[Content_Types].xml".to_string(), xml::write(&ct)),
        ("xl/worksheets/guide.xml".to_string(), xml::write(&guide)),
    ]);
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in &parts {
        if name.starts_with("xl/worksheets/")
            || name.starts_with("xl/printerSettings/")
            || replaced.iter().any(|(n, _)| n == name)
        {
            continue;
        }
        out.start_file(name.as_str(), opts).map_err(|e| e.to_string())?;
        out.write_all(bytes).map_err(|e| e.to_string())?;
    }
    for (name, bytes) in &replaced {
        out.start_file(name.as_str(), opts).map_err(|e| e.to_string())?;
        out.write_all(bytes).map_err(|e| e.to_string())?;
    }
    Ok(out.finish().map_err(|e| e.to_string())?.into_inner())
}

/// 인원수 칸도 금액 칸처럼 0을 -로 보이게 한다(양식은 일반 서식이라 0이 그대로 보였다).
/// 칸을 비우면 반기·총계 수식(COUNT로 여섯 달이 다 있는지 확인)이 빈칸이 되고, 빈칸은 아직 안
/// 채운 칸과 구별되지 않으므로 값은 0으로 두고 서식만 바꾼다.
fn dash_zero_counts(styles: &mut Element) -> Result<(), String> {
    let fmts = styles.child_mut("numFmts").ok_or("양식에 숫자 서식이 없습니다.")?;
    fmts.push(Element::new("numFmt").with_attr("numFmtId", ACCOUNTING_FORMAT).with_attr("formatCode", ACCOUNTING_CODE));
    let n = fmts.elements().count();
    fmts.set_attr("count", n);
    for xf in styles.child_mut("cellXfs").ok_or("양식에 셀 서식이 없습니다.")?.elements_mut() {
        if xf.attr("numFmtId") == Some(TEMPLATE_ACCOUNTING_FORMAT) {
            xf.set_attr("numFmtId", ACCOUNTING_FORMAT);
            xf.set_attr("applyNumberFormat", 1);
        }
    }
    let xf = styles
        .child_mut("cellXfs")
        .and_then(|x| x.elements_mut().nth(COUNT_STYLE))
        .ok_or("양식 서식에 인원수 스타일이 없습니다.")?;
    xf.set_attr("numFmtId", ACCOUNTING_FORMAT);
    xf.set_attr("applyNumberFormat", 1);
    Ok(())
}

/// 익월지급인데 전년도 12월 급여대장이 없을 때의 안내
pub fn prior_december_missing(ledger: &Ledger) -> String {
    format!(
        "익월지급은 맨 위에 전년도 12월(귀속) 줄이 필요합니다. 전년도 12월 급여대장({}-{}12.xlsx)을 함께 넣으세요.",
        ledger.employer,
        ledger.year - 1
    )
}

/// 결과를 저장한다. 원천 파일을 덮어쓰지 않고, 임시 파일에 다 쓴 뒤 바꿔 넣는다.
pub fn save(path: &Path, ledger: &Ledger, sources: &[Sheet], overwrite: bool) -> Result<(), String> {
    save_inner(path, ledger, None, sources, overwrite)
}

/// 미리보기와 같은 정정 표를 원천 파일과 분리해 저장한다.
pub fn save_review(
    path: &Path,
    ledger: &Ledger,
    original: &Ledger,
    sources: &[Sheet],
    overwrite: bool,
) -> Result<(), String> {
    if ledger.needs_prior_december() {
        return Err(prior_december_missing(ledger));
    }
    save_inner(path, ledger, Some(original), sources, overwrite)
}

fn save_inner(
    path: &Path,
    ledger: &Ledger,
    original: Option<&Ledger>,
    sources: &[Sheet],
    overwrite: bool,
) -> Result<(), String> {
    let full = std::path::absolute(path).map_err(|e| e.to_string())?;
    let ext_ok = full.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("xlsx"));
    if !ext_ok {
        return Err("결과 파일 확장자는 .xlsx여야 합니다.".into());
    }
    let same = |a: &Path| a.to_string_lossy().to_lowercase() == full.to_string_lossy().to_lowercase();
    if sources.iter().any(|s| same(&s.path)) {
        return Err("원천 파일과 다른 이름으로 저장하세요.".into());
    }
    if !overwrite && full.exists() {
        return Err("같은 이름의 결과 파일이 있습니다.".into());
    }
    let bytes = build_bytes(ledger, original)?;
    let dir = full.parent().ok_or("저장할 폴더를 찾을 수 없습니다.")?;
    // 같은 프로세스에서 동시에 저장해도 임시 파일이 겹치지 않게 번호를 붙인다.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".taxass-{}-{seq}.tmp", std::process::id()));
    let result = std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &full));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| {
        // 엑셀이 연 파일을 덮어쓰면 윈도우가 os error 5(거부) 또는 32·33(공유 위반)을 낸다.
        let locked = e.kind() == std::io::ErrorKind::PermissionDenied || matches!(e.raw_os_error(), Some(32 | 33));
        if locked && full.exists() {
            format!(
                "{}이(가) 엑셀 등 다른 프로그램에 열려 있어 바꿀 수 없습니다. 그 파일을 닫고 다시 저장하세요.",
                full.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            )
        } else {
            format!("결과 엑셀을 저장할 수 없습니다: {e}")
        }
    })
}

fn tray_relationship(ws: &mut Element, n: usize) -> Result<Element, String> {
    let prefix = ws
        .attrs
        .iter()
        .find(|(k, v)| k.starts_with("xmlns:") && v == REL_NS)
        .map(|(k, _)| k.trim_start_matches("xmlns:").to_string());
    let prefix = match prefix {
        Some(p) => p,
        None => {
            ws.set_attr("xmlns:r", REL_NS);
            "r".into()
        }
    };
    ws.child_mut("pageSetup").ok_or("인쇄 설정이 없습니다.")?.set_attr(&format!("{prefix}:id"), "rPrinter");
    let sheet_rels = Element::new("Relationships")
        .with_attr("xmlns", "http://schemas.openxmlformats.org/package/2006/relationships")
        .with_child(
            Element::new("Relationship")
                .with_attr("Id", "rPrinter")
                .with_attr("Type", format!("{REL_NS}/printerSettings"))
                .with_attr("Target", format!("../printerSettings/printerSettings{n}.bin")),
        );
    Ok(sheet_rels)
}

fn tray_type(ct: &mut Element) {
    ct.push(
        Element::new("Default")
            .with_attr("Extension", "bin")
            .with_attr("ContentType", "application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings"),
    );
}

pub fn single_sheet_tray1(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut source = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut rels = None;
    let mut types = false;
    for i in 0..source.len() {
        let mut f = source.by_index(i).map_err(|e| e.to_string())?;
        let name = f.name().map_err(|e| e.to_string())?.to_string();
        out.start_file(&name, opts).map_err(|e| e.to_string())?;
        if name == "xl/worksheets/sheet1.xml" || name == "[Content_Types].xml" {
            let mut data = Vec::new();
            f.read_to_end(&mut data).map_err(|e| e.to_string())?;
            let mut root = xml::parse(&data)?;
            if name == "[Content_Types].xml" {
                tray_type(&mut root);
                types = true;
            } else {
                rels = Some(tray_relationship(&mut root, 1)?);
            }
            out.write_all(&xml::write(&root)).map_err(|e| e.to_string())?;
        } else {
            std::io::copy(&mut f, &mut out).map_err(|e| e.to_string())?;
        }
    }
    if !types {
        return Err("엑셀 양식을 확인하세요.".into());
    }
    out.start_file("xl/worksheets/_rels/sheet1.xml.rels", opts).map_err(|e| e.to_string())?;
    out.write_all(&xml::write(&rels.ok_or("인쇄 시트가 없습니다.")?)).map_err(|e| e.to_string())?;
    out.start_file("xl/printerSettings/printerSettings1.bin", opts).map_err(|e| e.to_string())?;
    out.write_all(PRINTER_SETTINGS).map_err(|e| e.to_string())?;
    Ok(out.finish().map_err(|e| e.to_string())?.into_inner())
}
