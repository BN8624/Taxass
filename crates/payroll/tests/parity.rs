//! 원본 Payroll(C#)과의 비교. `fixtures/<묶음>`의 가짜 원천 자료를 원본이 처리한 결과
//! (`expected.xlsx` 또는 `expected-error.txt`, tools/payroll-parity로 생성)와 Rust 결과를 맞춘다.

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

#[test]
fn employer_name_in_a1() {
    let l = ledger("full");
    assert_eq!((l.employer.as_str(), l.year), ("가상상사", 2024));
    // 결과 엑셀 두 시트의 A1:B1에 업체명을 병합해 넣는다.
    let bytes = payroll::workbook_bytes(&l).unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    for sheet in ["xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"] {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut z.by_name(sheet).unwrap(), &mut text).unwrap();
        assert!(text.contains(r#"<c r="A1" t="inlineStr"><is><t>가상상사</t></is></c>"#), "{sheet}");
        assert!(text.contains(r#"<mergeCell ref="A1:B1" />"#), "{sheet}");
    }
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut z.by_name(name).unwrap(), &mut text).unwrap();
    text
}

#[test]
fn print_on_one_or_two_landscape_pages() {
    // 급여만 있으면 A4 가로 한 페이지에 맞춘다.
    let only = payroll::workbook_bytes(&ledger("payroll_only")).unwrap();
    for sheet in ["xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"] {
        let text = part(&only, sheet);
        assert!(text.contains(r#"<pageSetUpPr fitToPage="1" />"#), "{sheet}");
        assert!(text.contains(r#"orientation="landscape" fitToWidth="1" fitToHeight="1""#), "{sheet}");
        assert!(!text.contains("colBreaks"), "{sheet}");
    }
    assert!(!part(&only, "xl/workbook.xml").contains("Print_Titles"));

    // 다른 소득이 있으면 급여(A~L)와 그 밖(M~X) 두 페이지, A열 반복, 고정 배율
    let full = payroll::workbook_bytes(&ledger("full")).unwrap();
    for sheet in ["xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"] {
        let text = part(&full, sheet);
        assert!(!text.contains("fitToPage"), "{sheet}");
        assert!(text.contains(r#"<brk id="12" max="1048575" man="1" />"#), "{sheet}");
        let scale: i64 = text.split(r#"scale=""#).nth(1).unwrap().split('"').next().unwrap().parse().unwrap();
        assert!((60..=100).contains(&scale), "{sheet} 배율 {scale}");
    }
    let wb = part(&full, "xl/workbook.xml");
    assert!(wb.contains(r#"localSheetId="0">'반기별'!$A:$A</definedName>"#), "{wb}");
    assert!(wb.contains(r#"localSheetId="1">'월별'!$A:$A</definedName>"#), "{wb}");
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

#[test]
fn exit_list_is_written_below_the_table() {
    let mut sources: Vec<_> =
        inputs(&fixtures().join("full")).iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
    let base = payroll::Ledger::build(&sources).unwrap();
    let month_of = |code: &str| base.employees.iter().find(|e| e.code == code).unwrap().inferred_exit;
    let cell = |c: u32, v: &str| (c, v.to_string());
    let mut rows = std::collections::BTreeMap::new();
    rows.insert(1, vec![cell(1, "Code"), cell(2, "사원명"), cell(3, "완료")]);
    // 목록 순서와 상관없이 퇴사월 순으로 적고, 급여대장에 없는 사람은 ?로 적는다.
    rows.insert(2, vec![cell(1, "999"), cell(2, "없는사람"), cell(3, "완료/마감")]);
    rows.insert(3, vec![cell(1, "103"), cell(2, "가상셋"), cell(3, "완료/마감")]);
    rows.insert(4, vec![cell(1, "102"), cell(2, "가상둘"), cell(3, "완료/마감")]);
    sources.push(payroll::Sheet {
        path: "중도퇴사자.xlsx".into(),
        kind: payroll::EXITS,
        month: 0,
        payroll_year: 0,
        employer: String::new(),
        date1904: false,
        rows,
    });
    let l = payroll::Ledger::build(&sources).unwrap();
    let (m102, m103) = (month_of("102").unwrap(), month_of("103").unwrap());
    assert!(m102 < m103, "{m102} {m103}");
    let lines: Vec<String> =
        l.exits.iter().map(|e| format!("{}. {}", e.month.map_or("?".into(), |m| m.to_string()), e.name)).collect();
    assert_eq!(lines, [format!("{m102}. 가상둘"), format!("{m103}. 가상셋"), "?. 없는사람".to_string()]);
    assert!(l.notes.iter().any(|n| n.contains("없는사람")));

    let bytes = payroll::workbook_bytes(&l).unwrap();
    let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
    for (i, line) in lines.iter().enumerate() {
        assert!(sheet.contains(&format!(r#"<c r="A{}" t="inlineStr"><is><t>{line}</t></is></c>"#, 29 + i)), "{line}");
    }
    assert!(sheet.contains(r#"<dimension ref="A1:X31" />"#));
    // 월별 시트에는 적지 않는다.
    assert!(!part(&bytes, "xl/worksheets/sheet2.xml").contains("가상둘"));
}
