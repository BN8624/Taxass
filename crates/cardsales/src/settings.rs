// 화면 설정(저장 폴더, 브라우저)을 %LOCALAPPDATA%\card_sales\settings.json 에 보관하는 모듈
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::browser::BrowserKind;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Settings {
    #[serde(default)]
    pub out_dir: Option<PathBuf>,
    /// 미리 로그인해 두는 브라우저.
    #[serde(default)]
    pub browser: BrowserKind,
}

fn path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("card_sales").join("settings.json")
}

/// 설정을 읽는다. 없거나 깨졌으면 기본값.
pub fn load() -> Settings {
    std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// 설정을 저장한다. 실패해도 앱 동작에는 영향이 없으므로 무시한다.
pub fn save(s: &Settings) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(b) = serde_json::to_vec_pretty(s) {
        let _ = std::fs::write(p, b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_users_start_with_chrome_edge_and_old_choice_is_kept() {
        assert_eq!(Settings::default().browser, BrowserKind::Extension);
        let read = |s: &str| serde_json::from_str::<Settings>(s).unwrap().browser;
        assert_eq!(read(r#"{"out_dir": null}"#), BrowserKind::Extension);
        assert_eq!(read(r#"{"out_dir": null, "browser": "ego"}"#), BrowserKind::Ego);
        assert_eq!(read(r#"{"out_dir": null, "browser": "extension"}"#), BrowserKind::Extension);
    }
}
