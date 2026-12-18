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

/// 원본에 없는 '확인할 사원' 줄(작성 안내 맨 끝)을 뺀다.
fn without_review_rows(mut p: BTreeMap<String, Element>) -> BTreeMap<String, Element> {
    if let Some(guide) = p.get_mut("xl/worksheets/guide.xml")
        && let Some(data) = guide.child_mut("sheetData")
    {
        data.children.retain(|n| match n {
            xml::Node::Element(row) => {
                row.children_named("c").next().map(|c| c.text()) != Some(payroll::REVIEW_KEY.to_string())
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
    let a = without_printer(without_monthly_sheet(without_employer(without_review_rows(parts(expected)))));
    let b = without_printer(without_monthly_sheet(without_employer(without_review_rows(parts(actual)))));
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
            // 행 높이는 원본과 일부러 다르다: 출력물에 정정값을 손으로 적도록 월별~총계 줄을 높인다(2026-12-18).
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
