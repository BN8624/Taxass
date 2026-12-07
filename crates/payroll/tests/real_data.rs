//! 실제 자료로 원본과 비교한다(자료는 저장소에 없다). PAYROLL_REAL_DIR 아래의 각 폴더에
//! 원천 엑셀들과 원본이 만든 expected.xlsx를 두고 실행한다.
//! PAYROLL_REAL_DIR=... cargo test -p payroll --test real_data -- --ignored --nocapture

mod support;

#[test]
#[ignore = "실제 자료가 있을 때만 실행"]
fn real_sets_match_original() {
    let Ok(root) = std::env::var("PAYROLL_REAL_DIR") else { return };
    for entry in std::fs::read_dir(&root).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        let expected = std::fs::read(dir.join("expected.xlsx")).unwrap();
        let mut inputs: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "xlsx") && p.file_name().unwrap() != "expected.xlsx")
            .collect();
        inputs.sort();
        let sources: Vec<_> = inputs.iter().map(|p| payroll::Sheet::read(p).unwrap()).collect();
        let ledger = payroll::Ledger::build(&sources).unwrap();
        let actual = payroll::workbook_bytes(&ledger).unwrap();
        println!("{}: 확인할 사원 {}명", dir.display(), ledger.review_notes([22, 23]).len());
        let diffs = support::compare(&expected, &actual);
        println!("{}: 차이 {}개", dir.display(), diffs.len());
        for d in diffs.iter().take(20) {
            println!("  {d}");
        }
        assert!(diffs.is_empty());
    }
}
