//! 업체별 업종·계정 예외·불공 후보 키워드·카드공제 대상 여부(원본 `tally/settings.py`).
//! 원본과 같은 `data/companies.json` 형식으로 읽고 쓴다.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::profiles::INDUSTRIES;

pub const DEFAULT_VEHICLE_KEYWORDS: [&str; 6] = ["차량유지비", "주유", "수리", "타이어", "세차", "자동차"];
pub const DEFAULT_PERSONAL_KEYWORDS: [&str; 4] = ["개인사용", "가사용", "사적", "가사"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanySettings {
    pub name: String,
    pub industry: String,
    pub fixed_asset_codes: BTreeSet<String>,
    /// 계정코드 → 열 이름. 저장 순서를 지키려고 입력 순서 목록도 둔다.
    pub account_overrides: BTreeMap<String, String>,
    pub override_order: Vec<String>,
    pub vehicle_keywords: Vec<String>,
    pub vendor_keywords: Vec<String>,
    pub personal_keywords: Vec<String>,
    pub card_deduction_eligible: bool,
}

impl CompanySettings {
    /// 원본 `__post_init__`과 같은 정리·검사
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: &str,
        industry: &str,
        fixed_asset_codes: impl IntoIterator<Item = String>,
        account_overrides: impl IntoIterator<Item = (String, String)>,
        vehicle_keywords: Vec<String>,
        vendor_keywords: Vec<String>,
        personal_keywords: Vec<String>,
        card_deduction_eligible: bool,
    ) -> Result<Self, String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("업체명은 비워둘 수 없습니다.".into());
        }
        if !INDUSTRIES.contains(&industry) {
            return Err(format!("업종은 {} 중 하나여야 합니다.", INDUSTRIES.join(", ")));
        }
        let fixed = fixed_asset_codes.into_iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect();
        let mut overrides = BTreeMap::new();
        let mut order = Vec::new();
        for (code, category) in account_overrides {
            let (code, category) = (code.trim().to_string(), category.trim().to_string());
            if code.is_empty() || category.is_empty() {
                continue;
            }
            if !overrides.contains_key(&code) {
                order.push(code.clone());
            }
            overrides.insert(code, category);
        }
        Ok(Self {
            name,
            industry: industry.to_string(),
            fixed_asset_codes: fixed,
            account_overrides: overrides,
            override_order: order,
            vehicle_keywords,
            vendor_keywords,
            personal_keywords,
            card_deduction_eligible,
        })
    }

    /// 업종만 정한 기본 설정
    pub fn basic(name: &str, industry: &str) -> Result<Self, String> {
        Self::new(
            name,
            industry,
            [],
            [],
            DEFAULT_VEHICLE_KEYWORDS.iter().map(|s| s.to_string()).collect(),
            vec![],
            DEFAULT_PERSONAL_KEYWORDS.iter().map(|s| s.to_string()).collect(),
            true,
        )
    }

    pub fn to_json(&self) -> Value {
        let mut overrides = Map::new();
        for code in &self.override_order {
            overrides.insert(code.clone(), Value::String(self.account_overrides[code].clone()));
        }
        json!({
            "name": self.name,
            "industry": self.industry,
            "fixed_asset_codes": self.fixed_asset_codes.iter().collect::<Vec<_>>(),
            "account_overrides": overrides,
            "vehicle_keywords": self.vehicle_keywords,
            "vendor_keywords": self.vendor_keywords,
            "personal_keywords": self.personal_keywords,
            "card_deduction_eligible": self.card_deduction_eligible,
        })
    }

    pub fn from_json(v: &Value) -> Result<Self, String> {
        let text = |x: &Value| match x {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let list = |key: &str, default: &[&str]| -> Vec<String> {
            match v.get(key) {
                Some(Value::Array(a)) => a.iter().map(text).collect(),
                _ => default.iter().map(|s| s.to_string()).collect(),
            }
        };
        let name = v.get("name").map(text).ok_or("업체 설정에 이름이 없습니다.")?;
        let industry = v.get("industry").map(text).unwrap_or_else(|| "기본".into());
        let fixed = list("fixed_asset_codes", &[]);
        let overrides: Vec<(String, String)> = match v.get("account_overrides") {
            Some(Value::Object(m)) => m.iter().map(|(k, x)| (k.clone(), text(x))).collect(),
            _ => vec![],
        };
        let eligible = match v.get("card_deduction_eligible") {
            Some(Value::Bool(b)) => *b,
            Some(Value::Null) => false,
            Some(Value::Number(n)) => n.as_f64() != Some(0.0),
            Some(Value::String(s)) => !s.is_empty(),
            _ => true,
        };
        Self::new(
            &name,
            &industry,
            fixed,
            overrides,
            list("vehicle_keywords", &DEFAULT_VEHICLE_KEYWORDS),
            list("vendor_keywords", &[]),
            list("personal_keywords", &DEFAULT_PERSONAL_KEYWORDS),
            eligible,
        )
    }
}

/// 업체 설정 파일(`data/companies.json`)
pub struct SettingsStore {
    pub path: PathBuf,
}

impl SettingsStore {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self { path: path.as_ref().to_path_buf() }
    }

    pub fn load_all(&self) -> Result<BTreeMap<String, CompanySettings>, String> {
        if !self.path.exists() {
            return Ok(BTreeMap::new());
        }
        let text = std::fs::read_to_string(&self.path).map_err(|e| format!("업체 설정을 읽을 수 없습니다: {e}"))?;
        // 최상위가 업체명 → 설정 객체가 아니면 오류다(빈 목록으로 보면 다음 저장 때 덮어쓴다).
        let raw: Map<String, Value> =
            serde_json::from_str(&text).map_err(|e| format!("업체 설정 파일이 올바르지 않습니다: {e}"))?;
        raw.into_iter().map(|(name, value)| Ok((name, CompanySettings::from_json(&value)?))).collect()
    }

    pub fn save(&self, settings: &CompanySettings) -> Result<(), String> {
        let mut companies = self.load_all()?;
        companies.insert(settings.name.clone(), settings.clone());
        self.write_all(&companies)
    }

    /// 업체 설정을 바꾼다. 이름을 바꿨으면 예전 이름의 설정은 지운다.
    pub fn replace(&self, old_name: &str, settings: &CompanySettings) -> Result<(), String> {
        let mut companies = self.load_all()?;
        if old_name != settings.name && companies.contains_key(&settings.name) {
            return Err(format!("같은 이름의 업체 설정이 이미 있습니다. 업체명={}", settings.name));
        }
        companies.remove(old_name);
        companies.insert(settings.name.clone(), settings.clone());
        self.write_all(&companies)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let mut companies = self.load_all()?;
        companies.remove(name);
        self.write_all(&companies)
    }

    /// 다른 설정 파일(예: 원본 Tally의 data/companies.json)의 업체를 합친다.
    /// 이미 있는 업체명은 건드리지 않는다. (추가한 업체, 건너뛴 업체)를 돌려준다.
    pub fn import(&self, other: impl AsRef<Path>) -> Result<(Vec<String>, Vec<String>), String> {
        let incoming = SettingsStore::new(other).load_all()?;
        let mut companies = self.load_all()?;
        let (mut added, mut skipped) = (Vec::new(), Vec::new());
        for (name, c) in incoming {
            if companies.contains_key(&name) {
                skipped.push(name);
            } else {
                companies.insert(name.clone(), c);
                added.push(name);
            }
        }
        if !added.is_empty() {
            self.write_all(&companies)?;
        }
        Ok((added, skipped))
    }

    fn write_all(&self, companies: &BTreeMap<String, CompanySettings>) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("업체 설정 폴더를 만들 수 없습니다: {e}"))?;
        }
        let mut payload = Map::new();
        for (name, c) in companies {
            payload.insert(name.clone(), c.to_json());
        }
        let text = serde_json::to_string_pretty(&Value::Object(payload)).expect("JSON");
        // 임시 파일에 다 쓴 뒤 바꿔 넣는다. 쓰는 도중에 멈춰도 원래 설정 파일이 남는다.
        let tmp = self.path.with_extension(format!("json.{}.tmp", std::process::id()));
        let result = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &self.path));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result.map_err(|e| format!("업체 설정을 저장할 수 없습니다: {e}"))
    }

    pub fn get(&self, name: &str) -> Result<CompanySettings, String> {
        self.load_all()?.remove(name).ok_or_else(|| format!("업체 설정을 찾을 수 없습니다. 업체명={name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_python_format() {
        let dir = std::env::temp_dir().join(format!("vat-settings-{}", std::process::id()));
        let store = SettingsStore::new(dir.join("data/companies.json"));
        let s = CompanySettings::new(
            " 가상 ",
            "건설",
            ["208".to_string(), " ".to_string()],
            [("899".to_string(), "도급".to_string()), ("777".to_string(), "기타".to_string())],
            vec!["주유".into()],
            vec![],
            vec![],
            false,
        )
        .unwrap();
        store.save(&s).unwrap();
        let text = std::fs::read_to_string(&store.path).unwrap();
        assert!(text.contains("\"account_overrides\": {\n      \"899\": \"도급\",\n      \"777\": \"기타\""), "{text}");
        assert_eq!(store.get("가상").unwrap(), s);
        std::fs::remove_dir_all(&dir).ok();
        assert!(CompanySettings::basic("", "기본").is_err());
        assert!(CompanySettings::basic("a", "숙박").is_err());
    }

    #[test]
    fn replace_delete_import() {
        let dir = std::env::temp_dir().join(format!("vat-settings-edit-{}", std::process::id()));
        let store = SettingsStore::new(dir.join("a.json"));
        store.save(&CompanySettings::basic("가", "기본").unwrap()).unwrap();
        store.save(&CompanySettings::basic("나", "건설").unwrap()).unwrap();
        // 이름 바꾸기: 예전 이름은 지운다. 다른 업체 이름으로는 바꿀 수 없다.
        store.replace("가", &CompanySettings::basic("다", "제조").unwrap()).unwrap();
        assert_eq!(store.load_all().unwrap().into_keys().collect::<Vec<_>>(), ["나", "다"]);
        assert!(store.replace("다", &CompanySettings::basic("나", "기본").unwrap()).is_err());
        store.delete("나").unwrap();
        assert_eq!(store.load_all().unwrap().into_keys().collect::<Vec<_>>(), ["다"]);

        let other = SettingsStore::new(dir.join("b.json"));
        other.save(&CompanySettings::basic("다", "기본").unwrap()).unwrap();
        other.save(&CompanySettings::basic("라", "음식점").unwrap()).unwrap();
        let (added, skipped) = store.import(dir.join("b.json")).unwrap();
        assert_eq!((added, skipped), (vec!["라".to_string()], vec!["다".to_string()]));
        assert_eq!(store.get("다").unwrap().industry, "제조");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn file_that_is_not_an_object_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("vat-settings-shape-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("companies.json");
        std::fs::write(&path, "[]").unwrap();
        let store = SettingsStore::new(&path);
        assert!(store.load_all().is_err());
        assert!(store.save(&CompanySettings::basic("가", "기본").unwrap()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[]");
        std::fs::remove_dir_all(&dir).ok();
    }
}
