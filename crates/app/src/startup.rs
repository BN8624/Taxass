//! 시작 실패를 사용자에게 알리고, 그래픽 초기화가 안 되면 OpenGL로 다시 시도한다.
//!
//! 배포용 실행 파일은 콘솔 창이 없어서, 그대로 두면 시작 중 오류가 나도 아무것도 보이지 않는다.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 값이 `glow`이면 처음부터 OpenGL로 그린다. 자동 재시도할 때도 이 값을 넘긴다.
pub const RENDERER_ENV: &str = "TAXLOOM_RENDERER";

/// 창이 만들어져 앱이 시작되었는지. 시작 전 실패만 OpenGL 재시도 대상이다.
static STARTED: AtomicBool = AtomicBool::new(false);

pub fn mark_started() {
    STARTED.store(true, Ordering::SeqCst);
}

pub fn renderer() -> eframe::Renderer {
    match std::env::var(RENDERER_ENV).as_deref() {
        Ok("glow") => eframe::Renderer::Glow,
        _ => eframe::Renderer::Wgpu,
    }
}

fn is_fallback() -> bool {
    std::env::var(RENDERER_ENV).is_ok()
}

/// 같은 인자로 OpenGL 모드의 새 프로세스를 띄운다.
fn relaunch_with_glow() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    std::process::Command::new(exe).args(std::env::args_os().skip(1)).env(RENDERER_ENV, "glow").spawn().is_ok()
}

/// 오류 내용을 실행 파일 옆(안 되면 임시 폴더)의 `TaxLoom-오류.txt`에 남긴다.
fn write_report(text: &str) -> Option<PathBuf> {
    let body = format!(
        "TaxLoom {} 오류 보고\n시각: {}\n그래픽: {}\nWindows 그래픽 재시도: {}\n\n{text}\n",
        env!("CARGO_PKG_VERSION"),
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        if matches!(renderer(), eframe::Renderer::Glow) { "OpenGL" } else { "기본(DirectX/Vulkan)" },
        if is_fallback() { "예" } else { "아니오" },
    );
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) {
        dirs.push(dir);
    }
    dirs.push(std::env::temp_dir());
    dirs.into_iter().map(|d| d.join("TaxLoom-오류.txt")).find(|p| std::fs::write(p, &body).is_ok())
}

fn show_error(text: &str) {
    let report = write_report(text);
    let mut msg = format!("TaxLoom을 시작하지 못했습니다.\n\n{text}");
    if let Some(p) = report {
        msg.push_str(&format!("\n\n자세한 내용을 다음 파일에 저장했습니다:\n{}", p.display()));
    }
    rfd::MessageDialog::new().set_title("TaxLoom 오류").set_description(msg).set_level(rfd::MessageLevel::Error).show();
}

/// 시작 실패 처리. 기본 그래픽으로 실패했으면 OpenGL로 한 번 더 시도하고, 그래도 안 되면 알린다.
pub fn handle_failure(text: &str) {
    if !STARTED.load(Ordering::SeqCst) && !is_fallback() && relaunch_with_glow() {
        write_report(&format!("기본 그래픽으로 시작하지 못해 OpenGL로 다시 시도합니다.\n\n{text}"));
        return;
    }
    show_error(text);
}

/// 패닉을 잡아 오류 창과 보고 파일로 남긴다(배포 빌드는 패닉 뒤 바로 종료된다).
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let location = info.location().map(|l| format!(" ({}:{})", l.file(), l.line())).unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "알 수 없는 오류".into());
        handle_failure(&format!("{message}{location}"));
    }));
}
