//! 비교용: tools/vat-parity의 사례(cases.json)를 Rust로 처리해 결과를 쓴다.
//! 사용법: cargo run -p vat --example run_cases -- <자료 폴더> <출력 폴더>
//! 원본과 셀 단위로 비교하려고 예전 모양(`Form::Classic`)으로 쓴다. 새 모양과의 금액 일치는 tests/layout.rs가 본다.
//! 사례마다 <출력>/<키>.xlsx(결과)와 <키>.json({passed, period, periods} 또는 {error})을 쓴다.

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (data, out) = (Path::new(&args[0]), Path::new(&args[1]));
    std::fs::create_dir_all(out).unwrap();
    let cases: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("cases.json")).unwrap()).unwrap();
    for case in cases.as_array().unwrap() {
        let settings = vat::CompanySettings::from_json(&case["company"]).unwrap();
        for period in case["periods"].as_array().unwrap() {
            let label = period.as_str();
            let key = format!(
                "{}{}",
                case["name"].as_str().unwrap(),
                label.map(|l| format!("@{}", l.replace(' ', "_"))).unwrap_or_default()
            );
            let run = || -> Result<vat::ProcessingResult, String> {
                let source = vat::parse_workbook(&data.join(case["ledger"].as_str().unwrap()))?;
                let mut result = vat::process_classic(&source, &settings, None)?;
                if let Some(l) = label {
                    let p = result
                        .periods
                        .iter()
                        .find(|p| p.label() == l)
                        .copied()
                        .ok_or_else(|| format!("과세기간 선택지에 없음: {l}"))?;
                    result = vat::process_classic(&source, &settings, Some(p))?;
                }
                Ok(result)
            };
            let record = match run() {
                Ok(result) => {
                    vat::export_workbook(&result, &out.join(format!("{key}.xlsx"))).unwrap();
                    serde_json::json!({
                        "passed": result.validation_passed,
                        "period": result.period.map(|p| p.label()),
                        "periods": result.periods.iter().map(|p| p.label()).collect::<Vec<_>>(),
                    })
                }
                Err(e) => serde_json::json!({ "error": e }),
            };
            std::fs::write(out.join(format!("{key}.json")), record.to_string()).unwrap();
        }
    }
}
