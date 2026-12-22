//! Taxass 도우미 크롬 확장 프로그램: 급여(위하고 T에서 원천 엑셀 받기)와 카드매출(cardsales.or.kr 탭에서
//! 요청 대신 보내기)을 함께 맡는다. 실행 파일에 담아 두었다가 폴더에 풀어 크롬에 '압축해제된 확장
//! 프로그램'으로 한 번 설치하게 한다. 급여 화면과 카드매출 화면이 같은 폴더에 푼다.

use std::path::Path;

pub const EXTENSION_FILES: [(&str, &str); 7] = [
    ("manifest.json", include_str!("../extension/manifest.json")),
    ("background.js", include_str!("../extension/background.js")),
    ("content.js", include_str!("../extension/content.js")),
    ("card.js", include_str!("../extension/card.js")),
    ("access.js", include_str!("../extension/access.js")),
    ("access.html", include_str!("../extension/access.html")),
    ("access-page.js", include_str!("../extension/access-page.js")),
];

/// 담긴 manifest.json의 버전. 크롬이 읽어 둔 확장이 이와 다르면 앱이 확장에게 다시 불러오라고 한다.
pub fn version() -> &'static str {
    let manifest = EXTENSION_FILES[0].1;
    let key = "\"version\": \"";
    let rest = &manifest[manifest.find(key).expect("manifest.json에 version이 없음") + key.len()..];
    &rest[..rest.find('"').expect("manifest.json의 version이 끝나지 않음")]
}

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
        // 카드매출 부분은 배경 스크립트가 importScripts로 부른다.
        assert!(EXTENSION_FILES[1].1.contains("importScripts(\"card.js\")"));
        assert!(EXTENSION_FILES.iter().any(|(n, _)| *n == "card.js"));
        // 권한 허용 화면은 access.js가 연다.
        assert!(EXTENSION_FILES[1].1.contains("importScripts(\"access.js\")"));
        for file in ["access.js", "access.html", "access-page.js"] {
            assert!(EXTENSION_FILES.iter().any(|(n, _)| *n == file), "{file}가 담겨 있지 않음");
        }
        assert!(manifest.contains("https://www.cardsales.or.kr/*"), "카드매출 사이트 권한");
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
