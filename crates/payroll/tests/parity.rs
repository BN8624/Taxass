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

/// 사원 단위 판단으로 다시 계산해도, 판단을 바꾸지 않으면 원본 결과와 같아야 한다.
#[test]
fn recomputing_from_default_review_matches_original() {
    for dir in ["full", "payroll_only"] {
        let mut l = ledger(dir);
        let before = l.clone();
        l.apply_review(l.default_review.clone());
        assert_eq!(l.v, before.v, "{dir}");
        assert_eq!(l.extra, before.extra, "{dir}");
        let expected = std::fs::read(fixtures().join(dir).join("expected.xlsx")).unwrap();
        let diffs = support::compare(&expected, &payroll::workbook_bytes(&l).unwrap());
        assert!(diffs.is_empty(), "{dir}: {diffs:?}");
    }
}

#[test]
fn employees_needing_review_are_flagged() {
    use payroll::Flag;
    let l = ledger("full");
    let flags = |code: &str| l.employees.iter().find(|e| e.code == code).unwrap().flags();
    assert_eq!(flags("101"), vec![]);
    assert_eq!(flags("102"), vec![], "환급하며 퇴사한 경우는 확인할 것이 없다");
    assert_eq!(flags("103"), vec![Flag::LeftWithoutRefund(8)]);
    assert_eq!(flags("104"), vec![Flag::DecemberRefund]);
    assert_eq!(flags("105"), vec![Flag::ZeroPay(vec![6, 7])]);
    assert_eq!(flags("106"), vec![Flag::RefundThenStayed(2)]);
    assert_eq!(l.default_review.exit[l.employees.iter().position(|e| e.code == "103").unwrap()], Some(8));
}

#[test]
fn review_changes_recompute_months_and_are_listed_in_guide() {
    let mut l = ledger("full");
    let pos = |l: &payroll::Ledger, code: &str| l.employees.iter().position(|e| e.code == code).unwrap();
    let mut review = l.default_review.clone();
    // 103: 8월 이후 휴직이었다 → 퇴사 아님
    review.exit[pos(&l, "103")] = None;
    // 104: 12월 환급은 연말정산 환급이었다 → 계속 근무
    review.exit[pos(&l, "104")] = None;
    // 105: 6월 무급휴직이지만 인원에 넣는다
    review.counted[pos(&l, "105")][6] = true;
    let before = l.v;
    let net_dec = l.net[12][0].unwrap();
    let h22_before = l.extra("H22").unwrap();
    l.apply_review(review);

    assert_eq!(l.v[8][7], Some(before[8][7].unwrap() - 1), "8월 퇴사 인원");
    assert_eq!(l.v[8][8], Some(0), "8월 퇴사 누적급여");
    assert_eq!(l.v[12][7], Some(0));
    assert_eq!(l.v[12][9], Some(0), "12월 퇴사 세액");
    assert_eq!(l.v[12][5], Some(net_dec), "12월 급여 소득세 = 월 합산세액");
    assert_eq!(l.v[6][2], Some(before[6][2].unwrap() + 1), "6월 인원");
    assert!(l.extra("H22").unwrap() > h22_before, "104가 계속근무자가 되어 연간 식대가 늘어난다");

    let guide = payroll::guide_lines(&l);
    let changes: Vec<&str> = guide.iter().filter(|(k, _)| k == "검토 반영").map(|(_, v)| v.as_str()).collect();
    assert_eq!(
        changes,
        // 사원은 급여대장에 처음 나온 순서(104는 3월 입사)
        ["103 가상삼 · 8월 퇴사 → 계속 근무", "105 가상오 · 인원 포함 6월", "104 가상사 · 12월 퇴사 → 계속 근무"]
    );
    assert!(guide.iter().any(|(k, v)| k == "사용자 보완" && v.starts_with("8월 퇴사 인원")));

    // 되돌리면 원본과 같다.
    l.apply_review(l.default_review.clone());
    let expected = std::fs::read(fixtures().join("full/expected.xlsx")).unwrap();
    assert!(support::compare(&expected, &payroll::workbook_bytes(&l).unwrap()).is_empty());
}
