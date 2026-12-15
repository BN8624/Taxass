// 크롬·엣지가 확장 프로그램을 위해 띄우는 연결 도우미(네이티브 메시징 호스트)와, 그 도우미를 브라우저에 등록하는 일을 맡는 모듈
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// 확장 프로그램이 찾는 연결 도우미 이름 (extension/background.js 의 HOST와 같아야 함).
pub const HOST_NAME: &str = "com.card_sales.bridge";
/// extension/manifest.json 의 key로 정해지는 확장 프로그램 ID.
pub const EXTENSION_ID: &str = "jeppbkokiakcibmagigmaglghhpankpe";

/// 브라우저가 이 실행 파일을 연결 도우미로 띄웠으면 띄운 확장 프로그램의 ID (첫 인자 `chrome-extension://{ID}/`에서).
pub fn caller_extension_id() -> Option<String> {
    std::env::args()
        .skip(1)
        .find_map(|a| a.strip_prefix("chrome-extension://").map(|id| id.trim_end_matches('/').to_string()))
}

/// 카드매출 확장 프로그램의 연결 도우미로 메시지를 옮긴다.
pub fn run() {
    run_with_pipe(crate::bridge::pipe_name());
}

/// 연결 도우미: 브라우저(표준 입출력, 4바이트 길이 + JSON)와 앱(파이프 `pipe`, 한 줄에 JSON 하나) 사이에서 메시지를 옮긴다.
/// 앱이 꺼져 있으면 켜질 때까지 1초마다 다시 붙어 보고, 브라우저가 연결을 닫으면 끝난다.
/// 급여(위하고) 확장 프로그램도 같은 도우미를 다른 파이프로 쓴다.
pub fn run_with_pipe(pipe: String) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
    rt.block_on(relay(pipe));
}

async fn relay(pipe_name: String) {
    let (tx, mut from_ext) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        while let Ok(msg) = read_message(&mut stdin).await {
            if tx.send(msg).is_err() {
                break;
            }
        }
    });
    let mut stdout = tokio::io::stdout();
    // 앱에 다시 붙을 때 어느 브라우저인지 알려 주려고 마지막 인사말을 기억해 둔다.
    let mut hello: Option<Vec<u8>> = None;
    loop {
        let pipe = loop {
            if let Some(p) = open_pipe(&pipe_name) {
                break p;
            }
            tokio::select! {
                m = from_ext.recv() => match m {
                    None => return,
                    Some(m) => if is_hello(&m) { hello = Some(m) },
                },
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        };
        let (r, mut w) = tokio::io::split(pipe);
        let mut lines = BufReader::new(r).lines();
        if let Some(h) = &hello
            && write_line(&mut w, h).await.is_err()
        {
            continue;
        }
        loop {
            tokio::select! {
                m = from_ext.recv() => {
                    let Some(m) = m else { return };
                    if is_hello(&m) {
                        hello = Some(m.clone());
                    }
                    if write_line(&mut w, &m).await.is_err() {
                        break;
                    }
                }
                line = lines.next_line() => {
                    let Ok(Some(line)) = line else { break };
                    if write_message(&mut stdout, line.as_bytes()).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
fn open_pipe(name: &str) -> Option<tokio::net::windows::named_pipe::NamedPipeClient> {
    tokio::net::windows::named_pipe::ClientOptions::new().open(name).ok()
}

#[cfg(not(windows))]
fn open_pipe(_name: &str) -> Option<tokio::io::DuplexStream> {
    None
}

fn is_hello(m: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(m).is_ok_and(|v| v["type"] == "hello")
}

async fn write_line<W: AsyncWriteExt + Unpin>(w: &mut W, m: &[u8]) -> std::io::Result<()> {
    w.write_all(m).await?;
    w.write_all(b"\n").await?;
    w.flush().await
}

async fn read_message<R: AsyncReadExt + Unpin>(r: &mut R) -> std::io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let mut buf = vec![0u8; u32::from_le_bytes(len) as usize];
    r.read_exact(&mut buf).await?;
    Ok(buf)
}

async fn write_message<W: AsyncWriteExt + Unpin>(w: &mut W, m: &[u8]) -> std::io::Result<()> {
    w.write_all(&(m.len() as u32).to_le_bytes()).await?;
    w.write_all(m).await?;
    w.flush().await
}

/// 카드매출 연결 도우미 설명 파일 내용(테스트에서 확인).
#[cfg(test)]
fn host_manifest(exe: &Path) -> serde_json::Value {
    host_manifest_for(HOST_NAME, "Taxass 카드매출 연결 도우미", exe, EXTENSION_ID)
}

fn host_manifest_for(name: &str, description: &str, exe: &Path, extension_id: &str) -> serde_json::Value {
    serde_json::json!({
        "name": name,
        "description": description,
        "path": exe,
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{extension_id}/")],
    })
}

/// 지금 실행 파일을 크롬·엣지의 카드매출 연결 도우미로 등록한다 (이 Windows 사용자에게만, 관리자 권한 불필요).
/// 앱을 켤 때마다 다시 써서, 실행 파일을 옮기거나 새 버전으로 바꿔도 맞춰진다.
pub fn register() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    register_host(HOST_NAME, "Taxass 카드매출 연결 도우미", EXTENSION_ID, &base.join("card_sales"))
}

/// 연결 도우미 `name`을 확장 프로그램 `extension_id`에게만 열어 등록한다.
/// `dir`에 실행 파일 복사본(`Taxass_host.exe`)과 설명 파일(`{name}.json`)을 두고 HKCU에 그 파일을 적는다.
pub fn register_host(name: &str, description: &str, extension_id: &str, dir: &Path) -> Result<PathBuf> {
    let exe = std::env::current_exe().context("실행 파일 위치를 알 수 없습니다")?;
    let file = dir.join(format!("{name}.json"));
    std::fs::create_dir_all(dir)?;
    let host = host_copy(&exe, &dir.join("Taxass_host.exe"));
    std::fs::write(&file, serde_json::to_vec_pretty(&host_manifest_for(name, description, &host, extension_id))?)?;
    #[cfg(windows)]
    for vendor in [r"Google\Chrome", r"Microsoft\Edge"] {
        registry::set_default(&format!(r"Software\{vendor}\NativeMessagingHosts\{name}"), &file.to_string_lossy())?;
    }
    Ok(file)
}

/// 크롬·엣지에 '압축해제된 확장 프로그램'으로 넣을 폴더. 실행 파일에 담아 둔 확장 프로그램 파일을
/// `%LOCALAPPDATA%\card_sales\extension`에 풀어 둔다(내용이 같으면 다시 쓰지 않는다).
/// 확장 프로그램 ID는 manifest의 key로 정해지므로 폴더 위치가 예전 앱과 달라도 같은 확장 프로그램이다.
pub fn install_extension() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("card_sales").join("extension");
    write_extension(&dir)?;
    Ok(dir)
}

const EXTENSION_FILES: [(&str, &str); 2] = [
    ("manifest.json", include_str!("../extension/manifest.json")),
    ("background.js", include_str!("../extension/background.js")),
];

fn write_extension(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("{} 폴더를 만들 수 없습니다", dir.display()))?;
    for (name, text) in EXTENSION_FILES {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
            std::fs::write(&path, text).with_context(|| format!("{} 저장 실패", path.display()))?;
        }
    }
    Ok(())
}

/// 브라우저가 띄울 연결 도우미 실행 파일. 브라우저가 켜져 있는 내내 도우미가 돌기 때문에
/// 앱 실행 파일을 그대로 쓰면 그동안 앱을 새 버전으로 바꿀 수 없다. 그래서 복사본을 쓴다.
/// 복사본이 지금 돌고 있어 바꿀 수 없으면 그것을 계속 쓴다 (도우미는 메시지만 옮기므로 버전이 달라도 된다).
/// 복사본이 아예 없고 만들 수도 없으면 앱 실행 파일을 쓴다.
fn host_copy(exe: &Path, copy: &Path) -> PathBuf {
    let stamp = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()));
    if stamp(exe).is_some() && stamp(exe) == stamp(copy) {
        return copy.to_path_buf();
    }
    // 복사(CopyFile)는 수정 시각도 옮기므로 다음에 켤 때는 위에서 같다고 본다.
    if std::fs::copy(exe, copy).is_ok() || copy.is_file() { copy.to_path_buf() } else { exe.to_path_buf() }
}

#[cfg(windows)]
pub(crate) mod registry {
    use anyhow::{Result, bail};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// HKCU\{key} 의 기본값을 문자열로 쓴다 (키가 없으면 만든다).
    pub fn set_default(key: &str, value: &str) -> Result<()> {
        let key_w = wide(key);
        let value_w = wide(value);
        let rc = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key_w.as_ptr(),
                std::ptr::null(),
                REG_SZ,
                value_w.as_ptr().cast(),
                (value_w.len() * 2) as u32,
            )
        };
        if rc != 0 {
            bail!("브라우저 연결 등록 실패 ({key}, 오류 {rc})");
        }
        Ok(())
    }

    /// `{root}\{key}`의 기본값(문자열). 키나 값이 없으면 None.
    pub fn get_default(root: HKEY, key: &str) -> Option<String> {
        let key_w = wide(key);
        let mut buf = vec![0u16; 1024];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: 키 이름은 0으로 끝나고, buf와 bytes는 호출 동안 살아 있으며 bytes가 buf 크기를 알린다.
        let rc = unsafe {
            RegGetValueW(
                root,
                key_w.as_ptr(),
                std::ptr::null(),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if rc != 0 {
            return None;
        }
        buf.truncate(bytes as usize / 2);
        let value = String::from_utf16_lossy(&buf).trim_end_matches('\0').to_string();
        (!value.is_empty()).then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_allows_only_our_extension() {
        let m = host_manifest(Path::new(r"C:\앱\card_sales.exe"));
        assert_eq!(m["name"], HOST_NAME);
        assert_eq!(m["path"], r"C:\앱\card_sales.exe");
        assert_eq!(m["allowed_origins"], serde_json::json!(["chrome-extension://jeppbkokiakcibmagigmaglghhpankpe/"]));
    }

    #[test]
    fn extension_files_agree_with_app() {
        let js = include_str!("../extension/background.js");
        assert!(js.contains(&format!("const HOST = \"{HOST_NAME}\"")));
        let manifest: serde_json::Value = serde_json::from_str(include_str!("../extension/manifest.json")).unwrap();
        // key(공개키)에서 확장 프로그램 ID를 계산해 앱이 아는 ID와 같은지 본다.
        use base64::Engine;
        let der = base64::engine::general_purpose::STANDARD.decode(manifest["key"].as_str().unwrap()).unwrap();
        assert_eq!(extension_id_from_key(&der), EXTENSION_ID);
    }

    fn extension_id_from_key(der: &[u8]) -> String {
        // 크롬 방식: 공개키 SHA-256의 앞 16바이트를 a~p 글자로.
        use sha2::Digest;
        let digest = sha2::Sha256::digest(der);
        digest[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
    }

    #[test]
    fn browser_runs_a_copy_of_the_app() {
        let dir = std::env::temp_dir().join(format!("card_sales_host_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (exe, copy) = (dir.join("card_sales.exe"), dir.join("card_sales_host.exe"));

        std::fs::write(&exe, b"v1").unwrap();
        assert_eq!(host_copy(&exe, &copy), copy);
        assert_eq!(std::fs::read(&copy).unwrap(), b"v1");

        // 앱이 새 버전으로 바뀌면 복사본도 바뀐다.
        std::fs::write(&exe, b"v2 new").unwrap();
        assert_eq!(host_copy(&exe, &copy), copy);
        assert_eq!(std::fs::read(&copy).unwrap(), b"v2 new");

        // 복사본이 쓰이고 있어(다른 프로그램이 열고 있어) 바꿀 수 없으면 그것을 그대로 쓴다.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let busy = std::fs::OpenOptions::new().read(true).share_mode(1).open(&copy).unwrap(); // 읽기만 함께 허용
            std::fs::write(&exe, b"v3 newer").unwrap();
            assert_eq!(host_copy(&exe, &copy), copy);
            drop(busy);
            assert_eq!(std::fs::read(&copy).unwrap(), b"v2 new");
        }

        // 복사본을 만들 수 없으면 앱 실행 파일을 쓴다.
        let nowhere = dir.join("없는 폴더").join("card_sales_host.exe");
        assert_eq!(host_copy(&exe, &nowhere), exe);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn extension_folder_is_written_from_the_embedded_files() {
        let dir = std::env::temp_dir().join(format!("cardsales_ext_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_extension(&dir).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["manifest_version"], 3);
        std::fs::write(dir.join("background.js"), "old").unwrap();
        write_extension(&dir).unwrap();
        assert!(std::fs::read_to_string(dir.join("background.js")).unwrap().contains(HOST_NAME));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn native_message_framing_round_trips() {
        let mut buf = Vec::new();
        write_message(&mut buf, br#"{"a":1}"#).await.unwrap();
        assert_eq!(&buf[..4], &7u32.to_le_bytes());
        let mut r = &buf[..];
        assert_eq!(read_message(&mut r).await.unwrap(), br#"{"a":1}"#);
    }
}
