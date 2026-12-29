//! 앱 설정 위치. 실행 파일을 어느 폴더에 받아도 설정이 따라오도록 사용자 폴더에 둔다.
//!
//! - Windows: `%APPDATA%\Taxass`
//! - 그 밖: `$XDG_CONFIG_HOME/taxass` 또는 `~/.config/taxass`
//!
//! 저장 자료는 이 폴더의 `taxass.sqlite3` 하나에 둔다([APP-D06], `storage`). 예전 파일은 처음 켤 때 한 번 옮긴다.

use std::path::{Path, PathBuf};

use storage::{Doc, Sources};

/// 저장 자료를 모두 두는 파일
pub fn database_file() -> PathBuf {
    app_data_dir().join("taxass.sqlite3")
}

/// 옮겨 올 예전 파일들. 앱 이름이 TaxLoom이던 때의 폴더와 실행 파일 옆 `data`도 본다.
pub fn old_sources() -> Sources {
    let local = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    let (new, old) = (app_data_dir(), data_dir("TaxLoom", "taxloom"));
    let either = |name: &str| vec![new.join(name), old.join(name)];
    let mut companies = either("companies.json");
    // 첫 자리가 비었을 때만 쓰던 순서 그대로: TaxLoom 폴더, 그다음 실행 파일 옆.
    companies.extend(std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("data").join("companies.json"))));
    let payroll = if cfg!(windows) { local.join("Taxass") } else { new.clone() };
    Sources {
        databases: vec![payroll.join("payroll-v1.sqlite3"), new.join("cardsales-v1.sqlite3")],
        docs: vec![
            ("companies", companies),
            ("cpc_presets", either("cpc_presets.json")),
            ("payroll_employers", either("payroll_employers.json")),
            ("card_settings", vec![local.join("card_sales").join("settings.json")]),
            ("card_companies", vec![local.join("card_sales").join("companies.dat")]),
            ("zeropay", vec![local.join("ZeroPayDesktop").join("state.json")]),
        ],
    }
}

/// `storage::init`이 끝난 뒤에만 쓴다.
pub fn database() -> PathBuf {
    #[cfg(test)]
    prepare_for_tests();
    storage::path().expect("storage::init")
}

fn shared(name: &'static str) -> Doc {
    #[cfg(test)]
    prepare_for_tests();
    Doc::Shared(name)
}

/// 시험이 사용자의 저장 자료를 열지 않게 한다.
#[cfg(test)]
fn prepare_for_tests() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let path = std::env::temp_dir().join(format!("taxass-tests-{}.sqlite3", std::process::id()));
        let _ = std::fs::remove_file(&path);
        storage::init(&path, &Sources::default()).unwrap();
    });
}

pub fn app_data_dir() -> PathBuf {
    data_dir("Taxass", "taxass")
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

pub fn companies() -> Doc {
    shared("companies")
}

pub fn cpc_presets() -> Doc {
    shared("cpc_presets")
}

/// 급여·소득 집계 업체명(파일명의 사업장명 → 결과 엑셀 업체명)
pub fn payroll_employers() -> Doc {
    shared("payroll_employers")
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

/// 경로가 달라도 하드 링크 등으로 같은 파일을 가리키면 원본 저장을 막는다.
pub fn same_file(target: &Path, source: &Path) -> bool {
    same_file::is_same_file(target, source).unwrap_or(false)
}

/// 저장 창에 미리 넣을 파일 이름의 한 부분(업체명 등). Windows 파일 이름에 쓸 수 없는 글자는 `_`로 바꾼다.
pub fn file_name_part(text: &str) -> String {
    text.chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect()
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
    fn file_name_part_replaces_characters_windows_refuses() {
        assert_eq!(file_name_part("(주)가나/다라:1"), "(주)가나_다라_1");
        assert_eq!(file_name_part(r#"a\b*c?d"e<f>g|h"#), "a_b_c_d_e_f_g_h");
        assert_eq!(file_name_part("가나 상사"), "가나 상사");
    }
}
