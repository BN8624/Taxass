// 제로페이 업체·작업 상태(조회 구간과 처리 결과)를 저장하고, 업체 로그인 정보를 Windows DPAPI로 잠가 두는 모듈
use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{Months, NaiveDate};
use serde::{Deserialize, Serialize};
use storage::Doc;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct State {
    pub shops: Vec<Shop>,
    pub job: Option<Job>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Shop {
    pub id: Uuid,
    pub name: String,
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portal_key: Option<PortalKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortalKey {
    pub business: String,
    pub store: String,
}

impl Shop {
    pub fn verified_portal_key(&self, reply: &str) -> Result<PortalKey> {
        if let Some(bound) = &self.portal_key {
            ensure!(reply == "selected", "등록한 포털 사업장·매장을 확인하지 못했습니다.");
            return Ok(bound.clone());
        }
        let json = reply.strip_prefix("bound:").context("포털 사업장·매장 연결을 확인해 주세요.")?;
        let key: PortalKey = serde_json::from_str(json)?;
        ensure!(!key.business.trim().is_empty() && !key.store.trim().is_empty(), "포털 식별값을 확인하지 못했습니다.");
        Ok(key)
    }
}

/// 같은 포털 매장을 다른 이름으로 등록한 두 업체. 함께 받으면 거래가 두 번 들어간다. [ZERO-D06]
pub fn twins<'a>(shops: impl IntoIterator<Item = &'a Shop>) -> Option<(&'a Shop, &'a Shop)> {
    let mut seen = std::collections::BTreeMap::new();
    shops.into_iter().find_map(|shop| {
        let key = shop.portal_key.as_ref()?;
        seen.insert((key.business.trim(), key.store.trim()), shop).map(|first| (first, shop))
    })
}

#[derive(Serialize, Deserialize, Zeroize)]
#[zeroize(drop)]
pub struct Login {
    pub id: String,
    pub password: String,
    pub role: String,
}

impl Login {
    pub fn usable(&self) -> bool {
        self.id.len() == 10
            && self.id.bytes().all(|b| b.is_ascii_digit())
            && matches!(self.role.as_str(), "00" | "03")
            && !self.password.is_empty()
            && self.password.chars().count() <= 17
    }

    pub fn protect(&self) -> Result<String> {
        ensure!(self.usable(), "저장할 수 있는 로그인 정보를 확인하지 못했습니다.");
        let input = Zeroizing::new(serde_json::to_vec(self)?);
        Ok(STANDARD.encode(crypt(&input, true)?))
    }

    pub fn unprotect(secret: &str) -> Result<Self> {
        let clear = crypt(&STANDARD.decode(secret)?, false)?;
        Ok(serde_json::from_slice(&clear)?)
    }
}

#[cfg(not(windows))]
fn crypt(_input: &[u8], _protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    anyhow::bail!("로그인 정보 암호화 저장은 Windows에서만 됩니다.")
}

#[cfg(windows)]
fn crypt(input: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    use windows::{
        Win32::{
            Foundation::{HLOCAL, LocalFree},
            Security::Cryptography::{
                CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
            },
        },
        core::PCWSTR,
    };
    let input = CRYPT_INTEGER_BLOB { cbData: input.len().try_into()?, pbData: input.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if protect {
            CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)?;
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Period {
    pub from: NaiveDate,
    pub to: NaiveDate,
}

impl Period {
    pub fn from_months(start: &str, end: &str) -> Result<Self> {
        let parse = |month: &str| NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d");
        let from = parse(start).context("시작월을 확인해 주세요.")?;
        let last_month = parse(end).context("종료월을 확인해 주세요.")?;
        ensure!(last_month >= from, "종료월은 시작월과 같거나 이후여야 합니다.");
        let to = last_month
            .checked_add_months(Months::new(1))
            .and_then(|next_month| next_month.pred_opt())
            .context("종료월을 확인해 주세요.")?;
        Ok(Self { from, to })
    }

    pub fn split(self) -> Result<Vec<Self>> {
        ensure!(self.to >= self.from, "종료일은 시작일 이후여야 합니다.");
        let mut periods = Vec::new();
        let mut from = self.from;
        loop {
            let next = from.checked_add_months(Months::new(3)).context("조회 기간이 범위를 벗어났습니다.")?;
            let to = self.to.min(next.pred_opt().context("잘못된 조회 기간입니다.")?);
            periods.push(Self { from, to });
            if to == self.to {
                return Ok(periods);
            }
            from = next;
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: Uuid,
    pub period: Period,
    pub folder: PathBuf,
    pub segments: Vec<Segment>,
    pub output: Option<PathBuf>,
}

impl Job {
    pub fn new(period: Period, folder: PathBuf, shops: &[Shop]) -> Result<Self> {
        let periods = period.split()?;
        let segments = shops
            .iter()
            .flat_map(|shop| {
                periods.iter().map(move |&period| Segment {
                    shop_id: shop.id,
                    shop_name: shop.name.clone(),
                    period,
                    status: Status::Queued,
                    source_digest: None,
                })
            })
            .collect();
        Ok(Self { id: Uuid::new_v4(), period, folder, segments, output: None })
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Segment {
    pub shop_id: Uuid,
    pub shop_name: String,
    pub period: Period,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_digest: Option<[u8; 32]>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum Status {
    Queued,
    Login(String),
    Review(String),
    File(PathBuf),
    Empty,
}

impl Status {
    pub fn done(&self) -> bool {
        matches!(self, Self::File(_) | Self::Empty)
    }

    /// 사이트에서 직접 내려받은 파일. 자동 조회(.json)와 달리 사이트의 건수와 대조하지 않았다. [ZERO-D05]
    pub fn uncounted(&self) -> bool {
        matches!(self, Self::File(path) if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xls")))
    }
}

/// 업체·작업 상태는 `doc`에, 받은 파일과 업체별 브라우저 자료는 `root` 폴더에 둔다.
pub struct Store {
    pub root: PathBuf,
    doc: Doc,
    _lock: fs::File,
}

impl Store {
    pub fn open(root: PathBuf, doc: Doc) -> Result<Self> {
        fs::create_dir_all(&root)?;
        let mut options = fs::OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        // 다른 프로그램(예전 제로페이 앱 등)이 같은 저장소를 함께 쓰지 못하게 잠근다.
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
        let lock = options.open(root.join("app.lock")).context(
            "제로페이 자료 폴더를 열 수 없습니다. 예전 제로페이 앱이 켜져 있으면 알림 영역에서 종료한 뒤 다시 시도하세요.",
        )?;
        Ok(Self { root, doc, _lock: lock })
    }

    pub fn load(&self) -> Result<State> {
        let Some(bytes) = self.doc.read().map_err(anyhow::Error::msg)? else { return Ok(State::default()) };
        let mut state: State = serde_json::from_slice(&bytes).context("저장된 업체와 작업을 읽지 못했습니다.")?;
        if let Some(job) = &mut state.job
            && job.output.is_none()
        {
            for segment in &mut job.segments {
                if matches!(segment.status, Status::File(_)) && segment.source_digest.is_none() {
                    segment.status = Status::Queued;
                }
            }
        }
        Ok(state)
    }

    pub fn save(&self, state: &State) -> Result<()> {
        self.doc.write(&serde_json::to_vec(state)?).map_err(anyhow::Error::msg)
    }

    pub fn download_dir(&self, job: Uuid) -> Result<PathBuf> {
        let path = self.root.join("downloads").join(job.to_string());
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    pub fn profile_dir(&self, shop: Uuid) -> PathBuf {
        self.root.join("browser").join(shop.to_string())
    }
}

/// [ZERO-D04] `copy`가 2 이상이면 이미 있는 같은 이름의 파일을 두고 ` (2)`처럼 번호를 붙인다.
pub fn output_path(job: &Job, copy: usize) -> PathBuf {
    let shops: std::collections::BTreeSet<_> = job.segments.iter().map(|segment| segment.shop_id).collect();
    let first = job.segments.first().map_or("", |segment| segment.shop_name.as_str());
    let name: String =
        first.chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    let others = if shops.len() > 1 { format!(" 외 {}곳", shops.len() - 1) } else { String::new() };
    let number = if copy > 1 { format!(" ({copy})") } else { String::new() };
    job.folder.join(format!("제로페이_{}_{}_{name}{others}{number}.xlsx", job.period.from, job.period.to))
}

pub fn open_folder(path: &Path) -> Result<()> {
    std::process::Command::new("explorer.exe").arg(path).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn month_selection_covers_full_calendar_months() -> Result<()> {
        assert_eq!(
            Period::from_months("2026-12", "2026-12")?,
            Period { from: date("2026-12-01"), to: date("2026-12-31") }
        );
        assert_eq!(Period::from_months("2026-11", "2026-11")?.to, date("2026-11-30"));
        assert_eq!(Period::from_months("2024-02", "2024-02")?.to, date("2024-02-29"));
        assert_eq!(Period::from_months("2026-10", "2026-12")?.split()?.len(), 1);
        assert_eq!(Period::from_months("2026-12", "2027-02")?.to, date("2027-02-28"));
        assert!(Period::from_months("2026-12", "2026-11").is_err());
        Ok(())
    }

    #[test]
    fn periods_cover_user_dates_once_with_three_month_limit() {
        let periods = Period { from: date("2026-01-01"), to: date("2026-08-31") }.split().unwrap();
        let expected = [("2026-01-01", "2026-03-31"), ("2026-04-01", "2026-06-30"), ("2026-07-01", "2026-08-31")];
        assert_eq!(periods, expected.map(|(from, to)| Period { from: date(from), to: date(to) }));
        let periods = Period { from: date("2023-11-30"), to: date("2024-05-31") }.split().unwrap();
        assert_eq!(periods.first().unwrap().from, date("2023-11-30"));
        assert_eq!(periods.last().unwrap().to, date("2024-05-31"));
        for pair in periods.windows(2) {
            assert_eq!(pair[0].to.succ_opt(), Some(pair[1].from));
        }
        assert!(periods.iter().all(|p| p.to < p.from.checked_add_months(Months::new(3)).unwrap()));
        assert!(Period { from: date("2026-02-01"), to: date("2026-01-01") }.split().is_err());
    }

    #[test]
    fn only_the_same_portal_store_is_a_twin() {
        let shop = |name: &str, key: Option<(&str, &str)>| Shop {
            id: Uuid::new_v4(),
            name: name.into(),
            secret: None,
            portal_key: key.map(|(business, store)| PortalKey { business: business.into(), store: store.into() }),
        };
        let shops = [
            shop("본점", Some(("1", "S1"))),
            shop("지점", Some(("1", "S2"))),
            shop("다른 사업장", Some(("2", "S1"))),
            shop("연결 전", None),
            shop("연결 전 둘", None),
        ];
        assert!(twins(&shops).is_none());
        let again = shop("본점 다시", Some(("1", "S1")));
        let (a, b) = twins(shops.iter().chain([&again])).unwrap();
        assert_eq!((a.name.as_str(), b.name.as_str()), ("본점", "본점 다시"));
    }

    /// [ZERO-D04]
    #[test]
    fn output_name_shows_the_period_and_the_shop() -> Result<()> {
        let shop = |name: &str| Shop { id: Uuid::new_v4(), name: name.into(), secret: None, portal_key: None };
        let name = |shops: &[Shop], copy| -> Result<String> {
            let period = Period { from: date("2026-01-01"), to: date("2026-12-31") };
            let path = output_path(&Job::new(period, "out".into(), shops)?, copy);
            assert_eq!(path.parent(), Some(Path::new("out")));
            Ok(path.file_name().unwrap().to_string_lossy().into_owned())
        };
        let one = [shop("가상상점춘천점")];
        assert_eq!(name(&one, 1)?, "제로페이_2026-01-01_2026-12-31_가상상점춘천점.xlsx");
        assert_eq!(name(&one, 2)?, "제로페이_2026-01-01_2026-12-31_가상상점춘천점 (2).xlsx");
        assert_eq!(name(&[shop("(주)가/나:다")], 1)?, "제로페이_2026-01-01_2026-12-31_(주)가_나_다.xlsx");
        let three = [shop("첫째"), shop("둘째"), shop("셋째")];
        assert_eq!(name(&three, 1)?, "제로페이_2026-01-01_2026-12-31_첫째 외 2곳.xlsx");
        Ok(())
    }

    #[test]
    fn saved_job_resumes_only_unfinished_periods() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().to_owned(), dir.path().join("state.json").into())?;
        let shop = Shop { id: Uuid::new_v4(), name: "테스트 매장".into(), secret: None, portal_key: None };
        let mut job = Job::new(
            Period { from: date("2026-01-01"), to: date("2026-06-30") },
            dir.path().to_owned(),
            std::slice::from_ref(&shop),
        )?;
        job.segments[0].status = Status::Empty;
        store.save(&State { shops: vec![shop], job: Some(job) })?;
        let saved = store.load()?.job.unwrap();
        assert!(saved.segments[0].status.done());
        assert!(matches!(saved.segments[1].status, Status::Queued));
        Ok(())
    }

    #[test]
    fn legacy_resume_requeues_only_files_without_receipts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().to_owned(), dir.path().join("state.json").into())?;
        let shop = Shop { id: Uuid::nil(), name: String::new(), secret: None, portal_key: None };
        let period = Period::from_months("2026-01", "2026-09")?;
        let mut job = Job::new(period, dir.path().into(), std::slice::from_ref(&shop))?;
        job.segments[0].status = Status::File("old.xls".into());
        job.segments[1].status = Status::Empty;
        job.segments[2].status = Status::File("checked.xls".into());
        job.segments[2].source_digest = Some([7; 32]);
        store.save(&State { shops: vec![shop], job: Some(job) })?;
        let restored = store.load()?.job.unwrap();
        assert!(matches!(restored.segments[0].status, Status::Queued));
        assert!(matches!(restored.segments[1].status, Status::Empty));
        assert!(matches!(restored.segments[2].status, Status::File(_)));
        assert_eq!(restored.segments[2].source_digest, Some([7; 32]));
        Ok(())
    }

    #[test]
    fn old_registration_needs_confirmation_and_keeps_the_portal_pair_after_reload() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().into(), dir.path().join("state.json").into())?;
        let mut shop: Shop = serde_json::from_value(serde_json::json!({"id": Uuid::nil(), "name":"", "secret":null}))?;
        for reply in ["selected", "pending", "cancel", r#"bound:{"business":"","store":"a"}"#] {
            assert!(shop.verified_portal_key(reply).is_err());
            assert!(shop.portal_key.is_none());
        }
        shop.portal_key = Some(shop.verified_portal_key(r#"bound:{"business":"b","store":"s"}"#)?);
        store.save(&State { shops: vec![shop], job: None })?;
        let loaded = store.load()?.shops.remove(0);
        let key = loaded.verified_portal_key("selected")?;
        assert_eq!((key.business.as_str(), key.store.as_str()), ("b", "s"));
        assert!(loaded.verified_portal_key(r#"bound:{"business":"other","store":"s"}"#).is_err());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_can_reopen_protected_credentials() -> Result<()> {
        let login = Login { id: "0123456789".into(), password: "FixturePass123!".into(), role: "00".into() };
        let encrypted = login.protect()?;
        assert!(!String::from_utf8_lossy(&STANDARD.decode(&encrypted)?).contains(&login.password));
        let decrypted = Login::unprotect(&encrypted)?;
        assert_eq!(login.id, decrypted.id);
        assert_eq!(login.password, decrypted.password);
        assert_eq!(login.role, decrypted.role);
        Ok(())
    }
}
