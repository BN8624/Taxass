// 에고라이트(ego-browser)에 작업 스크립트를 보내, 사용자가 로그인해 둔 페이지 안에서 사이트 요청을 실행하는 모듈
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::browser::{AccountId, FetchRequest, FetchResult, JobOutput, Problem, REQUEST_GAP, Trouble};
use crate::site::MerchantGroup;

const JOB_SCRIPT: &str = include_str!("ego_job.js");
/// 에고라이트에서 이 앱이 쓰는 작업공간 이름.
const SPACE_NAME: &str = "card_sales";

const NOT_LOGGED_IN: Problem = Problem(
    Trouble::NotLoggedIn,
    "에고라이트에 cardsales.or.kr 로그인이 돼 있지 않습니다. 에고라이트에서 받을 계정으로 먼저 로그인한 뒤 다시 눌러 주세요",
);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Job<'a> {
    space: &'a str,
    base: &'a str,
    requests: &'a [FetchRequest],
    finish: bool,
    pin: Option<&'a Pin>,
    verify: bool,
    #[serde(rename = "gapMs")]
    gap_ms: u64,
}

#[derive(Serialize)]
struct Pin {
    page: PageKey,
    identity: AccountId,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PageKey {
    space_id: u64,
    label: String,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Message {
    NotLoggedIn,
    Session {
        page: PageKey,
        #[serde(rename = "memberId")]
        member_id: Option<String>,
        groups: Vec<MerchantGroup>,
    },
    Fetched {
        index: usize,
        status: u16,
        #[serde(rename = "contentType")]
        content_type: String,
    },
    Done,
}

pub struct Ego {
    exe: PathBuf,
    base: String,
    pin: Option<Pin>,
}

impl Ego {
    /// 사용자가 에고라이트에 미리 로그인해 둔 계정으로 요청을 실행한다 (앱은 로그인하지 않는다).
    pub fn new(exe: Option<PathBuf>, base: &str) -> Self {
        Self {
            exe: exe.unwrap_or_else(|| PathBuf::from("ego-browser")),
            base: base.trim_end_matches('/').to_string(),
            pin: None,
        }
    }

    /// 로그인된 계정을 확인한 뒤 요청들을 차례로 실행한다. 로그인돼 있지 않으면 NOT_LOGGED_IN 오류.
    pub async fn run(&mut self, requests: &[FetchRequest], verify: bool, finish: bool) -> Result<JobOutput> {
        if self.pin.is_none() && !requests.is_empty() {
            bail!("카드매출 받기 전 로그인 확인이 필요합니다");
        }
        let job = Job {
            space: SPACE_NAME,
            base: &self.base,
            requests,
            finish,
            pin: self.pin.as_ref(),
            verify: verify || self.pin.is_none(),
            gap_ms: REQUEST_GAP.as_millis() as u64,
        };
        let mut events = EventFile::new();
        let mut value = serde_json::to_value(&job)?;
        value["events"] = serde_json::Value::String(events.path.to_string_lossy().replace('\\', "/"));
        let script = JOB_SCRIPT.replacen("__JOB__", &value.to_string(), 1);

        let mut cmd = Command::new(&self.exe);
        cmd.arg("nodejs").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        // 창 없는 GUI 앱에서 실행하면 검은 명령창이 뜨므로 창을 만들지 않게 한다.
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn().with_context(|| {
            format!(
                "ego-browser를 실행하지 못했습니다 ({}). 에고라이트가 설치돼 있는지 확인해 주세요",
                self.exe.display()
            )
        })?;
        {
            let mut stdin = child.stdin.take().context("ego-browser 입력을 열 수 없습니다")?;
            stdin.write_all(script.as_bytes()).await?;
        }
        // ego-browser는 스크립트가 끝날 때까지 출력을 모아 두므로, 진행 소식은 events 파일로 받고
        // 출력(stdout/stderr)은 오류 내용을 알아내는 데만 쓴다.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let stdout = child.stdout.take().context("ego-browser 출력을 열 수 없습니다")?;
        let stderr = child.stderr.take().context("ego-browser 오류 출력을 열 수 없습니다")?;
        forward_lines(stdout, tx.clone());
        forward_lines(stderr, tx);

        let deadline = Instant::now() + Duration::from_secs(120 + 240 * requests.len() as u64);
        let mut p = Progress { session: None, results: vec![None; requests.len()], done: false, not_logged_in: false };
        let mut other = Vec::new();
        let mut tick = tokio::time::interval(Duration::from_millis(300));
        loop {
            tokio::select! {
                line = rx.recv() => {
                    let Some(line) = line else { break };
                    other.push(line.trim_start_matches('\u{feff}').trim_end().to_string());
                }
                _ = tick.tick() => {
                    for line in events.read_new() {
                        apply(&mut p, &line)?;
                    }
                    if Instant::now() > deadline {
                        let _ = child.kill().await;
                        bail!("에고라이트 작업이 시간 안에 끝나지 않았습니다");
                    }
                }
            }
        }
        for line in events.read_new() {
            apply(&mut p, &line)?;
        }
        let status = child.wait().await?;
        if p.not_logged_in {
            return Err(NOT_LOGGED_IN.into());
        }
        if !status.success() || !p.done {
            if other.iter().any(|l| l.contains("Control of this task space is with the user")) {
                bail!(
                    "에고라이트의 '{SPACE_NAME}' 탭을 사용자가 조작하고 있어서 앱이 멈췄습니다. \
                     받는 중에는 그 탭을 건드리지 말고 다시 눌러 주세요"
                );
            }
            bail!("에고라이트 작업 실패: {}", other.iter().take(8).cloned().collect::<Vec<_>>().join("\n"));
        }
        let results = p
            .results
            .into_iter()
            .enumerate()
            .map(|(i, r)| r.ok_or_else(|| anyhow!("{}번째 요청 결과가 없습니다", i + 1)))
            .collect::<Result<Vec<_>>>()?;
        // 탭이 처음 것인지는 스크립트의 mainPage가 확인한다.
        if !job.verify {
            return Ok(JobOutput { results, ..Default::default() });
        }
        let (page, member_id, groups) = p.session.context("로그인 정보가 없습니다")?;
        let output = JobOutput { member_id, groups, results };
        if let Some(pin) = &self.pin {
            if pin.page != page {
                bail!("처음 확인한 에고라이트 탭이 아닙니다");
            }
            pin.identity.check(&output)?;
        } else if !finish {
            self.pin = Some(Pin { page, identity: AccountId::from_output(&output)? });
        }
        Ok(output)
    }
}

struct Progress {
    session: Option<(PageKey, Option<String>, Vec<MerchantGroup>)>,
    results: Vec<Option<FetchResult>>,
    done: bool,
    not_logged_in: bool,
}

/// events 파일의 한 줄(스크립트가 보낸 소식)을 반영한다.
fn apply(p: &mut Progress, line: &str) -> Result<()> {
    let msg = serde_json::from_str::<Message>(line).with_context(|| format!("알 수 없는 메시지: {line}"))?;
    match msg {
        Message::NotLoggedIn => p.not_logged_in = true,
        Message::Session { page, member_id, groups } => p.session = Some((page, member_id, groups)),
        Message::Fetched { index, status, content_type } => {
            if let Some(slot) = p.results.get_mut(index) {
                *slot = Some(FetchResult { status, content_type });
            }
        }
        Message::Done => p.done = true,
    }
    Ok(())
}

/// 스크립트가 소식을 한 줄씩(JSON) 덧붙이는 임시 파일. 읽은 곳 다음부터 새 줄만 읽는다.
struct EventFile {
    path: PathBuf,
    offset: usize,
}

impl EventFile {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("card_sales_ego_{}_{n}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self { path, offset: 0 }
    }

    fn read_new(&mut self) -> Vec<String> {
        let Ok(bytes) = std::fs::read(&self.path) else { return Vec::new() };
        let Some(end) = bytes.iter().rposition(|&b| b == b'\n').map(|i| i + 1) else { return Vec::new() };
        if end <= self.offset {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&bytes[self.offset..end]).into_owned();
        self.offset = end;
        text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
    }
}

impl Drop for EventFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn forward_lines<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    reader: R,
    tx: tokio::sync::mpsc::UnboundedSender<String>,
) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn job_is_embedded_as_json() {
        let reqs = [FetchRequest::new("/page/purchase/term?a=1".into(), Path::new(r"C:\tmp\x.html"))];
        let job = Job {
            space: SPACE_NAME,
            base: "https://www.cardsales.or.kr",
            requests: &reqs,
            finish: false,
            pin: None,
            verify: true,
            gap_ms: 0,
        };
        let json = serde_json::to_string(&job).unwrap();
        let script = JOB_SCRIPT.replacen("__JOB__", &json, 1);
        assert!(!script.contains("__JOB__"));
        assert!(script.contains(r#""saveAs":"C:/tmp/x.html""#));
        assert!(!json.contains("login"));
    }

    #[test]
    fn parses_messages() {
        let m: Message =
            serde_json::from_str(r#"{"type":"session","page":{"spaceId":1,"label":"p1"},"memberId":"abc","groups":[{"code":"1","codeName":"A"}]}"#)
                .unwrap();
        assert!(
            matches!(m, Message::Session { ref member_id, ref groups, .. } if member_id.as_deref() == Some("abc") && groups[0].name == "A")
        );
        let m: Message =
            serde_json::from_str(r#"{"type":"session","page":{"spaceId":1,"label":"p1"},"memberId":null,"groups":[]}"#)
                .unwrap();
        assert!(matches!(m, Message::Session { member_id: None, .. }));
        let m: Message =
            serde_json::from_str(r#"{"type":"fetched","index":2,"status":200,"contentType":"x"}"#).unwrap();
        assert!(matches!(m, Message::Fetched { index: 2, status: 200, .. }));
        assert!(matches!(
            serde_json::from_str::<Message>(r#"{"type":"not_logged_in"}"#).unwrap(),
            Message::NotLoggedIn
        ));
    }
}
