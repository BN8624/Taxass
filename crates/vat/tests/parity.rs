//! 원본 tally(파이썬)와의 비교(파이썬 없이 도는 부분). 사례마다 오류 문구, 검산 통과 여부, 과세기간과 선택지가
//! 원본 기대값(fixtures/expected, tools/vat-parity로 생성)과 같은지 본다. 결과 엑셀의 셀 단위 비교는
//! tools/vat-parity/check.py가 한다(CI에서 실행).

use std::path::PathBuf;

#[test]
fn every_case_matches_original_outcome() {
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let cases: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("cases.json")).unwrap()).unwrap();
    let mut checked = 0;
    for case in cases.as_array().unwrap() {
        let settings = vat::CompanySettings::from_json(&case["company"]).unwrap();
        for period in case["periods"].as_array().unwrap() {
            let label = period.as_str();
            let key = format!(
                "{}{}",
                case["name"].as_str().unwrap(),
                label.map(|l| format!("@{}", l.replace(' ', "_"))).unwrap_or_default()
            );
            let want: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(data.join("expected").join(format!("{key}.json"))).unwrap(),
            )
            .unwrap();
            let got = vat::parse_workbook(&data.join(case["ledger"].as_str().unwrap())).and_then(|source| {
                let r = vat::process_transactions(&source, &settings, None)?;
                match label {
                    None => Ok(r),
                    Some(l) => {
                        let p = r.periods.iter().find(|p| p.label() == l).copied().ok_or("기간 없음")?;
                        vat::process_transactions(&source, &settings, Some(p))
                    }
                }
            });
            match (want.get("error"), got) {
                (Some(e), Err(g)) => assert_eq!(e.as_str().unwrap(), g, "{key}"),
                (None, Ok(r)) => {
                    assert_eq!(want["passed"].as_bool().unwrap(), r.validation_passed, "{key}");
                    assert_eq!(want["period"].as_str(), r.period.map(|p| p.label()).as_deref(), "{key}");
                    let periods: Vec<String> = r.periods.iter().map(|p| p.label()).collect();
                    let want_periods: Vec<String> =
                        want["periods"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect();
                    assert_eq!(want_periods, periods, "{key}");
                    assert!(!vat::workbook_bytes(&r).unwrap().is_empty());
                }
                (w, g) => panic!("{key}: 기대 {w:?} / 실제 {:?}", g.map(|r| r.validation_passed)),
            }
            checked += 1;
        }
    }
    assert!(checked >= 39, "{checked}");
}
