//! 두 결과 엑셀을 셀 단위로 비교한다(값·수식·서식 번호·자료형, 열 너비·숨김, 병합, 시트 목록).
//! 압축 순서나 XML 선언처럼 결과에 영향이 없는 차이는 보지 않는다.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use payroll::xml::{self, Element};

fn parts(bytes: &[u8]) -> BTreeMap<String, Element> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).expect("zip");
    let mut out = BTreeMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let name = f.name().unwrap().to_string();
        if name.ends_with(".xml") || name.ends_with(".rels") {
            let mut b = Vec::new();
            f.read_to_end(&mut b).unwrap();
            out.insert(name, xml::parse(&b).unwrap());
        }
    }
    out
}

fn cells(sheet: &Element) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(data) = sheet.child("sheetData") {
        for row in data.children_named("row") {
            for c in row.children_named("c") {
                let r = c.attr("r").unwrap_or("?").to_string();
                let f = c.child("f").map(|f| f.text()).unwrap_or_default();
                let v = c.child("v").map(|v| v.text());
                let is = c.child("is").map(|i| i.text());
                out.insert(
                    r,
                    format!(
                        "s={:?} t={:?} f={f:?} v={v:?} is={is:?} row={}",
                        c.attr("s"),
                        c.attr("t"),
                        row.attr("r").unwrap_or("")
                    ),
                );
            }
        }
    }
    out
}

fn attrs(e: &Element) -> BTreeMap<String, String> {
    e.attrs.iter().cloned().collect()
}

fn sheet_shape(sheet: &Element) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(d) = sheet.child("dimension") {
        out.push(format!("dimension {:?}", d.attr("ref")));
    }
    if let Some(cols) = sheet.child("cols") {
        for c in cols.children_named("col") {
            out.push(format!("col {:?}", attrs(c)));
        }
    }
    let merges: BTreeSet<String> = sheet
        .child("mergeCells")
        .map(|m| m.children_named("mergeCell").filter_map(|c| c.attr("ref").map(String::from)).collect())
        .unwrap_or_default();
    out.push(format!("merge {merges:?}"));
    out.push(format!("children {:?}", sheet.elements().map(|e| e.local().to_string()).collect::<Vec<_>>()));
    out
}

/// 원본에 없는 '확인할 사원' 줄(작성 안내 맨 끝)과, 다른 소득이 제 시트로 옮겨 열 이름이 바뀐 '기타소득' 줄을 뺀다.
fn without_review_rows(mut p: BTreeMap<String, Element>) -> BTreeMap<String, Element> {
    if let Some(guide) = p.get_mut("xl/worksheets/guide.xml")
        && let Some(data) = guide.child_mut("sheetData")
    {
        data.children.retain(|n| match n {
            xml::Node::Element(row) => {
                let key = row.children_named("c").next().map(|c| c.text()).unwrap_or_default();
                key != payroll::REVIEW_KEY && key != "기타소득"
            }
            xml::Node::Text(_) => true,
        });
    }
    p
}

/// 원본은 반기별·월별 두 시트를 만들었지만 이제는 신고 주기에 맞는 한 시트만 만든다.
/// 원본 결과에서 월별 시트(sheet2)와 그 등록을 빼고 반기별 시트끼리 비교한다.
fn without_monthly_sheet(mut p: BTreeMap<String, Element>) -> BTreeMap<String, Element> {
    p.remove("xl/worksheets/sheet2.xml");
    if let Some(wb) = p.get_mut("xl/workbook.xml")
        && let Some(sheets) = wb.child_mut("sheets")
    {
        sheets.children.retain(|n| !matches!(n, xml::Node::Element(e) if e.attr("name") == Some("월별")));
    }
    if let Some(rels) = p.get_mut("xl/_rels/workbook.xml.rels") {
        rels.children
            .retain(|n| !matches!(n, xml::Node::Element(e) if e.attr("Target") == Some("worksheets/sheet2.xml")));
    }
    if let Some(ct) = p.get_mut("[Content_Types].xml") {
        ct.children
            .retain(|n| !matches!(n, xml::Node::Element(e) if e.attr("PartName") == Some("/xl/worksheets/sheet2.xml")));
    }
    p
}

/// 원본에 없는 업체명 칸(A1과 업체명에 맞춘 A열 너비)과 인쇄 설정(sheetPr, colBreaks, printOptions)을 뺀다.
fn without_employer(mut p: BTreeMap<String, Element>) -> BTreeMap<String, Element> {
    for sheet in ["xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"] {
        let Some(ws) = p.get_mut(sheet) else { continue };
        if let Some(data) = ws.child_mut("sheetData") {
            for row in data.elements_mut().filter(|r| r.attr("r") == Some("1")) {
                row.children.retain(|n| !matches!(n, xml::Node::Element(c) if c.attr("r") == Some("A1")));
            }
        }
        ws.children.retain(
            |n| !matches!(n, xml::Node::Element(e) if matches!(e.local(), "sheetPr" | "colBreaks" | "printOptions")),
        );
        if let Some(cols) = ws.child_mut("cols") {
            for col in cols.elements_mut().filter(|c| c.attr("min") == Some("1")) {
                col.remove_attr("width");
            }
        }
    }
    p
}

/// 결과는 급여·다른 소득·퇴직소득 시트로 나뉜다(값이 있는 시트만). 다른 소득 시트의 B열부터가 원래 M열이므로
/// 급여 시트에 다시 붙이고, 나머지 결과 시트와 그 등록은 뺀다. 원본 한 시트와 비교하기 위해서다.
fn joined(mut p: BTreeMap<String, Element>) -> BTreeMap<String, Element> {
    let names: Vec<String> = p["xl/workbook.xml"]
        .descendants("sheet")
        .into_iter()
        .filter_map(|s| s.attr("name").map(String::from))
        .filter(|n| n != "작성 안내")
        .collect();
    for (i, name) in names.iter().enumerate().skip(1) {
        let n = i + 1;
        let extra = p.remove(&format!("xl/worksheets/sheet{n}.xml")).expect("결과 시트");
        p.remove(&format!("xl/worksheets/_rels/sheet{n}.xml.rels"));
        if name == "일용·사업·기타" {
            put_other_back(p.get_mut("xl/worksheets/sheet1.xml").expect("급여 시트"), &extra);
        }
        let target = format!("worksheets/sheet{n}.xml");
        let part = format!("/xl/worksheets/sheet{n}.xml");
        if let Some(rels) = p.get_mut("xl/_rels/workbook.xml.rels") {
            rels.children.retain(|x| !matches!(x, xml::Node::Element(e) if e.attr("Target") == Some(&target)));
        }
        if let Some(ct) = p.get_mut("[Content_Types].xml") {
            ct.children.retain(|x| !matches!(x, xml::Node::Element(e) if e.attr("PartName") == Some(&part)));
        }
        if let Some(sheets) = p.get_mut("xl/workbook.xml").and_then(|w| w.child_mut("sheets")) {
            sheets.children.retain(|x| !matches!(x, xml::Node::Element(e) if e.attr("name") == Some(name)));
        }
    }
    p
}

/// 다른 소득 시트(A열은 급여와 같은 월 이름표)의 B열부터를 M열부터로 옮겨 급여 시트에 붙인다.
fn put_other_back(main: &mut Element, other: &Element) {
    use payroll::source::{col_index, col_name};
    let re = regex::Regex::new(r"\b(\$?)([A-Z]{1,3})(\$?)(\d+)\b").unwrap();
    let moved = |s: &str| {
        re.replace_all(s, |c: &regex::Captures| {
            let i = col_index(&c[2]);
            let name = if i >= 2 { col_name(i + 11) } else { c[2].to_string() };
            format!("{}{name}{}{}", &c[1], &c[3], &c[4])
        })
        .into_owned()
    };
    let grid = main.child_mut("sheetData").unwrap();
    for row in other.child("sheetData").unwrap().children_named("row") {
        let r = row.attr("r").unwrap();
        let cells: Vec<Element> = row
            .children_named("c")
            .filter(|c| col_index(c.attr("r").unwrap()) >= 2)
            .map(|c| {
                let mut c = c.clone();
                c.set_attr("r", moved(c.attr("r").unwrap()));
                if let Some(f) = c.child_mut("f") {
                    let text = moved(&f.text());
                    f.remove_nodes();
                    f.children.push(xml::Node::Text(text));
                }
                c
            })
            .collect();
        if !grid.elements().any(|x| x.attr("r") == Some(r)) {
            let mut target = row.clone();
            target.remove_nodes();
            grid.push(target);
        }
        let target = grid.elements_mut().find(|x| x.attr("r") == Some(r)).unwrap();
        cells.into_iter().for_each(|c| target.push(c));
    }
    let cols: Vec<Element> = other
        .child("cols")
        .unwrap()
        .children_named("col")
        .filter(|c| c.attr("min") != Some("1"))
        .map(|c| {
            let mut c = c.clone();
            for k in ["min", "max"] {
                let v: u32 = c.attr(k).unwrap().parse().unwrap();
                c.set_attr(k, v + 11);
            }
            c
        })
        .collect();
    let main_cols = main.child_mut("cols").unwrap();
    cols.into_iter().for_each(|c| main_cols.push(c));
    let merges: Vec<Element> = other
        .descendants("mergeCell")
        .into_iter()
        .filter(|m| col_index(m.attr("ref").unwrap()) >= 2)
        .map(|m| m.clone().with_attr("ref", moved(m.attr("ref").unwrap())))
        .collect();
    if let Some(list) = main.child_mut("mergeCells") {
        merges.into_iter().for_each(|m| list.push(m));
    }
}

/// 원본 시트의 숨긴 다른 소득 열(M~X)과 총계 아래(22행부터) 다른 소득 칸, 크기 정보와 행 spans를 뺀다.
/// 이제 다른 소득은 값이 있을 때만 제 시트에 총계까지 두기 때문이다.
fn without_hidden_other(mut p: BTreeMap<String, Element>) -> BTreeMap<String, Element> {
    use payroll::source::col_index;
    let Some(ws) = p.get_mut("xl/worksheets/sheet1.xml") else { return p };
    let hidden: BTreeSet<u32> = ws
        .child("cols")
        .map(|cols| {
            cols.children_named("col")
                .filter(|c| c.attr("hidden") == Some("1"))
                .filter_map(|c| c.attr("min")?.parse().ok())
                .filter(|&c: &u32| c >= 13)
                .collect()
        })
        .unwrap_or_default();
    let gone = |address: &str| {
        let c = col_index(address);
        let r: u32 = address.trim_start_matches(char::is_alphabetic).parse().unwrap_or(0);
        c >= 13 && (hidden.contains(&c) || r > 21)
    };
    if let Some(grid) = ws.child_mut("sheetData") {
        for row in grid.elements_mut() {
            row.remove_attr("spans");
            row.children.retain(|n| !matches!(n, xml::Node::Element(c) if gone(c.attr("r").unwrap_or(""))));
        }
    }
    if let Some(cols) = ws.child_mut("cols") {
        cols.children.retain(|n| {
            !matches!(n, xml::Node::Element(c) if c.attr("min").and_then(|m| m.parse::<u32>().ok()).is_some_and(|m| hidden.contains(&m)))
        });
    }
    if let Some(merges) = ws.child_mut("mergeCells") {
        merges
            .children
            .retain(|n| !matches!(n, xml::Node::Element(m) if m.attr("ref").unwrap_or("").split(':').any(&gone)));
        merges.remove_attr("count");
    }
    ws.children.retain(|n| !matches!(n, xml::Node::Element(e) if e.local() == "dimension"));
    p
}

/// 원본에 없는 사무실 프린터 급지 설정(시트 rels와 bin 형식 등록)을 뺀다.
fn without_printer(mut p: BTreeMap<String, Element>) -> BTreeMap<String, Element> {
    p.remove("xl/worksheets/_rels/sheet1.xml.rels");
    if let Some(ct) = p.get_mut("[Content_Types].xml") {
        ct.children.retain(|n| !matches!(n, xml::Node::Element(e) if e.attr("Extension") == Some("bin")));
    }
    p
}

/// 차이 목록(비었으면 같다). 원본에 없는 '확인할 사원' 줄, 업체명 칸, 한 페이지 인쇄 설정은 보지 않는다.
pub fn compare(expected: &[u8], actual: &[u8]) -> Vec<String> {
    let a = without_hidden_other(without_printer(without_monthly_sheet(without_employer(without_review_rows(
        joined(parts(expected)),
    )))));
    let b = without_hidden_other(without_printer(without_monthly_sheet(without_employer(without_review_rows(
        joined(parts(actual)),
    )))));
    let mut diffs = Vec::new();
    let names_a: BTreeSet<_> = a.keys().collect();
    let names_b: BTreeSet<_> = b.keys().collect();
    if names_a != names_b {
        diffs.push(format!("구성 요소가 다름: {names_a:?} vs {names_b:?}"));
    }
    for sheet in ["xl/worksheets/sheet1.xml", "xl/worksheets/guide.xml"] {
        let (Some(x), Some(y)) = (a.get(sheet), b.get(sheet)) else {
            diffs.push(format!("{sheet} 없음"));
            continue;
        };
        let (cx, cy) = (cells(x), cells(y));
        for k in cx.keys().chain(cy.keys()).collect::<BTreeSet<_>>() {
            if cx.get(k) != cy.get(k) {
                diffs.push(format!("{sheet} {k}: 기대 {:?} / 실제 {:?}", cx.get(k), cy.get(k)));
            }
        }
        let (sx, sy) = (sheet_shape(x), sheet_shape(y));
        if sx != sy {
            diffs.push(format!("{sheet} 모양: 기대 {sx:?} / 실제 {sy:?}"));
        }
        let rows = |s: &Element| -> Vec<BTreeMap<String, String>> {
            // [PAY-D08]
            let rows = s.child("sheetData").map(|d| d.children_named("row").map(attrs).collect::<Vec<_>>());
            rows.unwrap_or_default()
                .into_iter()
                .map(|mut a| {
                    a.remove("ht");
                    a.remove("customHeight");
                    a
                })
                .collect()
        };
        if rows(x) != rows(y) {
            diffs.push(format!("{sheet} 행 속성: 기대 {:?} / 실제 {:?}", rows(x), rows(y)));
        }
    }
    let wb = |p: &BTreeMap<String, Element>| {
        let w = &p["xl/workbook.xml"];
        let sheets: Vec<_> = w.descendants("sheet").into_iter().map(attrs).collect();
        (sheets, w.child("calcPr").map(attrs))
    };
    if wb(&a) != wb(&b) {
        diffs.push(format!("통합 문서: 기대 {:?} / 실제 {:?}", wb(&a), wb(&b)));
    }
    for part in ["xl/_rels/workbook.xml.rels", "[Content_Types].xml"] {
        let set = |p: &BTreeMap<String, Element>| p[part].elements().map(attrs).collect::<BTreeSet<_>>();
        if set(&a) != set(&b) {
            diffs.push(format!("{part}: 기대 {:?} / 실제 {:?}", set(&a), set(&b)));
        }
    }
    diffs
}
