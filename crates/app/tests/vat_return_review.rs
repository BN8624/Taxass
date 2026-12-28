//! The same isolated binary/worker protocol the VAT window starts, on Windows and Linux.
use std::path::Path;
use std::process::Command;
use vat::review::Preview;
#[test]
fn shipped_worker_accepts_real_files_and_rejects_wrong_company() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../vat/tests/review-fixtures");
    for (name, ok) in [("one-won.pdf", true), ("other-name.pdf", false)] {
        let out = Command::new(env!("CARGO_BIN_EXE_Taxass"))
            .arg("--vat-return-review-worker")
            .arg(dir.join("finalized.xlsx"))
            .arg(dir.join(name))
            .output()
            .unwrap();
        assert!(out.status.success());
        let preview: Result<Preview, String> = serde_json::from_slice(&out.stdout).unwrap();
        if ok {
            let stage = preview.unwrap();
            assert_eq!(stage.identity.return_name, "가상상사");
            let result = stage.confirm();
            assert_eq!(result.rows.iter().find(|r| r.item.starts_with("(30)")).unwrap().difference(), Some(-1));
        } else {
            assert!(preview.unwrap_err().contains("사업장명 불일치"))
        }
    }
}

// 위하고에서 가져온 신고서와 놓은 결과 엑셀. 신고서는 표준 입력으로 간다. [VAT-D06]
#[test]
fn shipped_filed_worker_needs_the_same_company_and_period() {
    use std::io::Write;
    use std::process::Stdio;
    use vat::review::{Report, filed::Filed};
    let xlsx = Path::new(env!("CARGO_MANIFEST_DIR")).join("../vat/tests/review-fixtures/finalized.xlsx");
    let filed = vec![Filed { label: "정기".into(), cells: Default::default() }];
    for (company, period, ok) in [
        ("가상상사", "2026년 1기 예정", true),
        ("다른상사", "2026년 1기 예정", false),
        ("가상상사", "2026년 1기 확정", false),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_Taxass"))
            .arg("--vat-filed-review-worker")
            .arg(&xlsx)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&serde_json::to_vec(&(company, period, &filed)).unwrap()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let read: Result<Vec<Report>, String> = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(read.is_ok(), ok, "{company} {period}: {:?}", read.err());
    }
}

// 원천세 신고서 작업 프로세스. 실제 신고서는 저장소에 두지 않아 다른 서식을 거절하는지로 길만 확인한다.
#[test]
fn shipped_withholding_worker_refuses_another_form() {
    let pdf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../vat/tests/review-fixtures/return.pdf");
    let out =
        Command::new(env!("CARGO_BIN_EXE_Taxass")).arg("--withholding-return-review-worker").arg(pdf).output().unwrap();
    assert!(out.status.success());
    let read: Result<vat::review::withholding::Withholding, String> = serde_json::from_slice(&out.stdout).unwrap();
    assert!(read.unwrap_err().contains("원천징수이행상황신고서 PDF가 아닙니다"));
}

// Drive the review corpus through the very same executable protocol the dialog uses.
// Test-only synthetic documents are isolated; verify that the process never rewrites them.
fn prepare_bytes(x: &[u8], p: &[u8]) -> Result<Preview, String> {
    let t = tempfile::tempdir().unwrap();
    let (xlsx, pdf) = (t.path().join("final.xlsx"), t.path().join("return.pdf"));
    std::fs::write(&xlsx, x).unwrap();
    std::fs::write(&pdf, p).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_Taxass"))
        .arg("--vat-return-review-worker")
        .arg(&xlsx)
        .arg(&pdf)
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.status);
    assert_eq!(std::fs::read(&xlsx).unwrap(), x);
    assert_eq!(std::fs::read(&pdf).unwrap(), p);
    serde_json::from_slice(&out.stdout).unwrap()
}
#[path = "../../vat/tests/support/return_cases.rs"]
mod cases;
