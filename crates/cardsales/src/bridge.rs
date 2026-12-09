// 크롬·엣지 확장 프로그램과 앱을 잇는 통로: 앱은 이름 있는 파이프를 열어 두고, 브라우저가 띄운 연결 도우미(native_host)가 여기에 붙는다
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::browser::{FetchRequest, FetchResult, JobOutput};
use crate::site::MerchantGroup;

/// 로그인 확인 안내 (화면이 이 문구로 로그인 문제를 알아본다).
pub const NOT_LOGGED_IN: &str = "브라우저에 cardsales.or.kr 로그인이 돼 있지 않습니다. 크롬·엣지에서 받을 계정으로 먼저 로그인한 뒤 다시 눌러 주세요";
const NOT_CONNECTED: &str = "크롬·엣지 확장 프로그램과 연결되지 않았습니다. 확장 프로그램을 설치했는지, 브라우저가 켜져 있는지 확인해 주세요 (브라우저를 켠 뒤 30초쯤 걸릴 수 있습니다)";
const NO_TAB: &str =
    "크롬·엣지에 cardsales.or.kr 탭이 없습니다. 브라우저에서 사이트에 로그인해 두고 그 탭을 닫지 말아 주세요";

/// 앱과 연결 도우미가 같이 쓰는 파이프 이름 (Windows 사용자마다 따로).
pub fn pipe_name() -> String {
    let user: String =
        std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!(r"\\.\pipe\card_sales_bridge_{user}")
}

/// 연결된 브라우저 하나.
#[derive(Clone)]
struct Client {
    #[cfg_attr(not(windows), allow(dead_code))]
    id: u64,
    browser: Arc<Mutex<String>>,
    tx: mpsc::UnboundedSender<(Value, oneshot::Sender<Value>)>,
}

#[derive(Default)]
pub struct Bridge {
    clients: Mutex<Vec<Client>>,
    /// 파이프를 열지 못한 이유 (예: 앱이 이미 하나 더 켜져 있음).
    error: Mutex<Option<String>>,
}

static BRIDGE: OnceLock<Arc<Bridge>> = OnceLock::new();

/// 앱이 켜질 때 한 번 파이프를 연다.
pub fn start() -> Arc<Bridge> {
    BRIDGE
        .get_or_init(|| {
            let bridge = Arc::new(Bridge::default());
            let b = bridge.clone();
            std::thread::spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        *b.error.lock().unwrap() = Some(format!("연결 준비 실패: {e}"));
                        return;
                    }
                };
                if let Err(e) = rt.block_on(serve(b.clone())) {
                    *b.error.lock().unwrap() = Some(format!("{e:#}"));
                }
            });
            bridge
        })
        .clone()
}

impl Bridge {
    /// 연결된 브라우저 이름들 (예: ["Chrome"]).
    pub fn browsers(&self) -> Vec<String> {
        self.clients.lock().unwrap().iter().map(|c| c.browser.lock().unwrap().clone()).collect()
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }

    async fn request(&self, client: &Client, msg: Value, timeout: Duration) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        client.tx.send((msg, tx)).map_err(|_| anyhow!("브라우저 연결이 끊겼습니다"))?;
        let reply = tokio::time::timeout(timeout, rx)
            .await
            .map_err(|_| anyhow!("브라우저가 시간 안에 답하지 않았습니다"))?
            .map_err(|_| anyhow!("브라우저 연결이 끊겼습니다"))?;
        if reply["type"] == "error" {
            bail!("브라우저 확장 프로그램 오류: {}", reply["message"].as_str().unwrap_or("?"));
        }
        Ok(reply)
    }
}

#[cfg(windows)]
async fn serve(bridge: Arc<Bridge>) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::net::windows::named_pipe::ServerOptions;
    let name = pipe_name();
    let mut server = ServerOptions::new().first_pipe_instance(true).create(&name).context(
        "확장 프로그램 연결 통로를 열지 못했습니다 (Taxass나 예전 카드매출 앱이 이미 켜져 있을 수 있습니다)",
    )?;
    static NEXT: AtomicU64 = AtomicU64::new(1);
    loop {
        server.connect().await?;
        let conn = server;
        server = ServerOptions::new().create(&name)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let client =
            Client {
                id: NEXT.fetch_add(1, Ordering::Relaxed), browser: Arc::new(Mutex::new("브라우저".into())), tx
            };
        bridge.clients.lock().unwrap().push(client.clone());
        let b = bridge.clone();
        tokio::spawn(async move {
            handle(conn, client.browser.clone(), rx).await;
            b.clients.lock().unwrap().retain(|c| c.id != client.id);
        });
    }
}

#[cfg(not(windows))]
async fn serve(_bridge: Arc<Bridge>) -> Result<()> {
    bail!("크롬·엣지 연결은 Windows에서만 됩니다")
}

/// 연결 하나: 앱의 요청에 번호를 붙여 보내고, 같은 번호의 답을 돌려준다.
#[cfg_attr(not(windows), allow(dead_code))]
async fn handle<S>(
    conn: S,
    browser: Arc<Mutex<String>>,
    mut rx: mpsc::UnboundedReceiver<(Value, oneshot::Sender<Value>)>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (r, mut w) = tokio::io::split(conn);
    let mut lines = BufReader::new(r).lines();
    let mut pending: HashMap<u64, oneshot::Sender<Value>> = HashMap::new();
    let mut next = 1u64;
    loop {
        tokio::select! {
            req = rx.recv() => {
                let Some((mut msg, reply)) = req else { return };
                msg["id"] = json!(next);
                pending.insert(next, reply);
                next += 1;
                let line = msg.to_string() + "\n";
                if w.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
            line = lines.next_line() => {
                let Ok(Some(line)) = line else { return };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                if v["type"] == "hello" {
                    *browser.lock().unwrap() = v["browser"].as_str().unwrap_or("브라우저").to_string();
                } else if let Some(id) = v["id"].as_u64()
                    && let Some(reply) = pending.remove(&id)
                {
                    let _ = reply.send(v);
                }
            }
        }
    }
}

/// 크롬·엣지 확장 프로그램으로 요청을 실행한다 (에고라이트의 Ego와 같은 역할).
pub struct Extension {
    base: String,
}

impl Extension {
    pub fn new(base: &str) -> Self {
        Self { base: base.trim_end_matches('/').to_string() }
    }

    /// 사이트에 로그인된 브라우저를 찾아 로그인 정보를 확인한 뒤 요청들을 차례로 실행한다.
    pub async fn run(&self, requests: &[FetchRequest]) -> Result<JobOutput> {
        let bridge = BRIDGE.get().cloned().context(NOT_CONNECTED)?;
        let clients = bridge.clients.lock().unwrap().clone();
        if clients.is_empty() {
            match bridge.error() {
                Some(e) => bail!("{e}"),
                None => bail!(NOT_CONNECTED),
            }
        }
        let mut found = None;
        let mut has_tab = false;
        let mut last_err = None;
        for c in &clients {
            match bridge.request(c, json!({"type": "session", "base": self.base}), Duration::from_secs(60)).await {
                Ok(v) if v["type"] == "session" => {
                    found = Some((c.clone(), v));
                    break;
                }
                Ok(v) if v["type"] == "not_logged_in" => has_tab = true,
                Ok(_) => {}
                Err(e) => last_err = Some(e),
            }
        }
        let Some((client, session)) = found else {
            if has_tab {
                bail!(NOT_LOGGED_IN);
            }
            if let Some(e) = last_err {
                return Err(e);
            }
            bail!(NO_TAB);
        };
        let member_id = session["memberId"].as_str().map(String::from);
        let groups: Vec<MerchantGroup> =
            serde_json::from_value(session["groups"].clone()).context("가맹점그룹 형식이 잘못됐습니다")?;

        let mut results = Vec::new();
        for req in requests {
            let msg = json!({"type": "fetch", "base": self.base, "url": req.url, "headers": req.headers});
            let v = bridge.request(&client, msg, Duration::from_secs(180)).await?;
            match v["type"].as_str() {
                Some("fetched") => {}
                Some("no_tab") => bail!("받는 중에 cardsales.or.kr 탭이 닫혔습니다"),
                other => bail!("브라우저에서 알 수 없는 답: {}", other.unwrap_or("?")),
            }
            let body = base64::engine::general_purpose::STANDARD
                .decode(v["body"].as_str().unwrap_or_default())
                .context("받은 내용을 풀 수 없습니다")?;
            std::fs::write(&req.save_as, body).with_context(|| format!("{} 저장 실패", req.save_as))?;
            results.push(FetchResult {
                status: v["status"].as_u64().unwrap_or(0) as u16,
                content_type: v["contentType"].as_str().unwrap_or_default().to_string(),
            });
        }
        Ok(JobOutput { member_id, groups, results })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn matches_replies_by_id_and_reads_hello() {
        let (app, ext) = tokio::io::duplex(1 << 16);
        let browser = Arc::new(Mutex::new(String::new()));
        let (tx, rx) = mpsc::unbounded_channel();
        let b = browser.clone();
        tokio::spawn(async move { handle(app, b, rx).await });

        // 확장 프로그램 쪽 흉내: hello 후, 받은 요청에 같은 id로 답한다.
        let (r, mut w) = tokio::io::split(ext);
        w.write_all(b"{\"type\":\"hello\",\"browser\":\"Edge\"}\n").await.unwrap();
        tokio::spawn(async move {
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let v: Value = serde_json::from_str(&line).unwrap();
                let reply = json!({"id": v["id"], "type": "session", "echo": v["type"]});
                w.write_all((reply.to_string() + "\n").as_bytes()).await.unwrap();
            }
        });
        let (otx, orx) = oneshot::channel();
        tx.send((json!({"type": "session"}), otx)).unwrap();
        let v = orx.await.unwrap();
        assert_eq!(v["echo"], "session");
        assert_eq!(*browser.lock().unwrap(), "Edge");
    }
}
