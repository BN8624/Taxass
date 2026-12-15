//! 위하고 T에서 원천 엑셀을 받는 크롬 확장 프로그램. 실행 파일에 담아 두었다가 폴더에 풀어
//! 크롬에 '압축해제된 확장 프로그램'으로 한 번 설치하게 한다(카드매출 확장과 같은 방식).

use std::path::Path;

/// 확장 프로그램 파일(이름, 내용)
pub const EXTENSION_FILES: [(&str, &str); 3] = [
    ("manifest.json", include_str!("../extension/manifest.json")),
    ("background.js", include_str!("../extension/background.js")),
    ("content.js", include_str!("../extension/content.js")),
];

/// 확장 프로그램 파일을 `dir`에 푼다. 내용이 같은 파일은 다시 쓰지 않는다.
pub fn write_extension(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (name, text) in EXTENSION_FILES {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
            std::fs::write(&path, text)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// manifest가 부르는 스크립트가 모두 담겨 있어야 크롬이 설치를 받아 준다.
    #[test]
    fn every_script_the_manifest_names_is_bundled() {
        let manifest = EXTENSION_FILES[0].1;
        for script in ["background.js", "content.js"] {
            assert!(manifest.contains(&format!("\"{script}\"")), "manifest에 {script}가 없음");
            assert!(EXTENSION_FILES.iter().any(|(n, _)| *n == script), "{script}가 담겨 있지 않음");
        }
    }

    #[test]
    fn writes_the_files_and_replaces_stale_ones() {
        let dir = std::env::temp_dir().join(format!("payroll_ext_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("content.js"), "옛 내용").unwrap();
        write_extension(&dir).unwrap();
        for (name, text) in EXTENSION_FILES {
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text);
        }
        write_extension(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
