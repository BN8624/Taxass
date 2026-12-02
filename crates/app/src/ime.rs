//! 한글 입력 칸에 들어가면 Windows 입력기를 한글 모드로 바꾼다.
//!
//! 입력기 문맥은 winit이 글자 입력 칸에 포커스가 생긴 다음 화면부터 붙이므로,
//! 포커스를 얻은 뒤 몇 화면 동안 성공할 때까지 다시 시도한다.

use eframe::egui;

/// 포커스를 얻은 뒤 한글 모드 전환을 시도할 최대 화면 수
const RETRY_FRAMES: u8 = 10;

/// 한글 모드로 시작하는 한 줄 입력 칸.
pub fn hangul_edit(ui: &mut egui::Ui, edit: egui::TextEdit<'_>) -> egui::Response {
    let resp = ui.add(edit);
    let id = resp.id.with("hangul-mode");
    if resp.gained_focus() {
        ui.data_mut(|d| d.insert_temp(id, RETRY_FRAMES));
    }
    if resp.has_focus() {
        let left: u8 = ui.data(|d| d.get_temp(id).unwrap_or(0));
        if left > 0 {
            let next = if set_hangul_mode() { 0 } else { left - 1 };
            ui.data_mut(|d| d.insert_temp(id, next));
            if next > 0 {
                ui.ctx().request_repaint();
            }
        }
    }
    resp
}

/// 현재 창의 입력기를 한글(네이티브) 모드로 바꾼다. 입력기 문맥이 아직 없으면 false.
#[cfg(windows)]
fn set_hangul_mode() -> bool {
    use windows_sys::Win32::UI::Input::Ime::{
        IME_CMODE_NATIVE, ImmGetContext, ImmGetConversionStatus, ImmReleaseContext, ImmSetConversionStatus,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

    // SAFETY: 이 창을 만든 UI 스레드에서 부르고, 얻은 입력기 문맥은 같은 창에 돌려준다.
    unsafe {
        let hwnd = GetActiveWindow();
        if hwnd.is_null() {
            return false;
        }
        let himc = ImmGetContext(hwnd);
        if himc.is_null() {
            return false;
        }
        let (mut conversion, mut sentence) = (0u32, 0u32);
        let mut ok = ImmGetConversionStatus(himc, &mut conversion, &mut sentence) != 0;
        if ok && conversion & IME_CMODE_NATIVE == 0 {
            ok = ImmSetConversionStatus(himc, conversion | IME_CMODE_NATIVE, sentence) != 0;
        }
        ImmReleaseContext(hwnd, himc);
        ok
    }
}

#[cfg(not(windows))]
fn set_hangul_mode() -> bool {
    true
}
