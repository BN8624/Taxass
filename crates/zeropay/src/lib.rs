//! 제로페이: 업체마다 따로 로그인한 제로페이 화면에서 결제내역을 기간별로 받아 엑셀 한 파일로 합친다.
//! 원본은 PC의 zeropay 앱(tao + wry 창, WebView2 대시보드, 알림 영역).
//!
//! Taxass에서는 대시보드를 egui 화면으로 바꾸고, 제로페이 화면(WebView2 창)과 받기 진행은
//! `Taxass.exe --zeropay-worker`로 띄운 작업 프로세스가 맡는다. 둘은 원래 대시보드와 같은 명령(`Action`)과
//! 화면 상태(`Model`)를 표준 입출력으로 한 줄에 JSON 하나씩 주고받는다.

#[cfg(windows)]
mod browser;
mod reply;
pub mod report;
pub mod state;
#[cfg(windows)]
pub mod worker;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 업체와 작업 상태를 두는 문서
pub const DOC: storage::Doc = storage::Doc::Shared("zeropay");

/// 작업 프로세스를 띄울 때 주는 인자
pub const WORKER_ARG: &str = "--zeropay-worker";

/// 화면이 작업 프로세스에 보내는 명령(원본 대시보드의 `cmd`와 같다).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Action {
    Ready,
    /// 저장 폴더를 바꾼다(원본은 작업 쪽에서 폴더 선택 창을 띄웠다).
    SetFolder {
        path: PathBuf,
    },
    Open,
    Register {
        name: String,
    },
    Reauth {
        id: Uuid,
    },
    Start {
        shops: Vec<Uuid>,
        start_month: String,
        end_month: String,
    },
    Pause,
    Resume,
    Retry,
    Manual {
        index: usize,
    },
    /// 매장이 여럿일 때 사용자가 고른 매장
    Choose {
        key: state::PortalKey,
    },
    CancelChoice,
}

/// [ZERO-D03] 이 로그인의 매장이 여럿이라 사용자가 골라야 한다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub shop: String,
    pub stores: Vec<StoreView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoreView {
    #[serde(flatten)]
    pub key: state::PortalKey,
    pub name: String,
}

/// 화면에 보이는 업체(로그인 정보는 보내지 않고 저장 여부만).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShopView {
    pub id: Uuid,
    pub name: String,
    pub saved: bool,
}

/// 화면 상태(원본 `render`가 대시보드에 넘기던 값).
#[derive(Clone, Serialize, Deserialize)]
pub struct Model {
    pub shops: Vec<ShopView>,
    /// 기간 처음 값 `YYYY-MM`
    pub from: String,
    pub to: String,
    pub folder: PathBuf,
    pub can_start: bool,
    pub job: Option<state::Job>,
    pub message: String,
    /// 안내가 아니라 문제를 알리는 message다.
    pub trouble: bool,
    /// 지금 제로페이 창이 처리하는 조회 구간
    pub active: Option<usize>,
    pub running: bool,
    pub busy: bool,
    pub merging: bool,
    pub choice: Option<Choice>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Update {
    Model(Box<Model>),
    /// Taxass 창을 앞으로(원본은 대시보드 창을 보였다).
    Focus,
    /// 작업 프로세스를 시작하지 못함
    Fatal {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_keep_the_dashboard_wire_format() {
        let id = Uuid::nil();
        let start = Action::Start { shops: vec![id], start_month: "2026-01".into(), end_month: "2026-03".into() };
        let text = serde_json::to_string(&start).unwrap();
        assert_eq!(
            text,
            r#"{"cmd":"start","shops":["00000000-0000-0000-0000-000000000000"],"start_month":"2026-01","end_month":"2026-03"}"#
        );
        assert_eq!(serde_json::from_str::<Action>(&text).unwrap(), start);
        assert_eq!(serde_json::from_str::<Action>(r#"{"cmd":"pause"}"#).unwrap(), Action::Pause);
    }

    #[test]
    fn updates_round_trip_with_the_job() {
        let shop = state::Shop { id: Uuid::nil(), name: "가나 상점".into(), secret: None, portal_key: None };
        let period = state::Period::from_months("2026-01", "2026-06").unwrap();
        let job = state::Job::new(period, PathBuf::from("out"), &[shop]).unwrap();
        let model = Model {
            shops: vec![ShopView { id: Uuid::nil(), name: "가나 상점".into(), saved: false }],
            from: "2026-01".into(),
            to: "2026-06".into(),
            folder: PathBuf::from("out"),
            can_start: false,
            job: Some(job),
            message: String::new(),
            trouble: true,
            active: Some(1),
            running: true,
            busy: true,
            merging: false,
            choice: Some(Choice {
                shop: "가나 상점".into(),
                stores: vec![StoreView {
                    key: state::PortalKey { business: "00000000000000".into(), store: "S".into() },
                    name: "가상 매장".into(),
                }],
            }),
        };
        let line = serde_json::to_string(&Update::Model(Box::new(model))).unwrap();
        let Update::Model(back) = serde_json::from_str(&line).unwrap() else { panic!("model") };
        assert!(back.trouble && back.choice.unwrap().stores[0].key.store == "S");
        let job = back.job.unwrap();
        assert_eq!(job.segments.len(), 2);
        assert!(matches!(job.segments[1].status, state::Status::Queued));
        assert_eq!(back.active, Some(1));
        assert!(matches!(serde_json::from_str(r#"{"type":"focus"}"#).unwrap(), Update::Focus));
    }
}
