//! Taxass 창은 한 번에 하나만 켠다. 브라우저 연결 도우미와 제로페이·대조 작업 프로세스는 이 검사 앞에서 갈라진다.

/// 켜도 되면 true. 이미 켜져 있으면 그 창을 앞으로 가져오고 false.
#[cfg(windows)]
pub fn acquire(title: &str, has_files: bool) -> bool {
    // 업데이트·그래픽 재시도로 다시 켜진 실행은 앞 프로세스가 끝나는 동안 기다린다.
    let restarted = std::env::args_os().nth(1).is_some_and(|a| a == crate::update::AFTER_UPDATE)
        || std::env::var_os(crate::startup::RENDERER_ENV).is_some();
    if claim("Local\\Taxass.Window", if restarted { 20_000 } else { 0 }) {
        return true;
    }
    if has_files || !focus(title) {
        let text = if has_files {
            "Taxass가 이미 켜져 있습니다. 파일은 켜져 있는 창에 넣어 주세요."
        } else {
            "Taxass가 이미 켜져 있습니다. 켜져 있는 창을 사용하세요."
        };
        rfd::MessageDialog::new().set_title("Taxass").set_description(text).show();
        focus(title);
    }
    false
}

#[cfg(not(windows))]
pub fn acquire(_title: &str, _has_files: bool) -> bool {
    true
}

/// 부른 스레드가 이름을 차지한다. 핸들을 닫지 않으므로 프로세스가 어떻게 끝나든 그때 풀린다.
#[cfg(windows)]
fn claim(name: &str, wait_ms: u32) -> bool {
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
    let name = wide(name);
    // SAFETY: 이름은 널로 끝나고 호출 동안 살아 있다. 핸들은 null이 아닐 때만 쓴다.
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        // 확인할 수 없으면 앱을 못 켜게 만들지 않는다.
        h.is_null() || WaitForSingleObject(h, wait_ms) != WAIT_TIMEOUT
    }
}

#[cfg(windows)]
fn focus(title: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    let title = wide(title);
    // SAFETY: 제목은 널로 끝나고, 찾은 창 핸들이 있을 때만 쓴다.
    unsafe {
        let window = FindWindowW(std::ptr::null(), title.as_ptr());
        if window.is_null() {
            return false;
        }
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window) != 0
    }
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_second_window_is_refused_until_the_first_one_ends() {
        let name = format!("Local\\Taxass.Test.{}", std::process::id());
        let (ready, is_ready) = std::sync::mpsc::channel();
        let (end, wait_end) = std::sync::mpsc::channel::<()>();
        let first = std::thread::spawn({
            let name = name.clone();
            move || {
                ready.send(claim(&name, 0)).unwrap();
                let _ = wait_end.recv();
            }
        });
        assert!(is_ready.recv().unwrap());
        assert!(!claim(&name, 0));
        end.send(()).unwrap();
        first.join().unwrap();
        assert!(claim(&name, 5_000), "앞 실행이 끝나면 다시 켤 수 있다");
    }
}
