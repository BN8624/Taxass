// 제로페이 작업 프로세스: Taxass 화면의 명령을 받아 제로페이 창을 열고 조회 구간을 차례로 받아 합친다(원본 main.rs)
//! 원본과 달라진 점: 대시보드 WebView2 창과 알림 영역 아이콘이 없다. 명령은 표준 입력으로 받고 화면 상태는
//! 표준 출력으로 보낸다. 표준 입력이 닫히면(Taxass가 꺼지면) 끝난다. 끝낸 구간은 저장돼 있어 이어서 받을 수 있다.

use std::{
    io::{BufRead, Write},
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use chrono::{FixedOffset, Utc};
use tao::{
    event::{Event as TaoEvent, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget},
};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::browser::{LOGIN_URL, Mode, Phase, Portal, REPORT_URL};
use crate::reply::Reply;
use crate::report;
use crate::state::{Job, Login, Period, PortalKey, Shop, State, Status, Store, open_folder, twins};
use crate::{Action, Choice, Model, ShopView, Update};

pub enum Event {
    Dashboard(Action),
    Evaluated(Uuid, String),
    SecureLogin(Uuid),
    Credentials(Uuid, Login),
    Downloaded(Uuid, Option<PathBuf>, bool),
    Checked(Uuid, PathBuf, Result<[u8; 32]>),
    Merged(Uuid, Result<report::Merged>),
    Exit,
}

struct App {
    proxy: EventLoopProxy<Event>,
    store: Store,
    state: State,
    folder: PathBuf,
    portal: Option<Portal>,
    downloading: Option<PathBuf>,
    running: bool,
    merging: bool,
    message: String,
    trouble: bool,
    next_tick: Instant,
}

/// 화면에 소식 한 줄을 보낸다. 화면이 닫혔으면 보낼 곳이 없으므로 버린다.
fn emit(update: &Update) {
    if let Ok(line) = serde_json::to_string(update) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

/// 받은 파일과 업체별 브라우저 자료를 두는 폴더: `%LOCALAPPDATA%\ZeroPayDesktop`(원본 앱과 같은 곳이라 로그인이 이어진다).
/// `TAXASS_ZEROPAY_DIR`을 주면 업체·작업 상태까지 그 폴더에 둔다(시험용).
fn open_store() -> Result<Store> {
    if let Some(dir) = std::env::var_os("TAXASS_ZEROPAY_DIR").map(PathBuf::from) {
        let doc = dir.join("state.json").into();
        return Store::open(dir, doc);
    }
    let root = std::env::var_os("LOCALAPPDATA").context("Windows 앱 저장 위치를 찾지 못했습니다.")?;
    Store::open(PathBuf::from(root).join("ZeroPayDesktop"), crate::DOC)
}

/// 작업 프로세스 진입점. 시작하지 못하면 그 이유를 화면에 보내고 끝난다.
pub fn run() {
    if let Err(error) = start() {
        emit(&Update::Fatal { message: format!("{error:#}") });
    }
}

fn start() -> Result<()> {
    let store = open_store()?;
    let state = store.load()?;
    let folder = state.job.as_ref().map(|job| job.folder.clone()).unwrap_or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| store.root.clone())
            .join("Documents")
            .join("제로페이 결제내역")
    });
    let event_loop = EventLoopBuilder::<Event>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    // 화면의 명령을 한 줄씩 읽는다. 입력이 끝나면(Taxass가 꺼지면) 작업을 끝낸다.
    let input = proxy.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if line.len() < 65_536
                && let Ok(action) = serde_json::from_str::<Action>(&line)
            {
                let _ = input.send_event(Event::Dashboard(action));
            }
        }
        let _ = input.send_event(Event::Exit);
    });
    let mut app = App {
        proxy,
        store,
        state,
        folder,
        portal: None,
        downloading: None,
        running: false,
        merging: false,
        message: String::new(),
        trouble: false,
        next_tick: Instant::now(),
    };
    event_loop.run(move |event, event_loop, flow| {
        *flow = ControlFlow::WaitUntil(app.next_tick);
        let result = match event {
            TaoEvent::UserEvent(Event::Exit) => {
                app.close_portal();
                *flow = ControlFlow::Exit;
                return;
            }
            TaoEvent::UserEvent(event) => app.event(event_loop, event),
            TaoEvent::WindowEvent { window_id, event: WindowEvent::CloseRequested, .. } => {
                if app.portal.as_ref().is_some_and(|portal| portal.window.id() == window_id)
                    && (app.portal_index().is_none_or(|_| !app.running)
                        || app.portal.as_ref().is_some_and(|p| p.phase == Phase::Binding))
                {
                    app.running = false;
                    app.close_portal();
                    app.say("제로페이 창을 닫았습니다.");
                    app.render();
                }
                Ok(())
            }
            TaoEvent::NewEvents(_) if Instant::now() >= app.next_tick => {
                app.next_tick = Instant::now() + Duration::from_millis(350);
                *flow = ControlFlow::WaitUntil(app.next_tick);
                app.tick(event_loop)
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            app.warn(format!("{error:#}"));
            app.running = false;
            app.close_portal();
            app.render();
        }
    });
}

fn refuse_twins<'a>(shops: impl IntoIterator<Item = &'a Shop>) -> Result<()> {
    if let Some((a, b)) = twins(shops) {
        anyhow::bail!(
            "'{}'과(와) '{}'은(는) 같은 제로페이 매장입니다. 함께 받으면 거래가 두 번 들어가 받지 않습니다. 둘 중 하나만 골라 ‘자료 받기’를 누르세요. 등록한 업체와 받은 파일은 그대로 있습니다.",
            a.name,
            b.name
        );
    }
    Ok(())
}

impl App {
    fn busy(&self) -> bool {
        self.running || self.merging || self.portal.is_some()
    }

    fn say(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.trouble = false;
    }

    fn warn(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.trouble = true;
    }

    fn portal_index(&self) -> Option<usize> {
        match &self.portal.as_ref()?.mode {
            Mode::Auto { index, .. } | Mode::Manual { index } => Some(*index),
            Mode::Register { .. } => None,
        }
    }

    fn close_portal(&mut self) {
        self.portal = None;
        self.downloading = None;
    }

    fn render(&self) {
        let today = Utc::now().with_timezone(&FixedOffset::east_opt(9 * 3600).unwrap()).date_naive();
        let job = &self.state.job;
        let model = Model {
            shops: self
                .state
                .shops
                .iter()
                .map(|shop| ShopView { id: shop.id, name: shop.name.clone(), saved: shop.secret.is_some() })
                .collect(),
            from: job.as_ref().map_or(today, |j| j.period.from).format("%Y-%m").to_string(),
            to: job.as_ref().map_or(today, |j| j.period.to).format("%Y-%m").to_string(),
            folder: self.folder.clone(),
            can_start: !self.busy() && (job.as_ref().is_none_or(|j| j.output.is_some()) || self.job_twins().is_err()),
            job: job.clone(),
            message: self.message.clone(),
            trouble: self.trouble,
            active: self.portal_index(),
            running: self.running,
            busy: self.busy(),
            merging: self.merging,
            choice: self.choice(),
        };
        emit(&Update::Model(Box::new(model)));
    }

    fn choice(&self) -> Option<Choice> {
        let portal = self.portal.as_ref().filter(|portal| !portal.choices.is_empty())?;
        let shop = match &portal.mode {
            Mode::Register { shop } => shop,
            _ => self.state.shops.iter().find(|s| s.id == portal.shop_id)?,
        };
        Some(Choice { shop: shop.name.clone(), stores: portal.choices.clone() })
    }

    fn save(&mut self, state: State) -> Result<()> {
        self.store.save(&state)?;
        self.state = state;
        Ok(())
    }

    /// 원본은 대시보드 창을 보였다. 이제는 Taxass 창을 앞으로 가져오게 한다.
    fn show(&self) {
        emit(&Update::Focus);
    }

    fn output_folder(&self) -> &std::path::Path {
        self.state.job.as_ref().map_or(self.folder.as_path(), |job| job.folder.as_path())
    }

    fn event(&mut self, event_loop: &EventLoopWindowTarget<Event>, event: Event) -> Result<()> {
        match event {
            Event::Dashboard(action) => self.action(event_loop, action),
            Event::Evaluated(key, value) if self.portal.as_ref().is_some_and(|portal| portal.key == key) => {
                self.evaluated(event_loop, &value)
            }
            Event::SecureLogin(key) => {
                if let Some(portal) = &self.portal
                    && portal.key == key
                {
                    portal.view.load_url(LOGIN_URL)?;
                }
                Ok(())
            }
            Event::Credentials(key, login) => {
                if let Some(portal) = &mut self.portal
                    && portal.key == key
                    && matches!(portal.mode, Mode::Register { .. })
                {
                    portal.captured = Some(login);
                }
                Ok(())
            }
            Event::Downloaded(key, path, ok) if self.portal.as_ref().is_some_and(|portal| portal.key == key) => {
                self.download(event_loop, path, ok)
            }
            Event::Checked(key, path, result) if self.portal.as_ref().is_some_and(|portal| portal.key == key) => {
                match result {
                    Ok(digest) => self.record_segment(event_loop, Status::File(path), Some(digest)),
                    Err(error) => {
                        self.complete_segment(event_loop, Status::Review(format!("다운로드 파일 확인 실패. {error:#}")))
                    }
                }
            }
            Event::Merged(id, result) if self.state.job.as_ref().is_some_and(|job| job.id == id) => {
                self.merging = false;
                if let Err(error) = &result
                    && let Some(report::SourceChanged(index)) = error.downcast_ref()
                {
                    let mut state = self.state.clone();
                    let segment = &mut state.job.as_mut().unwrap().segments[*index];
                    segment.status = Status::Review(error.to_string());
                    segment.source_digest = None;
                    self.save(state)?;
                }
                let merged = result?;
                let mut state = self.state.clone();
                state.job.as_mut().unwrap().output = Some(merged.path);
                self.save(state)?;
                match merged.unknown {
                    None => self.say("결제내역을 엑셀 한 파일로 저장했습니다."),
                    Some(rows) => self.warn(format!(
                        "결제내역을 엑셀 한 파일로 저장했지만, 결제완료나 환불이 아닌 거래 {rows}이 그대로 들어 있습니다.\n엑셀의 ‘조회 범위’ 시트에서 업체와 기간을 찾아 결제금액을 확인하세요."
                    )),
                }
                self.render();
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn action(&mut self, event_loop: &EventLoopWindowTarget<Event>, action: Action) -> Result<()> {
        match action {
            Action::Ready => {}
            Action::SetFolder { path } => self.folder = path,
            Action::Open => {
                std::fs::create_dir_all(self.output_folder())?;
                open_folder(self.output_folder())?
            }
            Action::Register { name } => {
                ensure!(!self.busy(), "현재 업체 연결 또는 다운로드를 마친 뒤 등록할 수 있습니다.");
                let name = name.trim().to_owned();
                ensure!(!name.is_empty() && name.chars().count() <= 80, "상호를 1~80자로 입력해 주세요.");
                ensure!(!self.state.shops.iter().any(|s| s.name == name), "이미 같은 이름의 업체가 있습니다.");
                self.register(event_loop, Shop { id: Uuid::new_v4(), name, secret: None, portal_key: None })?;
            }
            Action::Reauth { id } => {
                ensure!(!self.busy(), "현재 작업이 끝난 뒤 로그인할 수 있습니다.");
                let shop = self.state.shops.iter().find(|shop| shop.id == id).context("등록된 업체가 없습니다.")?;
                self.register(event_loop, shop.clone())?;
            }
            Action::Start { shops, start_month, end_month } => {
                ensure!(
                    !self.busy()
                        && (self.state.job.as_ref().is_none_or(|job| job.output.is_some())
                            || self.job_twins().is_err()),
                    "진행 중인 작업이 있습니다."
                );
                let selected: Vec<_> =
                    self.state.shops.iter().filter(|shop| shops.contains(&shop.id)).cloned().collect();
                ensure!(!selected.is_empty(), "업체를 하나 이상 선택해 주세요.");
                refuse_twins(&selected)?;
                let period = Period::from_months(&start_month, &end_month)?;
                std::fs::create_dir_all(&self.folder)?;
                let mut state = self.state.clone();
                state.job = Some(Job::new(period, self.folder.clone(), &selected)?);
                self.save(state)?;
                self.running = true;
                self.say("");
                self.advance(event_loop)?;
            }
            Action::Pause => {
                self.running = false;
                self.close_portal();
                self.say("일시정지했습니다. 완료된 구간은 저장되어 있습니다.");
            }
            Action::Resume => {
                ensure!(!self.busy(), "진행 중인 작업이 있습니다.");
                self.running = true;
                self.say("");
                self.advance(event_loop)?;
            }
            Action::Retry => {
                ensure!(!self.busy(), "진행 중인 작업이 있습니다.");
                let mut state = self.state.clone();
                let job = state.job.as_mut().context("다시 받을 작업이 없습니다.")?;
                let mut retried = false;
                for segment in &mut job.segments {
                    if matches!(segment.status, Status::Review(_)) {
                        segment.status = Status::Queued;
                        retried = true;
                    }
                }
                ensure!(retried, "다시 받을 조회 구간이 없습니다.");
                self.save(state)?;
                self.running = true;
                self.say("");
                self.advance(event_loop)?;
            }
            Action::Choose { key } => {
                // 화면이 늦게 보낸 답은 버린다. 보여 준 목록에 있는 매장만 연결한다.
                if self.portal.as_ref().is_some_and(|portal| portal.choices.iter().any(|store| store.key == key)) {
                    return self.bind(key);
                }
            }
            Action::CancelChoice => {
                if self.choice().is_some() {
                    let register = self.portal_index().is_none();
                    self.running = false;
                    self.close_portal();
                    self.say(if register {
                        "매장을 고르지 않아 업체를 저장하지 않았습니다."
                    } else {
                        "매장을 고르지 않아 멈췄습니다. 이어서 받으면 다시 고를 수 있습니다."
                    });
                }
            }
            Action::Manual { index } => {
                ensure!(!self.busy(), "진행 중인 작업이 있습니다.");
                let job = self.state.job.as_ref().context("진행 중인 작업이 없습니다.")?;
                let segment = job.segments.get(index).context("조회 구간을 찾을 수 없습니다.")?;
                ensure!(
                    matches!(segment.status, Status::Review(_)),
                    "확인이 필요한 조회 구간만 직접 처리할 수 있습니다."
                );
                let shop =
                    self.state.shops.iter().find(|s| s.id == segment.shop_id).context("업체를 찾을 수 없습니다.")?;
                let hint = format!("{} ~ {}", segment.period.from, segment.period.to);
                let portal = Portal::open(
                    event_loop,
                    self.proxy.clone(),
                    self.store.profile_dir(shop.id),
                    shop,
                    Mode::Manual { index },
                    Some(hint.clone()),
                )?;
                self.portal = Some(portal);
                self.say(format!(
                    "제로페이 창에서 {}의 {hint} 기간을 조회하고 결제내역 다운로드를 누르세요.",
                    shop_name(&self.state, index)
                ));
            }
        }
        self.render();
        Ok(())
    }

    fn register(&mut self, event_loop: &EventLoopWindowTarget<Event>, shop: Shop) -> Result<()> {
        self.portal = Some(Portal::open(
            event_loop,
            self.proxy.clone(),
            self.store.profile_dir(shop.id),
            &shop,
            Mode::Register { shop: shop.clone() },
            None,
        )?);
        self.say(format!("제로페이 창에서 {} 계정으로 로그인해 주세요.", shop.name));
        Ok(())
    }

    fn advance(&mut self, event_loop: &EventLoopWindowTarget<Event>) -> Result<()> {
        if !self.running {
            return Ok(());
        }
        self.job_twins()?;
        let job = self.state.job.as_ref().context("진행 중인 작업이 없습니다.")?;
        if let Some((index, shop_id)) = job
            .segments
            .iter()
            .enumerate()
            .find(|(_, s)| matches!(s.status, Status::Queued))
            .map(|(index, segment)| (index, segment.shop_id))
        {
            if let Some(portal) = &mut self.portal
                && portal.shop_id == shop_id
                && let Mode::Auto { index: current, .. } = &mut portal.mode
            {
                *current = index;
                portal.enter(Phase::Query, 25);
                return Ok(());
            }
            self.close_portal();
            let shop = self.state.shops.iter().find(|s| s.id == shop_id).context("업체를 찾을 수 없습니다.")?;
            let login = shop.secret.as_deref().and_then(|secret| Login::unprotect(secret).ok());
            self.portal = Some(Portal::open(
                event_loop,
                self.proxy.clone(),
                self.store.profile_dir(shop.id),
                shop,
                Mode::Auto { index, login, submitted: false },
                None,
            )?);
            return Ok(());
        }
        self.close_portal();
        self.running = false;
        let job = self.state.job.as_ref().unwrap();
        if job.segments.iter().all(|s| s.status.done()) {
            ensure!(job.output.is_none(), "이미 엑셀 파일을 저장했습니다.");
            let job = job.clone();
            let proxy = self.proxy.clone();
            let businesses = self
                .state
                .shops
                .iter()
                .filter_map(|s| s.portal_key.as_ref().map(|key| (s.id, key.business.clone())))
                .collect();
            self.merging = true;
            std::thread::spawn(move || {
                let _ = proxy.send_event(Event::Merged(job.id, report::merge_checked(&job, Some(&businesses))));
            });
        } else {
            self.warn("자동 처리를 마쳤습니다. 남은 구간의 상태를 확인해 주세요.");
        }
        Ok(())
    }

    fn tick(&mut self, event_loop: &EventLoopWindowTarget<Event>) -> Result<()> {
        let Some(portal) = &mut self.portal else {
            return Ok(());
        };
        if portal.evaluating {
            return Ok(());
        }
        let shop = match &portal.mode {
            Mode::Register { shop } => shop,
            _ => self.state.shops.iter().find(|s| s.id == portal.shop_id).context("등록된 업체가 없습니다.")?,
        };
        if portal.phase == Phase::Binding {
            if let Some(key) = &shop.portal_key {
                portal.eval(&self.proxy, "selectStore", &serde_json::to_string(key)?)?;
            } else if portal.choices.is_empty() {
                if Instant::now() >= portal.deadline {
                    return self.unbound(event_loop, "제로페이 매장 목록을 받지 못했습니다. 다시 받아 주세요.");
                }
                portal.eval(&self.proxy, "findStore", "")?;
            }
            return Ok(());
        }
        match portal.mode {
            Mode::Manual { index } => {
                if portal.phase == Phase::Download && Instant::now() >= portal.deadline && self.downloading.is_some() {
                    return self.complete_segment(
                        event_loop,
                        Status::Review("엑셀 다운로드 완료를 확인하지 못했습니다.".into()),
                    );
                }
                if portal.phase == Phase::Manual {
                    let s = &self.state.job.as_ref().unwrap().segments[index];
                    let args = format!(
                        "{},{},{}",
                        serde_json::json!(s.period.from),
                        serde_json::json!(s.period.to),
                        serde_json::json!(shop.portal_key)
                    );
                    portal.eval(&self.proxy, "manualGuard", &args)?;
                } else if portal.phase != Phase::Download {
                    portal.eval(&self.proxy, "access", "")?;
                }
                return Ok(());
            }
            Mode::Register { .. } => {
                portal.eval(&self.proxy, "access", "")?;
                return Ok(());
            }
            Mode::Auto { .. } => {}
        }
        if Instant::now() >= portal.deadline {
            return if portal.phase == Phase::SigningIn {
                self.needs_login(event_loop, "로그인 또는 추가 인증이 필요합니다.")
            } else {
                let reason = match portal.phase {
                    Phase::Access => "제로페이 화면을 열지 못했습니다.",
                    Phase::Query => "결제내역을 요청하지 못했습니다.",
                    Phase::Results => "제로페이 서버의 응답이 오지 않았습니다.",
                    Phase::Download => "받은 결제내역을 확인하지 못했습니다.",
                    Phase::SigningIn | Phase::Binding | Phase::Manual => unreachable!(),
                };
                self.complete_segment(event_loop, Status::Review(reason.into()))
            };
        }
        match portal.phase {
            Phase::Access | Phase::SigningIn => portal.eval(&self.proxy, "access", "")?,
            Phase::Query => {
                let Mode::Auto { index, .. } = portal.mode else { unreachable!() };
                let s = &self.state.job.as_ref().unwrap().segments[index];
                let args = format!(
                    "{},{},{}",
                    serde_json::json!(s.period.from),
                    serde_json::json!(s.period.to),
                    serde_json::json!(shop.portal_key)
                );
                portal.eval(&self.proxy, "request", &args)?;
            }
            Phase::Results => portal.eval(&self.proxy, "reply", "")?,
            Phase::Binding | Phase::Manual => unreachable!(),
            Phase::Download => {}
        }
        Ok(())
    }

    fn evaluated(&mut self, event_loop: &EventLoopWindowTarget<Event>, value: &str) -> Result<()> {
        let portal = self.portal.as_mut().unwrap();
        portal.evaluating = false;
        if portal.phase == Phase::Binding {
            match value {
                "pending" => return Ok(()),
                "signed" => {
                    portal.view.load_url(REPORT_URL)?;
                    portal.enter(Phase::Access, 30);
                    return Ok(());
                }
                "login" if matches!(portal.mode, Mode::Auto { .. }) => {
                    return self.needs_login(event_loop, "제로페이 창에서 직접 로그인해 주세요.");
                }
                "login" => {
                    portal.enter(Phase::Access, 30);
                    return Ok(());
                }
                _ => {}
            }
            if let Some(json) = value.strip_prefix("choose:") {
                portal.choices = serde_json::from_str(json).context("제로페이 매장 목록을 읽지 못했습니다.")?;
                portal.window.set_visible(false);
                self.show();
                self.render();
                return Ok(());
            }
            if let Some(reason) = value.strip_prefix("failed:") {
                return self.unbound(event_loop, reason);
            }
            let shop = match &portal.mode {
                Mode::Register { shop } => shop,
                _ => self.state.shops.iter().find(|s| s.id == portal.shop_id).context("등록된 업체가 없습니다.")?,
            };
            let key = match shop.verified_portal_key(value) {
                Ok(key) => key,
                Err(error) => {
                    if matches!(portal.mode, Mode::Register { .. }) {
                        self.close_portal();
                        self.warn(error.to_string());
                        self.render();
                        return Ok(());
                    }
                    self.running = false;
                    let result = self.complete_segment(event_loop, Status::Review(error.to_string()));
                    self.render();
                    return result;
                }
            };
            return self.bind(key);
        }
        if matches!(portal.mode, Mode::Manual { .. } | Mode::Register { .. }) {
            match value {
                "signed" => portal.view.load_url(REPORT_URL)?,
                "report" => portal.enter(Phase::Binding, 30),
                "manual-download" if portal.phase == Phase::Manual => {
                    self.prepare_file()?;
                    let portal = self.portal.as_mut().unwrap();
                    portal.enter(Phase::Download, 180);
                    portal.eval(&self.proxy, "save", "")?;
                }
                "manual-empty" if portal.phase == Phase::Manual => {
                    return self.complete_segment(event_loop, Status::Empty);
                }
                "pending" if portal.phase == Phase::Download => {
                    portal.disarm();
                    portal.enter(Phase::Manual, 180);
                    self.downloading = None;
                }
                "login" if portal.phase == Phase::Manual => portal.enter(Phase::Access, 30),
                _ => {}
            }
            return Ok(());
        }
        match (portal.phase, value) {
            (Phase::Access | Phase::SigningIn, "report") => {
                let shop =
                    self.state.shops.iter().find(|s| s.id == portal.shop_id).context("등록된 업체가 없습니다.")?;
                if shop.portal_key.is_some() {
                    portal.enter(Phase::Query, 35);
                } else {
                    portal.enter(Phase::Binding, 30);
                }
            }
            (Phase::Access | Phase::SigningIn, "signed") => {
                portal.view.load_url(REPORT_URL)?;
                portal.enter(Phase::SigningIn, 30);
            }
            (Phase::Access, "login") => {
                let Mode::Auto { login, submitted, .. } = &mut portal.mode else {
                    return Ok(());
                };
                if *submitted || login.is_none() {
                    return self.needs_login(event_loop, "저장된 로그인 세션이 만료되었습니다.");
                }
                let args = Zeroizing::new(serde_json::to_string(login.as_ref().unwrap())?);
                *submitted = true;
                portal.enter(Phase::SigningIn, 30);
                portal.eval(&self.proxy, "signIn", &args)?;
            }
            (Phase::SigningIn, "manual") | (Phase::Query | Phase::Results, "login") => {
                return self.needs_login(event_loop, "제로페이 창에서 직접 로그인해 주세요.");
            }
            (Phase::Query, "requested") => portal.enter(Phase::Results, 60),
            (Phase::Results, _) => {
                if let Some(json) = value.strip_prefix("reply:") {
                    return self.receive(event_loop, json);
                }
                if let Some(reason) = value.strip_prefix("failed:") {
                    return self.complete_segment(event_loop, Status::Review(reason.into()));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// 받는 작업에 같은 매장이 두 번 있는지. 있으면 이 작업은 끝낼 수 없어 새 작업을 시작할 수 있게 한다. [ZERO-D06]
    fn job_twins(&self) -> Result<()> {
        let Some(job) = &self.state.job else { return Ok(()) };
        refuse_twins(self.state.shops.iter().filter(|shop| job.segments.iter().any(|s| s.shop_id == shop.id)))
    }

    /// 매장 연결을 저장하고 받기나 등록을 잇는다.
    fn bind(&mut self, key: PortalKey) -> Result<()> {
        let portal = self.portal.as_mut().context("제로페이 창이 닫혔습니다.")?;
        let shop = match &portal.mode {
            Mode::Register { shop } => shop,
            _ => self.state.shops.iter().find(|s| s.id == portal.shop_id).context("등록된 업체가 없습니다.")?,
        };
        let mut saved = shop.clone();
        let first = saved.portal_key.is_none();
        saved.portal_key = Some(key);
        let register = matches!(portal.mode, Mode::Register { .. });
        // 새로 등록하는 매장만 막는다. 이미 등록된 업체는 연결을 적어 두어야 받을 때 겹침을 안다.
        if !self.state.shops.iter().any(|s| s.id == saved.id)
            && let Some((other, _)) = self.state.shops.iter().find_map(|s| twins([s, &saved]))
        {
            anyhow::bail!("이미 '{}'(으)로 등록한 제로페이 매장이라 다시 등록하지 않았습니다.", other.name);
        }
        if register && let Some(login) = portal.captured.take() {
            saved.secret = Some(login.protect()?);
        }
        match portal.mode {
            Mode::Auto { .. } => {
                portal.window.set_visible(false);
                portal.enter(Phase::Query, 35);
            }
            Mode::Manual { .. } if first => {
                portal.window.set_visible(true);
                portal.enter(Phase::Binding, 30);
            }
            Mode::Manual { .. } => portal.enter(Phase::Manual, 180),
            Mode::Register { .. } => {}
        }
        if first || register {
            let mut state = self.state.clone();
            if let Some(shop) = state.shops.iter_mut().find(|s| s.id == saved.id) {
                *shop = saved.clone();
            } else {
                state.shops.push(saved.clone());
            }
            if register && let Some(job) = &mut state.job {
                for segment in &mut job.segments {
                    if segment.shop_id == saved.id && matches!(segment.status, Status::Login(_)) {
                        segment.status = Status::Queued;
                    }
                }
            }
            self.save(state)?;
            if !register {
                self.job_twins()?;
            }
        }
        if register {
            self.close_portal();
            self.say("업체 연결을 저장했습니다.");
            self.show();
        }
        self.render();
        Ok(())
    }

    /// 매장 목록을 알 수 없어 연결하지 못했다.
    fn unbound(&mut self, event_loop: &EventLoopWindowTarget<Event>, reason: &str) -> Result<()> {
        if self.portal_index().is_some() {
            return self.complete_segment(event_loop, Status::Review(reason.into()));
        }
        self.close_portal();
        self.warn(reason);
        self.show();
        self.render();
        Ok(())
    }

    /// 서버 응답을 검사해 원본으로 남긴다. 거래일·금액 칸은 파일로 받을 때와 같은 확인(`Event::Checked`)을 거친다.
    fn receive(&mut self, event_loop: &EventLoopWindowTarget<Event>, json: &str) -> Result<()> {
        let index = self.portal_index().context("활성 조회 구간이 없습니다.")?;
        let job = self.state.job.as_ref().unwrap();
        let segment = &job.segments[index];
        let period = segment.period;
        let bound = self.state.shops.iter().find(|s| s.id == segment.shop_id).and_then(|s| s.portal_key.as_ref());
        let checked = Reply::parse(json).and_then(|reply| {
            reply.check(period, bound.context("포털 사업장·매장 연결을 확인해 주세요.")?)?;
            Ok(reply.is_empty())
        });
        match checked {
            Err(error) => self.complete_segment(event_loop, Status::Review(format!("{error:#}"))),
            Ok(true) => self.complete_segment(event_loop, Status::Empty),
            Ok(false) => {
                let dir = self.store.download_dir(job.id)?;
                let path = dir.join(format!("{}-{}.json", index + 1, Uuid::new_v4().simple()));
                std::fs::write(&path, json)?;
                let portal = self.portal.as_mut().unwrap();
                portal.enter(Phase::Download, 180);
                self.verify(path, period);
                Ok(())
            }
        }
    }

    fn verify(&self, path: PathBuf, period: Period) {
        let Some(portal) = self.portal.as_ref() else { return };
        let key = portal.key;
        let business = self
            .state
            .shops
            .iter()
            .find(|s| s.id == portal.shop_id)
            .and_then(|s| s.portal_key.as_ref())
            .map(|k| k.business.clone());
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let result = business
                .as_deref()
                .context("등록된 사업장 연결을 확인하세요.")
                .and_then(|id| report::validate_business(&path, period, Some(id)));
            let _ = proxy.send_event(Event::Checked(key, path, result));
        });
    }

    fn prepare_file(&mut self) -> Result<()> {
        let index = self.portal_index().context("활성 조회 구간이 없습니다.")?;
        let job = self.state.job.as_ref().unwrap();
        let dir = self.store.download_dir(job.id)?;
        let path = dir.join(format!("{}-{}.xls", index + 1, Uuid::new_v4().simple()));
        self.portal.as_ref().unwrap().arm(path.clone());
        self.downloading = Some(path);
        Ok(())
    }

    fn download(&mut self, event_loop: &EventLoopWindowTarget<Event>, path: Option<PathBuf>, ok: bool) -> Result<()> {
        let Some(path) = path
            .filter(|p| self.downloading.as_ref() == Some(p))
            .or_else(|| self.downloading.as_ref().filter(|p| ok && p.is_file()).cloned())
        else {
            if self.downloading.is_some() && !ok {
                return self.complete_segment(event_loop, Status::Review("다운로드가 중단되었습니다.".into()));
            }
            return Ok(());
        };
        self.downloading = None;
        if !ok {
            return self.complete_segment(event_loop, Status::Review("다운로드가 중단되었습니다.".into()));
        }
        let index = self.portal_index().context("활성 조회 구간이 없습니다.")?;
        let period = self.state.job.as_ref().unwrap().segments[index].period;
        self.verify(path, period);
        Ok(())
    }

    fn complete_segment(&mut self, event_loop: &EventLoopWindowTarget<Event>, status: Status) -> Result<()> {
        self.record_segment(event_loop, status, None)
    }

    fn record_segment(
        &mut self,
        event_loop: &EventLoopWindowTarget<Event>,
        status: Status,
        digest: Option<[u8; 32]>,
    ) -> Result<()> {
        let index = self.portal_index().context("활성 조회 구간이 없습니다.")?;
        let mut state = self.state.clone();
        let done = status.done();
        let empty = matches!(status, Status::Empty);
        let segment = &mut state.job.as_mut().unwrap().segments[index];
        segment.status = status;
        segment.source_digest = digest;
        self.save(state)?;
        let manual = self.portal.as_ref().is_some_and(|p| matches!(p.mode, Mode::Manual { .. }));
        if manual || !done {
            self.close_portal();
        }
        if manual {
            self.show();
            if done {
                self.say(if empty {
                    "조회한 기간에 결제내역이 없음을 확인했습니다."
                } else {
                    "조회 파일의 기간을 확인했습니다. 파일 건수는 사이트와 대조하지 않았습니다(파일 건수 미대조)."
                });
            } else {
                self.warn("조회 구간을 저장하지 못했습니다. 진행 상태를 확인해 주세요.");
            }
            self.running = done;
        }
        self.downloading = None;
        self.advance(event_loop)?;
        self.render();
        Ok(())
    }

    fn needs_login(&mut self, event_loop: &EventLoopWindowTarget<Event>, reason: &str) -> Result<()> {
        let shop_id = self.portal.as_ref().context("로그인할 업체를 찾을 수 없습니다.")?.shop_id;
        let mut state = self.state.clone();
        for segment in &mut state.job.as_mut().unwrap().segments {
            if segment.shop_id == shop_id && matches!(segment.status, Status::Queued) {
                segment.status = Status::Login(reason.into());
            }
        }
        self.save(state)?;
        self.close_portal();
        self.advance(event_loop)?;
        self.render();
        Ok(())
    }
}

fn shop_name(state: &State, index: usize) -> &str {
    &state.job.as_ref().unwrap().segments[index].shop_name
}
