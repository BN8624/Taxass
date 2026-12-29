// 크롬·엣지 확장 프로그램과 앱을 잇는 통로: 앱은 이름 있는 파이프를 열어 두고, 브라우저가 띄운 연결 도우미(native_host)가 여기에 붙는다
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::browser::{AccountId, FetchRequest, FetchResult, JobOutput, Problem, REQUEST_GAP, Trouble};

const NOT_LOGGED_IN: Problem = Problem(
    Trouble::NotLoggedIn,
    "브라우저에 cardsales.or.kr 로그인이 돼 있지 않습니다. 크롬·엣지에서 받을 계정으로 먼저 로그인한 뒤 다시 눌러 주세요",
);
const NOT_CONNECTED: Problem = Problem(
    Trouble::NotConnected,
    "크롬·엣지 확장 프로그램과 연결되지 않았습니다. 확장 프로그램을 설치했는지, 브라우저가 켜져 있는지 확인해 주세요 (브라우저를 켠 뒤 30초쯤 걸릴 수 있습니다)",
);
const NO_TAB: &str =
    "크롬·엣지에 cardsales.or.kr 탭이 없습니다. 브라우저에서 사이트에 로그인해 두고 그 탭을 닫지 말아 주세요";

/// 앱과 연결 도우미가 같이 쓰는 파이프 이름 (Windows 사용자마다 따로).
pub fn pipe_name() -> String {
    let user: String =
        std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!(r"\\.\pipe\card_sales_bridge_{user}")
}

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
    bridge: Option<Arc<Bridge>>,
    pinned: Option<(Client, u64, AccountId)>,
    gap: Duration,
}

impl Extension {
    pub fn new(base: &str) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            bridge: BRIDGE.get().cloned(),
            pinned: None,
            gap: REQUEST_GAP,
        }
    }

    fn output(reply: Value) -> Result<(u64, JobOutput)> {
        if reply["type"] != "session" {
            bail!("처음 확인한 카드매출 탭 또는 계정을 확인할 수 없습니다");
        }
        let tab = reply["tabId"].as_u64().context("카드매출 도우미를 다시 불러온 뒤 받으세요")?;
        let groups = serde_json::from_value(reply["groups"].clone()).context("가맹점그룹 형식이 잘못됐습니다")?;
        let member_id = reply["memberId"].as_str().map(String::from);
        Ok((tab, JobOutput { member_id, groups, results: Vec::new() }))
    }

    // 계정 확인은 도우미가 요청 두 번(그룹, 회원)을 보내므로 그 사이의 간격도 알려 준다.
    fn session(&self, tab: Option<u64>) -> Value {
        let mut msg = json!({"type": "session", "base": self.base, "gapMs": self.gap.as_millis() as u64});
        if let Some(tab) = tab {
            msg["tabId"] = tab.into();
        }
        msg
    }

    async fn check_tab(&self, bridge: &Bridge, client: &Client, tab: u64, identity: &AccountId) -> Result<JobOutput> {
        let reply = bridge.request(client, self.session(Some(tab)), Duration::from_secs(60)).await?;
        let (seen, output) = Self::output(reply)?;
        if seen != tab {
            bail!("처음 확인한 카드매출 탭이 아닙니다");
        }
        identity.check(&output)?;
        Ok(output)
    }

    pub async fn run(&mut self, requests: &[FetchRequest], verify: bool, finish: bool) -> Result<JobOutput> {
        let bridge = self.bridge.clone().ok_or(NOT_CONNECTED)?;
        if self.pinned.is_none() {
            if !requests.is_empty() {
                bail!("카드매출 받기 전 로그인 확인이 필요합니다");
            }
            let clients = bridge.clients.lock().unwrap().clone();
            for client in clients {
                match bridge.request(&client, self.session(None), Duration::from_secs(60)).await {
                    Ok(v) if v["type"] == "session" => {
                        let (tab, output) = Self::output(v)?;
                        if !finish {
                            self.pinned = Some((client, tab, AccountId::from_output(&output)?));
                        }
                        return Ok(output);
                    }
                    Ok(v) if v["type"] == "not_logged_in" => return Err(NOT_LOGGED_IN.into()),
                    Ok(v) if v["type"] == "no_tab" => (),
                    Ok(_) => bail!("브라우저에서 알 수 없는 답을 받았습니다"),
                    Err(e) => return Err(e),
                }
            }
            if bridge.clients.lock().unwrap().is_empty() {
                if let Some(e) = bridge.error() {
                    bail!("{e}");
                }
                return Err(NOT_CONNECTED.into());
            }
            bail!(NO_TAB);
        }
        let (client, tab, identity) = self.pinned.as_ref().unwrap();
        let mut results = Vec::new();
        for req in requests {
            tokio::time::sleep(self.gap).await;
            let msg = json!({"type": "fetch", "base": self.base, "tabId": tab, "url": req.url, "headers": req.headers});
            let v = bridge.request(client, msg, Duration::from_secs(180)).await?;
            match v["type"].as_str() {
                Some("fetched") if v["tabId"].as_u64() == Some(*tab) => {}
                Some("fetched") => bail!("응답이 처음 확인한 카드매출 탭에서 오지 않았습니다"),
                Some("no_tab") => bail!("받는 중에 cardsales.or.kr 탭이 닫혔습니다"),
                other => bail!("브라우저에서 알 수 없는 답: {}", other.unwrap_or("?")),
            }
            if v["status"] != 200 {
                bail!("카드매출 요청 실패 (HTTP {}). 수집을 중단했습니다.", v["status"]);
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
        let mut output = JobOutput::default();
        if verify {
            tokio::time::sleep(self.gap).await;
            output = self.check_tab(&bridge, client, *tab, identity).await?;
        }
        output.results = results;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn login_and_connection_problems_carry_their_kind() {
        use crate::browser::trouble;
        let run = async |bridge: Option<Arc<Bridge>>| {
            let mut site = Extension { base: "https://x".into(), bridge, pinned: None, gap: Duration::ZERO };
            let e = site.run(&[], true, false).await.err().unwrap();
            trouble(&e.context("덧붙인 설명"))
        };
        assert_eq!(run(None).await, Some(Trouble::NotConnected));
        assert_eq!(run(Some(Default::default())).await, Some(Trouble::NotConnected));
        for (reply, kind) in [("not_logged_in", Some(Trouble::NotLoggedIn)), ("no_tab", None), ("새 답", None)] {
            let (tx, mut rx) = mpsc::unbounded_channel::<(Value, oneshot::Sender<Value>)>();
            let bridge = Arc::new(Bridge::default());
            bridge.clients.lock().unwrap().push(Client { id: 1, browser: Default::default(), tx });
            tokio::spawn(async move {
                while let Some((_, tx)) = rx.recv().await {
                    let _ = tx.send(json!({"type": reply}));
                }
            });
            assert_eq!(run(Some(bridge)).await, kind, "{reply}");
        }
    }

    #[tokio::test]
    async fn interrupted_second_month_keeps_first_and_resumes_with_overlap() {
        use crate::{
            browser::{Browser, BrowserKind},
            fetch::{FetchJob, fetch_using, received_through},
            period::Month,
        };
        let dir = tempfile::tempdir().unwrap();
        let from = Month { year: 2026, month: 1 };
        let job = FetchJob {
            from,
            to: from.next(),
            out: dir.path().into(),
            site_url: "https://example.invalid".into(),
            browser: BrowserKind::Extension,
            companies: vec![],
        };
        let gap = Duration::ZERO;
        for stop in [true, false] {
            let (tx, mut rx) = mpsc::unbounded_channel::<(Value, oneshot::Sender<Value>)>();
            let bridge = Arc::new(Bridge::default());
            bridge.clients.lock().unwrap().push(Client { id: 1, browser: Default::default(), tx });
            let worker = tokio::spawn(async move {
                let mut queried = vec![];
                while let Some((msg, tx)) = rx.recv().await {
                    let reply = if msg["type"] == "session" {
                        json!({"type":"session","tabId":7,"memberId":"A","groups":[{"code":"G","codeName":"G"}]})
                    } else {
                        let url = url::Url::parse(&format!("https://example.invalid{}", msg["url"].as_str().unwrap()))
                            .unwrap();
                        let start = url.query_pairs().find(|(k, _)| k == "q.searchStrDate").unwrap().1.into_owned();
                        queried.push(start.clone());
                        let status = if stop && start == "2026-02-01" { 403 } else { 200 };
                        let body = format!(
                            r#"<form id="searchForm"><input id="oldSearchStrDate" value="{start}"><table><tbody id="tbodyMain"><tr><td>조회된 내역이 없습니다</td></tr></tbody></table></form>"#
                        );
                        json!({"type":"fetched","tabId":7,"status":status,"body":base64::engine::general_purpose::STANDARD.encode(body)})
                    };
                    tx.send(reply).unwrap();
                }
                queried
            });
            let browser =
                Browser::Extension(Extension { base: job.site_url.clone(), bridge: Some(bridge), pinned: None, gap });
            let out = fetch_using(browser, &job, &|_| {}, job.to.last_day()).await;
            let queried = worker.await.unwrap();
            if stop {
                assert!(out.unwrap_err().to_string().contains("403"));
                assert_eq!(queried, ["2026-01-01", "2026-01-21", "2026-02-01"]);
                let db = dir.path().join("test.sqlite3");
                let through = |from| received_through(&db, r#"["A","G"]"#, from, job.to).unwrap();
                assert_eq!(through(from), Some(from));
                assert_eq!(through(job.to), None);
            } else {
                assert_eq!(out.unwrap().rows, 0);
                assert_eq!(queried, ["2026-01-25", "2026-02-01", "2026-02-21"]);
            }
        }
    }

    #[tokio::test]
    async fn changed_or_unidentified_batch_never_replaces_the_monthly_export() {
        use crate::browser::{Browser, BrowserKind};
        use crate::fetch::{FetchJob, fetch_using};
        use crate::period::Month;
        use calamine::{Data, Reader, Xlsx, open_workbook};
        for (phase, member, group, tab) in [
            (1, None, "G", 7),
            (2, Some("B"), "G", 7),
            (2, Some("A"), "H", 7),
            (2, Some("A"), "G", 8),
            (2, None, "G", 7),
            (0, Some("A"), "G", 7),
        ] {
            let (tx, mut rx) = mpsc::unbounded_channel::<(Value, oneshot::Sender<Value>)>();
            let bridge = Arc::new(Bridge::default());
            bridge.clients.lock().unwrap().push(Client { id: 1, browser: Default::default(), tx });
            let worker = tokio::spawn(async move {
                let mut n = 0;
                let mut seen = vec![];
                while let Some((msg, tx)) = rx.recv().await {
                    seen.push((msg["type"].as_str().unwrap().to_owned(), std::time::Instant::now()));
                    let reply = if msg["type"] == "session" {
                        n += 1;
                        assert_eq!(msg["gapMs"], 20);
                        if n > 1 {
                            assert_eq!(msg["tabId"], 7);
                        }
                        let (m, g, t) = if n == phase { (member, group, tab) } else { (Some("A"), "G", 7) };
                        json!({"type":"session","tabId":t,"memberId":m,"groups":[{"code":g,"codeName":"G"}]})
                    } else {
                        assert_eq!(msg["tabId"], 7);
                        let url = msg["url"].as_str().unwrap();
                        let bytes = if url.starts_with("/page/api/purchase/termDetailExcel") {
                            include_bytes!("../tests/fixtures/synthetic-dates.xls").to_vec()
                        } else {
                            let first = url.contains("2026-01-01");
                            let start = if first { "2026-01-01" } else { "2026-01-21" };
                            let rows = if first {
                                [("20260110",1200),("20260119",300)].map(|(d,a)|format!(r#"<tr><td><input name="chkArrBase" value="{d}"><input name="amt" value="{a}"><input name="tcnt" value="1"></td></tr>"#)).join("")
                            } else {
                                "<tr><td>조회된 내역이 없습니다</td></tr>".into()
                            };
                            format!(r#"<form id="searchForm"><input id="oldSearchStrDate" value="{start}"><table><tbody id="tbodyMain">{rows}</tbody></table></form>"#).into_bytes()
                        };
                        json!({"type":"fetched","tabId":7,"status":200,"body":base64::engine::general_purpose::STANDARD.encode(bytes)})
                    };
                    tx.send(reply).unwrap();
                }
                seen
            });
            let gap = Duration::from_millis(20);
            let directory = tempfile::tempdir().unwrap();
            let out = directory.path().join("카드매입내역_G_2026-01.xlsx");
            std::fs::write(&out, b"previous").unwrap();
            let month = Month { year: 2026, month: 1 };
            let job = FetchJob {
                from: month,
                to: month,
                out: directory.path().into(),
                site_url: "https://example.invalid".into(),
                browser: BrowserKind::Extension,
                companies: vec![],
            };
            let browser =
                Browser::Extension(Extension { base: job.site_url.clone(), bridge: Some(bridge), pinned: None, gap });
            let result = fetch_using(browser, &job, &|_| {}, month.last_day()).await;
            let seen = worker.await.unwrap();
            assert!(seen.windows(2).all(|w| w[1].1 - w[0].1 >= gap), "{seen:?}");
            if phase != 1 {
                let kinds: Vec<_> = seen.iter().map(|(kind, _)| kind.as_str()).collect();
                assert_eq!(kinds, ["session", "fetch", "fetch", "fetch", "session"]);
            }
            if phase == 0 {
                let saved = result.unwrap();
                assert_eq!(saved.rows, 2);
                assert_eq!(std::fs::read(&out).unwrap(), b"previous");
                let mut wb: Xlsx<_> = open_workbook(&saved.path).unwrap();
                let range = wb.worksheet_range_at(0).unwrap().unwrap();
                assert_eq!(range[(1, 1)], Data::String("0007".into()));
                assert_eq!(range[(2, 5)], Data::Float(300.0));
            } else {
                let error = result.unwrap_err().to_string();
                let reason = if tab != 7 {
                    "탭"
                } else if member.is_none() {
                    "회원 ID"
                } else {
                    "바뀌어"
                };
                assert!(error.contains(reason), "session {phase}: {error}");
                assert_eq!(std::fs::read(&out).unwrap(), b"previous");
            }
        }
    }

    fn deposit_book(day: &str, sales: i64, paid: i64) -> Vec<u8> {
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        let total = paid.to_string();
        let values = [day, "가상카드"];
        for (r, row) in [&["건수", "1", "합계", &total][..], &["입금일자", "카드사", "매출건수", "실입금"], &values]
            .iter()
            .enumerate()
        {
            for (c, v) in row.iter().enumerate() {
                ws.write(r as u32, c as u16, *v).unwrap();
            }
        }
        ws.write(2, 2, sales).unwrap();
        ws.write(2, 3, paid).unwrap();
        wb.save_to_buffer().unwrap()
    }

    #[tokio::test]
    async fn deposits_are_checked_by_day_and_finished_months_survive_a_stop() {
        use crate::browser::{Browser, BrowserKind};
        use crate::fetch::{Deposits, FetchJob, collect_deposits};
        use crate::period::Month;
        // 둘째 달에서 생기는 문제: 없음, 화면과 다른 금액, 달 끝에서 바뀐 계정, 해석할 수 없는 화면
        for (problem, reason) in [("", ""), ("amount", "대조 실패"), ("account", "바뀌어"), ("page", "목록이 아닌")]
        {
            let (tx, mut rx) = mpsc::unbounded_channel::<(Value, oneshot::Sender<Value>)>();
            let bridge = Arc::new(Bridge::default());
            bridge.clients.lock().unwrap().push(Client { id: 1, browser: Default::default(), tx });
            let worker = tokio::spawn(async move {
                let (mut kinds, mut sessions) = (vec![], 0);
                while let Some((msg, tx)) = rx.recv().await {
                    let reply = if msg["type"] == "session" {
                        kinds.push("session");
                        sessions += 1;
                        let member = if problem == "account" && sessions == 3 { "B" } else { "A" };
                        json!({"type":"session","tabId":7,"memberId":member,"groups":[{"code":"G","codeName":"가상상사"}]})
                    } else {
                        let url = msg["url"].as_str().unwrap();
                        let parsed = url::Url::parse(&format!("https://example.invalid{url}")).unwrap();
                        let start = parsed.query_pairs().find(|(k, _)| k == "q.startDate").unwrap().1.into_owned();
                        let second = start == "2026-08-01";
                        let body = if url.starts_with("/page/api/payment/termDetailList/excel?") {
                            kinds.push("excel");
                            assert!(url.contains("q.loginId=A&") && url.contains("stdDateArray=%2C20260"));
                            let paid = if second && problem == "amount" { 899 } else { 900 };
                            deposit_book(&start.replace("-01", "-10"), 3, paid)
                        } else {
                            kinds.push("list");
                            assert!(
                                url.starts_with("/page/api/payment/termListAjax?") && msg["headers"]["AJAX"] == "true"
                            );
                            if second && problem == "page" {
                                b"<html></html>".to_vec()
                            } else {
                                let day = start.replace("-01", "10").replace('-', "");
                                json!({"resultList":[{"dt":day,"pcaCnt":"3","rcpScdAmt":"900"}]})
                                    .to_string()
                                    .into_bytes()
                            }
                        };
                        json!({"type":"fetched","tabId":7,"status":200,"body":base64::engine::general_purpose::STANDARD.encode(body)})
                    };
                    tx.send(reply).unwrap();
                }
                kinds
            });
            let dir = tempfile::tempdir().unwrap();
            let from = Month { year: 2026, month: 7 };
            let job = FetchJob {
                from,
                to: from.next(),
                out: dir.path().into(),
                site_url: "https://example.invalid".into(),
                browser: BrowserKind::Extension,
                companies: vec![],
            };
            let gap = Duration::ZERO;
            let browser =
                Browser::Extension(Extension { base: job.site_url.clone(), bridge: Some(bridge), pinned: None, gap });
            let got: Mutex<Option<Deposits>> = Mutex::default();
            let result = collect_deposits(browser, &job, None, &got, &|_| {}, job.to.last_day()).await;
            let kinds = worker.await.unwrap();
            let got = got.into_inner().unwrap().unwrap();
            if problem.is_empty() {
                result.unwrap();
                assert_eq!(kinds, ["session", "list", "excel", "session", "list", "excel", "session"]);
                assert_eq!(got.period(), Some((from, job.to)));
                let saved = got.export(dir.path()).unwrap();
                assert_eq!(saved.rows, 2);
                assert!(saved.path.ends_with("카드입금내역_가상상사_2026-07_2026-08.xlsx"));
            } else {
                let error = format!("{:#}", result.unwrap_err());
                assert!(error.contains(reason), "{problem}: {error}");
                assert_eq!(got.period(), Some((from, from)));
                assert_eq!(got.export(dir.path()).unwrap().rows, 1);
            }
        }
    }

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
