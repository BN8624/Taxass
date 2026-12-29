// 화면 설정(저장 폴더, 브라우저)을 저장 파일의 `card_settings` 문서에 보관하는 모듈
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::browser::BrowserKind;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Settings {
    #[serde(default)]
    pub out_dir: Option<PathBuf>,
    #[serde(default)]
    pub browser: BrowserKind,
}

const DOC: storage::Doc = storage::Doc::Shared("card_settings");

/// 설정을 읽는다. 없거나 깨졌으면 기본값.
pub fn load() -> Settings {
    DOC.read().ok().flatten().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// 설정을 저장한다. 실패해도 앱 동작에는 영향이 없으므로 무시한다.
pub fn save(s: &Settings) {
    if let Ok(b) = serde_json::to_vec_pretty(s) {
        let _ = DOC.write(&b);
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
