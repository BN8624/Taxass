//! 결과 엑셀을 만든다. 원본 `Output` 클래스처럼 양식(template.xlsx)의 XML에 값과 수식을 채운다.
//!
//! - 반기별 시트: 월별 내역(7~12, 14~19행), 반기 소계(13·20행), 총계(21행), 연말 조정(22~27행)
//! - 월별 시트: 반기별 시트를 참조하는 1~12월 연속 표
//! - 작성 안내 시트: 집계 기준과 확인 사항

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;

use crate::ledger::{LABELS, Ledger, MANUAL_COLS};
use crate::source::{Sheet, col_index, col_name, num, num_opt};
use crate::xml::{self, Element, Node};

/// 작성 안내에서 실물과 대조할 사원 줄의 제목
pub const REVIEW_KEY: &str = "확인할 사원";

const TEMPLATE: &[u8] = include_bytes!("../assets/template.xlsx");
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

#[derive(Default)]
struct Writer {
    /// 이 시트에 넣은 값(열 너비 계산과 합계에 쓴다)
    numbers: HashMap<String, Option<i64>>,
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

    fn fill(&mut self, worksheet: &mut Element, ledger: &Ledger) {
        let (grid_pos, mut grid) = take_child(worksheet, "sheetData");
        for m in 1..=12 {
            for c in 2..=24 {
                let row = if m <= 6 { m + 6 } else { m + 7 };
                if c == 4 {
                    continue;
                }
                let mut formula = None;
                if (c == 5 || c == 6)
                    && let Some(net) = ledger.net[m][c - 5]
                {
                    let exit_cell = format!("{}{row}", col(c + 4));
                    formula = Some(format!("IF(ISNUMBER({exit_cell}),{net}-{exit_cell},\"\")"));
                }
                self.put(&mut grid, &format!("{}{row}", col(c)), ledger.v[m][c], formula.as_deref());
            }
        }
        for (key, value) in &ledger.extra {
            self.put(&mut grid, key, *value, None);
        }
        for c in ["E", "F"] {
            self.sum(&mut grid, &format!("{c}3"), &format!("{c}1:{c}2"), &[format!("{c}1"), format!("{c}2")], 2);
        }
        for c in 2..=24 {
            let a = col(c);
            for end in [13usize, 20] {
                if c == 4 {
                    if ledger.extra(&format!("{a}{end}")).is_none() {
                        let first = if end == 13 { 1 } else { 7 };
                        let reported: i64 = (first..first + 6)
                            .map(|m| ledger.v[m][3].unwrap_or(0) - ledger.v[m][12].unwrap_or(0))
                            .sum();
                        self.put(&mut grid, &format!("{a}{end}"), Some(reported), Some(&format!("C{end}-L{end}")));
                    }
                    continue;
                }
                let refs: Vec<String> = (end - 6..end).map(|i| format!("{a}{i}")).collect();
                let args = format!("{}:{}", refs[0], refs[5]);
                self.sum(&mut grid, &format!("{a}{end}"), &args, &refs, if missing(c) { 6 } else { 0 });
            }
            let halves = [format!("{a}13"), format!("{a}20")];
            self.sum(&mut grid, &format!("{a}21"), &halves.join(","), &halves, 2);
        }
        if !ledger.employer.is_empty() {
            // 업체명: 길 수 있어 A1:B1을 병합해 넣는다(월별 시트는 이 배치를 그대로 가져간다).
            let a1 = cell(&mut grid, "A1");
            *a1 = text_cell("A", 1, &ledger.employer);
        }
        let l21 = self.get("L21");
        self.put(&mut grid, "D26", l21, Some("L21"));
        self.put(&mut grid, "H26", l21, Some("L21"));
        for a in ["B", "C", "D", "E", "F", "G", "H", "I", "J"] {
            let refs: Vec<String> = (21..=26).map(|i| format!("{a}{i}")).collect();
            let args = format!("{a}21:{a}26");
            let total: i64 = refs.iter().map(|x| self.get(x).unwrap_or(0)).sum();
            if a == "H" || a == "D" {
                let additions = if a == "H" { ",K23" } else { "" };
                let ready = self.get(&format!("{a}21")).is_some() && (a == "D" || self.get("H23").is_some());
                let test = if a == "H" { "COUNT(H21,H23)=2" } else { "ISNUMBER(D21)" };
                let f = format!("IF({test},SUM({args}{additions}),\"\")");
                self.put(&mut grid, &format!("{a}27"), ready.then_some(total), Some(&f));
            } else {
                let needed: Vec<String> = if a == "I" || a == "J" {
                    vec![format!("{a}21"), format!("{a}23")]
                } else {
                    vec![format!("{a}21")]
                };
                let ready = needed.iter().all(|x| self.get(x).is_some());
                let f = format!("IF(COUNT({})={},SUM({args}),\"\")", needed.join(","), needed.len());
                self.put(&mut grid, &format!("{a}27"), ready.then_some(total), Some(&f));
            }
        }
        worksheet.children[grid_pos] = Node::Element(grid);
        if !ledger.employer.is_empty() {
            let merges = worksheet.child_mut("mergeCells").expect("mergeCells");
            merges.push(Element::new("mergeCell").with_attr("ref", "A1:B1"));
            let count = merges.elements().count();
            merges.set_attr("count", count);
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
            let unused_other = c >= 21 && !ledger.has_other && !(1..=12).any(|m| ledger.v[m][c].is_some());
            if ((13..=16).contains(&c) && !ledger.has_daily)
                || ((17..=20).contains(&c) && !ledger.has_business)
                || unused_other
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

    /// 월별 시트: 반기별 시트의 배치를 가져와 소계 행을 빼고 1~12월을 잇는다.
    fn monthly_view(&self, half: &Element, monthly: &mut Element) {
        for name in ["dimension", "cols", "sheetData", "mergeCells"] {
            let copy = half.child(name).expect("양식 시트 구성").clone();
            match monthly.position(name) {
                Some(p) => monthly.children[p] = Node::Element(copy),
                None => {
                    let p = monthly.position("sheetData").expect("sheetData");
                    monthly.children.insert(p, Node::Element(copy));
                }
            }
        }
        monthly.child_mut("dimension").expect("dimension").set_attr("ref", "A1:X19");
        if let Some(first) = monthly.child_mut("cols").and_then(|c| c.elements_mut().next()) {
            first.set_attr("width", 23);
        }
        let mut view = Writer::default();
        let (grid_pos, mut grid) = take_child(monthly, "sheetData");
        grid.children.retain(|n| match n {
            Node::Element(e) if e.local() == "row" => {
                let original = row_no(e);
                !(original == 13 || original == 20 || original > 21)
            }
            _ => true,
        });
        for row in grid.elements_mut().filter(|e| e.local() == "row") {
            let original = row_no(row);
            let dest = if original <= 12 {
                original
            } else if original == 21 {
                19
            } else {
                original - 1
            };
            row.set_attr("r", dest);
            for c in row.elements_mut().filter(|e| e.local() == "c") {
                let name = col_name(col_index(c.attr("r").unwrap_or("")));
                c.set_attr("r", format!("{name}{dest}"));
            }
        }
        let link = |view: &mut Writer, grid: &mut Element, dest: &str, source: &str| {
            let r = format!("'반기별'!{source}");
            view.put(grid, dest, self.get(source), Some(&format!("IF(ISNUMBER({r}),{r},\"\")")));
        };
        for a in ["D1", "E1", "F1", "E2", "F2", "E3", "F3"] {
            link(&mut view, &mut grid, a, a);
        }
        for m in 1..=12usize {
            for c in 2..=24 {
                let a = col(c);
                link(
                    &mut view,
                    &mut grid,
                    &format!("{a}{}", m + 6),
                    &format!("{a}{}", if m <= 6 { m + 6 } else { m + 7 }),
                );
            }
        }
        for c in 2..=24 {
            let a = col(c);
            if c == 4 {
                // 신고서 금액은 반기 단위로만 있다.
                link(&mut view, &mut grid, "D19", "D21");
                continue;
            }
            let refs: Vec<String> = (7..=18).map(|i| format!("{a}{i}")).collect();
            view.sum(&mut grid, &format!("{a}19"), &format!("{a}7:{a}18"), &refs, if missing(c) { 12 } else { 0 });
        }
        monthly.children[grid_pos] = Node::Element(grid);
    }
}

/// 인쇄: A4 가로 한 페이지에 모두 나오도록 맞춘다.
fn fit_one_page(ws: &mut Element) {
    if ws.child("sheetPr").is_none() {
        let p = ws.position("dimension").unwrap_or(0);
        ws.children.insert(p, Node::Element(Element::new("sheetPr")));
    }
    let pr = ws.child_mut("sheetPr").expect("sheetPr");
    if pr.child("pageSetUpPr").is_none() {
        pr.push(Element::new("pageSetUpPr"));
    }
    pr.child_mut("pageSetUpPr").expect("pageSetUpPr").set_attr("fitToPage", 1);
    let setup = ws.child_mut("pageSetup").expect("양식에 인쇄 설정이 없습니다");
    setup.set_attr("paperSize", 9);
    setup.set_attr("orientation", "landscape");
    setup.set_attr("fitToWidth", 1);
    setup.set_attr("fitToHeight", 1);
}

fn text_cell(c: &str, row: usize, text: &str) -> Element {
    Element::new("c")
        .with_attr("r", format!("{c}{row}"))
        .with_attr("t", "inlineStr")
        .with_child(Element::new("is").with_child(Element::new("t").with_text(text)))
}

/// 작성 안내 시트의 줄들
pub fn guide_lines(ledger: &Ledger) -> Vec<(String, String)> {
    let mut lines: Vec<(String, String)> = Vec::new();
    let mut line = |k: &str, v: String| lines.push((k.to_string(), v));
    let count = |has: bool, n: i64| if has { format!("{n}건") } else { "미입력".to_string() };
    line("집계 기준", "반기별 시트의 월별 내역과 합계는 선택한 원천 자료로 작성했습니다.".into());
    line(
        "입력 내역",
        format!(
            "{}년 월별 급여대장 12개 · 일용직 {} · 사업소득 {} · 기타소득 {}",
            ledger.year,
            count(ledger.has_daily, ledger.day_records),
            count(ledger.has_business, ledger.biz_records),
            count(ledger.has_other, ledger.other_records)
        ),
    );
    line("급여 인원", "지급액계가 양수인 사원코드를 월별로 셉니다. 지급액이 0원인 무급 육아휴직자는 제외하며 공제 내역은 그대로 반영합니다.".into());
    line("중도퇴사 추정", "12월 전 마지막 등재 이후 연말까지 다시 나타나지 않은 사원을 포함합니다. 12월은 일반 세목에 음수 환급이 있는 경우만 포함합니다.".into());
    line("인원과 급여", "퇴사 추정월에 사원의 해당 연도 누적 지급액을 집계합니다. 휴직·재입사나 12월 퇴사는 급여대장만으로 확정하기 어렵습니다.".into());
    line("급여 세액", "퇴사 추정월에 발생한 일반 소득세·지방소득세의 음수분을 I·J열에 배분합니다. E·F열과 더하면 급여대장 월별 세목 합계와 같습니다.".into());
    line("연말정산", "급여대장의 별도 연말정산 세액은 E1:F2에 양수·음수로 나누며 E3:F3에 합산합니다.".into());
    line(
        "일용직·사업소득",
        "지급월별로 소득자를 한 번씩 셉니다. 일용직은 과세 지급액, 사업소득은 원천의 지급액을 사용합니다.".into(),
    );
    line("기타소득", "U열 인원은 같은 달 중복을 제거합니다. V열은 필요경비 차감 전 지급금액, W·X열은 소득/법인세와 지방소득세입니다.".into());
    line(
        "제출·미제출 비과세",
        "K열은 식대, L열은 자가운전 또는 자가운전보조비입니다. 월 지급액계에 이미 포함된 수당을 항목별로 집계합니다."
            .into(),
    );
    line("신고서 계산액", "상·하반기 소계에서 지급액(C)에서 미제출비과세(L)를 뺀 값을 D13·D20에 표시합니다. 월별 행의 D열은 비워 둡니다. 반기 금액을 직접 보완했다면 그 값을 우선합니다.".into());
    line(
        "중도퇴사 금액",
        "H열은 해당 사원의 누적 지급액에서 같은 기간 자가운전보조비를 뺀 금액입니다. 식대는 포함합니다.".into(),
    );
    line("연말 대조", "H22(계속제비)의 기본값은 연말 계속근무자로 분류된 사원의 연간 식대입니다. H23은 같은 사원의 누적 지급액에서 식대와 자가운전을 뺀 연말 급여입니다.".into());
    line("최종 대조", "26행(미비)에 연간 미제출비과세를 한 번 가산합니다. 27행은 급여대장(C), 신고 계산액 대조(D), 퇴사·연말 급여 대조(H)의 최종 합계입니다.".into());
    line(
        "연인원",
        "반기·연간 인원은 월별 인원의 합입니다. 같은 소득자가 여러 달에 걸쳐 지급받으면 각 지급월에 포함됩니다.".into(),
    );
    for note in &ledger.notes {
        line("확인 사항", note.clone());
    }
    let shown = |v: Option<i64>| if v.is_some() { num_opt(v) } else { "빈칸".to_string() };
    for &c in &MANUAL_COLS {
        for m in 1..=12 {
            if ledger.v[m][c] != ledger.source_values[m][c] {
                line(
                    "사용자 보완",
                    format!(
                        "{m}월 {}  ·  원천 집계 {}  →  확인값 {}",
                        LABELS[c - 1],
                        shown(ledger.source_values[m][c]),
                        shown(ledger.v[m][c])
                    ),
                );
            }
        }
    }
    // 원본에 없는 줄: 급여대장 실물과 대조할 사원(맨 끝에 붙여 원본 줄의 위치는 그대로 둔다)
    for note in ledger.review_notes() {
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

/// 결과 통합 문서(xlsx)를 만든다.
pub fn workbook_bytes(ledger: &Ledger) -> Result<Vec<u8>, String> {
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

    let mut half = part("xl/worksheets/sheet1.xml")?;
    let mut writer = Writer::default();
    writer.fill(&mut half, ledger);
    let mut monthly = part("xl/worksheets/sheet2.xml")?;
    writer.monthly_view(&half, &mut monthly);
    fit_one_page(&mut half);
    fit_one_page(&mut monthly);

    let mut wb = part("xl/workbook.xml")?;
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
    rels.push(
        Element::new("Relationship")
            .with_attr("Id", "rGuide")
            .with_attr("Type", format!("{REL_NS}/worksheet"))
            .with_attr("Target", "worksheets/guide.xml"),
    );
    let mut ct = part("[Content_Types].xml")?;
    ct.push(
        Element::new("Override")
            .with_attr("PartName", "/xl/worksheets/guide.xml")
            .with_attr("ContentType", WORKSHEET_TYPE),
    );

    let replaced: Vec<(&str, Vec<u8>)> = vec![
        ("xl/worksheets/sheet2.xml", xml::write(&monthly)),
        ("xl/worksheets/sheet1.xml", xml::write(&half)),
        ("xl/workbook.xml", xml::write(&wb)),
        ("xl/_rels/workbook.xml.rels", xml::write(&rels)),
        ("[Content_Types].xml", xml::write(&ct)),
        ("xl/worksheets/guide.xml", xml::write(&guide_sheet(ledger))),
    ];
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in &parts {
        if replaced.iter().any(|(n, _)| n == name) {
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

/// 결과를 저장한다. 원천 파일을 덮어쓰지 않고, 임시 파일에 다 쓴 뒤 바꿔 넣는다.
pub fn save(path: &Path, ledger: &Ledger, sources: &[Sheet], overwrite: bool) -> Result<(), String> {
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
    let bytes = workbook_bytes(ledger)?;
    let dir = full.parent().ok_or("저장할 폴더를 찾을 수 없습니다.")?;
    let tmp = dir.join(format!(".taxloom-{}.tmp", std::process::id()));
    let result = std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &full));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("결과 엑셀을 저장할 수 없습니다: {e}"))
}
