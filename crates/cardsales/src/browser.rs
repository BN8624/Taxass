// 자료를 받을 브라우저(에고라이트 / 크롬·엣지 확장 프로그램)를 고르고, 두 방식이 함께 쓰는 요청·결과 형식을 정의하는 모듈
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::bridge::Extension;
use crate::ego::Ego;
use crate::site::MerchantGroup;

/// 사용자가 미리 로그인해 두는 브라우저. 처음 켜는 사람은 대부분 크롬·엣지를 쓰므로 그것이 기본.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserKind {
    Ego,
    /// 크롬·엣지에 설치한 확장 프로그램.
    #[default]
    Extension,
}

impl BrowserKind {
    pub const ALL: [BrowserKind; 2] = [BrowserKind::Extension, BrowserKind::Ego];

    /// 따로 설치할 것(확장 프로그램)이 있는지.
    pub fn needs_install_guide(self) -> bool {
        self == BrowserKind::Extension
    }

    pub fn label(self) -> &'static str {
        match self {
            BrowserKind::Ego => "에고라이트",
            BrowserKind::Extension => "크롬·엣지 (확장 프로그램)",
        }
    }
}

/// 화면이 따로 다루는 문제. 안내 문구가 아니라 이 종류로 가린다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    NotLoggedIn,
    NotConnected,
}

#[derive(Debug)]
pub(crate) struct Problem(pub(crate) Trouble, pub(crate) &'static str);

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.1)
    }
}

impl std::error::Error for Problem {}

/// 오류에 설명이 덧붙었어도 종류를 찾는다. 따로 다루지 않는 오류는 None.
pub fn trouble(error: &anyhow::Error) -> Option<Trouble> {
    error.chain().find_map(|e| e.downcast_ref::<Problem>()).map(|p| p.0)
}

/// 사이트 요청 사이에 쉬는 시간. 사이트가 연달아 온 요청을 `Too Many Requests`로 거절한 적이 있다(2026-12-29).
/// 탐지를 피하려는 것이 아니라 요청을 줄이려는 것이므로 무작위로 흔들지 않고, 거절되면 다시 시도하지 않는다.
pub(crate) const REQUEST_GAP: Duration = Duration::from_secs(3);

pub enum Browser {
    Ego(Ego),
    Extension(Extension),
}

impl Browser {
    pub fn new(kind: BrowserKind, base: &str) -> Self {
        match kind {
            BrowserKind::Ego => Browser::Ego(Ego::new(None, base)),
            BrowserKind::Extension => Browser::Extension(Extension::new(base)),
        }
    }

    /// 첫 호출은 요청 없이 로그인된 계정을 확인해 고정한다. 그 뒤로는 고정한 탭에서 요청들을 차례로 보내고, verify면 끝난 뒤
    /// 계정이 그대로인지 한 번 확인한다. verify 없이 받은 자료는 뒤의 verify 호출이 성공하기 전에 저장하면 안 된다.
    /// finish는 에고라이트 작업공간을 정리할지.
    pub async fn run(&mut self, requests: &[FetchRequest], verify: bool, finish: bool) -> Result<JobOutput> {
        match self {
            Browser::Ego(e) => e.run(requests, verify, finish).await,
            Browser::Extension(x) => x.run(requests, verify, finish).await,
        }
    }
}

/// 페이지 안에서 보낼 요청 하나. 응답 본문은 save_as 파일로 저장된다.
#[derive(Debug, Clone, Serialize)]
pub struct FetchRequest {
    pub url: String,
    pub headers: serde_json::Map<String, serde_json::Value>,
    #[serde(rename = "saveAs")]
    pub save_as: String,
}

impl FetchRequest {
    pub fn new(url: String, save_as: &Path) -> Self {
        Self { url, headers: Default::default(), save_as: save_as.to_string_lossy().replace('\\', "/") }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchResult {
    pub status: u16,
    pub content_type: String,
}

/// member_id와 groups는 계정을 확인한 호출에서만 채워진다.
#[derive(Default)]
pub struct JobOutput {
    pub member_id: Option<String>,
    pub groups: Vec<MerchantGroup>,
    pub results: Vec<FetchResult>,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(crate) struct AccountId {
    pub member: String,
    pub group: String,
}

impl AccountId {
    fn read(member: Option<&str>, groups: &[MerchantGroup]) -> Result<Self> {
        let [group] = groups else {
            bail!("카드매출 가맹점그룹을 하나로 확인할 수 없어 이번 받기를 중단했습니다");
        };
        let Some(member) = member.map(str::trim).filter(|s| !s.is_empty()) else {
            bail!("카드매출 회원 ID를 확인할 수 없어 이번 받기를 중단했습니다");
        };
        if group.code.trim().is_empty() {
            bail!("카드매출 가맹점그룹을 확인할 수 없어 이번 받기를 중단했습니다");
        }
        Ok(Self { member: member.into(), group: group.code.clone() })
    }

    pub(crate) fn from_output(output: &JobOutput) -> Result<Self> {
        Self::read(output.member_id.as_deref(), &output.groups)
    }

    pub(crate) fn check(&self, output: &JobOutput) -> Result<()> {
        if self != &Self::from_output(output)? {
            bail!("카드매출 로그인 계정 또는 가맹점그룹이 바뀌어 이번 받기를 중단했습니다");
        }
        Ok(())
    }
}
