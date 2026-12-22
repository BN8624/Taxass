//! 새 버전 확인과 교체. GitHub 릴리스의 `update.json`(publish-release.sh가 만든다)을 읽어 커밋 시각이 더 늦으면 알리고,
//! 사용자가 누르면 받은 파일의 크기·SHA-256을 확인한 뒤 실행 파일을 바꾸고 다시 켠다.
//! 확인값은 exe와 같은 곳에서 오므로 받다 깨진 파일을 거르는 용도이고, 배포 계정이 뚫린 경우까지 막지는 못한다.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use sha2::{Digest, Sha256};

use crate::style;

/// 업데이트 직후의 첫 실행: `--after-update <이전 프로세스 번호>`. 이전 창이 끝난 뒤에 시작한다(연결 통로를 하나만 열 수 있다).
pub const AFTER_UPDATE: &str = "--after-update";
const RELEASES: &str = "https://github.com/BN8624/taxass/releases";
/// 켜 둔 채로 며칠 쓰는 PC도 있어 다시 확인한다.
const RECHECK: Duration = Duration::from_secs(6 * 3600);
const MAX_SIZE: u64 = 300 << 20;

type Outcome<T> = Result<T, String>;

#[derive(Clone, Debug, PartialEq)]
struct Release {
    tag: String,
    /// 빌드한 커밋의 시각(유닉스 초). 버전 번호를 올리지 않아도 앞뒤를 가릴 수 있다.
    time: u64,
    size: u64,
    sha256: String,
}

fn own_time() -> u64 {
    env!("TAXASS_TIME").parse().unwrap_or(0)
}

fn parse(text: &str) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let r = Release {
        tag: v["tag"].as_str()?.into(),
        time: v["time"].as_u64()?,
        size: v["size"].as_u64()?,
        sha256: v["sha256"].as_str()?.to_ascii_lowercase(),
    };
    let tag_ok = !r.tag.is_empty() && r.tag.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b));
    let hash_ok = r.sha256.len() == 64 && r.sha256.bytes().all(|b| b.is_ascii_hexdigit());
    (tag_ok && hash_ok && (1..=MAX_SIZE).contains(&r.size)).then_some(r)
}

/// 커밋 시각을 모르는 빌드(own 0)는 앞뒤를 가릴 수 없으므로 바꾸지 않는다.
fn is_newer(r: &Release, own: u64) -> bool {
    own > 0 && r.time > own
}

/// 시험할 때만(디버그 빌드) 다른 주소를 쓸 수 있다.
fn base() -> String {
    if cfg!(debug_assertions)
        && let Ok(url) = std::env::var("TAXASS_UPDATE_BASE")
    {
        return url;
    }
    RELEASES.into()
}

fn agent(limit: Duration) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    // Windows에 설치된 인증서를 쓴다. 통신을 검사하는 백신·사내망에서도 받을 수 있다.
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(!cfg!(debug_assertions))
        .user_agent("Taxass")
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(limit))
        .build()
        .into()
}

/// `latest`는 시험판(하이픈이 붙은 태그)을 빼고 가장 최근 릴리스를 가리킨다.
fn check(base: &str) -> Option<Release> {
    let url = format!("{base}/latest/download/update.json");
    let mut res = agent(Duration::from_secs(20)).get(&url).call().ok()?;
    parse(&res.body_mut().with_config().limit(64 << 10).read_to_string().ok()?)
}

/// 받으면서 크기와 SHA-256을 확인한다. 맞지 않으면 파일을 남기지 않는다.
fn save(mut body: impl Read, path: &Path, want: &Release, got: &AtomicU64, stop: &AtomicBool) -> Outcome<()> {
    let mut run = || -> Outcome<()> {
        let mut file = std::fs::File::create(path).map_err(|e| {
            format!("Taxass가 있는 폴더에 새 파일을 만들 수 없습니다. 다른 폴더로 옮긴 뒤 다시 해 주세요. ({e})")
        })?;
        let (mut hash, mut buf) = (Sha256::new(), vec![0; 64 << 10]);
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err("업데이트를 취소했습니다.".into());
            }
            let n = body.read(&mut buf).map_err(|e| format!("받는 중에 연결이 끊겼습니다. ({e})"))?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(|e| format!("새 파일을 저장하지 못했습니다. ({e})"))?;
            if got.fetch_add(n as u64, Ordering::Relaxed) + n as u64 > want.size {
                break;
            }
        }
        file.sync_all().map_err(|e| format!("새 파일을 저장하지 못했습니다. ({e})"))?;
        let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got.load(Ordering::Relaxed) != want.size || hex != want.sha256 {
            return Err("받은 파일이 배포한 파일과 다릅니다. 바꾸지 않았습니다. 잠시 뒤 다시 해 주세요.".into());
        }
        Ok(())
    };
    let result = run();
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

fn beside(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// 백신이 막 받은 파일을 잠깐 잡고 있을 수 있어 몇 번 다시 해 본다.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = std::fs::rename(from, to);
    for _ in 0..15 {
        if last.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
        last = std::fs::rename(from, to);
    }
    last
}

/// 켜져 있는 exe도 이름은 바꿀 수 있다. 새 파일을 제자리에 두고 `start`로 켠다. 어느 단계든 실패하면 원래 파일을 되돌린다.
fn swap(exe: &Path, start: impl FnOnce(&Path) -> std::io::Result<()>) -> Outcome<()> {
    let (new, old) = (beside(exe, ".new"), beside(exe, ".old"));
    let _ = std::fs::remove_file(&old);
    let fail = |e: std::io::Error| format!("새 버전으로 바꾸지 못해 지금 버전을 그대로 둡니다. ({e})");
    let back = |e: std::io::Error| match rename(&old, exe) {
        Ok(()) => fail(e),
        Err(_) => format!("새 버전으로 바꾸지 못했습니다. {} 의 이름에서 .old를 지워 주세요. ({e})", old.display()),
    };
    rename(exe, &old).map_err(fail)?;
    if let Err(e) = rename(&new, exe) {
        return Err(back(e));
    }
    if let Err(e) = start(exe) {
        let _ = std::fs::remove_file(exe);
        return Err(back(e));
    }
    Ok(())
}

fn install(base: &str, r: &Release, got: &AtomicU64, stop: &AtomicBool) -> Outcome<()> {
    let exe = std::env::current_exe().map_err(|e| format!("실행 파일 위치를 알 수 없습니다. ({e})"))?;
    // latest가 아니라 확인한 태그에서 받는다. 그 사이 다음 버전이 올라와도 확인값이 어긋나지 않는다.
    let url = format!("{base}/download/{}/Taxass.exe", r.tag);
    let res = agent(Duration::from_secs(900))
        .get(&url)
        .call()
        .map_err(|e| format!("새 버전을 받지 못했습니다. 인터넷 연결을 확인해 주세요. ({e})"))?;
    save(res.into_body().into_reader(), &beside(&exe, ".new"), r, got, stop)?;
    swap(&exe, |exe| Command::new(exe).arg(AFTER_UPDATE).arg(std::process::id().to_string()).spawn().map(drop))
}

/// 업데이트 직후의 실행이면 이전 프로세스가 끝나기를 기다린다. 남은 인자(열 파일)만 돌려준다.
pub fn begin(mut args: Vec<OsString>) -> Vec<OsString> {
    if args.first().is_some_and(|a| a == AFTER_UPDATE) {
        let pid = args.get(1).and_then(|p| p.to_str()?.parse().ok());
        args.drain(..args.len().min(2));
        if let Some(pid) = pid {
            wait_exit(pid);
        }
    }
    args
}

#[cfg(windows)]
fn wait_exit(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: 받은 핸들이 있을 때만 쓰고 한 번 닫는다. 이미 끝난 프로세스면 핸들이 없다.
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, 20_000);
            CloseHandle(h);
        }
    }
}

#[cfg(not(windows))]
fn wait_exit(_pid: u32) {}

/// 지난 업데이트가 남긴 파일을 지운다. 이전 버전의 작업 프로세스가 아직 쥐고 있으면 다음에 켤 때 지운다.
fn clean() {
    let Ok(exe) = std::env::current_exe() else { return };
    for path in [beside(&exe, ".old"), beside(&exe, ".new")] {
        let mut tries = 0;
        while path.exists() && std::fs::remove_file(&path).is_err() && tries < 10 {
            tries += 1;
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

struct Loading {
    release: Release,
    rx: Receiver<Outcome<()>>,
    got: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

enum State {
    Idle,
    Found(Release),
    Confirm(Release),
    Loading(Loading),
    Failed(Release, String),
}

pub struct Updater {
    state: State,
    checking: Option<Receiver<Option<Release>>>,
    checked: Option<Instant>,
}

impl Default for Updater {
    fn default() -> Self {
        Self { state: State::Idle, checking: None, checked: None }
    }
}

impl Updater {
    pub fn installing(&self) -> bool {
        matches!(self.state, State::Loading(_))
    }

    fn poll_check(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.checking {
            match rx.try_recv() {
                Ok(found) => {
                    self.checking = None;
                    if let Some(r) = found
                        && matches!(self.state, State::Idle | State::Found(_))
                    {
                        self.state = State::Found(r);
                    }
                }
                Err(TryRecvError::Disconnected) => self.checking = None,
                Err(TryRecvError::Empty) => {}
            }
        } else if self.checked.is_none_or(|t| t.elapsed() > RECHECK) {
            let first = self.checked.is_none();
            self.checked = Some(Instant::now());
            let (tx, rx) = channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                if first {
                    clean();
                }
                // 인터넷이 안 되거나 릴리스가 없으면 조용히 지금 버전을 쓴다.
                let _ = tx.send(check(&base()).filter(|r| is_newer(r, own_time())));
                ctx.request_repaint();
            });
            self.checking = Some(rx);
        }
        ctx.request_repaint_after(RECHECK);
    }

    fn start(&mut self, release: Release, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let (got, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let (r, g, s, ctx) = (release.clone(), got.clone(), stop.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(install(&base(), &r, &g, &s));
            ctx.request_repaint();
        });
        self.state = State::Loading(Loading { release, rx, got, stop });
    }

    /// 새 버전 띠와 창. `working`이면 받기·저장이 끝날 때까지 시작하지 못한다. 새 버전을 켰으면 true(이 창을 닫는다).
    pub fn ui(&mut self, ui: &mut egui::Ui, working: bool) -> bool {
        let ctx = ui.ctx().clone();
        self.poll_check(&ctx);
        if let State::Found(r) = &self.state {
            let r = r.clone();
            let frame = egui::Frame::new().fill(style::ACCENT_SOFT).inner_margin(egui::Margin::symmetric(32, 8));
            egui::Panel::top("update").frame(frame).show_separator_line(false).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("새 버전이 있습니다.").color(style::INK));
                    if ui.add_enabled(!working, egui::Button::new("업데이트")).clicked() {
                        self.state = State::Confirm(r);
                    }
                    if working {
                        ui.label(
                            RichText::new("지금 하는 작업이 끝나면 누를 수 있습니다.").small().color(style::MUTED),
                        );
                    }
                });
            });
        }
        if matches!(self.state, State::Idle | State::Found(_)) {
            return false;
        }
        let mut next = None;
        let mut done = false;
        let mut start = None;
        egui::Modal::new(egui::Id::unique("update-modal")).show(&ctx, |ui| {
            ui.set_width(400.0);
            ui.label(RichText::new("Taxass 업데이트").font(style::bold(16.0)));
            ui.add_space(4.0);
            let right = egui::Layout::right_to_left(egui::Align::Center);
            match &self.state {
                State::Confirm(r) => {
                    ui.label(format!("새 버전({})을 받아 바꾼 뒤 Taxass를 다시 켭니다.", r.tag));
                    ui.label("화면에 열어 둔 자료와 저장하지 않은 입력은 사라집니다. 필요하면 먼저 저장하세요.");
                    ui.add_space(10.0);
                    ui.with_layout(right, |ui| {
                        if ui.add_enabled(!working, egui::Button::new("업데이트하고 다시 켜기")).clicked() {
                            start = Some(r.clone());
                        }
                        if ui.button("나중에").clicked() {
                            next = Some(State::Found(r.clone()));
                        }
                    });
                }
                State::Loading(l) => {
                    match l.rx.try_recv() {
                        Ok(Ok(())) => done = true,
                        Ok(Err(_)) if l.stop.load(Ordering::Relaxed) => next = Some(State::Found(l.release.clone())),
                        Ok(Err(e)) => next = Some(State::Failed(l.release.clone(), e)),
                        Err(TryRecvError::Disconnected) => {
                            next = Some(State::Failed(l.release.clone(), "업데이트가 중단되었습니다.".into()));
                        }
                        Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                    }
                    let got = l.got.load(Ordering::Relaxed).min(l.release.size);
                    ui.add(egui::ProgressBar::new(got as f32 / l.release.size as f32).show_percentage());
                    let all = got == l.release.size;
                    ui.label(if all {
                        "새 버전으로 바꾸는 중입니다."
                    } else {
                        "새 버전을 받는 중입니다."
                    });
                    ui.add_space(10.0);
                    ui.with_layout(right, |ui| {
                        if ui.add_enabled(!all, egui::Button::new("취소")).clicked() {
                            l.stop.store(true, Ordering::Relaxed);
                        }
                    });
                }
                State::Failed(r, e) => {
                    ui.colored_label(style::ERROR, e);
                    ui.add_space(10.0);
                    ui.with_layout(right, |ui| {
                        if ui.add_enabled(!working, egui::Button::new("다시 하기")).clicked() {
                            start = Some(r.clone());
                        }
                        if ui.button("닫기").clicked() {
                            next = Some(State::Found(r.clone()));
                        }
                    });
                }
                State::Idle | State::Found(_) => {}
            }
        });
        if let Some(r) = start {
            self.start(r, &ctx);
        } else if let Some(state) = next {
            self.state = state;
            ctx.request_repaint();
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(bytes: &[u8]) -> Release {
        let sha256 = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
        Release { tag: "v1".into(), time: 200, size: bytes.len() as u64, sha256 }
    }

    fn save_to(path: &Path, body: &[u8], want: &Release, stop: bool) -> Outcome<()> {
        save(body, path, want, &AtomicU64::new(0), &AtomicBool::new(stop))
    }

    #[test]
    fn only_a_well_formed_later_build_is_offered() {
        let text = |tag: &str, size: u64| format!(r#"{{"tag":"{tag}","time":200,"size":{size},"sha256":"{:064}"}}"#, 0);
        let r = parse(&text("v0.1.1", 10)).unwrap();
        assert!(is_newer(&r, 199) && !is_newer(&r, 200) && !is_newer(&r, 201) && !is_newer(&r, 0));
        for bad in [text("../v1", 10), text("", 10), text("v1", 0), text("v1", MAX_SIZE + 1), "<html>".into()] {
            assert_eq!(parse(&bad), None, "{bad}");
        }
        assert!(own_time() > 1_700_000_000, "빌드가 커밋 시각을 담아야 한다");
    }

    #[test]
    fn a_damaged_or_cancelled_download_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Taxass.exe.new");
        let want = release(b"new build");
        for (body, stop) in
            [(&b"new buil"[..], false), (b"new built", false), (b"new build!", false), (b"new build", true)]
        {
            assert!(save_to(&path, body, &want, stop).is_err());
            assert!(!path.exists());
        }
        save_to(&path, b"new build", &want, false).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new build");
    }

    #[test]
    fn a_failed_swap_puts_the_running_version_back() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("Taxass.exe");
        let new = beside(&exe, ".new");
        std::fs::write(&exe, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        assert!(swap(&exe, |_| Err(std::io::Error::other("차단"))).unwrap_err().contains("그대로"));
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        std::fs::write(&new, "new").unwrap();
        swap(&exe, |exe| {
            assert_eq!(std::fs::read_to_string(exe).unwrap(), "new");
            Ok(())
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(beside(&exe, ".old")).unwrap(), "old");
    }

    #[test]
    fn the_restart_argument_is_not_opened_as_a_file() {
        let args = |a: &[&str]| begin(a.iter().map(Into::into).collect());
        assert_eq!(args(&[AFTER_UPDATE, "4294967295"]), Vec::<OsString>::new());
        assert_eq!(args(&["a.xlsx"]), ["a.xlsx"]);
    }
}
