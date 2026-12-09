// 예전에 등록해 둔 상호별 cardsales.or.kr 아이디 목록(Windows DPAPI로 암호화된 파일)을 읽어, 아이디로 상호 이름을 찾게 하는 모듈
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// 이 앱 전용 추가 엔트로피: 같은 Windows 계정의 다른 프로그램이 엔트로피 없이 복호화하지 못하게 한다.
#[cfg(windows)]
const ENTROPY: &[u8] = b"card_sales/cardsales.or.kr/login/v1";
const FILE_NAME: &str = "companies.dat";

/// 상호 하나의 로그인 정보. 로그인은 사이트 화면에서 사용자가 직접 하므로 아이디만 쓴다.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Company {
    pub name: String,
    pub id: String,
    /// 예전 자동 로그인 시절에 저장한 비밀번호. 지금은 쓰지 않지만 사용자 데이터를 지우지 않으려고 그대로 보존한다.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
}

impl std::fmt::Debug for Company {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Company").field("name", &self.name).field("id", &self.id).field("password", &"***").finish()
    }
}

// 상호 목록을 고치는 화면이 없어져, 목록을 만들고 고치는 기능은 시험에서만 쓴다.
#[cfg(test)]
impl Company {
    pub fn new(name: &str, id: &str) -> Result<Self> {
        let (name, id) = (name.trim(), id.trim());
        if name.is_empty() {
            anyhow::bail!("상호를 입력해야 합니다");
        }
        if id.is_empty() {
            anyhow::bail!("아이디를 입력해야 합니다");
        }
        if id.chars().count() > 20 {
            anyhow::bail!("아이디는 20자를 넘길 수 없습니다");
        }
        Ok(Self { name: name.to_string(), id: id.to_string(), password: String::new() })
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Store {
    pub companies: Vec<Company>,
}

#[cfg(test)]
impl Store {
    /// 같은 상호가 있으면 바꾸고, 없으면 추가한다. 예전에 저장한 비밀번호는 지우지 않고 그대로 둔다.
    pub fn upsert(&mut self, mut company: Company) {
        match self.companies.iter_mut().find(|c| c.name == company.name) {
            Some(c) => {
                if company.password.is_empty() {
                    company.password = std::mem::take(&mut c.password);
                }
                *c = company;
            }
            None => self.companies.push(company),
        }
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.companies.len();
        self.companies.retain(|c| c.name != name);
        self.companies.len() != before
    }

    pub fn get(&self, name: &str) -> Option<&Company> {
        self.companies.iter().find(|c| c.name == name)
    }
}

/// 기본 저장 위치: %LOCALAPPDATA%\card_sales\companies.dat
pub fn default_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("card_sales").join(FILE_NAME)
}

#[cfg(test)]
pub fn save(path: &Path, store: &Store) -> Result<()> {
    let plain = serde_json::to_vec(store)?;
    let sealed = dpapi::protect(&plain)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, sealed).with_context(|| format!("{} 저장 실패", path.display()))
}

/// 저장된 상호 목록. 파일이 없으면 빈 목록.
pub fn load(path: &Path) -> Result<Store> {
    let sealed = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Store::default()),
        Err(e) => return Err(e).with_context(|| format!("{} 읽기 실패", path.display())),
    };
    let plain = dpapi::unprotect(&sealed)
        .context("저장된 로그인 정보를 풀 수 없습니다 (다른 Windows 계정에서 저장했을 수 있습니다)")?;
    serde_json::from_slice(&plain).context("저장된 로그인 정보 형식이 잘못됐습니다")
}

#[cfg(windows)]
mod dpapi {
    use anyhow::{Result, bail};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    /// DPAPI가 돌려준 버퍼를 복사하고 해제한다.
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(out.pbData as _) };
        v
    }

    #[cfg(test)]
    pub fn protect(plain: &[u8]) -> Result<Vec<u8>> {
        let input = blob(plain);
        let entropy = blob(super::ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = unsafe {
            windows_sys::Win32::Security::Cryptography::CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            bail!("암호화 실패: {}", std::io::Error::last_os_error());
        }
        Ok(unsafe { take(out) })
    }

    pub fn unprotect(sealed: &[u8]) -> Result<Vec<u8>> {
        let input = blob(sealed);
        let entropy = blob(super::ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            bail!("복호화 실패: {}", std::io::Error::last_os_error());
        }
        Ok(unsafe { take(out) })
    }
}

#[cfg(not(windows))]
mod dpapi {
    use anyhow::{Result, bail};
    #[cfg(test)]
    pub fn protect(_: &[u8]) -> Result<Vec<u8>> {
        bail!("로그인 정보 암호화 저장은 Windows에서만 지원합니다")
    }
    pub fn unprotect(_: &[u8]) -> Result<Vec<u8>> {
        bail!("로그인 정보 암호화 저장은 Windows에서만 지원합니다")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("card_sales_cred_{tag}_{}", std::process::id())).join(FILE_NAME)
    }

    #[cfg(windows)]
    #[test]
    fn round_trips_and_is_not_plaintext() {
        let path = temp_path("rt");
        assert_eq!(load(&path).unwrap(), Store::default());
        let mut store = Store::default();
        let mut first = Company::new("테스트치과", "test_user").unwrap();
        first.password = "pä$$-wörd 123".into();
        store.upsert(first);
        store.upsert(Company::new("둘째의원", "second").unwrap());
        save(&path, &store).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.windows(9).any(|w| w == b"test_user"));
        assert_eq!(load(&path).unwrap(), store);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[cfg(windows)]
    #[test]
    fn tampered_data_cannot_be_decrypted() {
        let sealed = dpapi::protect(b"secret").unwrap();
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert!(dpapi::unprotect(&tampered).is_err());
        assert_eq!(dpapi::unprotect(&sealed).unwrap(), b"secret");
    }

    #[test]
    fn upsert_replaces_and_old_files_still_load() {
        let mut store = Store::default();
        store.upsert(Company::new("A", "a").unwrap());
        store.upsert(Company::new("A", "b").unwrap());
        assert_eq!(store.companies.len(), 1);
        assert_eq!(store.get("A").unwrap().id, "b");
        // 예전 형식(비밀번호·실패 표시 포함)도 읽히고, 비밀번호는 보존된다.
        let old: Store =
            serde_json::from_str(r#"{"companies":[{"name":"X","id":"x","password":"p","login_failed":true}]}"#)
                .unwrap();
        assert_eq!(old.get("X").unwrap().password, "p");
        assert!(store.remove("A"));
        assert!(!store.remove("A"));
    }

    #[test]
    fn validates_input_and_hides_password() {
        assert!(Company::new(" ", "a").is_err());
        assert!(Company::new("A", " ").is_err());
        assert!(Company::new("A", &"a".repeat(21)).is_err());
        let mut c = Company::new(" A ", " a ").unwrap();
        assert_eq!((c.name.as_str(), c.id.as_str()), ("A", "a"));
        c.password = "secret".into();
        assert!(!format!("{c:?}").contains("secret"));
    }
}
