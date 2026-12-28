//! 앱 설정 위치. 실행 파일을 어느 폴더에 받아도 설정이 따라오도록 사용자 폴더에 둔다.
//!
//! - Windows: `%APPDATA%\Taxass`
//! - 그 밖: `$XDG_CONFIG_HOME/taxass` 또는 `~/.config/taxass`
//!
//! 예전처럼 실행 파일 옆 `data/companies.json`이 있고 새 위치에 아직 설정이 없으면 처음 한 번 가져온다.
//! 앱 이름이 TaxLoom이던 때의 설정 폴더(`%APPDATA%\TaxLoom` 등)도 새 위치에 파일이 없으면 처음 한 번 가져온다.

use std::path::{Path, PathBuf};

pub fn cardsales_database() -> PathBuf {
    app_data_dir().join("cardsales-v1.sqlite3")
}

pub fn app_data_dir() -> PathBuf {
    data_dir("Taxass", "taxass")
}

/// 앱 이름이 바뀌기 전 설정 폴더
fn old_data_dir() -> PathBuf {
    data_dir("TaxLoom", "taxloom")
}

fn data_dir(windows: &str, unix: &str) -> PathBuf {
    if cfg!(windows)
        && let Some(appdata) = std::env::var_os("APPDATA")
    {
        return PathBuf::from(appdata).join(windows);
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join(unix);
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        return PathBuf::from(home).join(".config").join(unix);
    }
    PathBuf::from("data")
}

/// 설정 파일 경로. 새 위치에 없고 예전 이름의 폴더에 있으면 처음 한 번 복사해 온다.
fn settings_file(name: &str) -> PathBuf {
    let path = app_data_dir().join(name);
    copy_if_missing(&old_data_dir().join(name), &path);
    path
}

pub fn companies_file() -> PathBuf {
    let path = settings_file("companies.json");
    if let Some(old) =
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("data").join("companies.json")))
    {
        copy_if_missing(&old, &path);
    }
    path
}

pub fn cpc_presets_file() -> PathBuf {
    settings_file("cpc_presets.json")
}

/// 급여·소득 집계 업체명(파일명의 사업장명 → 결과 엑셀 업체명) 파일
pub fn payroll_employers_file() -> PathBuf {
    settings_file("payroll_employers.json")
}

/// 'Taxass 도우미' 확장 프로그램(급여·카드매출)을 풀어 둘 폴더(크롬에 이 폴더를 설치한다).
/// 설정과 달리 실행 파일이 다시 풀어 쓰는 파일이므로 `%LOCALAPPDATA%\Taxass` 아래에 둔다.
/// 급여 확장만 있던 때의 폴더 이름을 그대로 써서, 이미 설치한 PC는 새로고침만 하면 된다.
pub fn extension_dir() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA") {
        Some(local) if cfg!(windows) => PathBuf::from(local).join("Taxass").join("payroll_extension"),
        _ => app_data_dir().join("payroll_extension"),
    }
}

/// 위하고에서 받은 원천 엑셀을 두는 폴더. 앱을 켤 때 비운다. [EXT-D09]
pub fn received_dir() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA") {
        Some(local) if cfg!(windows) => PathBuf::from(local).join("Taxass").join("received"),
        _ => app_data_dir().join("received"),
    }
}

/// 결과 저장 창을 처음 열 폴더. 앱이 옮겨 둔 원천이면 지워질 폴더 대신 다운로드 폴더를 연다.
pub fn save_dir(source: &Path) -> Option<PathBuf> {
    if !source.starts_with(received_dir()) {
        return source.parent().map(Path::to_path_buf);
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join("Downloads")).filter(|d| d.is_dir())
}

/// 크롬이 급여 확장 프로그램의 연결 도우미로 띄울 실행 파일 복사본과 설명 파일을 두는 폴더.
pub fn payroll_host_dir() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA") {
        Some(local) if cfg!(windows) => PathBuf::from(local).join("Taxass").join("payroll_host"),
        _ => app_data_dir().join("payroll_host"),
    }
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

/// 경로가 달라도 하드 링크 등으로 같은 파일을 가리키면 원본 저장을 막는다.
pub fn same_file(target: &Path, source: &Path) -> bool {
    same_file::is_same_file(target, source).unwrap_or(false)
}

/// 저장 창에 미리 넣을 파일 이름의 한 부분(업체명 등). Windows 파일 이름에 쓸 수 없는 글자는 `_`로 바꾼다.
pub fn file_name_part(text: &str) -> String {
    text.chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect()
}

fn copy_if_missing(old: &Path, target: &Path) {
    if !target.exists()
        && old != target
        && old.exists()
        && let Some(dir) = target.parent()
        && std::fs::create_dir_all(dir).is_ok()
    {
        let _ = std::fs::copy(old, target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_file_sees_through_relative_paths_and_hard_links() {
        let dir = std::env::temp_dir().join(format!("same-file-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let source = dir.join("원천.xlsx");
        std::fs::write(&source, "x").unwrap();
        assert!(same_file(&dir.join("sub").join("..").join("원천.xlsx"), &source));
        assert!(!same_file(&dir.join("결과.xlsx"), &source));
        let alias = dir.join("다른이름.xlsx");
        std::fs::hard_link(&source, &alias).unwrap();
        let linked = same_file(&alias, &source);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(linked);
    }

    #[test]
    fn copy_if_missing_brings_the_old_file_once_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("copy-if-missing-{}", std::process::id()));
        let old = dir.join("TaxLoom").join("companies.json");
        let new = dir.join("Taxass").join("companies.json");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "예전").unwrap();
        copy_if_missing(&old, &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "예전");
        std::fs::write(&old, "다시 바뀐 예전").unwrap();
        std::fs::write(&new, "새로 저장").unwrap();
        copy_if_missing(&old, &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "새로 저장");
        copy_if_missing(&dir.join("없음.json"), &dir.join("Taxass").join("다른.json"));
        assert!(!dir.join("Taxass").join("다른.json").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_name_part_replaces_characters_windows_refuses() {
        assert_eq!(file_name_part("(주)가나/다라:1"), "(주)가나_다라_1");
        assert_eq!(file_name_part(r#"a\b*c?d"e<f>g|h"#), "a_b_c_d_e_f_g_h");
        assert_eq!(file_name_part("가나 상사"), "가나 상사");
    }
}
