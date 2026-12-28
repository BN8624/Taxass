//! 원본 Payroll(C#)과의 비교. `fixtures/<묶음>`의 가짜 원천 자료를 원본이 처리한 결과
//! (`expected.xlsx` 또는 `expected-error.txt`, tools/payroll-parity로 생성)와 Rust 결과를 맞춘다.
#![allow(clippy::needless_range_loop)]

mod support;

use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn inputs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "xlsx") && p.file_name().unwrap() != "expected.xlsx")
        .collect();
    v.sort();
    v
}

/// 원본 `--generate`와 같은 순서: 모든 파일을 읽은 뒤 집계한다.
fn generate(dir: &Path) -> Result<Vec<u8>, String> {
    let sources = inputs(dir).iter().map(|p| payroll::Sheet::read(p)).collect::<Result<Vec<_>, _>>()?;
    let ledger = payroll::Ledger::build(&sources)?;
    payroll::workbook_bytes(&ledger)
}

#[test]
fn every_fixture_matches_original() {
    let mut checked = 0;
    let mut dirs: Vec<PathBuf> =
        std::fs::read_dir(fixtures()).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    for dir in dirs {
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let result = generate(&dir);
        if let Ok(expected) = std::fs::read(dir.join("expected.xlsx")) {
            let actual = result.unwrap_or_else(|e| panic!("{name}: 원본은 성공했는데 오류: {e}"));
            let diffs = support::compare(&expected, &actual);
            assert!(diffs.is_empty(), "{name}: 원본과 다름\n{}", diffs.join("\n"));
        } else {
            let expected = std::fs::read_to_string(dir.join("expected-error.txt")).unwrap();
            let err = result.err().unwrap_or_else(|| panic!("{name}: 원본은 오류인데 결과가 나옴"));
            assert_eq!(err, expected.trim_end(), "{name}: 오류 문구");
        }
        checked += 1;
    }
    assert!(checked >= 6, "비교한 묶음 {checked}개");
}

#[test]
fn comparator_notices_differences() {
    let a = std::fs::read(fixtures().join("full/expected.xlsx")).unwrap();
    let b = std::fs::read(fixtures().join("payroll_only/expected.xlsx")).unwrap();
    assert!(!support::compare(&a, &b).is_empty());
    assert!(support::compare(&a, &a).is_empty());
}

fn ledger(dir: &str) -> payroll::Ledger {
    let sources: Vec<_> = inputs(&fixtures().join(dir)).iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
    payroll::Ledger::build(&sources).unwrap()
}

#[test]
fn employees_to_check_are_flagged() {
    use payroll::Flag;
    let l = ledger("full");
    let flags = |code: &str| l.employees.iter().find(|e| e.code == code).unwrap().flags();
    assert_eq!(flags("101"), vec![]);
    assert_eq!(flags("102"), vec![], "환급하며 퇴사한 경우는 확인할 것이 없다");
    assert_eq!(flags("103"), vec![Flag::LeftWithoutRefund(8)]);
    assert_eq!(flags("104"), vec![Flag::DecemberRefund]);
    assert_eq!(flags("105"), vec![Flag::ZeroPay(vec![6, 7])]);
    assert_eq!(flags("106"), vec![Flag::RefundThenStayed(2)]);
    assert_eq!(l.employees.iter().find(|e| e.code == "103").unwrap().inferred_exit, Some(8));
}

#[test]
fn guide_ends_with_employees_to_check() {
    let l = ledger("full");
    let guide = payroll::guide_lines(&l);
    let notes: Vec<&str> = guide.iter().filter(|(k, _)| k == payroll::REVIEW_KEY).map(|(_, v)| v.as_str()).collect();
    // 급여대장에 처음 나온 순서(104는 3월 입사)
    assert_eq!(
        notes,
        [
            "103 가상삼 · 8월 이후 환급 없이 대장에서 빠짐 → 8월 퇴사로 집계(휴직이면 8월 G·H열 확인)",
            "105 가상오 · 6월, 7월 지급액 0원 → 그 달 급여 인원에서 제외(B열)",
            "106 가상육 · 2월 환급 후에도 계속 등재 → 환급 세액을 2월 급여 세액에 포함(E·F열)",
            "104 가상사 · 12월 환급 → 12월 퇴사로 집계(연말정산 환급이면 12월 G~J열과 H22·H23 확인)",
        ]
    );
    // 맨 끝에 붙는다(원본 줄의 위치는 그대로).
    let first = guide.iter().position(|(k, _)| k == payroll::REVIEW_KEY).unwrap();
    assert!(guide[first..].iter().all(|(k, _)| k == payroll::REVIEW_KEY));

    // 급여대장만 있는 사업장: 4월에 환급 없이 빠진 사원
    let station = payroll::guide_lines(&ledger("payroll_only"));
    assert!(station.iter().any(|(k, v)| k == payroll::REVIEW_KEY && v.contains("4월 이후 환급 없이")));
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut z.by_name(name).unwrap(), &mut text).unwrap();
    text
}

/// 시트의 셀 주소 → (수식, 값 또는 글자)
fn cells(bytes: &[u8], name: &str) -> std::collections::BTreeMap<String, (String, String)> {
    let sheet = payroll::xml::parse(part(bytes, name).as_bytes()).unwrap();
    let shared: Vec<String> = payroll::xml::parse(part(bytes, "xl/sharedStrings.xml").as_bytes())
        .unwrap()
        .children_named("si")
        .map(|si| si.text())
        .collect();
    let mut out = std::collections::BTreeMap::new();
    for c in sheet.descendants("c") {
        let f = c.child("f").map(|f| f.text()).unwrap_or_default();
        let mut v = c.child("v").map(|v| v.text()).or_else(|| c.child("is").map(|i| i.text())).unwrap_or_default();
        if c.attr("t") == Some("s") {
            v = shared[v.parse::<usize>().unwrap()].clone();
        }
        out.insert(c.attr("r").unwrap().to_string(), (f, v));
    }
    out
}

fn value(cells: &std::collections::BTreeMap<String, (String, String)>, a: &str) -> String {
    cells.get(a).map(|(_, v)| v.clone()).unwrap_or_default()
}

const SHEET: &str = "xl/worksheets/sheet1.xml";
const OTHER: &str = "일용·사업·기타";
const EXITS_SHEET: &str = "퇴직소득";

type Cells = std::collections::BTreeMap<String, (String, String)>;

fn sheet_names(bytes: &[u8]) -> Vec<String> {
    payroll::xml::parse(part(bytes, "xl/workbook.xml").as_bytes())
        .unwrap()
        .descendants("sheet")
        .into_iter()
        .filter_map(|s| s.attr("name").map(String::from))
        .filter(|n| n != "작성 안내")
        .collect()
}

/// 이름이 `name`인 결과 시트 파일
fn sheet_path(bytes: &[u8], name: &str) -> String {
    let i = sheet_names(bytes).iter().position(|n| n == name).unwrap_or_else(|| panic!("{name} 시트 없음"));
    format!("xl/worksheets/sheet{}.xml", i + 1)
}

/// 급여 시트에 다른 소득 시트를 원래 열(M열부터)로 되돌려 붙인 칸. 다른 소득 시트의 A열이 급여 A열과 같으면
/// 그 A열은 급여 월 이름표라 빼고 B열부터가 M열이다. 다르면 A열이 첫 묶음 앞 월 열(M열)이다.
fn joined_cells(bytes: &[u8]) -> Cells {
    let names = sheet_names(bytes);
    let salary = names
        .iter()
        .position(|n| n == "반기별" || n == "월별")
        .map(|i| cells(bytes, &format!("xl/worksheets/sheet{}.xml", i + 1)));
    let mut out = salary.clone().unwrap_or_default();
    let Some(i) = names.iter().position(|n| n == OTHER) else { return out };
    let other = cells(bytes, &format!("xl/worksheets/sheet{}.xml", i + 1));
    let labels = |m: &Cells| (7..=18).map(|r| value(m, &format!("A{r}"))).collect::<Vec<_>>();
    let keep_a = salary.as_ref().is_none_or(|s| labels(s) == labels(&other));
    let shift = if keep_a { 11 } else { 12 };
    let re = regex::Regex::new(r"\b(\$?)([A-Z]{1,3})(\$?)(\d+)\b").unwrap();
    let moved = |s: &str| {
        re.replace_all(s, |c: &regex::Captures| {
            let i = payroll::source::col_index(&c[2]);
            format!("{}{}{}{}", &c[1], payroll::source::col_name(i + shift), &c[3], &c[4])
        })
        .into_owned()
    };
    for (a, (f, v)) in other {
        if keep_a && payroll::source::col_index(&a) == 1 {
            continue;
        }
        out.insert(moved(&a), (moved(&f), v));
    }
    out
}

/// 퇴직소득 시트의 칸(A열 월, B열 성명, C열 인원수, D~F열 금액)
fn exit_cells(bytes: &[u8]) -> Cells {
    cells(bytes, &sheet_path(bytes, EXITS_SHEET))
}

/// 중도퇴사자 목록의 열 문자(월·성명·인원수·퇴직소득·퇴직소득세·퇴직지방세). 표 오른쪽, 4행 제목, 5행 머리글, 6행부터 사람.
fn exit_cols(cells: &std::collections::BTreeMap<String, (String, String)>) -> Vec<String> {
    let index = |a: &str| a.bytes().fold(0usize, |n, b| n * 26 + usize::from(b - b'A' + 1));
    let name = |mut n: usize| {
        let mut s = String::new();
        while n > 0 {
            s.insert(0, char::from(b'A' + ((n - 1) % 26) as u8));
            n = (n - 1) / 26;
        }
        s
    };
    let first = cells
        .iter()
        .find(|(a, (_, v))| a.trim_start_matches(char::is_alphabetic) == "5" && v == "성명")
        .map(|(a, _)| index(a.trim_end_matches(|c: char| c.is_ascii_digit())) - 1)
        .expect("중도퇴사자 목록 머리글");
    (first..first + 6).map(name).collect()
}

#[test]
fn employer_name_in_a1() {
    let l = ledger("full");
    assert_eq!((l.employer.as_str(), l.year), ("가상상사", 2024));
    let bytes = payroll::workbook_bytes(&l).unwrap();
    let text = part(&bytes, SHEET);
    assert!(text.contains(r#"<c r="A1" t="inlineStr"><is><t>가상상사</t></is></c>"#));
    // 병합하지 않고 A열 너비를 업체명에 맞춘다(짧으면 양식 너비 9, 아주 길면 24까지).
    assert!(!text.contains(r#"<mergeCell ref="A1:B1" />"#));
    let a_width = |l: &payroll::Ledger| {
        let text = part(&payroll::workbook_bytes(l).unwrap(), SHEET);
        let col = &text[text.find(r#"<col min="1" max="1""#).unwrap()..];
        let w = &col[col.find("width=\"").unwrap() + 7..];
        w[..w.find('"').unwrap()].to_string()
    };
    assert_eq!(a_width(&l), "9");
    let mut long = l.clone();
    long.employer = "주식회사 가상상사 본점".into();
    assert_eq!(a_width(&long), "22.75");
    long.employer = "주식회사 가상상사 아주 긴 이름의 본점".into();
    assert_eq!(a_width(&long), "24");
}

#[test]
fn one_result_sheet_per_filing_cycle() {
    // 반기 신고(기본): 반기별(급여)·다른 소득 시트와 작성 안내. 값이 있는 시트만 만든다.
    let half = ledger("full");
    assert!(half.semiannual);
    let half_bytes = payroll::workbook_bytes(&half).unwrap();
    assert_eq!(sheet_names(&half_bytes), ["반기별", OTHER]);
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(half_bytes.clone())).unwrap();
    assert!(z.by_name("xl/worksheets/sheet3.xml").is_err());
    assert!(
        part(&half_bytes, "docProps/app.xml")
            .contains("<vt:lpstr>반기별</vt:lpstr><vt:lpstr>일용·사업·기타</vt:lpstr><vt:lpstr>작성 안내</vt:lpstr>")
    );
    assert_eq!(sheet_names(&payroll::workbook_bytes(&ledger("payroll_only")).unwrap()), ["반기별"]);

    // 월별 신고: 반기 소계 없이 1~12월(7~18행), 총계 19행, 연말 대조 20~25행
    let mut monthly = ledger("full");
    monthly.semiannual = false;
    let month_bytes = payroll::workbook_bytes(&monthly).unwrap();
    assert!(part(&month_bytes, "xl/workbook.xml").contains(r#"name="월별""#));
    let h = joined_cells(&half_bytes);
    let m = joined_cells(&month_bytes);
    for c in ["B", "C", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "Q", "R", "U", "V", "W", "X"] {
        for month in 1..=12 {
            let half_row = if month <= 6 { month + 6 } else { month + 7 };
            assert_eq!(value(&m, &format!("{c}{}", month + 6)), value(&h, &format!("{c}{half_row}")), "{c} {month}월");
        }
    }
    for c in ["B", "C", "D", "E", "F", "G", "H", "I", "J"] {
        for (month_row, half_row) in [(19, 21), (20, 22), (21, 23), (22, 24), (23, 25), (24, 26), (25, 27)] {
            assert_eq!(value(&m, &format!("{c}{month_row}")), value(&h, &format!("{c}{half_row}")), "{c}{half_row}");
        }
    }
    // 신고서(계산)는 매월 지급액 - 미제출비과세
    for row in 7..=18 {
        let n = |a: &str| value(&m, &format!("{a}{row}")).parse::<i64>().unwrap_or(0);
        assert_eq!(n("D"), n("C") - n("L"), "D{row}");
        assert_eq!(m[&format!("D{row}")].0, format!("C{row}-L{row}"));
    }
    assert_eq!(m["C19"].0, "SUM(C7:C18)");
    assert_eq!(value(&m, "A19"), "총계");
    assert_eq!(value(&m, "A20"), "계속제비");
    assert_eq!(value(&m, "A25"), "계");
    assert!(!m.contains_key("A26"));
    // 원본이 만들던 월별 시트(반기별 시트를 참조하던 표)와 값이 같다(D열 제외).
    let original = std::fs::read(fixtures().join("full/expected.xlsx")).unwrap();
    let o = cells(&original, "xl/worksheets/sheet2.xml");
    for (a, (_, v)) in &o {
        let row: usize = a.trim_start_matches(|ch: char| ch.is_alphabetic()).parse().unwrap();
        if (7..=19).contains(&row) && !a.starts_with('D') && !a.starts_with('A') && !v.is_empty() {
            assert_eq!(&value(&m, a), v, "{a}");
        }
    }
}

#[test]
fn print_on_one_or_two_landscape_pages() {
    // 결과 시트마다 A4 가로 한 쪽, 배율은 모두 66%다. 쪽 나누기와 반복 열은 쓰지 않는다.
    let only = payroll::workbook_bytes(&ledger("payroll_only")).unwrap();
    let text = part(&only, SHEET);
    assert!(!text.contains("fitToPage"));
    assert!(text.contains(r#"orientation="landscape""#) && text.contains(r#"scale="66""#));
    assert!(!text.contains("colBreaks"));
    assert!(!part(&only, "xl/workbook.xml").contains("Print_Titles"));

    for semiannual in [true, false] {
        let mut l = ledger("full");
        l.semiannual = semiannual;
        let full = payroll::workbook_bytes(&l).unwrap();
        for name in sheet_names(&full) {
            let text = part(&full, &sheet_path(&full, &name));
            assert!(!text.contains("fitToPage") && !text.contains("colBreaks"), "{name}");
            assert!(text.contains(r#"orientation="landscape""#) && text.contains(r#"scale="66""#), "{name}");
        }
        assert!(!part(&full, "xl/workbook.xml").contains("definedName"));
    }
}

#[test]
fn daily_rows_without_id_are_told_apart_by_name() {
    let mut sources: Vec<_> =
        inputs(&fixtures().join("full")).iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
    let with_id = payroll::Ledger::build(&sources).unwrap();
    // 주민등록번호를 비워 내려받은 일용직 자료
    let daily = sources.iter_mut().find(|s| s.kind == payroll::DAILY).unwrap();
    let id = daily.header(1, "주민등록번호");
    for (_, row) in daily.rows.iter_mut().filter(|(r, _)| **r > 2) {
        for cell in row.iter_mut().filter(|(c, _)| *c == id) {
            cell.1.clear();
        }
    }
    let without_id = payroll::Ledger::build(&sources).unwrap();
    for m in 1..=12 {
        assert_eq!(with_id.v[m][13..=16], without_id.v[m][13..=16], "{m}월");
    }
    assert!(without_id.notes.iter().any(|n| n.contains("식별번호가 없는 행은 성명으로 구분")));
}

fn sheet_of(kind: &'static str, header: &[&str], rows: &[&[&str]]) -> payroll::Sheet {
    let mut map = std::collections::BTreeMap::new();
    let row = |values: &[&str]| -> Vec<(u32, String)> {
        values.iter().enumerate().filter(|(_, v)| !v.is_empty()).map(|(i, v)| (i as u32 + 1, v.to_string())).collect()
    };
    map.insert(1, row(header));
    for (i, r) in rows.iter().enumerate() {
        map.insert(i as u32 + 2, row(r));
    }
    payroll::Sheet {
        path: format!("{kind}.xlsx").into(),
        kind,
        month: 0,
        payroll_year: 0,
        employer: String::new(),
        date1904: false,
        rows: map,
    }
}

fn exit_list(rows: &[&[&str]]) -> payroll::Sheet {
    sheet_of(payroll::EXITS, &["Code", "사원명", "완료"], rows)
}

fn retirement_list(rows: &[&[&str]]) -> payroll::Sheet {
    sheet_of(
        payroll::RETIREMENT,
        &["구분", "", "Code", "사원명", "지급년월", "퇴직금지급총액", "퇴직금", "소득세", "지방소득세"],
        rows,
    )
}

fn full_with(extra: Vec<payroll::Sheet>) -> payroll::Ledger {
    let mut sources: Vec<_> =
        inputs(&fixtures().join("full")).iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
    sources.extend(extra);
    payroll::Ledger::build(&sources).unwrap()
}

#[test]
fn matching_never_overrides_conflicting_codes_or_ambiguous_names() {
    // 사원코드가 빈 줄(맨 아래 합계 줄 등)은 퇴사자가 아니다.
    let exits = exit_list(&[&["999", "가상이"], &["103", "가상삼"], &["", "동명이인"]]);
    let retirement = retirement_list(&[
        &["근로", "퇴직", "102", "가상이", "", "", "120"],
        &["근로", "퇴직", "103", "가상삼", "", "", "230"],
        &["근로", "퇴직", "991", "동명이인", "", "", "340"],
    ]);
    let l = full_with(vec![exits, retirement]);
    assert_eq!(l.exits.len(), 2);
    assert!(!l.exits.iter().any(|x| x.name == "동명이인"));
    let conflict = l.exits.iter().find(|x| x.code == "999").unwrap();
    assert_eq!(conflict.employee, None);
    assert_eq!(conflict.retirement, None);
    assert_eq!(l.retirement_unmatched.len(), 2);
    let unique = l.exits.iter().find(|x| x.name == "가상삼").unwrap();
    assert_eq!(unique.month, Some(8));
    assert_eq!(unique.retirement, Some([230, 0, 0]));
}

#[test]
fn one_exit_cannot_collect_two_namesakes_retirement_pay() {
    // 이름이 같아도 사원코드가 다른 퇴직소득은 붙이지도 합치지도 않는다.
    let exits = exit_list(&[&["780", "가상동명"]]);
    let retirement = retirement_list(&[
        &["근로", "퇴직", "781", "가상동명", "", "", "100"],
        &["근로", "퇴직", "782", "가상동명", "", "", "200"],
    ]);
    let l = full_with(vec![exits, retirement]);
    assert_eq!(l.exits[0].retirement, None);
    assert_eq!(l.retirement_unmatched.len(), 2);
}

#[test]
fn exit_list_with_month_and_half_totals_and_retirement_pay() {
    // 가짜 자료의 추정 퇴사: 102 5월, 103 8월, 104 12월. 101은 12월까지 다니므로 목록과 다르다.
    let exits = exit_list(&[
        &["999", "없는사람", "완료/마감"],
        &["104", "가상사", "완료/마감"],
        &["101", "가상일", "완료/마감"],
        &["103", "가상삼", "완료/마감"],
        &["102", "가상이", "완료/마감"],
    ]);
    let retirement = retirement_list(&[
        &["근로", "퇴직", "102", "가상이", "2024-05", "1000000", "1000000", "10000", "1000"],
        &["근로", "퇴직", "104", "가상사", "2024-12", "2000000", "2000000", "20000", "2000"],
        &["근로", "퇴직", "101", "가상일", "2024-12", "500000", "500000", "0", "0"],
        &["근로", "퇴직", "888", "모르는사람", "2024-12", "300000", "300000", "0", "0"],
        &["", "순인원(총인원):4명(4명)", "", "", "", "3,800,000", "3,800,000", "30,000", "3,000"],
    ]);
    let l = full_with(vec![exits, retirement]);

    let bytes = payroll::workbook_bytes(&l).unwrap();
    assert_eq!(sheet_names(&bytes), ["반기별", OTHER, EXITS_SHEET]);
    let c = exit_cells(&bytes);
    // 퇴직소득 시트 A열부터: 4행 제목, 5행 머리글, 6행부터 퇴사월(줄마다)·성명·퇴직금·퇴직소득세·퇴직지방소득세.
    // 월계·반기 계는 성명 열 이름표와 인원수 열 인원.
    let x = exit_cols(&c);
    assert_eq!(x, ["A", "B", "C", "D", "E", "F"]);
    assert_eq!(value(&c, "A4"), "퇴직소득");
    let header: Vec<String> = x.iter().map(|a| value(&c, &format!("{a}5"))).collect();
    assert_eq!(header, ["월", "성명", "인원수", "퇴직소득", "퇴직소득세", "퇴직지방세"]);
    let row = |r: usize| -> Vec<String> { x.iter().map(|a| value(&c, &format!("{a}{r}"))).collect() };
    let expect: [(usize, [&str; 6]); 8] = [
        (6, ["5", "가상이", "", "1000000", "10000", "1000"]),
        (7, ["", "계", "1", "1000000", "10000", "1000"]),
        (8, ["8", "가상삼", "", "", "", ""]),
        (9, ["12", "가상사", "", "2000000", "20000", "2000"]),
        (10, ["12", "가상일", "", "500000", "0", "0"]),
        (11, ["", "월계", "2", "2500000", "20000", "2000"]),
        (12, ["", "계", "3", "2500000", "20000", "2000"]),
        (13, ["?", "없는사람", "", "", "", ""]),
    ];
    for (r, want) in expect {
        assert_eq!(row(r), want, "{r}행");
    }
    assert!(row(14).iter().all(String::is_empty));
    assert_eq!(c["D11"].0, "SUM(D9,D10)");
    assert_eq!(c["D12"].0, "SUM(D8,D9,D10)");
    let text = part(&bytes, &sheet_path(&bytes, EXITS_SHEET));
    assert!(text.contains(r#"<dimension ref="A1:F13" />"#));
    // 금액 칸은 값이 없어도 회계 서식
    assert!(text.contains(r#"<c r="D8" s="4" />"#), "{}", &text[text.find(r#"r="D8""#).unwrap() - 5..][..60]);
    assert!(!part(&bytes, SHEET).contains("퇴직소득"), "급여 시트에는 퇴직소득 목록이 없다");

    // 다르면 알린다: 목록에만 있는 사원, 급여대장에 없는 사원, 목록에 없는 퇴직소득
    let notes = l.review_notes([22, 23]).join("\n");
    assert!(notes.contains("101 가상일 · 중도퇴사자 목록에 있지만 급여대장으로는 퇴사로 보지 않아"), "{notes}");
    assert!(notes.contains("999 없는사람 · 중도퇴사자 목록에 있지만 급여대장에서 찾지 못했습니다"), "{notes}");
    assert!(notes.contains("888 모르는사람 · 퇴직소득 자료에 있지만 중도퇴사자 목록에 없어"), "{notes}");
    assert!(!notes.contains("목록에 없습니다."), "{notes}");

    // 월별 신고: 반기 계 없이 같은 자리(4행 제목, 5행 머리글, 6행부터)
    let mut monthly = l.clone();
    monthly.semiannual = false;
    let c = exit_cells(&payroll::workbook_bytes(&monthly).unwrap());
    let x = exit_cols(&c);
    assert_eq!(value(&c, &format!("{}4", x[0])), "퇴직소득");
    let lines: Vec<(String, String)> =
        (6..=11).map(|r| (value(&c, &format!("{}{r}", x[0])), value(&c, &format!("{}{r}", x[1])))).collect();
    let want = [("5", "가상이"), ("8", "가상삼"), ("12", "가상사"), ("12", "가상일"), ("", "월계"), ("?", "없는사람")];
    assert_eq!(lines, want.map(|(a, b)| (a.to_string(), b.to_string())));
    assert_eq!(value(&c, &format!("{}10", x[2])), "2");
}

#[test]
fn deferred_pay_exit_list_halves_follow_the_salary_table() {
    // 익월지급이면 급여 표처럼 1~5월 계, 6~11월 계, 12월은 계 없이 따로(다음 해 상반기 신고분)
    let exits = exit_list(&[
        &["104", "가상사", "완료/마감"],
        &["101", "가상일", "완료/마감"],
        &["103", "가상삼", "완료/마감"],
        &["102", "가상이", "완료/마감"],
    ]);
    let mut l = full_with(vec![prior_december(), exits]);
    l.deferred = true;
    let c = exit_cells(&payroll::workbook_bytes(&l).unwrap());
    let x = exit_cols(&c);
    let lines: Vec<[String; 3]> = (6..=13).map(|r| [0, 1, 2].map(|i| value(&c, &format!("{}{r}", x[i])))).collect();
    let want = [
        ["5", "가상이", ""],
        ["", "계", "1"],
        ["8", "가상삼", ""],
        ["", "계", "1"],
        ["12", "가상사", ""],
        ["12", "가상일", ""],
        ["", "월계", "2"],
        ["", "", ""],
    ];
    assert_eq!(lines, want.map(|r| r.map(String::from)));
    let guide = payroll::guide_lines(&l);
    assert!(
        guide.iter().any(|(k, v)| k == "중도퇴사자" && v.contains("반기 계는 급여 표처럼 1~5월·6~11월로 묶고 12월")),
        "{guide:?}"
    );
}

#[test]
fn inferred_exit_missing_from_list_is_reported() {
    // 104(12월 환급 퇴사)를 목록에서 빼면 알린다. 퇴직소득 자료가 없으면 금액은 빈칸이다.
    let l = full_with(vec![exit_list(&[&["102", "가상이", "완료/마감"], &["103", "가상삼", "완료/마감"]])]);
    let notes = l.review_notes([22, 23]).join("\n");
    assert!(
        notes.contains(
            "104 가상사 · 급여대장으로는 12월 퇴사로 보아 중도퇴사(G~J열)에 넣었지만 중도퇴사자 목록에 없습니다."
        ),
        "{notes}"
    );
    assert_eq!(notes.matches("중도퇴사자 목록").count(), 1, "{notes}");
    let c = exit_cells(&payroll::workbook_bytes(&l).unwrap());
    let x = exit_cols(&c);
    let col = |i: usize| -> Vec<String> { (6..=9).map(|r| value(&c, &format!("{}{r}", x[i]))).collect() };
    assert_eq!(col(0), ["5", "", "8", ""]);
    assert_eq!(col(1), ["가상이", "계", "가상삼", "계"]);
    assert_eq!(col(3), ["", "", "", ""]);
}

#[test]
fn no_exit_list_means_no_exit_notes() {
    let notes = ledger("full").review_notes([22, 23]).join("\n");
    assert!(!notes.contains("중도퇴사자 목록"), "{notes}");
}

#[test]
fn zero_headcounts_show_dash_like_amounts() {
    // 인원수 열(B·G·M·Q·U)도 금액처럼 회계 서식(0은 -, 음수는 괄호)이다. 값 0이 남아야 반기·총계 수식(COUNT=6)이 맞는다.
    let l = ledger("full");
    let bytes = payroll::workbook_bytes(&l).unwrap();
    let styles = part(&bytes, "xl/styles.xml");
    let xfs = &styles[styles.find("<cellXfs").unwrap()..];
    let fourth = xfs.match_indices("<xf ").nth(3).unwrap().0;
    assert!(xfs[fourth..].starts_with(r#"<xf numFmtId="176""#), "{}", &xfs[fourth..fourth + 80]);
    // 결과의 회계 서식은 음수를 괄호로 감싼다.
    assert!(styles.contains(r#"<numFmt numFmtId="176" formatCode="_-* #,##0_)_-;_-* (#,##0)_-;"#), "{styles}");
    // 다른 소득 시트는 A열(월) 다음 B열부터가 원래 M열이다.
    let other = part(&bytes, &sheet_path(&bytes, OTHER));
    for (sheet, cols) in [(part(&bytes, SHEET), ["B", "G"].as_slice()), (other, ["B", "F", "J"].as_slice())] {
        for col in cols {
            for r in 7..=21 {
                let at = sheet.find(&format!(r#"<c r="{col}{r}""#)).unwrap_or_else(|| panic!("{col}{r}"));
                assert!(sheet[at..].split('>').next().unwrap().contains(r#"s="3""#), "{col}{r}");
            }
        }
    }
}

/// 익월지급용 전년도 12월 급여대장(가짜: 2024년 12월 대장을 2023년 12월로)
fn prior_december() -> payroll::Sheet {
    let mut s = payroll::Sheet::read(&fixtures().join("full").join("가상상사-202412.xlsx")).unwrap();
    s.payroll_year = 2023;
    s
}

#[test]
fn deferred_pay_lays_out_salary_by_attribution_month() {
    let mut l = full_with(vec![prior_december()]);
    assert!(l.has_prior_december());
    // 당월지급이면 전년도 12월 대장은 쓰지 않는다.
    let plain = full_with(vec![]);
    assert_eq!(
        part(&payroll::workbook_bytes(&l).unwrap(), SHEET),
        part(&payroll::workbook_bytes(&plain).unwrap(), SHEET)
    );

    l.deferred = true;
    let bytes = payroll::workbook_bytes(&l).unwrap();
    let c = joined_cells(&bytes);
    // 급여(A~L): 4행 전년 12월, 7~11행 1~5월, 12행 계, 13~18행 6~11월, 19행 계, 20행 12월, 21행 총계
    assert_eq!(value(&c, "A4"), "12");
    assert_eq!(value(&c, "C4"), l.v[0][3].unwrap().to_string());
    assert_eq!(c["E4"].0, format!("IF(ISNUMBER(I4),{}-I4,\"\")", l.net[0][0].unwrap()));
    let a: Vec<String> = (7..=21).map(|r| value(&c, &format!("A{r}"))).collect();
    let want = ["1", "2", "3", "4", "5", "계", "6", "7", "8", "9", "10", "11", "계", "12", "총계"];
    assert_eq!(a, want);
    assert_eq!(value(&c, "C13"), l.v[6][3].unwrap().to_string());
    assert_eq!(value(&c, "C20"), l.v[12][3].unwrap().to_string());
    assert_eq!(c["C12"].0, "SUM(C7:C11)");
    assert_eq!(c["B19"].0, "IF(COUNT(B13:B18)=6,SUM(B13:B18),\"\")");
    assert_eq!(c["E12"].0, "IF(COUNT(E7:E11)=5,SUM(E7:E11),\"\")");
    assert_eq!(c["C21"].0, "IF(COUNT(C12,C19,C20)=3,SUM(C12,C19,C20),\"\")");
    // 4행(전년 12월)은 계·총계에 넣지 않는다.
    assert_eq!(value(&c, "C21"), l.annual(3).to_string());
    // 신고서(D): 계(1~5월)·계(6~11월)·12월에 C−L. 6월 행(13)은 비운다.
    assert_eq!(c["D12"].0, "C12-L12");
    assert_eq!(c["D19"].0, "C19-L19");
    assert_eq!(c["D20"].0, "C20-L20");
    assert_eq!(value(&c, "D13"), "");
    let reported = l.annual(3) - l.annual(12);
    assert_eq!(value(&c, "D21"), reported.to_string());

    // 일용직·사업·기타소득은 지급월 1~6월·7~12월 그대로 N~Y열로 밀리고, 앞의 M열에 월 이름
    let m: Vec<String> = (7..=21).map(|r| value(&c, &format!("M{r}"))).collect();
    let want = ["1", "2", "3", "4", "5", "6", "계", "7", "8", "9", "10", "11", "12", "계", "총계"];
    assert_eq!(m, want);
    assert_eq!(value(&c, "M5"), "월");
    assert_eq!(value(&c, "N5"), "일용직");
    assert_eq!(value(&c, "V5"), "기타소득");
    assert_eq!(value(&c, "N7"), l.v[1][13].unwrap().to_string());
    assert_eq!(value(&c, "N12"), l.v[6][13].unwrap().to_string());
    assert_eq!(c["N13"].0, "IF(COUNT(N7:N12)=6,SUM(N7:N12),\"\")");
    assert_eq!(c["Y21"].0, "IF(COUNT(Y13,Y20)=2,SUM(Y13,Y20),\"\")");
    // 다른 소득 시트는 제 월 열이 A열이다(급여 A열의 월과 행이 달라 급여 이름표는 두지 않는다).
    let sheet = part(&bytes, &sheet_path(&bytes, OTHER));
    assert!(sheet.contains(r#"<mergeCell ref="A5:A6" />"#));
    assert!(sheet.contains(r#"<mergeCell ref="B5:C5" />"#));
    assert!(sheet.contains(r#"<dimension ref="A1:M21" />"#));
    assert!(sheet.contains(r#"<c r="A1" t="inlineStr"><is><t>가상상사</t></is></c>"#), "업체명");
    let guide = payroll::guide_lines(&l);
    assert!(guide.iter().any(|(k, v)| k == "지급 시기" && v.contains("4행 전년도 12월")), "{guide:?}");
    assert!(guide.iter().any(|(k, v)| k == "입력 내역" && v.contains("월별 급여대장 12개 + 2023년 12월")), "{guide:?}");
}

#[test]
fn deferred_pay_needs_prior_december_and_semiannual_filing() {
    let mut l = full_with(vec![]);
    l.deferred = true;
    let err = payroll::workbook_bytes(&l).unwrap_err();
    assert!(err.contains("전년도 12월 급여대장(가상상사-202312.xlsx)"), "{err}");
    let mut l = full_with(vec![prior_december()]);
    l.deferred = true;
    l.semiannual = false;
    assert_eq!(payroll::workbook_bytes(&l).unwrap_err(), "익월지급은 반기 신고에서만 집계합니다.");
}

/// 귀속년월과 지급일이 다른 건이 있는 가짜 사업소득(1월~다음 해 1월 지급분: 전년 12월 귀속 1월 지급,
/// 5월 귀속 6월 지급, 6월 귀속 6월 지급, 11월 귀속 12월 지급, 12월 귀속 다음 해 1월 지급, 다음 해 1월 귀속·지급)
fn deferred_business() -> payroll::Sheet {
    let row = |name: &'static str,
               id: &'static str,
               attributed: &'static str,
               paid: &'static str,
               amount: &'static str,
               tax: &'static str,
               local: &'static str|
     -> Vec<&'static str> {
        vec![name, "내", id, "[940600]자문/고문", attributed, paid, amount, "3.000%", "0", tax, local]
    };
    let rows = [
        row("가상갑", "800101-1******", "2023-12", "2024-01-10", "1000000", "30000", "3000"),
        row("가상을", "810101-2******", "2024-05", "2024-06-10", "2000000", "60000", "6000"),
        row("가상갑", "800101-1******", "2024-06", "2024-06-30", "500000", "15000", "1500"),
        row("가상병", "820101-1******", "2024-11", "2024-12-10", "700000", "21000", "2100"),
        row("가상병", "820101-1******", "2024-12", "2025-01-10", "800000", "24000", "2400"),
        row("가상정", "830101-1******", "2025-01", "2025-01-20", "300000", "9000", "900"),
        vec!["", "", "연간소득계", "(소득자: 5명  건수: 6)", "", "", "5,300,000", "", "", "159,000", "15,900"],
    ];
    let rows: Vec<&[&str]> = rows.iter().map(|r| r.as_slice()).collect();
    sheet_of(
        payroll::BUSINESS,
        &[
            "소득자명",
            "주민(외국인)등록번호",
            "",
            "소득구분",
            "귀속년월",
            "지급년월일",
            "지급액",
            "세율(%)",
            "학자금상환액",
            "소득세",
            "지방소득세",
        ],
        &rows,
    )
}

/// `full` 원천의 사업소득을 바꾼 장부
fn with_business(business: payroll::Sheet) -> payroll::Ledger {
    let mut sources: Vec<_> = inputs(&fixtures().join("full"))
        .iter()
        .filter(|p| !p.file_name().unwrap().to_string_lossy().starts_with("사업소득"))
        .map(|p| payroll::Sheet::read(p).unwrap())
        .collect();
    sources.push(business);
    payroll::Ledger::build(&sources).unwrap()
}

#[test]
fn income_file_without_its_total_line_asks_for_a_check() {
    let warned = |s: payroll::Sheet| {
        payroll::guide_lines(&with_business(s))
            .iter()
            .any(|(k, v)| k == payroll::CHECK_KEY && v.contains("‘연간소득계’ 줄이 없어") && v.contains("읽은 6건"))
    };
    assert!(!warned(deferred_business()));
    let mut cut = deferred_business();
    let last = *cut.rows.keys().next_back().unwrap();
    cut.rows.remove(&last);
    assert!(warned(cut));
}

#[test]
fn business_income_is_counted_by_attribution_month_with_halves_cut_at_the_filing() {
    // 전년 12월 귀속·1월 지급, 5월 귀속·6월 지급, 6월 귀속·6월 지급, 11월 귀속·12월 지급, 12월 귀속·다음 해 1월 지급:
    // 상반기 신고(지급 1~6월)는 귀속 12~6월, 하반기 신고(지급 7~12월)는 귀속 7~11월이다.
    let mut l = with_business(deferred_business());
    // 표의 값은 귀속월 기준이다(0행은 전년도 이전 귀속분).
    let amount = |m: usize| l.v[m][18];
    assert_eq!(
        (amount(0), amount(1), amount(5), amount(6), amount(11), amount(12)),
        (Some(1_000_000), Some(0), Some(2_000_000), Some(500_000), Some(700_000), Some(800_000))
    );
    assert!(l.notes.iter().any(|n| n.contains("귀속년월이 2025년인 다음 해 1월 지급분 1건은")), "{:?}", l.notes);
    assert!(l.paid_later[1].is_none(), "기타소득은 귀속과 지급이 같다");

    let bytes = payroll::workbook_bytes(&l).unwrap();
    let c = joined_cells(&bytes);
    // 사업소득 앞(Q)에 월 열: 4행 전년도, 1~6, 계, 7~11, 계, 12, 총계. 기타소득 앞(V)은 양식 배치.
    assert_eq!(value(&c, "M5"), "일용직");
    let q: Vec<String> = (4..=21).filter(|&r| r != 6).map(|r| value(&c, &format!("Q{r}"))).collect();
    let want = ["12", "월", "1", "2", "3", "4", "5", "6", "계", "7", "8", "9", "10", "11", "계", "12", "총계"];
    assert_eq!(q, want);
    let v: Vec<String> = (7..=21).map(|r| value(&c, &format!("V{r}"))).collect();
    let want = ["1", "2", "3", "4", "5", "6", "계", "7", "8", "9", "10", "11", "12", "계", "총계"];
    assert_eq!(v, want);
    assert_eq!(value(&c, "A4"), "12", "4행 이름은 A열이 맡는다");
    // 4행 전년도 귀속분(계·총계 제외), 상반기 계(13행)는 1~6월, 하반기 계(19행)는 7~11월, 20행 12월
    assert_eq!((value(&c, "R4"), value(&c, "S4")), ("1".into(), "1000000".into()));
    assert_eq!(
        (value(&c, "S11"), value(&c, "S12"), value(&c, "S18")),
        ("2000000".into(), "500000".into(), "700000".into())
    );
    assert_eq!(c["S13"].0, "IF(COUNT(S7:S12)=6,SUM(S7:S12),\"\")");
    assert_eq!(value(&c, "S13"), "2500000");
    assert_eq!(c["S19"].0, "IF(COUNT(S14:S18)=5,SUM(S14:S18),\"\")");
    assert_eq!((value(&c, "S19"), value(&c, "S20")), ("700000".into(), "800000".into()));
    assert_eq!(c["S21"].0, "IF(COUNT(S13,S19,S20)=3,SUM(S13,S19,S20),\"\")");
    assert_eq!(value(&c, "S21"), "4000000");
    assert_eq!(c["X13"].0, "IF(COUNT(X7:X12)=6,SUM(X7:X12),\"\")");
    // 다른 소득 시트에서는 A열(급여 월) 다음 B열부터가 원래 M열이다: Q → F, V → K
    let sheet = part(&bytes, &sheet_path(&bytes, OTHER));
    assert!(sheet.contains(r#"<mergeCell ref="F5:F6" />"#));
    assert!(sheet.contains(r#"<mergeCell ref="K5:K6" />"#));
    let guide = payroll::guide_lines(&l);
    let line = |key: &str, text: &str| guide.iter().any(|(k, v)| k == key && v.contains(text));
    assert!(line("사업소득 귀속월", "4건"), "{guide:?}");
    assert!(line("사업소득 귀속월", "일용·사업·기타 시트 사업소득(G~J열)"), "{guide:?}");
    assert!(line("사업소득 귀속월", "상반기 신고는 4행과 13행, 하반기 신고는 19행"), "{guide:?}");
    assert!(line("사업소득 귀속월", "다음 해 1월 지급분 1건"), "{guide:?}");
    assert!(!guide.iter().any(|(k, v)| k == payroll::CHECK_KEY && v.contains("반기가 다릅니다")), "{guide:?}");
    assert!(line("월 열", "F열은 사업소득(4행 전년도, 1~6, 계, 7~11, 계, 12, 총계)"), "{guide:?}");
    // 인원도 귀속월별로 센다(귀속과 지급이 같은 자료는 원본 문구 그대로).
    assert!(line("일용직·사업소득", "귀속월별로 소득자를"), "{guide:?}");
    assert!(line("연인원", "각 귀속월에 포함"), "{guide:?}");

    // 6월 귀속분을 7월에 줬으면 상반기 신고는 귀속 12~5월: 1~5, 계, 6~11, 계, 12
    let mut later = deferred_business();
    let date = later.need(1, "지급년월일").unwrap();
    set_cell(&mut later, 4, date, "2024-07-10");
    let c = joined_cells(&payroll::workbook_bytes(&with_business(later)).unwrap());
    assert_eq!((value(&c, "Q12"), value(&c, "Q13")), ("계".into(), "6".into()));
    assert_eq!(
        (value(&c, "S12"), value(&c, "S13"), value(&c, "S19")),
        ("2000000".into(), "500000".into(), "1200000".into())
    );

    // 한 귀속월(6월)을 두 신고에 나눠 줬으면 더 많이 준 쪽으로 끊고(같으면 익월지급 쪽: 1~5월),
    // 놓인 계와 지급 반기가 다른 건을 알린다.
    let mut split = deferred_business();
    let attributed = split.need(1, "귀속년월").unwrap();
    set_cell(&mut split, 5, attributed, "2024-06");
    set_cell(&mut split, 5, date, "2024-07-10");
    let split = with_business(split);
    assert_eq!(split.paid_later[0].as_ref().unwrap().halves, payroll::Halves::NEXT_MONTH);
    let guide = payroll::guide_lines(&split);
    let crossing: Vec<&String> = guide
        .iter()
        .filter(|(k, v)| k == payroll::CHECK_KEY && v.contains("반기가 다릅니다"))
        .map(|(_, v)| v)
        .collect();
    assert_eq!(crossing.len(), 1, "{guide:?}");
    assert!(crossing[0].contains("2024-06 귀속·2024-06-30 지급(500,000원)"), "{crossing:?}");
    // [PAY-D23] 표는 그대로 두고, 신고서에 적을 금액만 작은 표에 따로 낸다.
    let rows = split.shift_rows(false);
    let seen: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.text.as_str(), r.amounts, r.filing)).collect();
    let won = |a: i64| [Some(a), Some(a / 100 * 3), Some(a / 1000 * 3)];
    assert_eq!(
        seen,
        [
            ("사업소득", "6월 귀속 · 6/30 지급 → 상반기 신고서", won(500_000), false),
            ("상반기 신고서", "사업소득 전년도 귀속 + 상반기 계 + 500,000", won(3_500_000), true),
            ("하반기 신고서", "사업소득 하반기 계 − 500,000", won(700_000), true),
        ]
    );
    assert!(split.shift_rows(true).is_empty());
    let bytes = payroll::workbook_bytes(&split).unwrap();
    let sheets = payroll::output::preview(&bytes).unwrap();
    let marked: Vec<_> = {
        let mut m: Vec<_> = payroll::output::shift_cells(&sheets, &split.shifts()).into_iter().collect();
        m.sort_unstable();
        m.iter().map(|&(s, r, c)| sheets[s].1[r][c].0.clone()).collect()
    };
    assert_eq!(marked, ["6 *", "2", "1,200,000", "36,000", "3,600"]);
    assert!(!sheets.iter().any(|(_, s)| s.iter().flatten().any(|v| v.0.contains("신고서에") || v.0.contains("→"))));
    let xml = part(&bytes, &sheet_path(&bytes, OTHER));
    for text in ["* 귀속과 다른 반기에 지급한 건", "6월 귀속 · 6/30 지급 → 상반기 신고서", "<v>3500000</v>"]
    {
        assert!(xml.contains(text), "{text}");
    }
    let plain = part(&payroll::workbook_bytes(&l).unwrap(), &sheet_path(&bytes, OTHER));
    assert!(!plain.contains("귀속과 다른 반기에"), "그런 건이 없으면 표를 붙이지 않는다");

    // 월별 신고는 무조건 귀속월 1~12(7~18행, 19행 총계). 전년도 이전 귀속분은 넣지 않고 알린다.
    l.semiannual = false;
    let bytes = payroll::workbook_bytes(&l).unwrap();
    let c = joined_cells(&bytes);
    assert_eq!(value(&c, "Q5"), "사업소득");
    assert!(!c.contains_key("R4") && !c.contains_key("A4"), "월별 표에는 4행이 없다");
    assert_eq!((value(&c, "R7"), value(&c, "R11"), value(&c, "R12")), ("0".into(), "2000000".into(), "500000".into()));
    assert_eq!(
        (value(&c, "R17"), value(&c, "R18"), value(&c, "R19")),
        ("700000".into(), "800000".into(), "4000000".into())
    );
    let guide = payroll::guide_lines(&l);
    assert!(
        guide
            .iter()
            .any(|(k, v)| k == payroll::CHECK_KEY && v.contains("사업소득의 전년도 이전 귀속분(1명, 1,000,000원)")),
        "{guide:?}"
    );
    assert!(!guide.iter().any(|(k, _)| k == "사업소득 귀속월"), "{guide:?}");

    // 다음 해 2월 이후 지급분은 받지 않는다.
    let mut late = deferred_business();
    late.rows.insert(
        10,
        vec![
            (1, "가상무".into()),
            (3, "840101-1******".into()),
            (5, "2024-12".into()),
            (6, "2025-02-10".into()),
            (7, "100".into()),
        ],
    );
    let mut sources: Vec<_> = inputs(&fixtures().join("full"))
        .iter()
        .filter(|p| !p.file_name().unwrap().to_string_lossy().starts_with("사업소득"))
        .map(|p| payroll::Sheet::read(p).unwrap())
        .collect();
    sources.push(late);
    let err = payroll::Ledger::build(&sources).unwrap_err();
    assert!(err.contains("지급연도가 섞여 있습니다"), "{err}");
}

/// 표의 한 칸을 바꾼다(가짜 자료 변형용).
fn set_cell(s: &mut payroll::Sheet, row: u32, col: u32, value: &str) {
    let cells = s.rows.get_mut(&row).unwrap();
    match cells.iter_mut().find(|(c, _)| *c == col) {
        Some((_, v)) => *v = value.into(),
        None => cells.push((col, value.into())),
    }
}

#[test]
fn prior_december_leavers_are_noted_only_for_deferred_pay() {
    // 2024년 12월 대장의 환급자 104를 올해 대장에 없는 사원(199)으로 바꿔 전년 12월 퇴사자로 만든다.
    let mut prior = prior_december();
    let code = prior.need(1, "사원코드").unwrap();
    set_cell(&mut prior, 4, code, "199");
    let mut l = full_with(vec![prior]);
    assert_eq!(l.v[0][7], Some(1));
    let noted = |l: &payroll::Ledger| {
        payroll::guide_lines(l).iter().any(|(k, v)| k == payroll::CHECK_KEY && v.contains("4행 중도퇴사"))
    };
    // 당월지급 결과에는 4행이 없으니 알리지 않는다.
    assert!(!noted(&l));
    l.deferred = true;
    assert!(noted(&l));
}

#[test]
fn same_month_note_appears_once_for_several_employees() {
    // 2월에 106에 더해 105도 환급 후 계속 다니게 한다(합계 행도 맞춘다).
    let mut sources: Vec<_> =
        inputs(&fixtures().join("full")).iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
    let feb = sources.iter_mut().find(|s| s.kind == payroll::MONTHLY && s.month == 2).unwrap();
    let tax = feb.need(2, "소득세").unwrap();
    set_cell(feb, 6, tax, "-45000");
    set_cell(feb, 8, tax, "95,000");
    let l = payroll::Ledger::build(&sources).unwrap();
    let notes = l.notes.iter().filter(|n| n.starts_with("2월 환급 후 이후 대장")).count();
    assert_eq!(notes, 1, "{:?}", l.notes);
}

#[test]
fn employee_notes_point_at_year_end_rows_of_the_chosen_sheet() {
    let mut l = ledger("full");
    let note = |l: &payroll::Ledger| {
        payroll::guide_lines(l).into_iter().find(|(k, v)| k == payroll::REVIEW_KEY && v.starts_with("104 ")).unwrap().1
    };
    assert!(note(&l).contains("H22·H23"), "{}", note(&l));
    // 월별 시트는 반기 소계 두 줄이 없어 연말 대조가 20·21행이다.
    l.semiannual = false;
    assert!(note(&l).contains("H20·H21"), "{}", note(&l));
}

#[test]
fn months_without_pay_are_zero_and_must_not_overlap_the_ledgers() {
    let mut sources: Vec<_> =
        inputs(&fixtures().join("full")).iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
    assert!(payroll::Ledger::build_with_no_pay(&sources, &[3]).is_err(), "급여대장이 있는 달은 급여 없음이 될 수 없다");
    sources.retain(|s| !(s.kind == payroll::MONTHLY && s.month == 3));
    assert!(payroll::Ledger::build(&sources).is_err(), "빠진 달을 정하지 않으면 집계하지 않는다");
    let ledger = payroll::Ledger::build_with_no_pay(&sources, &[3]).unwrap();
    assert_eq!(ledger.no_pay, [3]);
    for c in [2, 3, 5, 6, 7, 8, 9, 10, 11, 12] {
        assert_eq!(ledger.v[3][c], Some(0), "3월 {c}열");
    }
    assert_eq!(ledger.net[3], [Some(0), Some(0)]);
    assert!(ledger.notes.iter().any(|n| n.contains("3월은 급여가 없는 달")));
    assert!(payroll::workbook_bytes(&ledger).is_ok());
    let guide = payroll::guide_lines(&ledger);
    assert!(
        guide.iter().any(|(k, v)| k == "입력 내역" && v.starts_with("2024년 월별 급여대장 11개(급여 없는 달 3월) · ")),
        "{guide:?}"
    );
}

#[test]
fn without_any_payroll_the_year_comes_from_the_downloaded_name() {
    let dir = std::env::temp_dir().join(format!("taxass-no-payroll-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let named = dir.join("가상상사-일용직-2024.xlsx");
    std::fs::copy(fixtures().join("full/일용직급여.xlsx"), &named).unwrap();
    let daily = payroll::Sheet::read(&named).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!((daily.employer.as_str(), daily.payroll_year), ("가상상사", 2024));
    let all: Vec<u32> = (1..=12).collect();
    let ledger = payroll::Ledger::build_with_no_pay(std::slice::from_ref(&daily), &all).unwrap();
    assert_eq!((ledger.year, ledger.employer.as_str()), (2024, "가상상사"));
    assert!(ledger.has_daily && ledger.day_records > 0);
    assert_eq!(ledger.annual(3), 0, "급여는 0");
    assert!(ledger.notes.iter().any(|n| n.contains("급여대장이 없는 업체로 보고")));
    assert!(payroll::workbook_bytes(&ledger).is_ok());
    // 작성 안내도 급여대장이 없었다고 적는다(예전에는 '12개'로 적어 아래 메모와 어긋났다).
    let guide = payroll::guide_lines(&ledger);
    assert!(
        guide.iter().any(|(k, v)| k == "입력 내역" && v.starts_with("2024년 월별 급여대장 없음(1~12월 급여 없음) · ")),
        "{guide:?}"
    );

    let unnamed = payroll::Sheet::read(&fixtures().join("full/일용직급여.xlsx")).unwrap();
    let err = payroll::Ledger::build_with_no_pay(&[unnamed], &all).unwrap_err();
    assert!(err.contains("연도를 알 수 없습니다"), "{err}");
}

/// 확장이 위하고 서버 자료로 만든 급여대장(`tests/direct`, 바이트는 extension.test.cjs가 고정)이
/// 위하고에서 내려받은 같은 달 급여대장과 똑같이 집계되는지 본다.
#[test]
fn direct_payroll_sheet_from_wehago_server_builds_the_same_ledger() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/direct/가상상사-202412.xlsx");
    let direct = payroll::Sheet::read(&file).unwrap();
    assert_eq!(
        (direct.kind, direct.payroll_year, direct.month, direct.employer.as_str()),
        (payroll::MONTHLY, 2024, 12, "가상상사")
    );
    let original: Vec<_> = inputs(&fixtures().join("full")).iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
    let swapped: Vec<_> = original
        .iter()
        .map(|s| if s.kind == payroll::MONTHLY && s.month == 12 { direct.clone() } else { s.clone() })
        .collect();
    assert_eq!(swapped.iter().filter(|s| s.path == direct.path).count(), 1);
    let expected = payroll::workbook_bytes(&payroll::Ledger::build(&original).unwrap()).unwrap();
    let actual = payroll::workbook_bytes(&payroll::Ledger::build(&swapped).unwrap()).unwrap();
    let diffs = support::compare(&expected, &actual);
    assert!(diffs.is_empty(), "서버 자료로 만든 급여대장의 집계가 다름\n{}", diffs.join("\n"));
}

fn direct(name: &str) -> payroll::Sheet {
    payroll::Sheet::read(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/direct").join(name)).unwrap()
}

#[test]
fn direct_yearly_sheets_from_wehago_server_build_the_same_ledger() {
    // extension.test.cjs가 가짜 서버 답으로 만든 일용직·사업소득·기타소득 파일을 화면에서 받은 파일 대신 넣는다.
    let swaps: Vec<_> = ["일용직", "사업소득", "기타소득"].map(|k| direct(&format!("가상상사-{k}-2024.xlsx"))).into();
    assert_eq!(swaps.iter().map(|s| s.kind).collect::<Vec<_>>(), [payroll::DAILY, payroll::BUSINESS, payroll::OTHER]);
    let original: Vec<_> = inputs(&fixtures().join("full")).iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
    let swapped: Vec<_> = original
        .iter()
        .map(|s| swaps.iter().find(|d| d.kind == s.kind).cloned().unwrap_or_else(|| s.clone()))
        .collect();
    assert_eq!(
        swapped
            .iter()
            .filter(|s| s.path.starts_with(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/direct")))
            .count(),
        3
    );
    let expected = payroll::workbook_bytes(&payroll::Ledger::build(&original).unwrap()).unwrap();
    let actual = payroll::workbook_bytes(&payroll::Ledger::build(&swapped).unwrap()).unwrap();
    let diffs = support::compare(&expected, &actual);
    assert!(diffs.is_empty(), "서버 자료로 만든 급여대장의 집계가 다름\n{}", diffs.join("\n"));
}

#[test]
fn direct_exit_and_retirement_sheets_match_the_lists() {
    // 서버 중도퇴사자(사원코드가 빈 합계 줄 포함)·퇴직소득 파일이 exit_list_with_month_and_half_totals_and_retirement_pay의
    // 목록과 같은 사람·퇴사월·퇴직금으로 읽힌다.
    let exits = direct("가상상사-중도퇴사자-2024.xlsx");
    let retirement = direct("가상상사-퇴직소득-2024.xlsx");
    assert_eq!((exits.kind, retirement.kind), (payroll::EXITS, payroll::RETIREMENT));
    let l = full_with(vec![exits, retirement]);
    let got: Vec<_> = l.exits.iter().map(|x| (x.code.as_str(), x.name.as_str(), x.month, x.retirement)).collect();
    assert_eq!(
        got,
        [
            ("102", "가상이", Some(5), Some([1000000, 10000, 1000])),
            ("103", "가상삼", Some(8), None),
            ("104", "가상사", Some(12), Some([2000000, 20000, 2000])),
            ("101", "가상일", Some(12), Some([500000, 0, 0])),
            ("999", "없는사람", None, None),
        ]
    );
    assert_eq!(l.retirement_unmatched.len(), 1);
    let notes = l.review_notes([22, 23]).join("\n");
    assert!(notes.contains("101 가상일 · 중도퇴사자 목록에 있지만 급여대장으로는 퇴사로 보지 않아"), "{notes}");
    assert!(notes.contains("888 모르는사람 · 퇴직소득 자료에 있지만 중도퇴사자 목록에 없어"), "{notes}");
}
