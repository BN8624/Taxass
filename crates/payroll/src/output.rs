//! 결과 엑셀을 만든다. 원본 `Output` 클래스처럼 양식(template.xlsx)의 XML에 값과 수식을 채운다.
//!
//! - 반기 신고: 반기별 시트. 월별 내역(7~12, 14~19행), 반기 소계(13·20행), 총계(21행), 연말 조정(22~27행)
//! - 월별 신고: 월별 시트. 반기 소계 없이 1~12월(7~18행), 총계(19행), 연말 조정(20~25행)
//! - 표는 귀속월 기준이다. 원천징수이행상황신고(반기면 지급 1~6월분·7~12월분)만 지급 기준이라, 반기 신고 표의
//!   계는 묶음(급여·일용직·사업·기타소득)마다 신고에 맞춰 끊는다(`Rows`). 4행은 전년도 귀속분(계·총계 제외).
//! - 표 아래 두 행을 비우고 중도퇴사자 목록(퇴사월·성명, 퇴직금·세액, 월계·반기 계)
//! - 작성 안내 시트: 집계 기준과 확인 사항

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::LazyLock;

use std::ops::RangeInclusive;

use regex::Regex;

use crate::ledger::{Exit, Halves, Ledger};
use crate::source::{Sheet, col_index, col_name, num};
use crate::xml::{self, Element, Node};

mod filing;
pub use filing::{Preview, preview};

/// 작성 안내에서 실물과 대조할 사원 줄의 제목
pub const REVIEW_KEY: &str = "확인할 사원";
/// 작성 안내에서 자료를 확인할 점(앱 요약 화면에도 같은 줄을 보인다)
pub const CHECK_KEY: &str = "확인 사항";

const TEMPLATE: &[u8] = include_bytes!("../assets/template.xlsx");
/// 사무실 프린터(KONICA MINOLTA 367SeriesPCL)에서 급지 트레이1을 고른 엑셀 인쇄 설정(DEVMODE, 급지 값 257).
/// 사용자가 엑셀에서 트레이1로 맞춰 저장한 결과 파일(2026-12-18)에서 꺼냈다. 다른 프린터에서는 엑셀이 무시하거나
/// 그 프린터 기본값을 쓴다. 안의 문자열은 프린터·트레이·글꼴 이름과 윈도우 계정명 "USER"뿐이다.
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
/// 결과의 숫자 서식. 음수는 괄호로 감싼다("-"가 잘 안 보인다, 2026-12-18 사용자). 양수·0은 괄호 폭만큼
/// 오른쪽을 비워 음수와 끝자리를 맞춘다.
const ACCOUNTING_CODE: &str = r#"_-* #,##0_)_-;_-* (#,##0)_-;_-* "-"_)_-;_-@_-"#;

/// 급여 열의 마지막(L열). 그 다음부터 일용직·사업소득·기타소득 열이다.
const SALARY_LAST_COL: usize = 12;
/// 반기 신고에서 전년도 귀속분(익월지급 급여의 전년도 12월, 사업·기타소득의 전년도 이전 귀속분)을 적는 행(머리글 위)
const PRIOR_DECEMBER_ROW: usize = 4;

/// 표 마지막 행(계)과 중도퇴사자 목록 머리글 사이: 두 행을 비운다.
const EXITS_GAP: usize = 3;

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

    /// 귀속월의 행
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
    /// 반기 신고에서 급여·일용직·사업소득·기타소득 묶음의 행. 일용직은 늘 귀속 = 지급이다. 사업·기타소득은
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
        let rows = if deferred { Rows { halves: Halves::NEXT_MONTH, prior: true } } else { Rows::TEMPLATE };
        let income = |i: usize| match &ledger.paid_later[i] {
            Some(p) => Rows { halves: p.halves, prior: ledger.v[0][GROUP_FIRST_COLS[i + 1]].is_some() },
            None => Rows::TEMPLATE,
        };
        Layout { semiannual: s, salary, deferred, groups: [rows, Rows::TEMPLATE, income(0), income(1)] }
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
    /// 명단의 순서가 바뀌어도 월·사원코드(또는 월계/반기 계)로 대조한다.
    exit_keys: std::collections::BTreeMap<usize, filing::ExitKey>,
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
        let last_row = self.exit_rows(&mut grid, ledger, layout);
        if !layout.salary {
            let hide = r(22)..=r(27);
            for row in grid.elements_mut().filter(|e| e.local() == "row" && hide.contains(&(row_no(e) as usize))) {
                row.set_attr("hidden", "1");
            }
        }
        worksheet.children[grid_pos] = Node::Element(grid);
        if let Some(d) = worksheet.child_mut("dimension") {
            d.set_attr("ref", format!("A1:X{}", last_row.max(r27)));
        }

        let numbers = &self.numbers;
        let columns = worksheet.child_mut("cols").expect("cols");
        let original: Vec<Element> = columns.elements().cloned().collect();
        columns.remove_nodes();
        for c in 1..=24usize {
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
            if (c >= GROUP_FIRST_COLS[0] && !group_visible(ledger, (c - GROUP_FIRST_COLS[0]) / 4))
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

    /// 표 아래 중도퇴사자 목록. 머리글(`exit_heading`) 다음 줄부터 퇴사월(B, 그 달 첫 줄에만)·성명(C)과
    /// 퇴직금(E)·퇴직소득세(F)·퇴직지방소득세(G)를 적는다. 같은 달에 두 명 이상이면 월계,
    /// 반기 신고면 급여 표의 두 반기 계(익월지급이면 1~5월·6~11월, 12월은 계 없이)마다 퇴사자가 있으면
    /// 계를 붙인다(C열에 이름표, D열에 인원).
    /// 마지막으로 쓴 행 번호를 돌려준다(목록이 없으면 0).
    fn exit_rows(&mut self, grid: &mut Element, ledger: &Ledger, layout: Layout) -> usize {
        if ledger.exits.is_empty() {
            return 0;
        }
        const AMOUNT_COLS: [&str; 3] = ["E", "F", "G"];
        // 금액 칸은 값이 없어도 표와 같은 회계 서식(양식의 4번 스타일: 쉼표, 0은 -)을 둔다.
        let amounts = |w: &mut Writer, grid: &mut Element, row: usize, values: [Option<(i64, Option<String>)>; 3]| {
            for (a, v) in AMOUNT_COLS.iter().zip(values) {
                let address = format!("{a}{row}");
                match v {
                    Some((val, formula)) => w.put(grid, &address, Some(val), formula.as_deref()),
                    None => {
                        cell(grid, &address);
                    }
                }
                cell(grid, &address).set_attr("s", AMOUNT_STYLE);
            }
        };
        let text = |grid: &mut Element, col: &str, row: usize, value: &str| {
            *cell(grid, &format!("{col}{row}")) = text_cell(col, row, value);
        };
        let person = |w: &mut Writer, grid: &mut Element, row: usize, month: Option<u32>, first: bool, x: &Exit| {
            w.exit_keys.insert(row, filing::ExitKey::person(x));
            if first {
                match month {
                    Some(m) => w.put(grid, &format!("B{row}"), Some(i64::from(m)), None),
                    None => text(grid, "B", row, "?"),
                }
            }
            text(grid, "C", row, &x.name);
            amounts(w, grid, row, x.retirement.map_or([None, None, None], |v| v.map(|n| Some((n, None)))));
        };
        let subtotal = |w: &mut Writer, grid: &mut Element, row: usize, label: &str, people: &[usize]| {
            text(grid, "C", row, label);
            w.put(grid, &format!("D{row}"), Some(people.len() as i64), None);
            // 인원도 금액처럼 회계 서식(0은 -)으로 둔다. 정정값(빨간 윗줄)도 이 서식을 따른다.
            cell(grid, &format!("D{row}")).set_attr("s", AMOUNT_STYLE);
            let sums = AMOUNT_COLS.map(|a| {
                let refs: Vec<String> = people.iter().map(|r| format!("{a}{r}")).collect();
                refs.iter().any(|x| w.get(x).is_some()).then(|| {
                    let val = refs.iter().map(|x| w.get(x).unwrap_or(0)).sum();
                    (val, Some(format!("SUM({})", refs.join(","))))
                })
            });
            amounts(w, grid, row, sums);
        };

        let header = layout.row(27) + EXITS_GAP;
        exit_heading(grid, header);
        let mut row = header + 1;
        // (첫 달, 끝 달, 계를 붙이는지)
        let spans: Vec<(u32, u32, bool)> = if layout.semiannual {
            let salary = layout.groups[0];
            let mut spans: Vec<_> = salary.sums().map(|(_, ms)| (*ms.start() as u32, *ms.end() as u32, true)).into();
            if salary.tail().is_some() {
                spans.push((12, 12, false));
            }
            spans
        } else {
            vec![(1, 12, false)]
        };
        for (first, last, half_total) in spans {
            let mut half_people = Vec::new();
            for m in first..=last {
                let mut month_people = Vec::new();
                for (i, x) in ledger.exits.iter().filter(|x| x.month == Some(m)).enumerate() {
                    person(self, grid, row, Some(m), i == 0, x);
                    month_people.push(row);
                    row += 1;
                }
                if month_people.len() >= 2 {
                    self.exit_keys.insert(row, filing::ExitKey::Month(m));
                    subtotal(self, grid, row, "월계", &month_people);
                    row += 1;
                }
                half_people.extend(month_people);
            }
            if half_total && !half_people.is_empty() {
                self.exit_keys.insert(row, filing::ExitKey::Half(first));
                subtotal(self, grid, row, "계", &half_people);
                row += 1;
            }
        }
        for (i, x) in ledger.exits.iter().filter(|x| x.month.is_none()).enumerate() {
            person(self, grid, row, None, i == 0, x);
            row += 1;
        }
        row - 1
    }
}

/// 업체명에 맞춰 넓히는 A열의 최대 너비. A열은 두 쪽 인쇄 때 쪽마다 되풀이된다.
const EMPLOYER_MAX_WIDTH: f64 = 24.0;

/// 맑은 고딕 11pt에서 글자가 차지하는 열 너비(한글 등 전각 2, 나머지 1)와 여백.
fn text_width(text: &str) -> f64 {
    let chars: usize = text.chars().map(|ch| if ch as u32 >= 0x1100 { 2 } else { 1 }).sum();
    chars as f64 + 0.75
}

/// 급여 열(A~L) 다음, 일용직·사업소득·기타소득 열(M~X)이 시작하는 열 번호
const OTHER_INCOME_FIRST_COL: usize = 13;
/// 결과 인쇄 배율(%). 급여 표가 A4 가로 한 쪽에 들어가는 배율로 모든 결과에 같게 쓴다.
const PRINT_SCALE: i64 = 69;

/// 열 너비(글자 수)를 포인트로. 맑은 고딕 11pt의 숫자 폭은 8픽셀 안팎이지만 PC·글꼴에 따라
/// 넓어질 수 있어, 9픽셀로 넉넉히 잡는다(픽셀 = 너비×9+5, 1픽셀 = 0.75pt).
fn col_points(width: f64) -> f64 {
    (width * 9.0 + 5.0).trunc() * 0.75
}

/// 월별 줄(7행)부터 총계 줄까지의 행 높이(pt). 출력물의 숫자 위에 정정값을 손으로 적을 수 있게
/// 기본 높이(16.5)에 글자 한 줄만큼 여유를 둔다(2026-12-18 사용자). 그 아래 줄은 기본 높이.
const ROOMY_ROW_HEIGHT: f64 = 33.0;

/// 인쇄 설정. A4 가로로,
/// - 급여 표(A~L)가 1쪽, 일용직·사업소득·기타소득 열(M~X)이 있으면 2쪽(왼쪽에 월 A열 반복),
///   중도퇴사자 목록(머리글 B열 "월"·C열 "성명")이 있으면 그 아래를 따로 떼어 마지막 쪽에 둔다(쪽 순서는 옆으로 먼저).
/// - 쪽을 나누지 않으면 한 페이지에 맞춘다. 엑셀은 '한 페이지에 맞춤'에서 직접 넣은
///   페이지 나누기를 무시하므로, 나눌 때는 열 너비·행 높이로 계산한 고정 배율을 쓴다.
///
/// 옆으로 나눴으면 통합 문서에 넣을 인쇄 제목(A열 반복) 정의를 돌려준다.
/// `repeat_first`면 두 번째 쪽에도 A열(월)을 되풀이한다(두 번째 쪽 첫 묶음 앞에 월 열을 넣었으면 되풀이하지 않는다).
fn print_setup(
    ws: &mut Element,
    shared: &[String],
    sheet_index: usize,
    sheet_name: &str,
    repeat_first: bool,
) -> Vec<Element> {
    let text_at = |row: &Element, a: &str| {
        row.elements()
            .find(|c| {
                c.local() == "c" && c.attr("r").is_some_and(|r| r.trim_end_matches(|ch: char| ch.is_ascii_digit()) == a)
            })
            .map(|c| {
                let t = c.text().trim().to_string();
                if c.attr("t") == Some("s") {
                    t.parse::<usize>().ok().and_then(|i| shared.get(i)).cloned().unwrap_or_default()
                } else {
                    t
                }
            })
            .unwrap_or_default()
    };
    let (total_row, exit_header) = ws.child("sheetData").map_or((0, None), |d| {
        let rows: Vec<&Element> = d.children_named("row").collect();
        let find = |a: &str, t: &str| rows.iter().find(|r| text_at(r, a) == t).map(|r| row_no(r) as usize);
        let exits =
            rows.iter().find(|r| text_at(r, "B") == "월" && text_at(r, "C") == "성명").map(|r| row_no(r) as usize);
        (find("A", "총계").unwrap_or(0), exits)
    });
    if let Some(d) = ws.child_mut("sheetData") {
        let mut half = false;
        for row in d.elements_mut().filter(|r| r.local() == "row") {
            let n = row_no(row) as usize;
            // 6행(인원수·금액 머리글)도 높여야 1월 위 간격이 다른 달 사이와 같다(2026-12-18 사용자).
            // 정정 초안의 빨간 윗줄(이미 customHeight)과 그 아래 줄은 높은 줄 하나를 반씩 나눠 표 모양을 지킨다.
            if !(6..=total_row).contains(&n) {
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
    let widths: Vec<(usize, f64)> = ws
        .child("cols")
        .map(|cols| {
            cols.elements()
                .filter(|c| c.attr("hidden") != Some("1"))
                .filter_map(|c| {
                    let min: usize = c.attr("min")?.parse().ok()?;
                    let w: f64 = c.attr("width")?.parse().ok()?;
                    Some((min, w))
                })
                .collect()
        })
        .unwrap_or_default();
    let two_pages = widths.iter().any(|&(c, _)| c >= OTHER_INCOME_FIRST_COL);

    let setup = ws.child_mut("pageSetup").expect("양식에 인쇄 설정이 없습니다");
    setup.set_attr("paperSize", 9);
    setup.set_attr("orientation", "landscape");
    // 페이지마다 들어갈 너비: 1쪽은 A~L, 2쪽은 반복하는 A열 + M~X
    let first_col =
        if repeat_first { widths.iter().find(|&&(c, _)| c == 1).map_or(0.0, |&(_, w)| col_points(w)) } else { 0.0 };
    let page1: f64 = widths.iter().filter(|&&(c, _)| c < OTHER_INCOME_FIRST_COL).map(|&(_, w)| col_points(w)).sum();
    let page2: f64 = if two_pages {
        first_col
            + widths.iter().filter(|&&(c, _)| c >= OTHER_INCOME_FIRST_COL).map(|&(_, w)| col_points(w)).sum::<f64>()
    } else {
        0.0
    };
    let default_height: f64 =
        ws.child("sheetFormatPr").and_then(|f| f.attr("defaultRowHeight")).and_then(|h| h.parse().ok()).unwrap_or(16.5);
    let (top, bottom) = ws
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
            let split = exit_header.map_or(last + 1, |h| h + 1 - EXITS_GAP);
            // 엑셀은 줄마다 높이를 인쇄 화소에 맞춰 올려 잡는다. 정정 초안(빨간 윗줄로 줄이 많음)에서 69%로 계산한
            // 1쪽이 넘친 것을 보고(2026-12-18) 줄마다 0.6pt를 더 잡는다.
            let pages = |r: std::ops::Range<usize>| r.map(|n| ht(n) + 0.6).sum::<f64>();
            (pages(1..split), pages(split..last + 1))
        })
        .unwrap_or((0.0, 0.0));
    // 배율은 어떤 결과든 69%로 같게 둔다(2026-12-18 사용자: "어떤 경우에도 배율은 일정한게 좋은데").
    // 넘치는 만큼은 여백을 줄여 담는다(좌우 0.7인치·위아래 0.6인치에서 최소 0.25인치까지). 글꼴·줄 높이 반올림
    // 차이로 1%를 더 잡아 계산한다. 여백을 다 줄여도 안 들어가면 그때만 배율을 낮춘다.
    let need = PRINT_SCALE as f64 / 100.0 + 0.01;
    let inches = |room: f64, used: f64, most: f64| {
        (((room - used * need) / 2.0 / 72.0).clamp(0.25, most) * 100.0).floor() / 100.0
    };
    let side = inches(841.9, page1.max(page2), 0.7);
    let vertical = inches(595.3, top.max(bottom), 0.6);
    if let Some(m) = ws.child_mut("pageMargins") {
        m.set_attr("left", side);
        m.set_attr("right", side);
        m.set_attr("top", vertical);
        m.set_attr("bottom", vertical);
        for edge in ["header", "footer"] {
            m.set_attr(edge, 0.2);
        }
    }
    let fit =
        ((841.9 - side * 144.0) / page1.max(page2).max(1.0)).min((595.3 - vertical * 144.0) / top.max(bottom).max(1.0));
    let scale = PRINT_SCALE.min((fit * 100.0).floor() as i64 - 1).clamp(10, 100);

    let setup = ws.child_mut("pageSetup").expect("pageSetup");
    setup.remove_attr("fitToWidth");
    setup.remove_attr("fitToHeight");
    setup.set_attr("scale", scale);
    setup.set_attr("pageOrder", "overThenDown");
    // 배율을 넉넉히 잡아 남는 폭은 가운데 맞춤으로 양쪽에 나눈다. 묶음이 숨어 두 번째 쪽이 훨씬 좁으면
    // 가운데에 떠 보이므로(2026-12-18 사용자) 두 쪽 모두 왼쪽에 붙인다. 한 쪽으로 합치면 배율이 너무 작아진다.
    if two_pages && page2 >= page1 * 0.8 {
        if ws.child("printOptions").is_none() {
            let p = ws.position("pageMargins").expect("양식에 여백 설정이 없습니다");
            ws.children.insert(p, Node::Element(Element::new("printOptions")));
        }
        ws.child_mut("printOptions").expect("printOptions").set_attr("horizontalCentered", 1);
    } else if let Some(p) = ws.child_mut("printOptions") {
        p.remove_attr("horizontalCentered");
    }
    let mut after = ws.position("headerFooter").or_else(|| ws.position("pageSetup")).expect("pageSetup");
    if let Some(header) = exit_header {
        let breaks = Element::new("rowBreaks").with_attr("count", 1).with_attr("manualBreakCount", 1).with_child(
            Element::new("brk").with_attr("id", header - EXITS_GAP).with_attr("max", 16383).with_attr("man", 1),
        );
        after += 1;
        ws.children.insert(after, Node::Element(breaks));
    }
    if !two_pages {
        return vec![];
    }
    let breaks = Element::new("colBreaks").with_attr("count", 1).with_attr("manualBreakCount", 1).with_child(
        Element::new("brk").with_attr("id", OTHER_INCOME_FIRST_COL - 1).with_attr("max", 1048575).with_attr("man", 1),
    );
    ws.children.insert(after + 1, Node::Element(breaks));
    let mut names = Vec::new();
    // 퇴직소득 쪽은 급여 열(A~G)만 쓰는데, 인쇄 범위를 하나로 두면 그 아래 2쪽 열 범위가 빈 쪽으로 한 장 더
    // 나온다(2026-12-18 엑셀로 확인). 표와 퇴직소득을 따로 인쇄 범위로 둔다.
    if let (Some(header), Some(d)) = (exit_header, ws.child("sheetData")) {
        let split = header + 1 - EXITS_GAP;
        let rows: Vec<&Element> = d.children_named("row").collect();
        let last_of = |from: usize, to: usize| {
            rows.iter()
                .filter(|r| (from..=to).contains(&(row_no(r) as usize)))
                .flat_map(|r| r.children_named("c"))
                .filter_map(|c| c.attr("r").map(col_index))
                .max()
                .unwrap_or(1)
        };
        let last = rows.iter().map(|r| row_no(r) as usize).max().unwrap_or(split);
        // 퇴직소득 쪽도 1쪽(급여)과 같은 열 폭으로 잡아 가운데 맞춤이어도 1쪽과 같은 자리에 인쇄되게 한다.
        let first_page = (OTHER_INCOME_FIRST_COL as u32 - 1).max(last_of(split, last));
        let (table, exits) = (col_name(last_of(1, split - 1)), col_name(first_page));
        names.push(
            Element::new("definedName")
                .with_attr("name", "_xlnm.Print_Area")
                .with_attr("localSheetId", sheet_index)
                .with_text(&format!(
                    "'{sheet_name}'!$A$1:${table}${},'{sheet_name}'!$A${split}:${exits}${last}",
                    split - 1
                )),
        );
    }
    if repeat_first {
        names.push(
            Element::new("definedName")
                .with_attr("name", "_xlnm.Print_Titles")
                .with_attr("localSheetId", sheet_index)
                .with_text(&format!("'{sheet_name}'!$A:$A")),
        );
    }
    names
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

/// 셀에 글자를 넣는다(서식은 그대로).
fn set_text(grid: &mut Element, address: &str, text: &str) {
    let c = cell(grid, address);
    c.remove_nodes();
    c.set_attr("t", "inlineStr");
    c.push(Element::new("is").with_child(Element::new("t").with_text(text)));
}

/// 퇴직소득 목록의 열 머리글(`header` 행)과 그 한 줄 위 B열 제목 "퇴직소득"(2026-12-18 사용자 요청).
const EXIT_LABELS: [(&str, &str); 6] =
    [("B", "월"), ("C", "성명"), ("D", "인원수"), ("E", "퇴직소득"), ("F", "퇴직소득세"), ("G", "퇴직지방세")];

fn exit_heading(grid: &mut Element, header: usize) {
    *cell(grid, &format!("B{}", header - 1)) = text_cell("B", header - 1, "퇴직소득");
    for (c, label) in EXIT_LABELS {
        *cell(grid, &format!("{c}{header}")) = text_cell(c, header, label).with_attr("s", 1);
    }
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

/// 작성 안내 시트의 줄들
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
        let cols = format!("{}~{}", final_col(first, &month_columns), final_col(first + 3, &month_columns));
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
                "귀속년월과 지급월이 다른 건이 {}건 있어 {name}({cols}열)도 귀속월로 놓고, 반기 계는 원천징수이행상황신고(지급 1~6월분·7~12월분)에 맞춰 끊었습니다: {}. {}인원은 귀속월별로 셉니다. 상반기 신고는 {prior}{end1}행, 하반기 신고는 {end2}행입니다.{tail}",
                p.differing,
                rows_text(rows),
                if rows.prior { "4행은 계·총계에 넣지 않으며 " } else { "" },
            ),
        );
        for x in &p.crossing {
            line(
                CHECK_KEY,
                format!(
                    "{name} {}-{:02} 귀속·{} 지급({}원)은 지급 반기와 놓인 행(귀속월)의 반기가 다릅니다. 반기 신고서와 대조할 때 옮겨서 보세요.",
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
                let label = col(first + month_columns.iter().filter(|&&(x, _)| x < first).count());
                format!("{label}열은 {}({kind})", groups.join("·"))
            })
            .collect();
        line("월 열", format!("행의 월이 왼쪽과 다른 묶음 앞에 월 열을 넣었습니다. {}의 월입니다.", parts.join(", ")));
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
            "{}년 {monthly}{} · 일용직 {} · 사업소득 {} · 기타소득 {}",
            ledger.year,
            if layout.deferred && ledger.has_prior_december() {
                format!(" + {}년 12월", ledger.year - 1)
            } else {
                String::new()
            },
            count(ledger.has_daily, ledger.day_records),
            count(ledger.has_business, ledger.biz_records),
            count(ledger.has_other, ledger.other_records)
        ),
    );
    if layout.salary {
        line("급여 인원", "지급액계가 양수인 사원코드를 월별로 셉니다. 지급액이 0원인 무급 육아휴직자는 제외하며 공제 내역은 그대로 반영합니다.".into());
        if ledger.exits_given {
            line(
                "중도퇴사 기준",
                format!(
                    "중도퇴사자 목록(연말정산현황의 정산년월{})에 있는 사원만 중도퇴사로 봅니다. 12월 퇴사자도 다른 달과 같습니다. 목록에 없는 사원은 급여대장에서 빠졌거나 마지막 달에 환급이 있어도 퇴사로 보지 않고, 아래 확인 사항에 적습니다.",
                    if ledger.deferred { ", 익월지급이라 한 달 앞 귀속월로 봄" } else { "" }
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
    }
    line(
        "일용직·사업소득",
        format!(
            "{}별로 소득자를 한 번씩 셉니다. 일용직은 과세 지급액, 사업소득은 원천의 지급액을 사용합니다.",
            month_kind
        ),
    );
    let other: Vec<String> = (21..=24).map(|c| final_col(c, &month_columns)).collect();
    line(
        "기타소득",
        format!(
            "{}열 인원은 같은 달 중복을 제거합니다. {}열은 필요경비 차감 전 지급금액, {}·{}열은 소득/법인세와 지방소득세입니다.",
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
        let totals = if layout.deferred {
            "같은 달 퇴사자가 둘 이상이면 월계, 퇴사자가 있는 반기마다 계를 붙이고 D열에 인원을 적습니다. 반기 계는 급여 표처럼 1~5월·6~11월로 묶고 12월은 계 없이 따로 둡니다."
        } else if layout.semiannual {
            "같은 달 퇴사자가 둘 이상이면 월계, 퇴사자가 있는 반기마다 계를 붙이고 D열에 인원을 적습니다."
        } else {
            "같은 달 퇴사자가 둘 이상이면 월계를 붙이고 D열에 인원을 적습니다."
        };
        let retirement = if ledger.exits.iter().any(|x| x.retirement.is_some()) {
            "퇴직소득 자료의 퇴직금·퇴직소득세·퇴직지방소득세를 E·F·G열에 적었습니다."
        } else {
            "퇴직금·퇴직소득세·퇴직지방소득세(E·F·G열)는 퇴직소득 자료를 넣으면 채웁니다."
        };
        let header = r27 + EXITS_GAP;
        line(
            "중도퇴사자",
            format!(
                "중도퇴사자 목록 {}명을 사원코드로 급여대장과 맞춰 {sheet} 시트 {header}행(머리글 월·성명·인원수·퇴직소득·퇴직소득세·퇴직지방세) 아래 {}행부터 퇴사월(B열)과 성명(C열)으로 적었습니다. 퇴사월은 급여대장의 마지막 등재월(중도퇴사 정산월)이고 그 달 첫 줄에만 적습니다. {totals} {retirement}",
                ledger.exits.len(),
                header + 1
            ),
        );
    }
    // 원본에 없는 줄: 급여대장 실물과 대조할 사원(맨 끝에 붙여 원본 줄의 위치는 그대로 둔다)
    for note in ledger.review_notes([r22, r23]) {
        line(REVIEW_KEY, note);
    }
    lines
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

/// 문서 속성의 시트 목록(결과 시트, 작성 안내)
fn app_properties(sheet: &str) -> Vec<u8> {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n\
         <Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\" \
         xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\">\
         <Application>Microsoft Excel</Application><DocSecurity>0</DocSecurity><ScaleCrop>false</ScaleCrop>\
         <HeadingPairs><vt:vector size=\"2\" baseType=\"variant\"><vt:variant><vt:lpstr>워크시트</vt:lpstr></vt:variant>\
         <vt:variant><vt:i4>2</vt:i4></vt:variant></vt:vector></HeadingPairs>\
         <TitlesOfParts><vt:vector size=\"2\" baseType=\"lpstr\"><vt:lpstr>{sheet}</vt:lpstr><vt:lpstr>작성 안내</vt:lpstr></vt:vector></TitlesOfParts>\
         <LinksUpToDate>false</LinksUpToDate><SharedDoc>false</SharedDoc><HyperlinksChanged>false</HyperlinksChanged>\
         <AppVersion>16.0300</AppVersion></Properties>"
    )
    .into_bytes()
}

/// 결과 통합 문서(xlsx)를 만든다.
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
            || old.deferred != ledger.deferred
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

    // 결과 시트는 신고 주기에 맞는 한 장(반기별 또는 월별)이다. 양식의 두 번째 시트(sheet2)는 쓰지 않는다.
    // 정정 초안은 당초 신고값을 바탕(검은 숫자·수식)으로 쓰고, 바뀐 칸 위 빨간 윗줄에 정정값을 적는다
    // (2026-12-18 사용자: 수기 정정처럼 원래 신고서 위에 빨간 글씨).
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
    let mut writer = Writer::default();
    writer.fill(&mut sheet, base, layout);
    let mut styles = part("xl/styles.xml")?;
    dash_zero_counts(&mut styles)?;
    let mut guide = guide_sheet(ledger);
    let mut changes = filing::Changes::default();
    if let Some(new) = corrected {
        let mut fixed = Writer::default();
        let mut template = part("xl/worksheets/sheet1.xml")?;
        Layout::of(new).shape(&mut template);
        fixed.fill(&mut template, new, Layout::of(new));
        changes.compare(&mut sheet, base, &writer, new, &fixed)?;
    }
    let month_columns = layout.month_columns(base);
    for &(first, rows) in month_columns.iter().rev() {
        insert_month_column(&mut sheet, first, rows);
    }
    changes.render(&mut sheet, &mut styles, &mut guide, layout, &month_columns)?;
    // 두 번째 쪽 첫 묶음 앞에 월 열을 넣었으면 A열(월)을 되풀이하지 않는다.
    let first_group = (0..3).find(|&g| group_visible(base, g)).map(|g| GROUP_FIRST_COLS[g]);
    let repeat_first = !month_columns.iter().any(|&(f, _)| Some(f) == first_group);
    let mut wb = part("xl/workbook.xml")?;
    let sheets = wb.child_mut("sheets").ok_or("양식 통합 문서에 시트 목록이 없습니다.")?;
    let mut first = true;
    sheets.children.retain(|n| match n {
        Node::Element(e) if e.local() == "sheet" => std::mem::replace(&mut first, false),
        _ => true,
    });
    sheets.child_mut("sheet").expect("시트").set_attr("name", name);
    let shared: Vec<String> =
        part("xl/sharedStrings.xml")?.children_named("si").map(|si| si.text().trim().to_string()).collect();
    let names = print_setup(&mut sheet, &shared, 0, name, repeat_first);
    if !names.is_empty() {
        let p = wb.position("sheets").ok_or("양식 통합 문서에 시트 목록이 없습니다.")? + 1;
        let mut defined = Element::new("definedNames");
        for n in names {
            defined.push(n);
        }
        wb.children.insert(p, Node::Element(defined));
    }

    let r_prefix = wb
        .attrs
        .iter()
        .find(|(k, v)| k.starts_with("xmlns:") && v == REL_NS)
        .map(|(k, _)| k.trim_start_matches("xmlns:").to_string())
        .unwrap_or_else(|| "r".into());
    wb.child_mut("sheets").ok_or("양식 통합 문서에 시트 목록이 없습니다.")?.push(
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
    rels.children.retain(|n| !matches!(n, Node::Element(e) if e.attr("Target") == Some("worksheets/sheet2.xml")));
    rels.push(
        Element::new("Relationship")
            .with_attr("Id", "rGuide")
            .with_attr("Type", format!("{REL_NS}/worksheet"))
            .with_attr("Target", "worksheets/guide.xml"),
    );
    let mut ct = part("[Content_Types].xml")?;
    ct.children.retain(|n| !matches!(n, Node::Element(e) if e.attr("PartName") == Some("/xl/worksheets/sheet2.xml")));
    ct.push(
        Element::new("Override")
            .with_attr("PartName", "/xl/worksheets/guide.xml")
            .with_attr("ContentType", WORKSHEET_TYPE),
    );

    ct.push(
        Element::new("Default")
            .with_attr("Extension", "bin")
            .with_attr("ContentType", "application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings"),
    );
    let sheet_prefix = sheet
        .attrs
        .iter()
        .find(|(k, v)| k.starts_with("xmlns:") && v == REL_NS)
        .map(|(k, _)| k.trim_start_matches("xmlns:").to_string());
    let sheet_prefix = match sheet_prefix {
        Some(p) => p,
        None => {
            sheet.set_attr("xmlns:r", REL_NS);
            "r".into()
        }
    };
    sheet.child_mut("pageSetup").expect("pageSetup").set_attr(&format!("{sheet_prefix}:id"), "rPrinter");
    let sheet_rels = Element::new("Relationships")
        .with_attr("xmlns", "http://schemas.openxmlformats.org/package/2006/relationships")
        .with_child(
            Element::new("Relationship")
                .with_attr("Id", "rPrinter")
                .with_attr("Type", format!("{REL_NS}/printerSettings"))
                .with_attr("Target", "../printerSettings/printerSettings1.bin"),
        );

    let replaced: Vec<(&str, Vec<u8>)> = vec![
        ("xl/printerSettings/printerSettings1.bin", PRINTER_SETTINGS.to_vec()),
        ("xl/worksheets/_rels/sheet1.xml.rels", xml::write(&sheet_rels)),
        ("xl/worksheets/sheet1.xml", xml::write(&sheet)),
        ("xl/styles.xml", xml::write(&styles)),
        ("docProps/app.xml", app_properties(name)),
        ("xl/workbook.xml", xml::write(&wb)),
        ("xl/_rels/workbook.xml.rels", xml::write(&rels)),
        ("[Content_Types].xml", xml::write(&ct)),
        ("xl/worksheets/guide.xml", xml::write(&guide)),
    ];
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in &parts {
        if name == "xl/worksheets/sheet2.xml" || replaced.iter().any(|(n, _)| n == name) {
            continue;
        }
        out.start_file(name.as_str(), opts).map_err(|e| e.to_string())?;
        out.write_all(bytes).map_err(|e| e.to_string())?;
    }
    for (name, bytes) in &replaced {
        out.start_file(*name, opts).map_err(|e| e.to_string())?;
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
