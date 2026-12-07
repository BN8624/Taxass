//! 그래픽 방식을 고르고, 시작에 실패하면 다른 방식으로 다시 시도하거나 사용자에게 알린다.
//!
//! 기본은 OpenGL(glow)이다. 일부 PC에서 wgpu(DirectX 12/Vulkan) 초기화가 드라이버 안에서
//! 메모리 접근 위반(0xC0000005)으로 죽었는데, 이런 충돌은 패닉 처리로도 잡을 수 없다.
//! OpenGL을 만들 수 없는 환경(원격 데스크톱 등)에서는 오류로 돌아오므로 그때 wgpu로 다시 띄운다.
//!
//! 배포용 실행 파일은 콘솔 창이 없어서, 그대로 두면 시작 중 오류가 나도 아무것도 보이지 않는다.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// 이 값이 `wgpu`이면 DirectX 12/Vulkan으로, `glow`이면 OpenGL로 그린다. 자동 재시도할 때도 이 값을 넘긴다.
pub const RENDERER_ENV: &str = "TAXLOOM_RENDERER";

/// 창이 만들어져 앱이 시작되었는지. 시작 전 실패만 다른 그래픽 방식으로 재시도한다.
static STARTED: AtomicBool = AtomicBool::new(false);

pub fn mark_started() {
    STARTED.store(true, Ordering::SeqCst);
}

pub fn renderer() -> eframe::Renderer {
    match std::env::var(RENDERER_ENV).as_deref() {
        Ok("wgpu") => eframe::Renderer::Wgpu,
        _ => eframe::Renderer::Glow,
    }
}

fn is_fallback() -> bool {
    std::env::var(RENDERER_ENV).is_ok()
}

fn renderer_name(r: eframe::Renderer) -> &'static str {
    match r {
        eframe::Renderer::Glow => "OpenGL",
        eframe::Renderer::Wgpu => "DirectX 12/Vulkan",
    }
}

/// 같은 인자로, 지금과 다른 그래픽 방식의 새 프로세스를 띄운다.
fn relaunch_with_other_renderer() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let other = match renderer() {
        eframe::Renderer::Glow => "wgpu",
        eframe::Renderer::Wgpu => "glow",
    };
    std::process::Command::new(exe).args(std::env::args_os().skip(1)).env(RENDERER_ENV, other).spawn().is_ok()
}

/// 오류 내용을 실행 파일 옆(안 되면 임시 폴더)의 `TaxLoom-오류.txt`에 남긴다.
fn write_report(text: &str) -> Option<PathBuf> {
    let body = format!(
        "TaxLoom {} 오류 보고\n시각: {}\n그래픽: {}\n다른 그래픽 방식으로 재시도한 실행: {}\n\n{text}\n",
        env!("CARGO_PKG_VERSION"),
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        renderer_name(renderer()),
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
    let heading = if STARTED.load(Ordering::SeqCst) {
        "TaxLoom에 오류가 생겨 종료합니다. 저장하지 않은 결과는 다시 만들어야 합니다."
    } else {
        "TaxLoom을 시작하지 못했습니다."
    };
    let mut msg = format!("{heading}\n\n{text}");
    if let Some(p) = report {
        msg.push_str(&format!("\n\n자세한 내용을 다음 파일에 저장했습니다:\n{}", p.display()));
    }
    rfd::MessageDialog::new().set_title("TaxLoom 오류").set_description(msg).set_level(rfd::MessageLevel::Error).show();
}

/// 시작 실패 처리. 처음 고른 그래픽 방식으로 실패했으면 다른 방식으로 한 번 더 시도하고, 그래도 안 되면 알린다.
pub fn handle_failure(text: &str) {
    if !STARTED.load(Ordering::SeqCst) && !is_fallback() && relaunch_with_other_renderer() {
        write_report(&format!(
            "{}로 시작하지 못해 다른 그래픽 방식으로 다시 시도합니다.\n\n{text}",
            renderer_name(renderer())
        ));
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
