//! 앱 설정 위치. 실행 파일을 어느 폴더에 받아도 설정이 따라오도록 사용자 폴더에 둔다.
//!
//! - Windows: `%APPDATA%\TaxLoom`
//! - 그 밖: `$XDG_CONFIG_HOME/taxloom` 또는 `~/.config/taxloom`
//!
//! 예전처럼 실행 파일 옆 `data/companies.json`이 있고 새 위치에 아직 설정이 없으면 처음 한 번 가져온다.

use std::path::{Path, PathBuf};

pub fn app_data_dir() -> PathBuf {
    if cfg!(windows)
        && let Some(appdata) = std::env::var_os("APPDATA")
    {
        return PathBuf::from(appdata).join("TaxLoom");
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("taxloom");
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        return PathBuf::from(home).join(".config").join("taxloom");
    }
    PathBuf::from("data")
}

/// 부가세 집계 업체 설정 파일
pub fn companies_file() -> PathBuf {
    let path = app_data_dir().join("companies.json");
    migrate_from_exe_folder(&path);
    path
}

/// 건별산출 업체별 기본값 파일
pub fn cpc_presets_file() -> PathBuf {
    app_data_dir().join("cpc_presets.json")
}

/// 급여·소득 집계 업체명(파일명의 사업장명 → 결과 엑셀 업체명) 파일
pub fn payroll_employers_file() -> PathBuf {
    app_data_dir().join("payroll_employers.json")
}

/// 설정 파일을 읽는다. 파일이 없으면 None. 읽을 수 없으면 오류로 돌려 저장할 때 덮어쓰지 않게 한다.
pub fn read_settings(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("설정 파일을 읽을 수 없습니다({}): {e}", path.display())),
    }
}

/// 설정 파일을 쓴다. 임시 파일에 다 쓴 뒤 바꿔 넣으므로 쓰는 도중에 멈춰도 원래 파일이 남는다.
pub fn write_settings(path: &Path, text: &str) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("설정 파일을 저장할 수 없습니다({}): {e}", path.display());
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(fail)?;
    let tmp =
        dir.join(format!(".{}.{}.tmp", path.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    let result = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(fail)
}

/// 저장하려는 결과 파일이 원천 파일과 같은 파일인지(대소문자·상대 경로가 달라도 같은 파일이면 true)
pub fn same_file(target: &Path, source: &Path) -> bool {
    match (std::fs::canonicalize(target), std::fs::canonicalize(source)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// 저장 창에 미리 넣을 파일 이름의 한 부분(업체명 등). Windows 파일 이름에 쓸 수 없는 글자는 `_`로 바꾼다.
pub fn file_name_part(text: &str) -> String {
    text.chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect()
}

fn migrate_from_exe_folder(target: &Path) {
    if target.exists() {
        return;
    }
    let Some(old) =
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("data").join("companies.json")))
    else {
        return;
    };
    if old.exists()
        && let Some(dir) = target.parent()
        && std::fs::create_dir_all(dir).is_ok()
    {
        let _ = std::fs::copy(&old, target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_file_sees_through_relative_paths() {
        let dir = std::env::temp_dir().join(format!("same-file-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let source = dir.join("원천.xlsx");
        std::fs::write(&source, "x").unwrap();
        assert!(same_file(&dir.join("sub").join("..").join("원천.xlsx"), &source));
        assert!(!same_file(&dir.join("결과.xlsx"), &source));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_name_part_replaces_characters_windows_refuses() {
        assert_eq!(file_name_part("(주)가나/다라:1"), "(주)가나_다라_1");
        assert_eq!(file_name_part(r#"a\b*c?d"e<f>g|h"#), "a_b_c_d_e_f_g_h");
        assert_eq!(file_name_part("가나 상사"), "가나 상사");
    }
}
