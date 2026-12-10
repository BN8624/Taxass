// 이 PC에 설치된 크롬·엣지·에고라이트를 찾아 카드매출 사이트를 여는 모듈
//! 앱 안에 브라우저를 띄우지 않고, 사용자가 평소 쓰는 브라우저(로그인·인증서가 그대로 있는)에서 사이트를 연다.
//! 이미 켜져 있으면 그 창에 새 탭으로 열린다.

use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::browser::BrowserKind;

/// 사이트를 열 브라우저
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launcher {
    Chrome,
    Edge,
    Ego,
}

impl Launcher {
    pub const ALL: [Launcher; 3] = [Launcher::Chrome, Launcher::Edge, Launcher::Ego];

    pub fn label(self) -> &'static str {
        match self {
            Launcher::Chrome => "크롬",
            Launcher::Edge => "엣지",
            Launcher::Ego => "에고라이트",
        }
    }

    /// 이 브라우저에 로그인해 두었을 때 자료를 받는 방식
    pub fn kind(self) -> BrowserKind {
        match self {
            Launcher::Chrome | Launcher::Edge => BrowserKind::Extension,
            Launcher::Ego => BrowserKind::Ego,
        }
    }

    fn exe_name(self) -> &'static str {
        match self {
            Launcher::Chrome => "chrome.exe",
            Launcher::Edge => "msedge.exe",
            Launcher::Ego => "ego.exe",
        }
    }

    /// 흔한 설치 위치(`Application` 폴더 아래 실행 파일). `env`는 환경 변수 읽기(시험에서 바꿔 넣는다).
    fn install_paths(self, env: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
        let folder: [&str; 2] = match self {
            Launcher::Chrome => ["Google", "Chrome"],
            Launcher::Edge => ["Microsoft", "Edge"],
            Launcher::Ego => ["Citro Labs", "ego lite"],
        };
        ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(env)
            .map(|root| {
                let mut path = PathBuf::from(root);
                path.extend(folder);
                path.extend(["Application", self.exe_name()]);
                path
            })
            .collect()
    }

    /// 설치된 실행 파일. Windows에 등록된 위치(App Paths)를 먼저 보고, 없으면 흔한 설치 위치를 본다.
    pub fn find(self) -> Option<PathBuf> {
        let registered = registered_path(self.exe_name());
        registered.into_iter().chain(self.install_paths(|v: &str| std::env::var_os(v))).find(|p| p.is_file())
    }

    /// 찾아 둔 실행 파일로 주소를 연다.
    pub fn open(self, exe: &std::path::Path, url: &str) -> Result<()> {
        std::process::Command::new(exe)
            .arg(url)
            .spawn()
            .map(|_| ())
            .with_context(|| format!("{}를 열지 못했습니다({})", self.label(), exe.display()))
    }
}

/// `HKCU`·`HKLM`의 `App Paths\{exe}`에 적힌 실행 파일 위치(설치 프로그램이 남긴다).
#[cfg(windows)]
fn registered_path(exe: &str) -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let key = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}");
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| crate::native_host::registry::get_default(root, &key))
        .map(|value| PathBuf::from(value.trim_matches('"')))
        .collect()
}

#[cfg(not(windows))]
fn registered_path(_exe: &str) -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_browser_fetches_through_its_own_way() {
        assert_eq!(Launcher::ALL.map(Launcher::label), ["크롬", "엣지", "에고라이트"]);
        assert_eq!(Launcher::Chrome.kind(), BrowserKind::Extension);
        assert_eq!(Launcher::Edge.kind(), BrowserKind::Extension);
        assert_eq!(Launcher::Ego.kind(), BrowserKind::Ego);
    }

    #[test]
    fn install_paths_look_in_program_files_and_the_user_folder() {
        let env = |var: &str| match var {
            "ProgramFiles" => Some(OsString::from("P")),
            "LOCALAPPDATA" => Some(OsString::from("L")),
            _ => None,
        };
        let join = |parts: &[&str]| parts.iter().collect::<PathBuf>();
        assert_eq!(
            Launcher::Chrome.install_paths(env),
            [
                join(&["P", "Google", "Chrome", "Application", "chrome.exe"]),
                join(&["L", "Google", "Chrome", "Application", "chrome.exe"])
            ]
        );
        assert_eq!(
            Launcher::Ego.install_paths(env)[0],
            join(&["P", "Citro Labs", "ego lite", "Application", "ego.exe"])
        );
    }
}
