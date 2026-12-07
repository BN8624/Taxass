//! 급여·소득 집계의 업체명. 급여대장 파일명의 사업장명(예: `덕양`)마다 결과 엑셀 A1에 쓸
//! 정식 업체명을 기억한다.
//!
//! 파일 형식(`payroll_employers.json`): `{ "파일명의 사업장명": "결과 엑셀에 쓸 업체명" }`

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::paths;

pub struct EmployerNames {
    path: PathBuf,
}

impl EmployerNames {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 기억한 업체명들. 파일이 없으면 비어 있고, 읽을 수 없거나 형식이 틀리면 오류다.
    fn load(&self) -> Result<BTreeMap<String, String>, String> {
        let Some(text) = paths::read_settings(&self.path)? else { return Ok(BTreeMap::new()) };
        serde_json::from_str(&text)
            .map_err(|e| format!("업체명 파일 형식이 올바르지 않습니다({}): {e}", self.path.display()))
    }

    /// 기억한 업체명. 없거나 파일을 읽을 수 없으면 파일명의 사업장명 그대로.
    pub fn get(&self, file_name: &str) -> String {
        self.load().ok().and_then(|all| all.get(file_name).cloned()).unwrap_or_else(|| file_name.to_string())
    }

    /// 업체명을 기억한다. 파일명과 같으면 기억할 것이 없으므로 지운다.
    pub fn save(&self, file_name: &str, employer: &str) -> Result<(), String> {
        let mut all = self.load()?;
        if all.get(file_name).map(String::as_str) == Some(employer)
            || (employer == file_name && !all.contains_key(file_name))
        {
            return Ok(());
        }
        if employer == file_name || employer.is_empty() {
            all.remove(file_name);
        } else {
            all.insert(file_name.to_string(), employer.to_string());
        }
        let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
        paths::write_settings(&self.path, &text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_full_name_per_file_name() {
        let dir = std::env::temp_dir().join(format!("taxloom-employers-{}", std::process::id()));
        let store = EmployerNames::new(dir.join("payroll_employers.json"));
        assert_eq!(store.get("가나"), "가나");
        store.save("가나", "주식회사 가나").unwrap();
        assert_eq!(store.get("가나"), "주식회사 가나");
        assert_eq!(store.get("다라"), "다라");
        store.save("가나", "가나").unwrap();
        assert_eq!(store.get("가나"), "가나");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unreadable_file_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("taxloom-employers-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("payroll_employers.json");
        std::fs::write(&path, "{\"가나\": \"주식회사 가나\",").unwrap();
        let store = EmployerNames::new(path.clone());
        assert_eq!(store.get("가나"), "가나");
        assert!(store.save("다라", "주식회사 다라").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"가나\": \"주식회사 가나\",");
        let _ = std::fs::remove_dir_all(dir);
    }
}
