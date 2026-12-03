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
