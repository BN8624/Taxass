//! Only the isolated return-review worker calls this, before opening either input.
#[cfg(any(target_os = "linux", windows))]
const BYTES: usize = 512 * 1024 * 1024;
#[cfg(any(target_os = "linux", windows))]
const ERROR: &str = "대조 작업의 메모리 상한을 설정할 수 없어 파일을 열지 않았습니다.";

#[cfg(target_os = "linux")]
pub(super) fn install() -> Result<(), String> {
    // Preserve a stricter limit inherited from a service or desktop sandbox.
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: both calls use a valid, initialized resource-limit structure for this process.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_AS, &mut limit) != 0 {
            return Err(ERROR.into());
        }
        limit.rlim_cur = limit.rlim_cur.min(BYTES as libc::rlim_t);
        if libc::setrlimit(libc::RLIMIT_AS, &limit) != 0 {
            return Err(ERROR.into());
        }
    }
    Ok(())
}
#[cfg(windows)]
pub(super) fn install() -> Result<(), String> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::{JobObjects::*, Threading::GetCurrentProcess};
    // SAFETY: the anonymous job's handle is owned by this short-lived child only.
    // The limit must be active before prepare() reads document bytes.
    unsafe {
        let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if h.is_null() {
            return Err(ERROR.into());
        }
        let owned = OwnedHandle::from_raw_handle(h);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        info.ProcessMemoryLimit = BYTES;
        if SetInformationJobObject(
            h,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(h, GetCurrentProcess()) == 0
        {
            return Err(ERROR.into());
        }
        // Keep it open until the worker exits. All other (normal app) flows are unaffected.
        std::mem::forget(owned);
    }
    Ok(())
}
#[cfg(not(any(target_os = "linux", windows)))]
pub(super) fn install() -> Result<(), String> {
    Err("이 운영체제의 격리된 PDF 검토는 지원하지 않습니다.".into())
}
