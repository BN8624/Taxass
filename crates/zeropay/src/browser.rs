// 업체마다 따로 둔 프로필로 제로페이 화면(WebView2 창)을 열고, 페이지 스크립트로 로그인·조회·다운로드를 진행하는 모듈
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Result;
use serde::Deserialize;
use tao::{
    dpi::LogicalSize,
    event_loop::{EventLoopProxy, EventLoopWindowTarget},
    window::{Window, WindowBuilder},
};
use uuid::Uuid;
use wry::{
    NewWindowResponse, PermissionKind, PermissionResponse, WebContext, WebView, WebViewBuilder,
    WebViewBuilderExtWindows, http::Uri,
};
use zeroize::Zeroizing;

use crate::{
    StoreView,
    state::{Login, Shop},
    worker::Event,
};

pub const LOGIN_URL: &str = "https://www.zeropay.or.kr/UI_HP_005.act";
pub const REPORT_URL: &str = "https://www.zeropay.or.kr/UI_HP_002_03_01.act";
const PORTAL_SCRIPT: &str = include_str!("portal.js");

fn official(uri: &Uri) -> bool {
    uri.scheme_str() == Some("https")
        && uri.port().is_none()
        && matches!(uri.authority().map(|host| host.as_str()), Some("www.zeropay.or.kr" | "zeropay.or.kr"))
}

fn login_redirect(uri: &Uri) -> bool {
    uri.scheme_str() == Some("http")
        && uri.path() == "/UI_HP_005.act"
        && matches!(
            uri.authority().map(|host| host.as_str()),
            Some("www.zeropay.or.kr" | "www.zeropay.or.kr:80" | "zeropay.or.kr" | "zeropay.or.kr:80")
        )
}

fn official_download(url: &str) -> bool {
    url.strip_prefix("blob:").unwrap_or(url).parse::<Uri>().is_ok_and(|uri| official(&uri))
}

#[derive(Deserialize)]
struct Capture {
    key: Uuid,
    #[serde(flatten)]
    login: Login,
}

pub enum Mode {
    Register { shop: Shop },
    Auto { index: usize, login: Option<Login>, submitted: bool },
    Manual { index: usize },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Access,
    SigningIn,
    Binding,
    Manual,
    Query,
    Results,
    Download,
}

pub struct Portal {
    pub view: WebView,
    pub window: Window,
    pub key: Uuid,
    pub shop_id: Uuid,
    pub mode: Mode,
    pub phase: Phase,
    pub deadline: Instant,
    pub evaluating: bool,
    /// 비어 있지 않으면 사용자가 이 가운데 고르기를 기다린다.
    pub choices: Vec<StoreView>,
    pub captured: Option<Login>,
    target: Arc<Mutex<Option<PathBuf>>>,
}

impl Portal {
    pub fn open(
        event_loop: &EventLoopWindowTarget<Event>,
        proxy: EventLoopProxy<Event>,
        profile: PathBuf,
        shop: &Shop,
        mode: Mode,
        period_hint: Option<String>,
    ) -> Result<Self> {
        std::fs::create_dir_all(&profile)?;
        let key = Uuid::new_v4();
        let is_register = matches!(mode, Mode::Register { .. });
        let is_auto = matches!(mode, Mode::Auto { .. });
        let start_url = match &mode {
            Mode::Register { .. } | Mode::Manual { .. } | Mode::Auto { login: Some(_), .. } => LOGIN_URL,
            _ => REPORT_URL,
        };
        let title = if let Some(hint) = period_hint {
            format!("{} · 조회 기간 {hint} · 제로페이", shop.name)
        } else {
            format!("{} · 제로페이 로그인", shop.name)
        };
        let window = WindowBuilder::new()
            .with_title(title)
            .with_visible(false)
            .with_inner_size(LogicalSize::new(1140, 760))
            .build(event_loop)?;
        let mut context = WebContext::new(Some(profile));
        let capture_key = if is_register { serde_json::to_string(&key)? } else { "null".to_owned() };
        let manual = matches!(mode, Mode::Manual { .. });
        let script =
            format!("(() => {{ const CAPTURE_KEY = {capture_key}, MANUAL_MODE = {manual}; {PORTAL_SCRIPT} }})();");
        let target = Arc::new(Mutex::new(None::<PathBuf>));
        let download_target = Arc::clone(&target);
        let permission_target = Arc::clone(&target);
        let download_proxy = proxy.clone();
        let navigation_proxy = proxy.clone();
        let view = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(start_url)
            .with_devtools(false)
            .with_browser_accelerator_keys(false)
            .with_default_context_menus(false)
            .with_initialization_script(script)
            .with_ipc_handler(move |request| {
                if !is_register || !official(request.uri()) || request.uri().path() != "/UI_HP_005.act" {
                    return;
                }
                let body = Zeroizing::new(request.into_body());
                if body.len() > 1024 {
                    return;
                }
                if let Ok(data) = serde_json::from_str::<Capture>(&body)
                    && data.key == key
                    && data.login.usable()
                {
                    let _ = proxy.send_event(Event::Credentials(key, data.login));
                }
            })
            .with_navigation_handler(move |url| {
                let Ok(uri) = url.parse::<Uri>() else {
                    return false;
                };
                if official(&uri) {
                    return true;
                }
                if login_redirect(&uri) {
                    let _ = navigation_proxy.send_event(Event::SecureLogin(key));
                }
                false
            })
            .with_new_window_req_handler(move |url, _| {
                if !is_auto
                    && (url == "about:blank" || url.parse::<Uri>().is_ok_and(|uri| uri.scheme_str() == Some("https")))
                {
                    NewWindowResponse::Allow
                } else {
                    NewWindowResponse::Deny
                }
            })
            .with_permission_handler(move |kind| {
                if kind == PermissionKind::AutomaticDownloads
                    && permission_target.lock().is_ok_and(|target| target.is_some())
                {
                    PermissionResponse::Allow
                } else {
                    PermissionResponse::Deny
                }
            })
            .with_download_started_handler(move |url, path| {
                if !official_download(&url) {
                    return false;
                }
                let Some(target) = download_target.lock().ok().and_then(|mut target| target.take()) else {
                    return false;
                };
                *path = target;
                true
            })
            .with_download_completed_handler(move |url, path, success| {
                if official_download(&url) {
                    let _ = download_proxy.send_event(Event::Downloaded(key, path, success));
                }
            })
            .build(&window)?;
        if !is_auto {
            window.set_visible(true);
            window.set_focus();
        }
        Ok(Self {
            view,
            window,
            key,
            shop_id: shop.id,
            mode,
            phase: Phase::Access,
            deadline: Instant::now() + Duration::from_secs(30),
            evaluating: false,
            choices: Vec::new(),
            captured: None,
            target,
        })
    }

    pub fn arm(&self, path: PathBuf) {
        *self.target.lock().unwrap() = Some(path);
    }

    pub fn disarm(&self) {
        *self.target.lock().unwrap() = None;
    }

    pub fn enter(&mut self, phase: Phase, seconds: u64) {
        self.phase = phase;
        self.choices.clear();
        self.deadline = Instant::now() + Duration::from_secs(seconds);
    }

    pub fn eval(&mut self, proxy: &EventLoopProxy<Event>, method: &str, args: &str) -> Result<()> {
        let key = self.key;
        let proxy = proxy.clone();
        let script = Zeroizing::new(format!("window.__zeroPayDesktop?.{method}({args}) ?? 'pending'"));
        self.view.evaluate_script_with_callback(&script, move |result| {
            let value = serde_json::from_str::<String>(&result).unwrap_or_default();
            let _ = proxy.send_event(Event::Evaluated(key, value));
        })?;
        self.evaluating = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_only_the_verified_login_redirect_to_https() {
        let redirect: Uri = "http://www.zeropay.or.kr/UI_HP_005.act".parse().unwrap();
        assert!(!official(&redirect));
        assert!(login_redirect(&redirect));
        assert!(official(&LOGIN_URL.parse().unwrap()));
        for address in [
            "http://www.zeropay.or.kr/UI_HP_002_03_01.act",
            "http://www.zeropay.or.kr.example.org/UI_HP_005.act",
            "http://www.zeropay.or.kr@evil.example/UI_HP_005.act",
            "http://www.zeropay.or.kr:8000/UI_HP_005.act",
        ] {
            let uri = address.parse::<Uri>().unwrap();
            assert!(!login_redirect(&uri));
            assert!(!official(&uri));
        }
    }
}
