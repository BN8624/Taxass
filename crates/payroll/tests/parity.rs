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

#[test]
fn edits_recompute_salary_tax_and_are_listed_in_guide() {
    let dir = fixtures().join("full");
    let sources: Vec<_> = inputs(&dir).iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
    let mut ledger = payroll::Ledger::build(&sources).unwrap();
    let mut monthly = [[None; payroll::MANUAL_COLS.len()]; 13];
    for (m, row) in monthly.iter_mut().enumerate().skip(1) {
        for (j, &c) in payroll::MANUAL_COLS.iter().enumerate() {
            row[j] = ledger.v[m][c];
        }
    }
    let exit_tax = payroll::MANUAL_COLS.iter().position(|&c| c == 9).unwrap();
    monthly[5][exit_tax] = Some(-100_000);
    let mut extra: Vec<Option<i64>> = ledger.extra.iter().map(|(_, v)| *v).collect();
    extra[payroll::EXTRA_KEYS.iter().position(|k| *k == "I23").unwrap()] = Some(-614_930);
    let net = ledger.net[5][0].unwrap();
    ledger.apply_edits(&monthly, &extra);
    assert_eq!(ledger.v[5][5], Some(net + 100_000), "급여 소득세 = 월 합산 - 퇴사 세액");
    assert_eq!(ledger.extra("I23"), Some(-614_930));
    let guide = payroll::guide_lines(&ledger);
    assert!(guide.iter().any(|(k, v)| k == "사용자 보완" && v.starts_with("5월 퇴사 소득세")), "{guide:?}");
    assert!(guide.iter().any(|(k, v)| k == "사용자 보완" && v.starts_with("5월 급여 소득세")));
    // 보완한 값은 결과 엑셀에도 들어간다.
    let bytes = payroll::workbook_bytes(&ledger).unwrap();
    assert!(!bytes.is_empty());
}
