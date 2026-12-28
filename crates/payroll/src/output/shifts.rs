//! 다른 반기에 지급한 건의 표시: 해당 달의 노란 칸과 `*`, 표 아래 작은 표. 그런 건이 없으면 양식을 건드리지 않는다. [PAY-D23]
use super::*;
use crate::shift::{HEADERS, Row, Shift, TITLE};

/// 월 이름 뒤에 `*`를 붙이는 서식(값은 월 숫자 그대로)
pub(super) const STAR_FORMAT: u32 = 177;
pub(super) const STAR: &str = " *";

pub(super) struct Styles {
    yellow: Vec<usize>,
    starred: Vec<usize>,
    green: [usize; 2],
}

const TEXT_STYLE: usize = 1;

impl Styles {
    pub(super) fn new(styles: &mut Element) -> Result<Self, String> {
        let fmts = styles.child_mut("numFmts").ok_or("양식에 숫자 서식이 없습니다.")?;
        filing::append(
            fmts,
            Element::new("numFmt").with_attr("numFmtId", STAR_FORMAT).with_attr("formatCode", "0\" *\""),
        );
        let fills = styles.child_mut("fills").ok_or("양식에 배경 정보가 없습니다.")?;
        let [yellow, green] = ["FFFFF2CC", "FFE1F1EA"].map(|rgb| {
            let fill = Element::new("patternFill")
                .with_attr("patternType", "solid")
                .with_child(Element::new("fgColor").with_attr("rgb", rgb))
                .with_child(Element::new("bgColor").with_attr("indexed", 64));
            filing::append(fills, Element::new("fill").with_child(fill))
        });
        let xfs = styles.child_mut("cellXfs").ok_or("양식에 셀 서식이 없습니다.")?;
        let old: Vec<Element> = xfs.elements().cloned().collect();
        let painted = |xf: &Element, fill: usize| xf.clone().with_attr("fillId", fill).with_attr("applyFill", 1);
        let mut out = Self { yellow: vec![], starred: vec![], green: [0; 2] };
        for xf in &old {
            let xf = painted(xf, yellow);
            out.yellow.push(filing::append(xfs, xf.clone()));
            let star = xf.with_attr("numFmtId", STAR_FORMAT).with_attr("applyNumberFormat", 1);
            out.starred.push(filing::append(xfs, star));
        }
        out.green = [TEXT_STYLE, AMOUNT_STYLE as usize].map(|i| filing::append(xfs, painted(&old[i], green)));
        Ok(out)
    }

    /// 사업·기타소득의 해당 달 이름과 네 칸을 칠한다. `shifted`는 정정 줄이 들어간 행.
    pub(super) fn paint(
        &self,
        ws: &mut Element,
        shifts: &[Shift],
        layout: Layout,
        months: &[(usize, Rows)],
        keep_a: bool,
        shifted: &[usize],
    ) {
        let grid = ws.child_mut("sheetData").expect("sheetData");
        let style = |c: &Element| c.attr("s").and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
        let mut done = std::collections::HashSet::new();
        for s in shifts.iter().filter(|s| s.kind == 2 || s.kind == 3) {
            let first = GROUP_FIRST_COLS[s.kind - 1];
            let row = if s.month == 0 { PRIOR_DECEMBER_ROW } else { layout.month_row_in(s.month, first) };
            let lower = filing::dest(shifted, row);
            let upper = filing::dest(shifted, row - 1) + 1;
            let before = months.iter().filter(|&&(f, _)| f <= first).count();
            let label = match before {
                0 => "A".to_string(),
                n => other_sheet_col(months[n - 1].0, &months[..n - 1], keep_a),
            };
            for r in upper..=lower {
                if done.insert((label.clone(), r)) {
                    let c = cell(grid, &format!("{label}{r}"));
                    let number = c.child("v").is_some();
                    c.set_attr("s", if number { self.starred[style(c)] } else { self.yellow[style(c)] });
                }
                for c in first..first + 4 {
                    let a = format!("{}{r}", other_sheet_col(c, months, keep_a));
                    if done.insert((a.clone(), r)) {
                        let c = cell(grid, &a);
                        c.set_attr("s", self.yellow[style(c)]);
                    }
                }
            }
        }
    }

    /// 시트의 마지막 행에서 한 줄 띄우고 작은 표를 쓴다. 좁은 열은 병합해 쓰고 모자라면 오른쪽에 열을 더한다.
    pub(super) fn table(&self, ws: &mut Element, rows: &[Row], corrected: bool) {
        if rows.is_empty() {
            return;
        }
        let texts = |f: fn(&Row) -> &String| rows.iter().map(|r| text_width(f(r))).fold(0.0, f64::max) + 2.0;
        let amounts = rows.iter().flat_map(|r| r.amounts.iter().flatten()).map(|v| num(*v).len() + 4);
        let money = amounts.max().unwrap_or(0).max(12) as f64;
        let need = [texts(|r| &r.name), texts(|r| &r.text), money, money, money];
        let cols = ws.child_mut("cols").expect("cols");
        let mut widths: Vec<f64> = vec![];
        for c in cols.elements() {
            let at = |k: &str| c.attr(k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            let width = c.attr("width").and_then(|v| v.parse().ok()).unwrap_or(8.5);
            widths.resize(widths.len().max(at("max")), 8.5);
            for i in at("min")..=at("max") {
                widths[i - 1] = if c.attr("hidden") == Some("1") { 0.0 } else { width };
            }
        }
        let mut spans = vec![];
        let mut next = 1;
        for need in need {
            while widths.get(next - 1) == Some(&0.0) {
                next += 1;
            }
            let (first, mut width) = (next, 0.0);
            while width < need {
                if next > widths.len() {
                    widths.push(need - width);
                    cols.push(
                        Element::new("col")
                            .with_attr("min", next)
                            .with_attr("max", next)
                            .with_attr("width", fmt_width(need - width))
                            .with_attr("customWidth", 1),
                    );
                }
                width += widths[next - 1];
                next += 1;
            }
            spans.push((first, next - 1));
        }
        let grid = ws.child_mut("sheetData").expect("sheetData");
        for row in grid.elements_mut().filter(|e| e.local() == "row") {
            row.remove_attr("spans");
        }
        let start = grid.children_named("row").map(row_no).max().unwrap_or(1) as usize + 2;
        let title = if corrected { format!("{TITLE} (정정값 기준)") } else { TITLE.to_string() };
        set_text(grid, &format!("A{start}"), &title);
        let mut merges = vec![];
        let mut put = |r: usize, styles: [usize; 2], texts: [&str; 2], values: [Result<i64, &str>; 3]| {
            let values = texts.map(Err).into_iter().chain(values);
            for (i, (&(first, last), value)) in spans.iter().zip(values).enumerate() {
                for c in first..=last {
                    cell(grid, &format!("{}{r}", col(c))).set_attr("s", styles[usize::from(i >= 2)]);
                }
                let a = format!("{}{r}", col(first));
                match value {
                    Err(t) => set_text(grid, &a, t),
                    Ok(v) => {
                        let c = cell(grid, &a);
                        c.push(Element::new("v").with_text(&v.to_string()));
                    }
                }
                if last > first {
                    merges.push(format!("{a}:{}{r}", col(last)));
                }
            }
        };
        let [a, b, x, y, z] = HEADERS;
        put(start + 1, [TEXT_STYLE; 2], [a, b], [Err(x), Err(y), Err(z)]);
        for (i, r) in rows.iter().enumerate() {
            let styles =
                if r.filing { self.green } else { [TEXT_STYLE, AMOUNT_STYLE as usize].map(|i| self.yellow[i]) };
            put(start + 2 + i, styles, [&r.name, &r.text], r.amounts.map(|v| v.ok_or("모름")));
        }
        if ws.child("mergeCells").is_none() {
            let at = ws.position("sheetData").expect("sheetData") + 1;
            ws.children.insert(at, Node::Element(Element::new("mergeCells")));
        }
        let list = ws.child_mut("mergeCells").expect("mergeCells");
        for m in merges {
            filing::append(list, Element::new("mergeCell").with_attr("ref", m));
        }
        if list.elements().next().is_none() {
            let at = ws.position("mergeCells").expect("mergeCells");
            ws.children.remove(at);
        }
        if let Some(d) = ws.child_mut("dimension") {
            d.set_attr("ref", format!("A1:{}{}", col(widths.len()), start + 1 + rows.len()));
        }
    }
}

/// 미리보기에서 칠할 칸 (시트, 행, 열): `*`가 붙은 달 이름과 그 묶음의 네 칸
pub fn shift_cells(sheets: &Sheets, shifts: &[Shift]) -> std::collections::HashSet<(usize, usize, usize)> {
    let mut out = std::collections::HashSet::new();
    let Some((s, (_, rows))) = sheets.iter().enumerate().find(|(_, (n, _))| n == OTHER_SHEET) else { return out };
    for shift in shifts.iter().filter(|s| s.kind == 2 || s.kind == 3) {
        let name = crate::TYPES[shift.kind];
        let Some((head, first)) =
            rows.iter().enumerate().find_map(|(r, row)| row.iter().position(|v| v.0 == name).map(|c| (r, c)))
        else {
            continue;
        };
        let Some(label) = (0..=first).rev().find(|&c| rows[head][c].0 == "월") else { continue };
        let wanted = format!("{}{STAR}", if shift.month == 0 { 12 } else { shift.month });
        let found = (0..rows.len()).find(|&r| (r < head) == (shift.month == 0) && rows[r][label].0 == wanted);
        let Some(row) = found else { continue };
        let pair = rows[row].iter().any(|v| v.1) && row + 1 < rows.len();
        for r in row..=row + usize::from(pair) {
            out.insert((s, r, label));
            out.extend((first..(first + 4).min(rows[r].len())).map(|c| (s, r, c)));
        }
    }
    out
}
