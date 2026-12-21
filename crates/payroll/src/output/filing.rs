//! 같은 양식에서 정정 전후를 대조한다. 표의 숫자와 수식은 당초 신고값이고, 바뀐 칸 위 빨간 윗줄의 정정값도
//! 같은 회계 서식의 숫자다. 계·총계의 SUM·COUNT 범위는 빨간 윗줄을 건너뛰도록 나눈다.

use super::*;
use std::collections::{BTreeMap, HashSet};

mod preview;
pub use preview::{Preview, Sheets, preview};

const RED: &str = "FFB91C1C";
static RANGE_OR_CELL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(\$?)([A-Z]{1,3})(\$?)(\d+)(?::(\$?)([A-Z]{1,3})(\$?)(\d+))?\b").unwrap());

#[derive(Clone, Hash, Eq, PartialEq)]
pub(super) enum ExitKey {
    Person(Option<u32>, String),
    Month(u32),
    Half(u32),
}

impl ExitKey {
    pub(super) fn person(x: &Exit) -> Self {
        let code =
            if x.code.trim().is_empty() { format!("이름:{}", x.name) } else { format!("코드:{}", x.code.trim()) };
        Self::Person(x.month, code)
    }
}

// [PAY-D16]
#[derive(Clone)]
enum Red {
    Number(i64),
    Name(String),
}

/// 바뀐 줄 → 양식 열 번호 → 정정값. 월 열 추가와 행 추가를 하기 전의 좌표다.
#[derive(Default)]
pub(super) struct Changes(BTreeMap<usize, BTreeMap<usize, Red>>);

/// 정정으로 넣은 윗줄 다음에 양식 행(r)이 놓이는 행
pub(super) fn dest(shifted: &[usize], r: usize) -> usize {
    r + shifted.partition_point(|&start| start <= r)
}

impl Changes {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 양식 열 범위(cols)의 정정만. 결과 시트마다 따로 윗줄을 넣는다.
    pub(super) fn part(&self, cols: RangeInclusive<usize>) -> Changes {
        let mut out = Changes::default();
        for (&r, delta) in &self.0 {
            let kept: BTreeMap<usize, Red> =
                delta.iter().filter(|(c, _)| cols.contains(c)).map(|(&c, v)| (c, v.clone())).collect();
            if !kept.is_empty() {
                out.0.insert(r, kept);
            }
        }
        out
    }

    fn number(&mut self, r: usize, c: usize, new: Option<i64>, old: Option<i64>) {
        if new != old {
            self.0.entry(r).or_default().insert(c, Red::Number(old.unwrap_or(0)));
        }
    }

    pub(super) fn compare(
        &mut self,
        sheet: &mut Element,
        ledger: &Ledger,
        new: &Writer,
        original: &Ledger,
        old: &Writer,
    ) -> Result<(), String> {
        let a = Layout::of(ledger);
        let b = Layout::of(original);
        // 사업·기타의 지급 반기가 바뀌어도 같은 달·같은 소계를 비교한다.
        for c in 2..=24 {
            if c > SALARY_LAST_COL && !group_visible(ledger, (c - 13) / 4) {
                continue;
            }
            let name = col(c);
            let mut pair = |r: usize, prev: usize| {
                self.number(r, c, new.get(&format!("{name}{r}")), old.get(&format!("{name}{prev}")));
            };
            for r in 1..=4 {
                pair(r, r);
            }
            for m in 1..=12 {
                pair(a.month_row_in(m, c), b.month_row_in(m, c));
            }
            if a.semiannual {
                for ((r, _), (prev, _)) in a.rows_of(c).sums().into_iter().zip(b.rows_of(c).sums()) {
                    pair(r, prev);
                }
            }
            for r in a.row(21)..=a.row(27) {
                pair(r, r);
            }
        }
        let grid = sheet.child_mut("sheetData").ok_or("양식에 급여 표가 없습니다.")?;
        if self.0.contains_key(&4) && !a.groups.iter().any(|g| g.prior) {
            set_text(grid, "A4", "12");
        }

        // 퇴직소득은 행 번호 대조 금지: 인원이 바뀌거나 명단 순서가 달라질 수 있다.
        let prior: HashMap<_, _> = old.exit_keys.iter().map(|(&r, k)| (k, r)).collect();
        let present: HashSet<_> = new.exit_keys.values().collect();
        if prior.len() != old.exit_keys.len() || present.len() != new.exit_keys.len() {
            return Err("같은 퇴사월에 같은 사원코드가 두 번 있어 퇴직소득을 대조할 수 없습니다.".into());
        }
        let old_names: HashMap<_, _> = original.exits.iter().map(|x| (ExitKey::person(x), &x.name)).collect();
        let names: HashMap<_, _> = ledger.exits.iter().map(|x| (ExitKey::person(x), &x.name)).collect();
        for (&r, key) in &new.exit_keys {
            if let Some(&name) = old_names.get(key)
                && names.get(key) != Some(&name)
            {
                self.0.entry(r).or_default().insert(EXIT_FIRST_COL + 1, Red::Name(name.clone()));
            }
            for c in EXIT_FIRST_COL + 2..=EXIT_LAST_COL {
                let name = col(c);
                let before = prior.get(key).and_then(|prev| old.get(&format!("{name}{prev}")));
                self.number(r, c, new.get(&format!("{name}{r}")), before);
            }
        }
        // 정정으로 새로 생긴 사람도 반드시 보인다. 이 행은 빨간 정정값만 있고 당초 월계/반기 계 수식에서 제외한다.
        let header = EXIT_HEADER_ROW;
        let mut end = new.exit_keys.keys().next_back().copied().unwrap_or(header);
        for (&r, key) in &old.exit_keys {
            let ExitKey::Person(m, _) = key else { continue };
            if present.contains(key) {
                continue;
            }
            if end == header {
                exit_heading(grid);
            }
            end += 1;
            // 새로 생긴 사람은 퇴사월까지 모두 빨간 정정값이다(당초에 없던 줄).
            let month = m.map_or(Red::Name("?".into()), |m| Red::Number(i64::from(m)));
            self.0.entry(end).or_default().insert(EXIT_FIRST_COL, month);
            // 당초 명단의 사람 줄처럼 금액 칸은 회계 서식으로 둔다(빨간 정정값도 이 서식을 따른다).
            for i in 3..=5 {
                cell(grid, &format!("{}{end}", exit_col(i))).set_attr("s", AMOUNT_STYLE);
            }
            self.0.entry(end).or_default().insert(EXIT_FIRST_COL + 1, Red::Name(old_names[key].clone()));
            for c in EXIT_FIRST_COL + 3..=EXIT_LAST_COL {
                self.number(end, c, None, old.get(&format!("{}{r}", col(c))));
            }
        }
        if end > header {
            if let Some(d) = sheet.child_mut("dimension") {
                d.set_attr("ref", format!("A1:{}{end}", exit_col(5)));
            }
            // Every exit was removed by the correction: the writer made no Y~AD columns, so add them for the red rows.
            if ledger.exits.is_empty()
                && let Some(cols) = sheet.child_mut("cols")
            {
                for (i, label) in EXIT_LABELS.iter().enumerate() {
                    let mut width = if i == 0 { 6.0 } else { 8.5_f64 }.max(text_width(label));
                    if i == 1 {
                        for x in &original.exits {
                            width = width.max(text_width(&x.name));
                        }
                    }
                    let c = EXIT_FIRST_COL + i;
                    cols.push(
                        Element::new("col")
                            .with_attr("min", c)
                            .with_attr("max", c)
                            .with_attr("width", fmt_width(width))
                            .with_attr("customWidth", 1),
                    );
                }
            }
        }
        Ok(())
    }

    /// 바뀐 줄 위에 빨간 윗줄을 넣고, 윗줄을 넣은 양식 행 목록(`dest`에 쓴다)을 돌려준다.
    pub(super) fn render(
        &self,
        sheet: &mut Element,
        review: &ReviewStyles,
        layout: Layout,
        inserted: &[(usize, Rows)],
    ) -> Result<Vec<usize>, String> {
        let shifted: Vec<usize> = self.0.keys().copied().collect();
        if shifted.is_empty() {
            return Ok(shifted);
        }
        let dest = |r: usize| dest(&shifted, r);
        let shift = |s: &str| {
            RE_CELL_REF
                .replace_all(s, |c: &regex::Captures| {
                    format!("{}{}{}{}", &c[1], &c[2], &c[3], dest(c[4].parse().unwrap()))
                })
                .into_owned()
        };
        // 빨간 윗줄은 진짜 숫자라서 계·총계 수식의 범위에서 뺀다(범위는 모두 SUM·COUNT 안에 있다).
        let red_rows: Vec<usize> = shifted.iter().map(|&r| dest(r) - 1).collect();
        let formula = |s: &str| {
            RANGE_OR_CELL
                .replace_all(s, |c: &regex::Captures| {
                    let Some(end) = c.get(8) else {
                        return format!("{}{}{}{}", &c[1], &c[2], &c[3], dest(c[4].parse().unwrap()));
                    };
                    let (first, last) = (dest(c[4].parse().unwrap()), dest(end.as_str().parse().unwrap()));
                    let mut pieces = Vec::new();
                    let mut from = first;
                    for &skip in red_rows.iter().filter(|&&x| x > first && x < last) {
                        pieces.push((from, skip - 1));
                        from = skip + 1;
                    }
                    pieces.push((from, last));
                    pieces
                        .iter()
                        .map(|(a, b)| format!("{}{}{}{a}:{}{}{}{b}", &c[1], &c[2], &c[3], &c[5], &c[6], &c[7]))
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .into_owned()
        };
        let (grid_pos, mut grid) = take_child(sheet, "sheetData");
        for row in grid.elements_mut().filter(|e| e.local() == "row") {
            let r = dest(row_no(row) as usize);
            row.set_attr("r", r);
            row.remove_attr("spans");
            for c in row.elements_mut().filter(|e| e.local() == "c") {
                c.set_attr("r", format!("{}{r}", col_name(col_index(c.attr("r").unwrap()))));
                if let Some(f) = c.child_mut("f") {
                    let text = formula(&f.text());
                    f.remove_nodes();
                    f.children.push(Node::Text(text));
                    if let Some(range) = f.attr("ref").map(shift) {
                        f.set_attr("ref", range);
                    }
                }
            }
        }
        if let Some(d) = sheet.child_mut("dimension") {
            let last = shift(d.attr("ref").unwrap_or_default());
            d.set_attr("ref", format!("A1:{}", last.split(':').next_back().unwrap()));
        }

        let merges = sheet.child_mut("mergeCells").ok_or("양식에 병합 정보가 없습니다.")?;
        for m in merges.elements_mut() {
            if let Some(range) = m.attr("ref").map(shift) {
                m.set_attr("ref", range);
            }
        }
        let (red_numbers, pale, top_styles) = review;
        let mut month_cols = vec!["A".to_string()];
        month_cols.extend(inserted.iter().enumerate().map(|(i, &(first, _))| col(first + i)));
        let mut widths: HashMap<String, f64> = HashMap::new();
        for (&r, delta) in &self.0 {
            let lower = dest(r);
            let upper = lower - 1;
            // A row can hold a table change (A~X) and an exit list change (Y~AD) side by side; paint each part.
            let mut parts: Vec<(usize, usize, Vec<String>)> = vec![];
            if delta.keys().any(|&c| c < EXIT_FIRST_COL) {
                let mut labels = vec![];
                let last = if r <= 3 {
                    if r == 1 {
                        labels.extend(["A".to_string(), "C".to_string()]);
                    }
                    6
                } else {
                    if r <= layout.row(21) {
                        labels.extend(month_cols.iter().cloned());
                    } else {
                        labels.push("A".to_string());
                    }
                    24 + inserted.len()
                };
                parts.push((1, last, labels));
            }
            if delta.keys().any(|&c| c >= EXIT_FIRST_COL) {
                let mut labels = vec![final_col(EXIT_FIRST_COL, inserted)];
                if !delta.contains_key(&(EXIT_FIRST_COL + 1)) {
                    labels.push(final_col(EXIT_FIRST_COL + 1, inserted));
                }
                parts.push((EXIT_FIRST_COL + inserted.len(), EXIT_LAST_COL + inserted.len(), labels));
            }
            // 같은 달/계의 두 줄만 한 색으로 묶고 월 표시는 한 번만 한다.
            let mut below: HashMap<String, usize> = HashMap::new();
            for (first, last, labels) in parts {
                for i in first..=last {
                    let a = col(i);
                    let top = format!("{a}{upper}");
                    let bottom = format!("{a}{lower}");
                    let current = cell(&mut grid, &bottom);
                    let style = current.attr("s").and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
                    below.insert(a.clone(), style);
                    current.set_attr("s", pale[style]);
                    if labels.contains(&a) && !current.children.is_empty() {
                        let mut label = current.clone();
                        label.set_attr("r", &top);
                        label.set_attr("s", top_styles[style]);
                        current.remove_nodes();
                        current.remove_attr("t");
                        *cell(&mut grid, &top) = label;
                        merges.push(Element::new("mergeCell").with_attr("ref", format!("{top}:{bottom}")));
                    } else {
                        cell(&mut grid, &top).set_attr("s", top_styles[0]);
                    }
                }
            }
            for (&c, value) in delta {
                let a = final_col(c, inserted);
                let address = format!("{a}{upper}");
                let shown = match value {
                    Red::Number(n) => {
                        let target = cell(&mut grid, &address);
                        target.remove_nodes();
                        target.remove_attr("t");
                        target.push(Element::new("v").with_text(&n.to_string()));
                        // 빨간 칸은 숫자·글자 모두 아래 당초 칸과 같은 서식·정렬에 색만 빨갛다.
                        target.set_attr("s", red_numbers[below.get(&a).copied().unwrap_or(0)]);
                        num(*n)
                    }
                    Red::Name(name) => {
                        set_text(&mut grid, &address, name);
                        cell(&mut grid, &address).set_attr("s", red_numbers[below.get(&a).copied().unwrap_or(0)]);
                        name.clone()
                    }
                };
                let width = widths.entry(a).or_default();
                *width = width.max(text_width(&shown) + 2.0);
            }
            if let Some(row) = grid.elements_mut().find(|row| row_no(row) as usize == upper) {
                row.set_attr("ht", 14);
                row.set_attr("customHeight", 1);
            }
        }
        let count = merges.elements().count();
        merges.set_attr("count", count);
        if let Some(cols) = sheet.child_mut("cols") {
            for c in cols.elements_mut() {
                if let Some(a) = c.attr("min").and_then(|s| s.parse::<u32>().ok())
                    && let Some(&w) = widths.get(&col_name(a))
                    && w > c.attr("width").and_then(|s| s.parse().ok()).unwrap_or(0.0)
                {
                    c.set_attr("width", fmt_width(w));
                }
            }
        }
        sheet.children[grid_pos] = Node::Element(grid);
        Ok(shifted)
    }
}

fn append(parent: &mut Element, child: Element) -> usize {
    let n = parent.elements().count();
    parent.push(child);
    parent.set_attr("count", n + 1);
    n
}

pub(super) type ReviewStyles = (Vec<usize>, Vec<usize>, Vec<usize>);

pub(super) fn styles_for_review(styles: &mut Element) -> Result<ReviewStyles, String> {
    let fonts = styles.child_mut("fonts").ok_or("양식에 글꼴 정보가 없습니다.")?;
    let font = Element::new("font")
        .with_child(Element::new("sz").with_attr("val", 11))
        .with_child(Element::new("color").with_attr("rgb", RED))
        .with_child(Element::new("name").with_attr("val", "맑은 고딕"));
    let red_font = append(fonts, font);
    let fills = styles.child_mut("fills").ok_or("양식에 배경 정보가 없습니다.")?;
    let fill = append(
        fills,
        Element::new("fill").with_child(
            Element::new("patternFill")
                .with_attr("patternType", "solid")
                .with_child(Element::new("fgColor").with_attr("rgb", "FFEFF6FF"))
                .with_child(Element::new("bgColor").with_attr("indexed", 64)),
        ),
    );
    // 연속으로 정정된 달도 경계가 보이도록 위쪽에만 선을 넣는다.
    let border = append(
        styles.child_mut("borders").ok_or("양식에 테두리 정보가 없습니다.")?,
        Element::new("border")
            .with_child(Element::new("left"))
            .with_child(Element::new("right"))
            .with_child(
                Element::new("top")
                    .with_attr("style", "thin")
                    .with_child(Element::new("color").with_attr("rgb", "FFBDD2EC")),
            )
            .with_child(Element::new("bottom"))
            .with_child(Element::new("diagonal")),
    );
    let xfs = styles.child_mut("cellXfs").ok_or("양식에 셀 서식이 없습니다.")?;
    let old: Vec<_> = xfs.elements().cloned().collect();
    let mut pale = Vec::new();
    let mut top = Vec::new();
    for xf in old.iter().cloned() {
        let xf = xf.with_attr("fillId", fill).with_attr("applyFill", 1);
        pale.push(append(xfs, xf.clone()));
        top.push(append(xfs, xf.with_attr("borderId", border).with_attr("applyBorder", 1)));
    }
    let red_numbers = old
        .iter()
        .map(|xf| {
            let xf = xf
                .clone()
                .with_attr("fontId", red_font)
                .with_attr("applyFont", 1)
                .with_attr("fillId", fill)
                .with_attr("applyFill", 1)
                .with_attr("borderId", border)
                .with_attr("applyBorder", 1);
            append(xfs, xf)
        })
        .collect();
    Ok((red_numbers, pale, top))
}

/// 안내의 셀 주소와 '7~12행' 등도 실제 결과 시트 행 번호로 바꾼다. 다른 소득 줄은 그 시트의 윗줄을 따른다.
pub(super) fn update_guide(guide: &mut Element, salary: &[usize], other: &[usize]) {
    static ADDRESS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([A-Z]{1,2})([0-9]+)|([0-9]+)~([0-9]+)행|([0-9]+)행").unwrap());
    let Some(grid) = guide.child_mut("sheetData") else { return };
    for row in grid.elements_mut() {
        // 사원코드·성명이 엑셀 주소처럼 생겨도 원문은 바꾸지 않는다.
        let key = row.elements().next().map(Element::text).unwrap_or_default();
        if matches!(key.as_str(), CHECK_KEY | "입력 내역" | "중도퇴사자") {
            continue;
        }
        let shifted =
            if key.ends_with("귀속월") || key == "월 열" || key == "기타소득" { other } else { salary };
        let dest = |r: usize| dest(shifted, r);
        let Some(value) = row.elements_mut().nth(1).and_then(|e| e.child_mut("is")).and_then(|e| e.child_mut("t"))
        else {
            continue;
        };
        let text = value.text();
        let (prefix, body) = if key == REVIEW_KEY {
            let Some((_, body)) = text.rsplit_once(" · ") else { continue };
            text.split_at(text.len() - body.len())
        } else {
            ("", text.as_str())
        };
        let new = ADDRESS
            .replace_all(body, |c: &regex::Captures| {
                let n = |idx: usize| dest(c[idx].parse().unwrap_or(0));
                if c.get(1).is_some() {
                    format!("{}{}", &c[1], n(2))
                } else if c.get(3).is_some() {
                    format!("{}~{}행", n(3), n(4))
                } else {
                    format!("{}행", n(5))
                }
            })
            .into_owned();
        value.remove_nodes();
        value.children.push(Node::Text(format!("{prefix}{new}")));
    }
    let r = grid.elements().count() + 1;
    grid.push(Element::new("row").with_attr("r", r).with_child(text_cell("A", r, "정정 표시")).with_child(text_cell(
        "B",
        r,
        "검은 숫자는 당초 신고값이고, 바뀐 칸만 바로 위 빨간 윗줄에 정정값을 적었습니다. 계·총계 수식은 빨간 윗줄을 빼고 더합니다.",
    )));
}

#[cfg(test)]
mod tests;
