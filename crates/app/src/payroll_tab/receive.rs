use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

// 위하고 파일명은 업체명의 금지문자를 _로 바꾼다. filing::safe_name과 같은 규칙.
pub(super) fn same_name(saved: &str, seen: &str) -> bool {
    saved == seen || saved.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_") == seen
}

pub(super) fn kind_names(kinds: &[&str]) -> String {
    kinds.iter().filter_map(|key| KEYS.iter().position(|k| k == key).map(|i| TYPES[i])).collect::<Vec<_>>().join(" · ")
}

const STEP_LABELS: [&str; 6] = ["월별 급여대장", "일용직", "중도퇴사자", "사업소득", "기타소득", "퇴직소득"];

/// 도우미가 알린 상태 글자가 자료 이름인지("월별 급여대장 3월", "일용직 다시" 등). 화면에 `받는 중`을 붙일 때만 쓴다.
pub(super) fn is_step(status: &str) -> bool {
    STEP_LABELS.iter().any(|label| status.starts_with(label))
}

/// 이번 달과 그 뒤 달은 위하고에 자료가 없어도 급여가 없다는 근거가 되지 않는다.
fn unfinished(year: i32, month: u32, today: chrono::NaiveDate) -> bool {
    use chrono::Datelike;
    (year, month) >= (today.year(), today.month())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mark {
    Now,
    Got,
    Empty,
    Check,
}

impl Fetch {
    /// 도우미가 알린 진행을 표의 칸에 적는다. month 0(연간 자료)은 한 해 전체다.
    pub(super) fn mark(&mut self, kind: &str, month: u32, state: &str) {
        let Some(i) = KEYS.iter().position(|k| *k == kind).filter(|i| (*i == 0) == (month > 0)) else { return };
        let mark = match state {
            "now" => Mark::Now,
            "got" => Mark::Got,
            "none" => Mark::Empty,
            _ => Mark::Check,
        };
        if mark == Mark::Now {
            // 끝났다는 말 없이 다음으로 넘어간 자료는 받지 못한 것이다.
            for m in self.marks.values_mut().filter(|m| **m == Mark::Now) {
                *m = Mark::Check;
            }
        }
        self.marks.insert((i, month), mark);
    }

    pub(super) fn mark_at(&self, kind: usize, month: u32) -> Option<Mark> {
        self.marks.get(&(kind, if kind == 0 { month } else { 0 })).copied()
    }

    /// 요청한 급여 달과 연간 자료 가운데 끝난 몫
    pub(super) fn fraction(&self) -> f32 {
        let all = self.months.len() + self.kinds.iter().filter(|k| **k != "monthly").count();
        let done = self.marks.values().filter(|m| **m != Mark::Now).count();
        if all == 0 { 0. } else { (done as f32 / all as f32).min(1.) }
    }
}

#[derive(Default)]
pub(super) struct Queued {
    pub(super) sheets: Vec<Sheet>,
    hashes: Vec<[u8; 32]>,
}
impl Queued {
    fn check_sources(&self) -> Result<(), String> {
        for (s, expected) in self.sheets.iter().zip(&self.hashes) {
            let digest = std::fs::read(&s.path).map(|bytes| <[u8; 32]>::from(Sha256::digest(bytes)));
            if digest.as_ref().ok() != Some(expected) {
                return Err(format!(
                    "대기 중 원천 파일이 변경되었거나 읽을 수 없습니다: {}. 파일을 다시 선택하세요.",
                    s.path.display()
                ));
            }
        }
        Ok(())
    }
}
fn read(paths: &[PathBuf], expected: Option<&str>) -> Result<Queued, String> {
    let mut batch = Queued::default();
    for p in paths {
        let bytes = std::fs::read(p).map_err(|e| format!("{} 파일을 열 수 없습니다: {e}", p.display()))?;
        let hash = Sha256::digest(&bytes).into();
        let s = Sheet::from_bytes(p, bytes)?;
        if let Some(kind) = expected
            && kind != s.kind
        {
            return Err(format!("{kind} 원천 파일을 선택하세요."));
        }
        if let Some(stem) = s.path.file_stem().and_then(|p| p.to_str())
            && let Some((prefix, y)) = stem.rsplit_once('-')
            && y.len() == 4
            && y.bytes().all(|b| b.is_ascii_digit())
            && let Some((_, k)) = prefix.rsplit_once('-')
            && TYPES.contains(&k)
            && k != MONTHLY
            && k != s.kind
        {
            return Err(format!("파일명의 {k}과 머리글의 {} 유형이 다릅니다.", s.kind));
        }
        batch.sheets.push(s);
        batch.hashes.push(hash);
    }
    Ok(batch)
}

impl PayrollTab {
    pub fn import(&mut self, paths: Vec<PathBuf>, expected: Option<&str>) {
        if self.fetch.since.is_some() {
            self.error = "위하고 받기가 끝난 뒤 파일을 넣으세요.".into();
            return;
        }
        match read(&paths, expected) {
            Ok(s) if !s.sheets.is_empty() => {
                self.queued = s;
                self.error.clear();
                if self.book.is_some() {
                    let r = self.manual(true);
                    self.notify(r);
                    return;
                }
                let named = self
                    .queued
                    .sheets
                    .iter()
                    .filter(|s| s.payroll_year > 0 && !s.employer.is_empty())
                    .max_by_key(|s| s.payroll_year)
                    .map(|s| (s.employer.clone(), s.payroll_year));
                match named {
                    Some((company, year)) => {
                        let r = self.open_from_files(company, year);
                        self.notify(r);
                    }
                    None => {
                        self.status =
                            "파일에 업체명·연도가 없습니다. 업체 코드·업체명을 넣고 장부를 연 뒤 ‘이 장부에 넣기’를 누르세요."
                                .into()
                    }
                }
            }
            Ok(_) => {}
            Err(e) => self.error = e,
        }
    }

    fn next_code(&self) -> String {
        let last = self.offices.iter().filter_map(|o| o.code.trim().parse::<u64>().ok()).max().unwrap_or(0);
        (last + 1).to_string()
    }

    pub(super) fn find_office(&mut self, company: &str, year: i32) -> Result<(Office, bool), String> {
        let found: Vec<_> = self.offices.iter().filter(|o| same_name(&o.name, company)).cloned().collect();
        let office = match found.as_slice() {
            [] => Office { code: self.next_code(), name: company.to_string() },
            [one] => one.clone(),
            _ => {
                self.book = None;
                self.invalidate();
                self.company = company.to_string();
                self.year = year;
                self.code.clear();
                self.show_setup = true;
                return Err(
                    "같은 업체명이 여러 개 저장돼 있습니다. 저장한 업체에서 코드를 골라 장부를 연 뒤 다시 하세요."
                        .into(),
                );
            }
        };
        let fresh = found.is_empty() || !self.db.as_ref().ok_or("장부를 여세요.")?.registered(&office, year)?;
        Ok((office, fresh))
    }

    fn cycle_label(&self) -> &'static str {
        match (self.semiannual, self.deferred) {
            (false, _) => "월별",
            (true, false) => "반기 · 당월지급",
            (true, true) => "반기 · 익월지급",
        }
    }

    pub(super) fn pick_office(&mut self, o: Office) {
        self.code = o.code;
        self.company = o.name;
        self.years_of = None;
        self.refresh_years();
    }

    // 코드가 바뀔 때만 DB를 읽는다. 연도 칸은 그 업체에서 마지막으로 작업한 연도로 맞춘다.
    pub(super) fn refresh_years(&mut self) {
        let code = self.code.trim().to_string();
        if self.years_of.as_deref() == Some(code.as_str()) {
            return;
        }
        let Some(db) = self.db.as_ref() else { return };
        self.years = db.years(&code).unwrap_or_default();
        let recent = db.recent_year(&code).ok().flatten();
        self.years_of = Some(code);
        self.other_year = false;
        if let Some(y) = recent.filter(|y| self.years.contains(y)).or(self.years.first().copied()) {
            self.year = y;
        }
    }

    pub(super) fn open_typed(&mut self) -> Result<(), String> {
        let office = Office { code: self.code.trim().into(), name: self.company.trim().into() };
        if office.code.is_empty() || office.name.is_empty() {
            return Err("업체 코드와 업체명을 넣으세요.".into());
        }
        if self.offices.iter().any(|o| o.code == office.code && o.name != office.name) {
            return Err("다른 업체에 연결된 코드입니다. 저장한 업체에서 고르거나 다른 코드를 쓰세요.".into());
        }
        self.init_db()?;
        let year = self.year;
        if self.db.as_ref().ok_or("장부를 여세요.")?.registered(&office, year)? {
            self.open_book(office, year)?;
            self.show_setup = false;
            return Ok(());
        }
        self.create_book(office, year, "저장된 장부가 없는 연도입니다.").map(|_| ())
    }

    fn create_book(&mut self, office: Office, year: i32, detail: &str) -> Result<bool, String> {
        let text = format!(
            "[{}] {} · {}년 장부를 새로 만듭니다.\n신고 주기: {}\n\n신고 주기와 지급 방식은 나중에 바꿀 수 없습니다. 다르면 ‘아니요’를 누르고 신고 주기를 고른 뒤 다시 하세요.\n\n{detail}",
            office.code,
            office.name,
            year,
            self.cycle_label()
        );
        if !confirm("새 장부 만들기", text) {
            return Ok(false);
        }
        self.open_book(office, year)?;
        self.show_setup = false;
        Ok(true)
    }

    fn open_from_files(&mut self, company: String, year: i32) -> Result<(), String> {
        let (office, fresh) = self.find_office(&company, year)?;
        if !fresh {
            self.open_book(office, year)?;
            return self.manual(true);
        }
        let files = self.queued_names();
        if !self.create_book(office.clone(), year, &format!("넣을 파일\n{files}"))? {
            self.code = office.code;
            self.company = office.name;
            self.year = year;
            self.status =
                "장부를 만들지 않았습니다. 신고 주기를 고르고 ‘장부 열기’를 누른 뒤 ‘이 장부에 넣기’를 누르세요."
                    .into();
            return Ok(());
        }
        self.manual(false)
    }

    fn queued_names(&self) -> String {
        self.queued
            .sheets
            .iter()
            .filter_map(|s| s.path.file_name())
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn manual(&mut self, ask: bool) -> Result<(), String> {
        let b = self.selected()?;
        let mapped = self.queued.sheets.iter().any(|s| s.payroll_year == 0 || s.employer != b.office().name);
        let extra = if mapped {
            "\n업체명 표기가 다르거나 연도 표시가 없는 자료가 있습니다. 원천의 업체와 연도를 직접 확인하세요."
        } else {
            ""
        };
        let files = self.queued_names();
        if (ask || mapped)
            && !confirm(
                "원천 연결 확인",
                format!(
                    "{} · {} · {}년 {} 장부에 다음 파일을 반영할까요?{}\n{}",
                    b.office().code,
                    b.office().name,
                    b.ledger().year,
                    self.period.label(),
                    extra,
                    files
                ),
            )
        {
            return Ok(());
        }
        let files = std::mem::take(&mut self.queued);
        files.check_sources()?;
        let result =
            self.change(Change::Import(self.period, Batch { files: &files.sheets, mapped, ..Default::default() }));
        if result.is_err() {
            self.queued = files;
        }
        result
    }

    pub(super) fn start_fetch(&mut self) {
        let kinds = fetch_kinds(&self.chosen);
        if kinds.is_empty() || self.fetch.since.is_some() {
            return;
        }
        self.retry = None;
        self.begin_fetch(kinds, None);
    }

    /// 받는 중에 사용자가 멈춘다. 받은 파일은 장부에 넣지 않고 도우미가 지운다.
    pub(super) fn stop_fetch(&mut self) {
        if self.fetch.since.take().is_none() {
            return;
        }
        self.wehago().link.stop();
        self.fetch.status.clear();
        self.fetch.log.push(("받기를 멈췄습니다. 이번에 받은 파일은 장부에 넣지 않았습니다.".into(), true));
    }

    pub(super) fn retry_fetch(&mut self, r: Retry) {
        if self.fetch.since.is_some() {
            return;
        }
        self.period = r.period;
        self.begin_fetch(r.kinds, Some(r.months));
    }

    fn begin_fetch(&mut self, kinds: Vec<&'static str>, only: Option<Vec<u32>>) {
        self.fetch = Fetch { kinds, only, ..Fetch::default() };
        self.error.clear();
        match self.wehago().link.probe() {
            Ok(()) => {
                self.fetch.since = Some(Instant::now());
                self.fetch.status = "위하고의 업체·연도 확인 중".into();
            }
            Err(e) => self.fetch.log.push((e, true)),
        }
    }

    // fresh=true: 장부가 아직 없다. 만들지는 site()가 사용자 확인 후 정한다.
    pub(super) fn prepare_site(&mut self, company: String, year: i32) -> Result<(Office, bool), String> {
        if self.fetch.target.is_some() {
            return Err("위하고 연결 확인이 중복되었습니다.".into());
        }
        let previous = self
            .book
            .as_ref()
            .filter(|b| same_name(&b.office().name, &company) && b.ledger().year == year)
            .map(|b| (b.office().clone(), b.version(), self.period));
        let office = match &previous {
            Some((o, _, _)) => o.clone(),
            None => match self.find_office(&company, year)? {
                (o, true) => return Ok((o, true)),
                (o, false) => o,
            },
        };
        let alias = self.employer.clone();
        self.open_book(office.clone(), year)?;
        if let Some((_, v, p)) = previous {
            if self.selected()?.version() != v {
                return Err("다른 창에서 장부가 바뀌어 갱신했습니다. 범위를 확인한 뒤 다시 받으세요.".into());
            }
            self.period = p;
            self.employer = alias;
        } else if self.selected()?.draft().is_some() {
            return Err("이 업체는 정정 초안이 있습니다. 기간과 초안을 확인한 뒤 다시 받으세요.".into());
        }
        Ok((office, false))
    }

    fn site(&mut self, company: String, year: i32, tab_id: i64) -> Result<(), String> {
        let (office, fresh) = self.prepare_site(company.clone(), year)?;
        if fresh {
            let detail = format!("위하고에서 받을 자료\n{}", kind_names(&self.fetch.kinds));
            if !self.create_book(office.clone(), year, &detail)? {
                self.show_setup = true;
                return Err("장부를 만들지 않았습니다. 신고 주기를 고른 뒤 다시 받으세요.".into());
            }
        }
        let b = self.selected()?;
        let prior = b.ledger().deferred;
        let mut months = b.months(self.period)?;
        if let Some(only) = &self.fetch.only {
            months.retain(|m| only.contains(m));
        }
        if !self.fetch.kinds.contains(&"monthly") {
            months.clear();
        }
        let kinds: Vec<_> = self
            .fetch
            .kinds
            .iter()
            .copied()
            .filter(|key| KEYS.iter().position(|k| k == key).is_some_and(|i| b.accepts(self.period, i)))
            .filter(|key| *key != "monthly" || !months.is_empty())
            .collect();
        if kinds.is_empty() {
            return Err("선택한 자료에 반영할 수 있는 열린 기간이 없습니다.".into());
        }
        let names = kind_names(&kinds);
        let labels = if months.is_empty() {
            "급여대장 제외".into()
        } else {
            format!("급여 귀속 {}월", month_list(&months))
        };
        let version = b.version();
        if !fresh
            && !confirm(
                "위하고 업체 확인",
                format!(
                    "[{}] {} · {}년 {}{}\n{}\n{names}\n위하고에 열린 회사가 이 업체 코드와 일치합니까?",
                    office.code,
                    company,
                    year,
                    self.period.label(),
                    if b.draft().is_some() { " 정정" } else { "" },
                    labels
                ),
            )
        {
            return Err("자료를 받지 않았습니다.".into());
        }
        self.fetch.kinds = kinds.clone();
        self.fetch.months = months.clone();
        self.wehago().link.run_scoped(prior, kinds, company, year, tab_id, months)?;
        self.fetch.target = Some((version, self.period));
        self.fetch.since = Some(Instant::now());
        self.fetch.status = "위하고 응답 대기 중".into();
        Ok(())
    }

    // 받은 것은 반영하고 못 받은 것은 retry로 남긴다. 중도퇴사자·퇴직소득은 서로 연결돼 있어 함께 반영하거나 함께 미룬다.
    pub(super) fn finish(
        &mut self,
        paths: &[PathBuf],
        empty: &[u32],
        results: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let b = self.selected()?;
        if self.fetch.target != Some((b.version(), self.period)) {
            return Err("요청한 장부와 수신한 장부가 다릅니다.".into());
        }
        let requested = self.fetch.kinds.clone();
        let want = self.fetch.months.clone();
        let list = read(paths, None)?.sheets;
        let kind_of = |s: &Sheet| TYPES.iter().position(|t| *t == s.kind).map(|i| KEYS[i]);
        let mut supplied: Vec<&str> = vec![];
        for s in &list {
            let k = kind_of(s).ok_or("지원하지 않는 유형")?;
            if s.payroll_year != b.ledger().year || s.employer.is_empty() {
                return Err("다운로드 업체·연도 확인 실패".into());
            }
            supplied.push(k);
        }
        let mut types = Vec::new();
        let state = |k: &str| results.get(k).map(String::as_str);
        let filed = supplied.clone();
        for k in results.keys().filter(|k| *k != "monthly" && state(k) == Some("none")) {
            let i = KEYS.iter().position(|t| *t == k).ok_or("자료 없음 유형을 확인하세요.")?;
            types.push(i);
            supplied.push(KEYS[i]);
        }
        let mut pay: Vec<_> =
            list.iter().filter(|s| s.kind == MONTHLY).map(|s| s.month).chain(empty.iter().copied()).collect();
        pay.sort_unstable();
        if supplied.iter().any(|k| !requested.contains(k))
            || pay.iter().any(|m| !want.contains(m))
            || pay.windows(2).any(|w| w[0] == w[1])
        {
            return Err("받은 자료·월이 요청과 다릅니다. 기존 장부를 유지합니다.".into());
        }
        // 받음이면 파일이 있고 자료 없음이면 파일이 없어야 한다. 그 밖의 상태나 모르는 값은 받지 못한 것으로 본다.
        let settled = |k: &str| match state(k) {
            Some("got") => filed.contains(&k),
            Some("none") => !filed.contains(&k),
            _ => false,
        };
        let mut failed: Vec<&'static str> =
            requested.iter().copied().filter(|k| *k != "monthly" && !settled(k)).collect();
        if failed.iter().any(|k| matches!(*k, "exits" | "retirement")) {
            for k in ["exits", "retirement"] {
                if requested.contains(&k) && !failed.contains(&k) {
                    failed.push(k);
                }
            }
        }
        // 급여대장은 달마다 파일과 빈 달로 따로 확인하므로 check·failed여도 받은 달은 쓴다. 모르는 값이면 한 달도 쓰지 않는다.
        let pay_known = matches!(state("monthly"), None | Some("got" | "none" | "check" | "failed"));
        let missing: Vec<u32> = want.iter().copied().filter(|m| !pay_known || !pay.contains(m)).collect();
        let (year, now) = (b.ledger().year, today());
        let (waiting, empty): (Vec<u32>, Vec<u32>) =
            empty.iter().filter(|_| pay_known).partition(|m| unfinished(year, **m, now));
        let keep = |k: &str| if k == "monthly" { pay_known } else { !failed.contains(&k) };
        let files: Vec<Sheet> = list.into_iter().filter(|s| kind_of(s).is_some_and(keep)).collect();
        types.retain(|i| keep(KEYS[*i]));
        let retry = (!failed.is_empty() || !missing.is_empty()).then(|| Retry {
            code: b.office().code.clone(),
            year: b.ledger().year,
            period: self.period,
            kinds: KEYS
                .iter()
                .copied()
                .filter(|k| failed.contains(k) || (*k == "monthly" && !missing.is_empty()))
                .collect(),
            months: missing,
        });
        if !waiting.is_empty() {
            self.fetch.log.push((
                format!(
                    "{}월은 아직 끝나지 않았고 급여대장이 없어 반영하지 않았습니다. 이미 넣은 값은 그대로 두고 빈 달은 미입력으로 남깁니다. 급여가 없는 달이면 ‘빠진 달은 급여 없음으로 확인’을 누르세요.",
                    month_list(&waiting)
                ),
                false,
            ));
        }
        if files.is_empty() && empty.is_empty() && types.is_empty() {
            self.retry = retry;
            if self.retry.is_none() && !waiting.is_empty() {
                return Ok(());
            }
            return Err(match &self.retry {
                Some(r) => format!("받은 자료가 없습니다: {}. ‘다시 받기’를 누르세요.", r.describe()),
                None => "반영할 자료가 없습니다.".into(),
            });
        }
        self.change(Change::Import(
            self.period,
            Batch { files: &files, empty_pay: &empty, empty_types: &types, mapped: true },
        ))?;
        self.fetch.log.push((format!("원천 {}개와 확인된 자료 없음을 반영했습니다.", files.len()), false));
        if let Some(r) = &retry {
            self.error = format!(
                "일부를 받지 못했습니다: {}. 받은 자료는 반영했습니다. ‘다시 받기’를 누르면 이것만 다시 받습니다.",
                r.describe()
            );
        }
        self.retry = retry;
        if self.retry.is_none() {
            let b = self.selected()?;
            let missing = b.missing(self.period).unwrap_or_default();
            let tail = if missing.is_empty() {
                "빠진 달 없음".into()
            } else {
                format!("급여대장이 아직 없는 달 {}월", month_list(&missing))
            };
            let version = b.version();
            self.received =
                Some((version, format!("✓ {}가지를 모두 받아 장부에 넣었습니다.  {tail}", requested.len())));
        }
        Ok(())
    }

    pub(super) fn poll_fetch(&mut self) {
        // 받기를 시키지 않았으면 소식을 꺼내지 않는다. 부가세 화면이 같은 연결로 받는 중일 수 있다.
        let Some(w) = self.wehago.as_ref().filter(|_| self.fetch.since.is_some()) else {
            return;
        };
        for e in w.link.take_events() {
            if self.fetch.since.is_none() {
                break;
            }
            let r = match e {
                Event::Site { company, year, tab_id } => self.site(company, year, tab_id),
                Event::LedgerAccounts(_) => continue,
                Event::Started => {
                    self.fetch.started = true;
                    self.fetch.status = "받는 중".into();
                    Ok(())
                }
                Event::Refused(e) | Event::Failed(e) => Err(e),
                Event::Status(t) => {
                    self.fetch.status = t;
                    Ok(())
                }
                Event::Progress { kind, month, state } => {
                    self.fetch.mark(&kind, month, &state);
                    Ok(())
                }
                Event::Log { text, bad } => {
                    self.fetch.log.push((text, bad));
                    Ok(())
                }
                Event::Done { files, empty, results, .. } => {
                    self.fetch.since = None;
                    self.finish(&files, &empty, &results)
                }
            };
            if let Err(e) = r {
                self.fetch.since = None;
                self.error = e.clone();
                self.fetch.log.push((e, true));
            }
        }
        if let Some(at) = self.fetch.since
            && !self.fetch.started
            && at.elapsed() > Duration::from_secs(30)
        {
            self.wehago().link.cancel();
            self.fetch.since = None;
            self.fetch.log.push(("위하고 탭이 답하지 않습니다. 탭을 새로 고친 뒤 다시 눌러 주세요.".into(), true));
        }
    }
}
