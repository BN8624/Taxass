// 급여 화면과 크롬 '위하고 급여 받기' 확장 프로그램을 잇는 통로: 이름 있는 파이프로 받기를 시키고 진행 소식을 받는다
//! 카드매출과 같은 방식이다. 앱이 파이프를 열어 두고, 크롬이 띄운 연결 도우미(Taxass 복사본)가 여기에 붙는다.
//! 앱 → 확장: `{"type":"run","prior":bool,"kinds":[..],"id":n}` 한 줄. `kinds`는 받을 자료의 키다(`fetch_kinds`).
//! 확장 → 앱: hello, 요청에 대한 답(started / refused), 받는 동안의 status / log, 끝의 done / failed.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

#[cfg(any(windows, test))]
use serde_json::Value;
use serde_json::json;

/// 확장 프로그램이 찾는 연결 도우미 이름 (crates/payroll/extension/background.js 의 HOST와 같아야 함).
pub const HOST_NAME: &str = "com.taxass.payroll";
/// crates/payroll/extension/manifest.json 의 key로 정해지는 확장 프로그램 ID.
pub const EXTENSION_ID: &str = "pknlnicbpdkjbbfcnhpigibnmngjbdod";

/// 앱과 연결 도우미가 같이 쓰는 파이프 이름 (Windows 사용자마다 따로, 카드매출 파이프와 다름).
pub fn pipe_name() -> String {
    let user: String =
        std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!(r"\\.\pipe\taxass_payroll_bridge_{user}")
}

/// 연결 도우미가 붙을 파이프. 'Taxass 도우미'는 급여·카드매출 두 부분이 각자 이어지며 인사말에 부분을 적는다.
/// 인사말에 부분이 없으면(예전 확장) 띄운 확장의 ID로 가린다: 예전 카드매출 도우미면 카드매출, 아니면 급여.
pub fn pipe_for(extension_id: &str, first: &[u8]) -> String {
    match cardsales::native_host::hello_part(first).as_deref() {
        Some("card") => cardsales::bridge::pipe_name(),
        Some(_) => pipe_name(),
        None if extension_id == cardsales::native_host::EXTENSION_ID => cardsales::bridge::pipe_name(),
        None => pipe_name(),
    }
}

/// 이 실행 파일을 크롬·엣지의 급여 연결 도우미로 등록한다 (켤 때마다 다시 써서 실행 파일을 옮겨도 맞춘다).
pub fn register() -> anyhow::Result<PathBuf> {
    cardsales::native_host::register_host(
        HOST_NAME,
        "Taxass 급여(위하고) 연결 도우미",
        &[EXTENSION_ID],
        &crate::paths::payroll_host_dir(),
    )
}

/// 확장 프로그램이 알려 온 것.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub enum Event {
    /// 위하고 탭이 받기를 시작했다.
    Started,
    /// 받기를 시작하지 못했다(위하고 탭 없음, 메인화면이 아님 등).
    Refused(String),
    /// 지금 받는 자료(예: "월별 급여대장 3월").
    Status(String),
    /// 진행 기록 한 줄. bad면 손으로 확인할 줄.
    Log { text: String, bad: bool },
    /// 다 받았다: 받은 파일 전체 경로와 손으로 확인할 자료 이름.
    /// `empty`: 위하고에서 급여가 없는 달로 확인한 월(복사할지 묻는 창이 뜬 달)
    Done { files: Vec<PathBuf>, todo: Vec<String>, empty: Vec<u32> },
    /// 받는 중에 멈췄다(탭이 닫힘 등).
    Failed(String),
}

/// 확장 프로그램이 보낸 한 줄을 읽는다. hello(브라우저 이름)는 따로 돌려준다.
#[cfg(any(windows, test))]
fn parse(line: &str) -> Option<Result<Event, String>> {
    let v: Value = serde_json::from_str(line).ok()?;
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let list = |k: &str| -> Vec<String> {
        v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
    };
    Some(Ok(match v["type"].as_str()? {
        "hello" => return Some(Err(v["browser"].as_str().unwrap_or("브라우저").to_string())),
        "started" => Event::Started,
        "refused" => Event::Refused(text("message")),
        "status" => Event::Status(text("text")),
        "log" => Event::Log { text: text("text"), bad: v["bad"].as_bool().unwrap_or(false) },
        "done" => Event::Done {
            files: list("files").into_iter().map(PathBuf::from).collect(),
            todo: list("todo"),
            empty: v["empty"]
                .as_array()
                .map(|a| {
                    a.iter().filter_map(|x| x.as_u64()).filter(|m| (1..=12).contains(m)).map(|m| m as u32).collect()
                })
                .unwrap_or_default(),
        },
        "failed" => Event::Failed(text("message")),
        _ => return None,
    }))
}

#[derive(Default)]
struct State {
    /// 지금 붙어 있는 브라우저: (연결 번호, 이름, 보낼 통로)
    client: Option<(u64, String, tokio::sync::mpsc::UnboundedSender<String>)>,
    events: Vec<Event>,
    /// 파이프를 열지 못한 이유 (예: Taxass가 이미 하나 더 켜져 있음).
    error: Option<String>,
    next_id: u64,
    waiting: bool,
}

#[cfg(any(windows, test))]
impl State {
    fn disconnect(&mut self) {
        self.client = None;
        if std::mem::take(&mut self.waiting) {
            self.events.push(Event::Failed("크롬 연결이 끊겨 받기를 중단했습니다. 연결되면 다시 눌러 주세요.".into()));
        }
    }
}

#[derive(Default)]
pub struct Link {
    state: Mutex<State>,
}

static LINK: OnceLock<Arc<Link>> = OnceLock::new();

/// 급여 화면을 처음 열 때 한 번 파이프를 연다.
pub fn start() -> Arc<Link> {
    LINK.get_or_init(|| {
        let link = Arc::new(Link::default());
        let l = link.clone();
        std::thread::spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    l.state.lock().unwrap().error = Some(format!("연결 준비 실패: {e}"));
                    return;
                }
            };
            if let Err(e) = rt.block_on(serve(l.clone())) {
                l.state.lock().unwrap().error = Some(e);
            }
        });
        link
    })
    .clone()
}

impl Link {
    #[cfg(test)]
    pub fn with_events(events: Vec<Event>) -> Self {
        Self { state: Mutex::new(State { events, ..State::default() }) }
    }

    /// 붙어 있는 브라우저 이름(없으면 None).
    pub fn browser(&self) -> Option<String> {
        self.state.lock().unwrap().client.as_ref().map(|c| c.1.clone())
    }

    pub fn error(&self) -> Option<String> {
        self.state.lock().unwrap().error.clone()
    }

    /// 위하고 탭에 받기를 시킨다. 답은 `take_events`로 온다(Started 또는 Refused).
    pub fn run(&self, prior: bool, kinds: &[&str]) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        s.next_id += 1;
        let id = s.next_id;
        let Some((_, _, tx)) = &s.client else {
            return Err("크롬 확장 프로그램과 연결되지 않았습니다. 확장 프로그램을 설치했는지, 크롬이 켜져 있는지 확인해 주세요(크롬을 켠 뒤 30초쯤 걸릴 수 있습니다).".into());
        };
        tx.send(json!({"type": "run", "prior": prior, "kinds": kinds, "id": id}).to_string())
            .map_err(|_| "크롬 연결이 끊겼습니다. 잠시 뒤 다시 눌러 주세요.".to_string())?;
        s.waiting = true;
        Ok(())
    }

    /// 쌓인 소식을 꺼낸다.
    pub fn take_events(&self) -> Vec<Event> {
        std::mem::take(&mut self.state.lock().unwrap().events)
    }

    /// 연결 하나: 앱의 요청을 보내고, 받은 줄을 소식으로 쌓는다. 연결이 끊기면 돌아온다.
    #[cfg(any(windows, test))]
    async fn handle<S>(&self, id: u64, conn: S)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let (r, mut w) = tokio::io::split(conn);
        let mut lines = BufReader::new(r).lines();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        {
            let mut s = self.state.lock().unwrap();
            s.disconnect();
            s.client = Some((id, "브라우저".into(), tx));
        }
        loop {
            tokio::select! {
                out = rx.recv() => {
                    let Some(out) = out else { break };
                    if w.write_all((out + "\n").as_bytes()).await.is_err() || w.flush().await.is_err() {
                        break;
                    }
                }
                line = lines.next_line() => {
                    let Ok(Some(line)) = line else { break };
                    let mut s = self.state.lock().unwrap();
                    if s.client.as_ref().is_none_or(|c| c.0 != id) {
                        break;
                    }
                    match parse(&line) {
                        Some(Ok(e)) if s.waiting => {
                            if matches!(e, Event::Done { .. } | Event::Refused(_) | Event::Failed(_)) {
                                s.waiting = false;
                            }
                            s.events.push(e);
                        }
                        Some(Err(browser)) => {
                            if let Some(c) = s.client.as_mut() {
                                c.1 = browser;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let mut s = self.state.lock().unwrap();
        if s.client.as_ref().is_some_and(|c| c.0 == id) {
            s.disconnect();
        }
    }
}

#[cfg(windows)]
async fn serve(link: Arc<Link>) -> Result<(), String> {
    use tokio::net::windows::named_pipe::ServerOptions;
    let name = pipe_name();
    let mut server = ServerOptions::new().first_pipe_instance(true).create(&name).map_err(|_| {
        "확장 프로그램 연결 통로를 열지 못했습니다(Taxass가 이미 하나 더 켜져 있을 수 있습니다).".to_string()
    })?;
    let mut id = 0u64;
    loop {
        server.connect().await.map_err(|e| e.to_string())?;
        let conn = server;
        server = ServerOptions::new().create(&name).map_err(|e| e.to_string())?;
        id += 1;
        let (l, n) = (link.clone(), id);
        tokio::spawn(async move { l.handle(n, conn).await });
    }
}

#[cfg(not(windows))]
async fn serve(_link: Arc<Link>) -> Result<(), String> {
    Err("크롬 연결은 Windows에서만 됩니다".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[test]
    fn reads_what_the_extension_sends() {
        assert_eq!(parse(r#"{"type":"hello","browser":"Chrome"}"#), Some(Err("Chrome".into())));
        assert_eq!(parse(r#"{"id":1,"type":"started"}"#), Some(Ok(Event::Started)));
        assert_eq!(
            parse(r#"{"id":1,"type":"refused","message":"메인화면이 아님"}"#),
            Some(Ok(Event::Refused("메인화면이 아님".into())))
        );
        assert_eq!(
            parse(r#"{"type":"log","text":"일용직: 받음","bad":false}"#),
            Some(Ok(Event::Log { text: "일용직: 받음".into(), bad: false }))
        );
        assert_eq!(
            parse(r#"{"type":"done","files":["C:\\d\\가짜-202401.xlsx"],"todo":["퇴직소득"],"empty":[3,13,4]}"#),
            Some(Ok(Event::Done {
                files: vec![PathBuf::from(r"C:\d\가짜-202401.xlsx")],
                todo: vec!["퇴직소득".into()],
                empty: vec![3, 4]
            }))
        );
        assert_eq!(parse("not json"), None);
        assert_eq!(parse(r#"{"type":"unknown"}"#), None);
    }

    #[test]
    fn extension_files_agree_with_app() {
        let js = include_str!("../../payroll/extension/background.js");
        assert!(js.contains(&format!("const HOST = \"{HOST_NAME}\"")));
        let manifest: Value = serde_json::from_str(include_str!("../../payroll/extension/manifest.json")).unwrap();
        // 크롬 방식: key(공개키) SHA-256의 앞 16바이트를 a~p 글자로 쓴 것이 확장 프로그램 ID다.
        use base64::Engine;
        use sha2::Digest;
        let der = base64::engine::general_purpose::STANDARD.decode(manifest["key"].as_str().unwrap()).unwrap();
        let digest = sha2::Sha256::digest(&der);
        let id: String = digest[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect();
        assert_eq!(id, EXTENSION_ID);
        assert_ne!(EXTENSION_ID, cardsales::native_host::EXTENSION_ID);
        assert_ne!(pipe_name(), cardsales::bridge::pipe_name());
        // 같은 확장의 카드매출 부분은 카드매출 도우미를 찾고, 인사말에 부분을 적는다.
        let card = include_str!("../../payroll/extension/card.js");
        assert!(card.contains(&format!("const HOST = \"{}\"", cardsales::native_host::HOST_NAME)));
        assert!(card.contains(r#"type: "hello", part: "card""#));
        assert!(js.contains(r#"type: "hello", part: "payroll""#));
    }

    #[test]
    fn the_helper_picks_the_pipe_from_the_hello() {
        let (card, pay) = (cardsales::bridge::pipe_name(), pipe_name());
        let old_card = cardsales::native_host::EXTENSION_ID;
        assert_eq!(pipe_for(EXTENSION_ID, br#"{"type":"hello","part":"card","browser":"Chrome"}"#), card);
        assert_eq!(pipe_for(EXTENSION_ID, br#"{"type":"hello","part":"payroll","browser":"Chrome"}"#), pay);
        // 예전 확장(부분 없음)은 ID로 가린다.
        assert_eq!(pipe_for(old_card, br#"{"type":"hello","browser":"Chrome"}"#), card);
        assert_eq!(pipe_for(EXTENSION_ID, br#"{"type":"hello","browser":"Chrome"}"#), pay);
    }

    #[tokio::test]
    async fn disconnect_after_start_reports_failure() {
        let link = Arc::new(Link::default());
        let (app, mut ext) = tokio::io::duplex(4096);
        let l = link.clone();
        let task = tokio::spawn(async move { l.handle(1, app).await });
        while link.browser().is_none() {
            tokio::task::yield_now().await;
        }
        link.run(false, &["monthly"]).unwrap();
        let mut line = String::new();
        BufReader::new(&mut ext).read_line(&mut line).await.unwrap();
        ext.write_all(b"{\"id\":1,\"type\":\"started\"}\n").await.unwrap();
        drop(ext);
        task.await.unwrap();
        assert!(matches!(link.take_events().as_slice(), [Event::Started, Event::Failed(_)]));
    }

    #[tokio::test]
    async fn sends_run_and_collects_events_until_the_browser_leaves() {
        let link = Arc::new(Link::default());
        assert!(link.run(false, &["monthly"]).is_err(), "연결 전에는 받기를 시킬 수 없다");
        let (app, ext) = tokio::io::duplex(1 << 16);
        let l = link.clone();
        let task = tokio::spawn(async move { l.handle(7, app).await });

        let (r, mut w) = tokio::io::split(ext);
        let mut lines = BufReader::new(r).lines();
        w.write_all(b"{\"type\":\"hello\",\"browser\":\"Chrome\"}\n").await.unwrap();
        // 연결이 잡힐 때까지 기다린 뒤 받기를 시킨다.
        while link.browser().as_deref() != Some("Chrome") {
            tokio::task::yield_now().await;
        }
        link.run(true, &["monthly", "exits"]).unwrap();
        let sent: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(sent["type"], "run");
        assert_eq!(sent["prior"], true);
        assert_eq!(sent["kinds"], json!(["monthly", "exits"]));
        w.write_all(format!("{{\"id\":{},\"type\":\"started\"}}\n", sent["id"]).as_bytes()).await.unwrap();
        w.write_all(b"{\"type\":\"done\",\"files\":[],\"todo\":[]}\n").await.unwrap();
        drop(w);
        drop(lines);
        task.await.unwrap();
        assert_eq!(
            link.take_events(),
            vec![Event::Started, Event::Done { files: vec![], todo: vec![], empty: vec![] }]
        );
        assert_eq!(link.browser(), None, "브라우저가 떠나면 연결 없음으로 돌아간다");
    }
}
