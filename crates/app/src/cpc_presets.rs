//! 건별산출 업체별 기본값. 업체마다 과세·면세를 나눠 마지막으로 성공한 실행의 옵션을 기억한다.
//!
//! 파일 형식(`cpc_presets.json`): `{ "업체명": { "과세": { "item": "건축자재", ... }, "면세": {...} } }`

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub item: String,
    pub tax_code: String,
    pub base_account: String,
    pub other_account: String,
    pub unit: i64,
    pub min_amount: String,
    pub max_amount: String,
}

fn mode(taxable: bool) -> &'static str {
    if taxable { "과세" } else { "면세" }
}

impl Preset {
    fn to_json(&self) -> Value {
        json!({
            "item": self.item,
            "tax_code": self.tax_code,
            "base_account": self.base_account,
            "other_account": self.other_account,
            "unit": self.unit,
            "min_amount": self.min_amount,
            "max_amount": self.max_amount,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        Some(Self {
            item: s("item")?,
            tax_code: s("tax_code")?,
            base_account: s("base_account")?,
            other_account: s("other_account")?,
            unit: v.get("unit").and_then(Value::as_i64)?,
            min_amount: s("min_amount").unwrap_or_default(),
            max_amount: s("max_amount").unwrap_or_default(),
        })
    }
}

pub struct PresetStore {
    path: PathBuf,
}

impl PresetStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn load(&self) -> BTreeMap<String, Value> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str::<Map<String, Value>>(&t).ok())
            .map(|m| m.into_iter().collect())
            .unwrap_or_default()
    }

    pub fn get(&self, company: &str, taxable: bool) -> Option<Preset> {
        self.load().get(company)?.get(mode(taxable)).and_then(Preset::from_json)
    }

    pub fn save(&self, company: &str, taxable: bool, preset: &Preset) -> Result<(), String> {
        let mut all = self.load();
        let entry = all.entry(company.to_string()).or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        entry.as_object_mut().expect("object").insert(mode(taxable).into(), preset.to_json());
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("설정 폴더를 만들 수 없습니다: {e}"))?;
        }
        let text = serde_json::to_string_pretty(&Value::Object(all.into_iter().collect())).expect("JSON");
        std::fs::write(&self.path, text).map_err(|e| format!("건별산출 기본값을 저장할 수 없습니다: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_per_company_and_mode() {
        let dir = std::env::temp_dir().join(format!("cpc-presets-{}", std::process::id()));
        let store = PresetStore::new(dir.join("cpc_presets.json"));
        assert_eq!(store.get("가상", true), None);
        let p = Preset {
            item: "타일".into(),
            tax_code: "14".into(),
            base_account: "401".into(),
            other_account: "108".into(),
            unit: 100,
            min_amount: "10,000".into(),
            max_amount: "".into(),
        };
        store.save("가상", true, &p).unwrap();
        let q = Preset { item: "본인부담액".into(), tax_code: "20".into(), ..p.clone() };
        store.save("가상", false, &q).unwrap();
        assert_eq!(store.get("가상", true), Some(p));
        assert_eq!(store.get("가상", false), Some(q));
        assert_eq!(store.get("다른", true), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
