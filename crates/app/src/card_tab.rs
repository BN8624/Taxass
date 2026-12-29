use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use cardsales::archive::Archive;
use cardsales::bridge::{self, Bridge};
use cardsales::browser::{BrowserKind, Trouble, trouble};
use cardsales::credentials::{self, Store};
use cardsales::fetch::{
    Account, Deposits, FetchJob, FetchOutput, SyncOptions, export_saved, fetch, fetch_deposits, received_through,
};
use cardsales::launch::Launcher;
use cardsales::merge::{self, Kind, Part};
use cardsales::native_host;
use cardsales::period::Month;
use cardsales::settings::{self, Settings};
use chrono::Datelike;
use eframe::egui::{self, Color32, RichText};

use crate::style;
use crate::widgets::section;

/// 무엇으로 엑셀을 만들지. 카드매출 사이트에는 Site만 접속한다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Site,
    Saved,
    /// 사이트에서 직접 받은 상세 엑셀들을 합치기만 한다(저장 자료에 넣지 않음).
    Merge,
}

enum Event {
    Log(String),
    Read(Vec<(PathBuf, anyhow::Result<Part>)>),
    Fetched(Result<FetchOutput, Failure>),
}

/// 화면에 보일 문구와, 화면이 따로 다룰 문제의 종류
struct Failure {
    trouble: Option<Trouble>,
    text: String,
    received: Option<Received>,
}

/// 수집이 멈춘 뒤 바로 엑셀로 꺼낼 수 있는, 빠진 날 없이 받은 기간.
#[derive(Clone, Debug, PartialEq)]
struct Received {
    what: Got,
    from: Month,
    to: Month,
}

#[derive(Clone, Debug, PartialEq)]
enum Got {
    /// 저장 자료에 쌓인 매입내역의 계정
    Purchases(String),
    /// 앱에 쌓지 않는 입금내역
    Deposits(Arc<Deposits>),
}

impl From<anyhow::Error> for Failure {
    fn from(e: anyhow::Error) -> Self {
        Self { trouble: trouble(&e), text: format!("{e:#}"), received: None }
    }
}

/// 브라우저 로그인 상태(마지막으로 확인한 것).
enum LoginState {
    Unknown,
    LoggedIn(Account),
    Problem(String),
}

/// 처음 화면을 열 때 준비하는 것들(연결 통로, 설정, 상호 목록).
struct Ready {
    since: std::time::Instant,
    bridge: Arc<Bridge>,
    /// 예전에 등록해 둔 상호 목록(아이디로 상호 이름을 찾아 파일 이름에 씀).
    store: Store,
    settings: Settings,
    /// 확장 프로그램 폴더(실행 파일에 담긴 파일을 풀어 둔 곳).
    extension: Result<PathBuf, String>,
    /// 사이트를 열 수 있는 브라우저와 그 실행 파일(설치돼 있지 않으면 None).
    launchers: Vec<(Launcher, Option<PathBuf>)>,
}

#[derive(Default)]
pub(crate) struct Preview {
    key: Option<(String, Month, Month, bool, chrono::NaiveDate)>,
    message: ResultText,
}

#[derive(Default)]
struct ResultText {
    text: String,
    valid: bool,
}

impl Preview {
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, db: &Path, id: &str, from: Month, to: Month, full: bool) -> bool {
        let yesterday = chrono::Local::now().date_naive().pred_opt().unwrap();
        let key = (id.to_owned(), from, to, full, yesterday);
        if self.key.as_ref() != Some(&key) {
            let plan = cardsales::period::month_ranges(from, to, yesterday)
                .and_then(|ranges| if id.is_empty() { Ok(ranges) } else { Archive::open(db)?.plan(id, &ranges, full) });
            self.message = match plan {
                Ok(ranges) => {
                    let prefix = if id.is_empty() && !full {
                        "최대 조회 기간 (로그인 후 저장 내역에 따라 단축)"
                    } else {
                        "조회 예정"
                    };
                    let dates =
                        ranges.iter().map(|r| format!("{} ~ {}", r.start, r.end)).collect::<Vec<_>>().join(", ");
                    ResultText { text: format!("{prefix} · {dates}"), valid: !ranges.is_empty() }
                }
                Err(e) => ResultText { text: format!("{e:#}"), valid: false },
            };
            self.key = Some(key);
        }
        ui.label(&self.message.text);
        self.message.valid
    }
}

pub struct CardTab {
    ready: Option<Ready>,
    full: bool,
    from: Month,
    to: Month,
    kind: Kind,
    source: Source,
    accounts: Vec<(String, String)>,
    selected: String,
    preview: Preview,
    /// 확장 프로그램 설치 안내를 펼쳤는지.
    show_guide: bool,
    diagnose: crate::diagnose::Panel,
    rx: Option<Receiver<Event>>,
    login: LoginState,
    history: Vec<FetchOutput>,
    last: Option<Result<FetchOutput, String>>,
    received: Option<Received>,
    /// 합칠 엑셀들(자료 종류마다 따로).
    parts: [Vec<Part>; 2],
    /// 읽지 못한 엑셀과 까닭. 사용자가 빼거나 다시 골라 읽힐 때까지 합치기를 막는다. [CARD-D01]
    unread: [Vec<(PathBuf, String)>; 2],
    /// 읽지 못해 사용자가 뺀 파일 이름. 합칠 때 기록에 남긴다.
    excluded: [Vec<String>; 2],
    /// 지금 도는 작업이 사이트 수집인지. 사이트 수집 화면에서도 저장 자료를 내보낼 수 있어 online과 다를 수 있다.
    collecting: bool,
    log: Vec<String>,
    /// [사이트 열기] 결과 안내(오류면 Err).
    opened: Option<Result<String, String>>,
}

impl Default for CardTab {
    fn default() -> Self {
        let month = previous_month();
        Self {
            ready: None,
            full: false,
            from: month,
            to: month,
            kind: Kind::Purchase,
            source: Source::Site,
            accounts: vec![],
            selected: String::new(),
            preview: Preview::default(),
            show_guide: false,
            diagnose: Default::default(),
            rx: None,
            login: LoginState::Unknown,
            history: Vec::new(),
            last: None,
            received: None,
            parts: Default::default(),
            unread: Default::default(),
            excluded: Default::default(),
            collecting: false,
            log: Vec::new(),
            opened: None,
        }
    }
}

fn previous_month() -> Month {
    let today = chrono::Local::now().date_naive();
    if today.month() == 1 {
        Month { year: today.year() - 1, month: 12 }
    } else {
        Month { year: today.year(), month: today.month() - 1 }
    }
}

impl CardTab {
    fn parts(&self) -> &[Part] {
        &self.parts[self.kind as usize]
    }

    fn parts_mut(&mut self) -> &mut Vec<Part> {
        &mut self.parts[self.kind as usize]
    }

    /// 읽지 못한 파일을 뺀다.
    fn exclude(&mut self, i: usize) {
        let kind = self.kind as usize;
        let name = file_name(&self.unread[kind].remove(i).0);
        self.log.push(excluded_line(std::slice::from_ref(&name)));
        self.excluded[kind].push(name);
        self.last = None;
    }

    fn online(&self) -> bool {
        self.source == Source::Site
    }

    pub fn is_busy(&self) -> bool {
        self.rx.is_some()
    }

    fn prepare(&mut self) {
        if self.ready.is_some() {
            return;
        }
        let mut settings = settings::load();
        if settings.out_dir.is_none() {
            settings.out_dir = Some(default_out_dir());
        }
        let store = match credentials::load(&credentials::DOC) {
            Ok(s) => s,
            Err(e) => {
                self.log.push(format!("상호 목록을 읽지 못했습니다: {e:#}"));
                Store::default()
            }
        };
        // 크롬·엣지가 Taxass를 연결 도우미로 찾을 수 있게 등록한다(실행 파일을 옮겨도 맞도록 켤 때마다).
        match native_host::register(crate::payroll_link::EXTENSION_ID) {
            Ok(f) => self.log.push(format!("크롬·엣지 연결 도우미 등록: {}", f.display())),
            Err(e) => self.log.push(format!("크롬·엣지 연결 도우미 등록 실패: {e:#}")),
        }
        // 급여와 같은 'Taxass 도우미' 확장을 같은 폴더에 푼다.
        let dir = crate::paths::extension_dir();
        let extension = payroll::extension::write_extension(&dir).map(|()| dir).map_err(|e| e.to_string());
        let launchers = Launcher::ALL.into_iter().map(|l| (l, l.find())).collect();
        self.ready = Some(Ready {
            since: std::time::Instant::now(),
            bridge: bridge::start(),
            store,
            settings,
            extension,
            launchers,
        });
        self.refresh_accounts();
    }

    fn refresh_accounts(&mut self) {
        match Archive::open(&crate::paths::database()).and_then(|a| a.accounts()) {
            Ok(list) => self.accounts = list,
            Err(e) => self.last = Some(Err(format!("{e:#}"))),
        }
        self.preview = Preview::default();
    }

    fn ready(&self) -> &Ready {
        self.ready.as_ref().expect("prepare 뒤에만 부른다")
    }

    fn out_dir(&self) -> PathBuf {
        self.ready().settings.out_dir.clone().unwrap_or_else(default_out_dir)
    }

    fn period_problem(&self) -> Option<String> {
        let yesterday = chrono::Local::now().date_naive().pred_opt()?;
        if self.from > self.to {
            Some("시작 월이 끝 월보다 늦습니다".into())
        } else if self.from.first_day() > yesterday {
            Some(format!("{}은(는) 아직 조회할 수 없습니다", self.from.label()))
        } else {
            None
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        self.received = None;
        self.launch(ctx, self.online(), self.selected.clone(), self.from, self.to);
    }

    fn launch(&mut self, ctx: &egui::Context, online: bool, selected: String, from: Month, to: Month) {
        if self.rx.is_some() {
            return;
        }
        self.collecting = online;
        settings::save(&self.ready().settings);
        self.last = None;
        self.log.clear();
        let job = FetchJob {
            from,
            to,
            out: self.out_dir(),
            site_url: cardsales::BASE_URL.to_string(),
            browser: self.ready().settings.browser,
            companies: self.ready().store.companies.clone(),
        };
        let database = crate::paths::database();
        let full = self.full;
        if online && self.kind == Kind::Deposit {
            self.rx = Some(spawn_job(ctx.clone(), move |log| async move {
                let expected = (!selected.is_empty()).then_some(selected);
                let got = std::sync::Mutex::new(None);
                let result = fetch_deposits(&job, expected.as_deref(), &got, &log).await;
                Event::Fetched(result.map_err(|e| {
                    let received = got.into_inner().ok().flatten().and_then(|got| {
                        let (from, to) = got.period()?;
                        Some(Received { what: Got::Deposits(Arc::new(got)), from, to })
                    });
                    Failure { received, ..e.into() }
                }))
            }));
            return;
        }
        self.rx = Some(spawn_job(ctx.clone(), move |log| async move {
            if !online {
                return Event::Fetched(export_saved(&job, &database, &selected, &log).map_err(Failure::from));
            }
            let expected = (!selected.is_empty()).then_some(selected);
            let seen = std::sync::OnceLock::new();
            let options = SyncOptions { database: &database, expected: expected.as_deref(), full, seen: &seen };
            Event::Fetched(fetch(&job, options, &log).await.map_err(|e| {
                let received = seen.get().and_then(|id| {
                    let to = received_through(&database, id, from, to).ok().flatten()?;
                    Some(Received { what: Got::Purchases(id.clone()), from, to })
                });
                Failure { received, ..e.into() }
            }))
        }));
    }

    fn export_received(&mut self, ctx: &egui::Context, received: Received) {
        let deposits = match received.what {
            Got::Purchases(id) => return self.launch(ctx, false, id, received.from, received.to),
            Got::Deposits(deposits) => deposits,
        };
        if self.rx.is_some() {
            return;
        }
        self.collecting = false;
        self.last = None;
        self.log.clear();
        let out = self.out_dir();
        self.rx = Some(spawn_job(ctx.clone(), move |_| async move {
            Event::Fetched(deposits.export(&out).map_err(Failure::from))
        }));
    }

    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        let events: Vec<Event> = rx.try_iter().collect();
        for ev in events {
            match ev {
                Event::Log(s) => self.log.push(s),
                Event::Read(parts) => {
                    let kind = self.kind as usize;
                    for (path, part) in parts {
                        // 다시 고른 파일은 새로 읽은 것만 남긴다. 읽지 못했으면 예전 내용도 합치지 않는다.
                        self.parts_mut().retain(|p| p.path != path);
                        self.unread[kind].retain(|(p, _)| *p != path);
                        self.excluded[kind].retain(|name| *name != file_name(&path));
                        match part {
                            Ok(part) => self.parts_mut().push(part),
                            Err(e) => self.unread[kind].push((path, format!("{e:#}"))),
                        }
                    }
                    self.parts_mut().sort_by_key(|p| (p.first, p.last));
                    self.last = None;
                    self.rx = None;
                }
                Event::Fetched(r) => {
                    match &r {
                        Ok(o) => {
                            self.log.push(format!("완료: {} ({}건)", o.path.display(), o.rows));
                            if self.collecting {
                                // 입금내역은 저장 업체로 등록하지 않으므로 고른 업체를 바꾸지 않는다.
                                if self.kind == Kind::Purchase {
                                    self.selected = o.account.storage_key().unwrap_or_default();
                                }
                                self.login = LoginState::LoggedIn(o.account.clone());
                            }
                            // 같은 파일을 다시 받았으면 예전 줄을 지우고 맨 위에 둔다.
                            self.history.retain(|h| h.path != o.path);
                            self.history.insert(0, o.clone());
                        }
                        Err(e) => {
                            self.log.push(format!("실패: {}", e.text));
                            if self.collecting {
                                self.received = e.received.clone();
                            }
                            self.show_guide |= e.trouble == Some(Trouble::NotConnected);
                            if e.trouble == Some(Trouble::NotLoggedIn) {
                                self.login = LoginState::Problem(e.text.clone());
                            }
                        }
                    }
                    self.last = Some(r.map_err(|e| e.text));
                    self.rx = None;
                    if self.collecting {
                        self.refresh_accounts();
                    }
                }
            }
        }
    }

    /// 합칠 엑셀을 읽어 목록에 더한다. 이미 있는 파일은 새로 읽어 바꾼다.
    fn add_parts(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if self.rx.is_some() || paths.is_empty() {
            return;
        }
        self.collecting = false;
        let kind = self.kind;
        self.rx = Some(spawn_job(ctx.clone(), move |_| async move {
            Event::Read(paths.into_iter().map(|path| (path.clone(), Part::read(&path, kind))).collect())
        }));
    }

    fn merge(&mut self, ctx: &egui::Context) {
        if self.rx.is_some() || !self.unread[self.kind as usize].is_empty() {
            return;
        }
        settings::save(&self.ready().settings);
        self.last = None;
        self.log.clear();
        let excluded = &self.excluded[self.kind as usize];
        if !excluded.is_empty() {
            self.log.push(excluded_line(excluded));
        }
        self.collecting = false;
        let (kind, parts, out) = (self.kind, self.parts().to_vec(), self.out_dir());
        self.rx = Some(spawn_job(ctx.clone(), move |log| async move {
            let total: usize = parts.iter().map(Part::count).sum();
            Event::Fetched(merge::write(kind, &parts, &out).map_err(Failure::from).map(|(path, rows)| {
                if rows < total {
                    log(format!("여러 파일에 똑같이 든 날의 {}건은 한 번만 넣었습니다.", total - rows));
                }
                let account = Account {
                    group: format!("합친 {}", kind.label()),
                    group_code: String::new(),
                    id: None,
                    company: None,
                };
                FetchOutput { account, path, rows, attention: None }
            }))
        }));
    }

    fn merge_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(format!(
                "카드매출 사이트의 기간별 {} 조회에서 받은 엑셀을 넣으세요. 이 화면에 끌어다 놓아도 됩니다.",
                self.kind.label()
            ))
            .color(style::MUTED),
        );
        let mut paths: Vec<PathBuf> =
            ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        ui.add_enabled_ui(self.rx.is_none(), |ui| {
            if ui.button("엑셀 고르기").clicked()
                && let Some(picked) = rfd::FileDialog::new().add_filter("엑셀", &["xls", "xlsx"]).pick_files()
            {
                paths = picked;
            }
            let mut removed = None;
            for (i, part) in self.parts().iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(part.name()).strong()).on_hover_text(part.path.display().to_string());
                    let count = crate::widgets::won(part.count() as i64);
                    ui.label(format!("{} ~ {} · {count}건", part.first, part.last));
                    if ui.small_button("빼기").clicked() {
                        removed = Some(i);
                    }
                });
            }
            let mut excluded = None;
            for (i, (path, why)) in self.unread[self.kind as usize].iter().enumerate() {
                egui::Frame::new()
                    .fill(style::ERROR_SOFT)
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(file_name(path)).strong().color(style::ERROR))
                                .on_hover_text(path.display().to_string());
                            ui.label(RichText::new(format!("읽지 못함 · {why}")).color(style::ERROR));
                            if ui.small_button("빼기").clicked() {
                                excluded = Some(i);
                            }
                        });
                    });
            }
            if let Some(i) = removed {
                self.parts_mut().remove(i);
                self.last = None;
            }
            if let Some(i) = excluded {
                self.exclude(i);
            }
            if self.parts().is_empty() && self.unread[self.kind as usize].is_empty() {
                self.excluded[self.kind as usize].clear();
            }
        });
        let ctx = ui.ctx().clone();
        self.add_parts(&ctx, paths);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.prepare();
        self.poll();
        if let Some(Err(e)) = &self.last {
            crate::widgets::strip(ui, Some(false), e, None);
            ui.add_space(6.0);
        }
        if let Some(Ok(FetchOutput { attention: Some(note), .. })) = &self.last {
            crate::widgets::strip(ui, Some(false), note, None);
            ui.add_space(6.0);
        }
        ui.label(
            RichText::new("수집 시작을 누를 때만 카드매출 사이트에 접속합니다. 이미 받은 자료는 저장 자료로 엑셀 만들기에서 접속 없이 꺼냅니다.")
                .color(style::MUTED),
        );
        ui.add_space(10.0);
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical().id_salt("card_left").auto_shrink([false, false]).show(&mut cols[0], |ui| {
                section(ui, "1. 자료 선택", |ui| self.source_ui(ui));
                ui.add_space(8.0);
                self.log_ui(ui);
            });
            egui::ScrollArea::vertical().id_salt("card_right").auto_shrink([false, false]).show(&mut cols[1], |ui| {
                if self.source != Source::Merge {
                    section(ui, "2. 기간", |ui| self.period_ui(ui));
                    ui.add_space(8.0);
                }
                section(ui, "3. 저장 폴더", |ui| self.folder_ui(ui));
                ui.add_space(8.0);
                section(ui, "4. 실행", |ui| self.run_ui(ui));
            });
        });
    }

    /// 브라우저를 바꾸면 앞 브라우저에서 실패한 받기 오류는 더 맞지 않으므로 지운다(받은 파일 결과는 둔다).
    fn forget_failed_run(&mut self) {
        self.received = None;
        if matches!(self.last, Some(Err(_))) {
            self.last = None;
        }
    }

    fn source_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(self.rx.is_none(), |ui| {
            let before = (self.source, self.selected.clone());
            let kind = self.kind;
            ui.label(RichText::new("자료 종류").color(style::MUTED).small());
            ui.horizontal_wrapped(|ui| {
                for kind in [Kind::Purchase, Kind::Deposit] {
                    ui.selectable_value(&mut self.kind, kind, kind.label());
                }
            });
            if self.kind != kind {
                self.forget_failed_run();
            }
            // 입금내역은 앱에 쌓지 않는다.
            if self.kind == Kind::Deposit && self.source == Source::Saved {
                self.source = Source::Site;
            }
            ui.label(RichText::new("만드는 방법").color(style::MUTED).small());
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.source, Source::Site, "사이트 수집");
                if self.kind == Kind::Purchase {
                    ui.selectable_value(&mut self.source, Source::Saved, "저장 자료로 엑셀 만들기");
                }
                ui.selectable_value(&mut self.source, Source::Merge, "엑셀 합치기");
            });
            if self.source == Source::Merge {
                if before.0 != self.source {
                    self.forget_failed_run();
                }
                return;
            }
            if self.online() && self.selected.starts_with("manual:") {
                self.selected.clear();
            }
            let prompt = if self.online() { "현재 로그인 계정" } else { "저장 업체 선택" };
            let label = self.accounts.iter().find(|(id, _)| id == &self.selected).map_or(prompt, |(_, label)| label);
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("saved_card_account").selected_text(label).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.selected, String::new(), prompt);
                    for (id, label) in &self.accounts {
                        if self.source != Source::Site || !id.starts_with("manual:") {
                            ui.selectable_value(&mut self.selected, id.clone(), label);
                        }
                    }
                });
            });
            if ui.small_button("저장 목록 새로고침").clicked() {
                self.refresh_accounts();
            }
            if before.0 != self.source || before.1 != self.selected {
                self.login = LoginState::Unknown;
                self.forget_failed_run();
            }
        });
        if self.source == Source::Merge {
            self.merge_ui(ui);
        } else if self.online() {
            self.login_ui(ui);
        } else if self.accounts.is_empty() {
            ui.small("저장된 업체가 없습니다. 카드미수금의 지급예정일 대조에서 엑셀을 올릴 수 있습니다.");
        }
    }

    fn login_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("브라우저");
            let Some(ready) = self.ready.as_mut() else { return };
            let before = ready.settings.browser;
            ui.add_enabled_ui(self.rx.is_none(), |ui| {
                egui::ComboBox::from_id_salt("card_browser")
                    .selected_text(ready.settings.browser.label())
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for kind in BrowserKind::ALL {
                            ui.selectable_value(&mut ready.settings.browser, kind, kind.label());
                        }
                    });
            });
            if ready.settings.browser != before {
                settings::save(&ready.settings);
                self.opened = None;
                self.login = LoginState::Unknown;
                self.forget_failed_run();
            }
        });
        let how = match self.ready().settings.browser {
            BrowserKind::Ego => {
                "에고라이트에서 cardsales.or.kr에 받을 계정으로 먼저 로그인해 두세요. 로그인된 계정의 자료만 받습니다."
            }
            BrowserKind::Extension => {
                "크롬이나 엣지에서 cardsales.or.kr에 받을 계정으로 먼저 로그인해 두세요. 확장 프로그램을 통해 로그인된 탭의 자료만 받습니다."
            }
        };
        ui.add(egui::Label::new(RichText::new(how).color(style::MUTED).small()).wrap());
        self.launch_ui(ui);
        if self.ready().settings.browser == BrowserKind::Extension {
            self.extension_ui(ui);
        }
        ui.add_space(4.0);
        match &self.login {
            LoginState::Unknown => {
                ui.label(RichText::new("수집 시작을 누르면 로그인 계정을 확인합니다.").color(style::MUTED));
            }
            LoginState::LoggedIn(a) => {
                ui.label(RichText::new(format!("최근 수집 · {}", a.label())).font(style::bold(16.0)).color(style::OK));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("아이디").color(style::MUTED));
                    ui.label(RichText::new(a.id.as_deref().unwrap_or("확인 불가")).monospace());
                });
                if a.company.is_none() && a.group != a.label() {
                    ui.label(RichText::new(format!("가맹점그룹: {}", a.group)).color(style::MUTED).small());
                }
            }
            LoginState::Problem(e) => {
                ui.add(egui::Label::new(RichText::new(e).color(style::ERROR)).wrap());
            }
        }
    }

    /// 이 PC의 크롬·엣지·에고라이트로 카드매출 사이트를 여는 단추. 누른 브라우저에 맞게 받는 방식도 바꾼다.
    fn launch_ui(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            ui.label("사이트 열기");
            for (launcher, exe) in &self.ready().launchers {
                let button = ui.add_enabled(self.rx.is_none() && exe.is_some(), egui::Button::new(launcher.label()));
                let button = match exe {
                    Some(exe) => button.on_hover_text(format!("{}에서 {} 열기", exe.display(), cardsales::BASE_URL)),
                    None => {
                        button.on_disabled_hover_text(format!("{}가 이 PC에 설치돼 있지 않습니다", launcher.label()))
                    }
                };
                if button.clicked()
                    && let Some(exe) = exe
                {
                    clicked = Some((*launcher, exe.clone()));
                }
            }
        });
        if let Some((launcher, exe)) = clicked {
            self.opened = Some(match launcher.open(&exe, cardsales::BASE_URL) {
                Ok(()) => Ok(format!("{}에서 로그인한 뒤 기간을 확인하고 [수집 시작]을 누르세요.", launcher.label())),
                Err(e) => Err(format!("{e:#}")),
            });
            if let Some(ready) = self.ready.as_mut()
                && ready.settings.browser != launcher.kind()
            {
                ready.settings.browser = launcher.kind();
                settings::save(&ready.settings);
                self.login = LoginState::Unknown;
                self.forget_failed_run();
            }
        }
        match &self.opened {
            Some(Ok(note)) => {
                ui.label(RichText::new(note).color(style::ACCENT).small());
            }
            Some(Err(e)) => {
                ui.add(egui::Label::new(RichText::new(e).color(style::ERROR).small()).wrap());
            }
            None => {}
        }
    }

    fn extension_ui(&mut self, ui: &mut egui::Ui) {
        // 연결 상태는 작업 스레드가 알리지 않고 바뀌므로 주기적으로 다시 그린다.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let browsers = self.ready().bridge.browsers();
        ui.horizontal_wrapped(|ui| {
            if let Some(e) = self.ready().bridge.error() {
                ui.label(RichText::new(format!("확장 프로그램 연결 불가: {e}")).color(style::ERROR).small());
            } else if browsers.is_empty() {
                crate::widgets::helper_missing(ui, self.ready().since, "확장 프로그램 연결 안 됨");
            } else {
                ui.label(
                    RichText::new(format!("● 확장 프로그램 연결됨 ({})", browsers.join(", "))).color(style::OK).small(),
                );
            }
            let label = if self.show_guide { "설치 방법 접기" } else { "설치 방법" };
            if ui.small_button(label).clicked() {
                self.show_guide = !self.show_guide;
            }
            self.diagnose.ui(ui, crate::diagnose::Target::Card);
        });
        if !self.show_guide {
            return;
        }
        egui::Frame::new().fill(style::ACCENT_SOFT).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("'Taxass 도우미' 확장 프로그램 설치(한 번만, 급여와 같은 확장)").strong());
            let steps = [
                "① 크롬은 주소창에 chrome://extensions, 엣지는 edge://extensions 를 넣습니다.",
                "② '개발자 모드'를 켭니다(크롬은 오른쪽 위, 엣지는 왼쪽 메뉴).",
                "③ '압축해제된 확장 프로그램을 로드합니다'(엣지: '압축을 푼 항목 로드')를 누르고 아래 폴더를 고릅니다.",
                "④ 브라우저를 껐다 켜거나 30초쯤 기다리면 위에 '연결됨'이 뜹니다.",
                "급여 화면에서 이미 설치했다면 확장 목록에서 'Taxass 도우미'의 새로고침(↻)만 누릅니다.",
                "예전 'Taxass 카드매출 도우미'는 이제 필요 없으니 확장 목록에서 삭제해도 됩니다.",
            ];
            for s in steps {
                ui.add(egui::Label::new(RichText::new(s).small()).wrap());
            }
            match &self.ready().extension {
                Ok(dir) => {
                    let dir = dir.clone();
                    ui.add(egui::Label::new(RichText::new(dir.display().to_string()).monospace().small()).wrap());
                    ui.horizontal(|ui| {
                        if ui.small_button("폴더 열기").clicked() {
                            open_path(&dir);
                        }
                        if ui.small_button("폴더 위치 복사").clicked() {
                            ui.ctx().copy_text(dir.display().to_string());
                        }
                    });
                }
                Err(e) => {
                    ui.label(
                        RichText::new(format!("확장 프로그램 폴더를 만들지 못했습니다: {e}"))
                            .color(style::ERROR)
                            .small(),
                    );
                }
            }
        });
    }

    fn period_ui(&mut self, ui: &mut egui::Ui) {
        let this_year = chrono::Local::now().year();
        let years: Vec<i32> = (this_year - 3..=this_year).collect();
        ui.add_enabled_ui(self.rx.is_none(), |ui| {
            if self.online() && self.kind == Kind::Purchase {
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(&mut self.full, false, "이어받기 · 최근 7일 중복");
                    ui.radio_value(&mut self.full, true, "선택 기간 전체 재수집");
                });
            }
            egui::Grid::new("card_period").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("시작");
                ui.horizontal(|ui| month_picker(ui, "card_from", &mut self.from, &years));
                ui.end_row();
                ui.label("끝");
                ui.horizontal(|ui| month_picker(ui, "card_to", &mut self.to, &years));
                ui.end_row();
            });
            ui.horizontal(|ui| {
                if ui.small_button("지난달").clicked() {
                    self.from = previous_month();
                    self.to = self.from;
                }
                if ui.small_button("올해").on_hover_text("올해 1월 ~ 지난달").clicked() {
                    let last = previous_month();
                    self.from = Month { year: last.year, month: 1 };
                    self.to = last;
                }
                if ui.small_button("한 달만").on_hover_text("끝 월을 시작 월과 같게").clicked() {
                    self.to = self.from;
                }
            });
        });
        match self.period_problem() {
            Some(p) => {
                ui.colored_label(style::ERROR, p);
            }
            None => {
                let n = (self.to.year - self.from.year) * 12 + self.to.month as i32 - self.from.month as i32 + 1;
                ui.label(RichText::new(format!("{n}개월 · 엑셀 한 파일로 합쳐 저장")).color(style::MUTED).small());
            }
        }
    }

    fn folder_ui(&mut self, ui: &mut egui::Ui) {
        let dir = self.out_dir();
        ui.add(egui::Label::new(RichText::new(dir.display().to_string()).monospace().small()).wrap())
            .on_hover_text(dir.display().to_string());
        ui.horizontal(|ui| {
            if ui.add_enabled(self.rx.is_none(), egui::Button::new("폴더 바꾸기")).clicked()
                && let Some(d) = rfd::FileDialog::new().set_directory(&dir).pick_folder()
                && let Some(ready) = self.ready.as_mut()
            {
                ready.settings.out_dir = Some(d);
                settings::save(&ready.settings);
            }
            if ui.button("폴더 열기").clicked() {
                open_path(&dir);
            }
        });
    }

    fn run_ui(&mut self, ui: &mut egui::Ui) {
        if self.rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("처리 중…").color(style::ACCENT));
            });
            if !self.collecting {
                return;
            }
            let note = match self.ready().settings.browser {
                BrowserKind::Ego => "받는 동안 에고라이트의 'card_sales' 탭은 건드리지 마세요",
                BrowserKind::Extension => "받는 동안 브라우저의 cardsales.or.kr 탭을 닫지 마세요",
            };
            ui.label(RichText::new(note).color(style::MUTED).small());
            return;
        }

        if self.source == Source::Merge {
            let rows: usize = self.parts().iter().map(Part::count).sum();
            ui.label(format!("파일 {}개 · {}건", self.parts().len(), crate::widgets::won(rows as i64)));
            let unread = self.unread[self.kind as usize].len();
            if unread > 0 {
                let text = format!(
                    "읽지 못한 파일 {unread}개가 있어 합칠 수 없습니다. 파일을 다시 고르거나, 필요 없는 파일이면 빼기를 누르세요."
                );
                ui.label(RichText::new(text).color(style::ERROR));
            }
            let button = crate::widgets::main_button("하나로 합치기");
            if ui.add_enabled(unread == 0 && !self.parts().is_empty(), button).clicked() {
                let ctx = ui.ctx().clone();
                self.merge(&ctx);
            }
        } else {
            self.make_ui(ui);
        }

        if self.history.is_empty() {
            return;
        }
        ui.add_space(6.0);
        ui.label(RichText::new("이번에 받은 파일").strong());
        for o in &self.history {
            ui.horizontal(|ui| {
                let what = if o.rows > 0 { format!("{}건", o.rows) } else { "매입 없음".to_string() };
                let name = o.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let line = if o.attention.is_some() {
                    let label = o.account.label();
                    let mark = if label.ends_with("_확인필요") { "" } else { "_확인필요" };
                    RichText::new(format!("{label}{mark} · {what}")).color(style::ERROR)
                } else {
                    RichText::new(format!("✔ {} · {what}", o.account.label())).color(style::OK)
                };
                ui.add(egui::Label::new(line).truncate()).on_hover_text(&name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("열기").on_hover_text(o.path.display().to_string()).clicked() {
                        open_path(&o.path);
                    }
                });
            });
        }
        if self.online() {
            ui.small("다른 계정으로 받으려면 업체 목록에서 현재 로그인 계정 또는 해당 업체를 선택하세요.");
        }
    }

    fn make_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(received) = self.received.clone() {
            ui.label(format!("{} ~ {}까지 받아 두었습니다.", received.from.label(), received.to.label()));
            let button = egui::Button::new(RichText::new("받은 달까지 엑셀 만들기").font(style::bold(16.0)));
            let size = egui::vec2(ui.available_width(), 40.0);
            if ui.add(button.corner_radius(10.0).min_size(size)).on_hover_text("사이트에 접속하지 않습니다").clicked()
            {
                let ctx = ui.ctx().clone();
                self.export_received(&ctx, received);
                return;
            }
            if self.kind == Kind::Deposit {
                ui.small("수집 시작을 누르면 처음부터 다시 받습니다.");
            } else if !self.full {
                ui.small("수집 시작을 누르면 남은 기간부터 이어받습니다.");
            }
            ui.add_space(6.0);
        }

        let mut enabled = self.period_problem().is_none();
        if self.online() && enabled {
            let (id, full) = if self.kind == Kind::Deposit { ("", true) } else { (self.selected.as_str(), self.full) };
            let database = crate::paths::database();
            enabled = self.preview.show(ui, &database, id, self.from, self.to, full);
        } else if !self.online() {
            enabled &= !self.selected.is_empty();
            ui.small("엑셀로 보충했거나 조회가 끝나지 않은 기간은 파일명에 ‘확인필요’로 표시합니다.");
        }
        let label = RichText::new(if self.online() { "수집 시작" } else { "저장 자료로 엑셀 만들기" })
            .font(style::bold(16.0))
            .color(Color32::WHITE);
        let button = egui::Button::new(label)
            .fill(if enabled { style::ACCENT } else { Color32::from_gray(170) })
            .corner_radius(10.0)
            .truncate();
        if ui.add_enabled(enabled, button.min_size(egui::vec2(ui.available_width(), 40.0))).clicked() {
            let ctx = ui.ctx().clone();
            self.start(&ctx);
        }
    }

    fn log_ui(&mut self, ui: &mut egui::Ui) {
        let failed = matches!(self.last, Some(Err(_)));
        crate::widgets::record(ui, "card_log", self.log.len(), failed, |ui| {
            egui::ScrollArea::vertical().stick_to_bottom(true).max_height(260.0).auto_shrink([false, true]).show(
                ui,
                |ui| {
                    for line in &self.log {
                        ui.add(egui::Label::new(RichText::new(line).monospace().small()).wrap());
                    }
                },
            );
        });
    }
}

fn month_picker(ui: &mut egui::Ui, id: &str, m: &mut Month, years: &[i32]) {
    egui::ComboBox::from_id_salt(format!("{id}_year")).selected_text(format!("{}년", m.year)).width(84.0).show_ui(
        ui,
        |ui| {
            for &y in years {
                ui.selectable_value(&mut m.year, y, format!("{y}년"));
            }
        },
    );
    egui::ComboBox::from_id_salt(format!("{id}_month")).selected_text(format!("{}월", m.month)).width(64.0).show_ui(
        ui,
        |ui| {
            for mo in 1..=12 {
                ui.selectable_value(&mut m.month, mo, format!("{mo}월"));
            }
        },
    );
}

/// 저장 폴더를 고르기 전 기본값: 실행 파일이 있는 폴더(원본과 같음).
fn default_out_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."))
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn excluded_line(names: &[String]) -> String {
    format!("읽지 못해 뺀 파일: {}", names.join(", "))
}

fn open_path(p: &Path) {
    let _ = std::process::Command::new("explorer").arg(p).spawn();
}

/// 작업 하나를 따로 스레드에서 돌리고, 기록과 결과를 화면으로 보낸다.
fn spawn_job<F, Fut>(ctx: egui::Context, work: F) -> Receiver<Event>
where
    F: FnOnce(Box<dyn Fn(String) + Send + Sync>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Event>,
{
    let (tx, rx) = channel::<Event>();
    std::thread::spawn(move || {
        let send = |tx: &Sender<Event>, ev: Event| {
            let _ = tx.send(ev);
            ctx.request_repaint();
        };
        let log_tx = tx.clone();
        let log_ctx = ctx.clone();
        let log: Box<dyn Fn(String) + Send + Sync> = Box::new(move |s: String| {
            let _ = log_tx.send(Event::Log(s));
            log_ctx.request_repaint();
        });
        match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
            Ok(rt) => {
                let ev = rt.block_on(work(log));
                send(&tx, ev);
            }
            Err(e) => send(
                &tx,
                Event::Fetched(Err(Failure {
                    trouble: None, text: format!("실행 준비 실패: {e}"), received: None
                })),
            ),
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_collection_is_the_default_and_waits_for_the_button() {
        let ready = Ready {
            since: std::time::Instant::now() - Duration::from_secs(10),
            bridge: Arc::default(),
            store: Store::default(),
            settings: Settings::default(),
            extension: Err(String::new()),
            launchers: vec![],
        };
        let mut tab = CardTab { ready: Some(ready), ..Default::default() };
        egui::__run_test_ui(|ui| tab.ui(ui));
        assert!(tab.online() && !tab.is_busy());
        for kind in BrowserKind::ALL {
            tab.ready.as_mut().unwrap().settings.browser = kind;
            egui::__run_test_ui(|ui| tab.ui(ui));
            assert!(!tab.is_busy());
            assert!(tab.preview.message.valid && tab.preview.message.text.contains("최대 조회 기간"));
        }
    }

    #[test]
    fn a_stopped_collection_offers_what_was_saved_until_the_choice_changes() {
        let from = Month { year: 2026, month: 7 };
        let received = Received { what: Got::Purchases("A".into()), from, to: from.next() };
        let ready = Ready {
            since: std::time::Instant::now(),
            bridge: Arc::default(),
            store: Store::default(),
            settings: Settings::default(),
            extension: Err(String::new()),
            launchers: vec![],
        };
        let (tx, rx) = channel();
        let mut tab = CardTab { ready: Some(ready), rx: Some(rx), collecting: true, ..Default::default() };
        let failure = Failure { trouble: None, text: "멈춤".into(), received: Some(received.clone()) };
        tx.send(Event::Fetched(Err(failure))).unwrap();
        tab.poll();
        assert_eq!(tab.received, Some(received.clone()));
        let ctx = egui::Context::default();
        let texts = |tab: &mut CardTab| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 1400.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| tab.ui(ui));
            out.textures_delta.clear();
            format!("{:?}", out.shapes)
        };
        let shown = texts(&mut tab);
        assert!(shown.contains("2026-07 ~ 2026-08까지 받아 두었습니다.") && shown.contains("받은 달까지 엑셀 만들기"));
        // 받은 것을 내보내도 사이트 수집의 계정 선택은 바뀌지 않고, 다시 내보낼 수 있다.
        let (tx, rx) = channel();
        (tab.rx, tab.collecting) = (Some(rx), false);
        let account = Account { group: "가상상사".into(), group_code: String::new(), id: None, company: None };
        let attention = Some("확인 필요 · 가상 안내".to_string());
        tx.send(Event::Fetched(Ok(FetchOutput { account, path: "x.xlsx".into(), rows: 1, attention }))).unwrap();
        tab.poll();
        let shown = texts(&mut tab);
        assert!(shown.contains("확인 필요 · 가상 안내") && shown.contains("가상상사_확인필요 · 1건"));
        assert!(matches!(tab.login, LoginState::Unknown) && tab.history.len() == 1);
        assert_eq!(tab.received, Some(received));
        tab.forget_failed_run();
        assert!(!texts(&mut tab).contains("받은 달까지"));
        // 합치기 화면: 기간 칸이 없고, 읽지 못한 파일은 알리되 읽은 파일은 남긴다.
        tab.source = Source::Merge;
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("가상1월.xls");
        std::fs::write(&good, include_bytes!("../../cardsales/tests/fixtures/synthetic-dates.xls")).unwrap();
        let (tx, rx) = channel();
        tab.rx = Some(rx);
        let read = || Part::read(&good, Kind::Purchase);
        let failed = |path: &str| (PathBuf::from(path), Err(anyhow::anyhow!("다른파일.xls 오류")));
        tx.send(Event::Read(vec![(good.clone(), read()), failed("다른파일.xls")])).unwrap();
        let shown = texts(&mut tab);
        for text in
            ["하나로 합치기", "가상1월.xls", "2026-01-10 ~ 2026-01-19 · 2건", "파일 1개 · 2건", "다른파일.xls 오류"]
        {
            assert!(shown.contains(text), "{text}");
        }
        assert!(!shown.contains("2. 기간") && !shown.contains("수집 시작\""));
        // 같은 파일을 다시 고르면 새로 읽어 바꾸고, 읽지 못하면 예전 내용도 뺀다.
        let again = |tab: &mut CardTab| {
            tab.add_parts(&ctx, vec![good.clone()]);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while tab.is_busy() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
                tab.poll();
            }
            tab.parts().len()
        };
        assert_eq!(again(&mut tab), 1);
        std::fs::write(&good, "엑셀이 아님").unwrap();
        assert_eq!(again(&mut tab), 0);
        let unread = |tab: &CardTab| tab.unread[0].iter().map(|(p, _)| file_name(p)).collect::<Vec<_>>();
        assert_eq!(unread(&tab), ["다른파일.xls", "가상1월.xls"], "다른 파일을 넣어도 실패한 줄은 남는다");
        std::fs::write(&good, include_bytes!("../../cardsales/tests/fixtures/synthetic-dates.xls")).unwrap();
        assert_eq!(again(&mut tab), 1);
        assert_eq!(unread(&tab), ["다른파일.xls"], "고쳐서 다시 고르면 풀린다");
        assert!(texts(&mut tab).contains("읽지 못한 파일 1개가 있어 합칠 수 없습니다"));
        tab.merge(&ctx);
        assert!(!tab.is_busy(), "빼기 전에는 합치지 않는다");
        tab.exclude(0);
        assert!(!texts(&mut tab).contains("합칠 수 없습니다"));
        assert_eq!(
            (tab.log.last().unwrap().as_str(), &tab.excluded[0]),
            ("읽지 못해 뺀 파일: 다른파일.xls", &vec!["다른파일.xls".to_string()])
        );
        // 입금내역은 넣은 파일을 따로 두고, 앱에 쌓지 않으므로 저장 자료와 이어받기가 없다.
        tab.kind = Kind::Deposit;
        let shown = texts(&mut tab);
        assert!(shown.contains("기간별 입금내역 조회") && shown.contains("파일 0개"));
        assert!(!shown.contains("가상1월.xls"));
        tab.source = Source::Saved;
        let shown = texts(&mut tab);
        assert!(tab.source == Source::Site && !shown.contains("저장 자료로 엑셀 만들기\""));
        assert!(shown.contains("수집 시작") && shown.contains("조회 예정") && !shown.contains("이어받기"));
    }

    #[test]
    fn a_login_problem_is_told_by_its_kind_not_its_words() {
        for (trouble, text, asks) in [
            (Some(Trouble::NotLoggedIn), "문구를 바꿈", true),
            (Some(Trouble::NotConnected), "문구를 바꿈", false),
            (None, "로그인이 돼 있지 않습니다", false),
        ] {
            let (tx, rx) = channel();
            let mut tab = CardTab { rx: Some(rx), ..Default::default() };
            tx.send(Event::Fetched(Err(Failure { trouble, text: text.into(), received: None }))).unwrap();
            tab.poll();
            assert_eq!(matches!(&tab.login, LoginState::Problem(t) if t == text), asks, "{trouble:?}");
            assert!(matches!(&tab.last, Some(Err(t)) if t == text));
        }
    }
}
