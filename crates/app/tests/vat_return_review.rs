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
            assert_eq!(stage.identity.business_number, "000-00-00000");
            let result = stage.confirm();
            assert_eq!(result.rows.iter().find(|r| r.item.starts_with("(30)")).unwrap().difference(), Some(-1));
        } else {
            assert!(preview.unwrap_err().contains("사업장명 불일치"))
        }
    }
}
