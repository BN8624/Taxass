use super::ask::Basis;
use super::*;
use payroll::filing::Saved;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

// 위하고 파일명은 업체명의 금지문자를 _로 바꾼다. filing::safe_name과 같은 규칙.
pub(super) fn same_name(saved: &str, seen: &str) -> bool {
    saved == seen || saved.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_") == seen
}

/// 장부와 위하고에 열린 업체의 관계 [PAY-D33]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Tie {
    Same,
    /// 이름은 같지만 아직 연결하지 않아 사용자에게 물어야 함
    Unasked,
    Different,
}

pub(super) fn tie(links: &BTreeMap<String, String>, office: &str, company_code: &str, named: bool) -> Tie {
    match links.get(office) {
        Some(c) if c == company_code => Tie::Same,
        None if named && !company_code.is_empty() && !links.values().any(|c| c == company_code) => Tie::Unasked,
        _ => Tie::Different,
    }
}

/// 업체가 다르다는 안내 뒤에 붙인다. 이름이 같으면 왜 다른지 알 수 없기 때문이다.
pub(super) fn other_code(named: bool) -> &'static str {
    if named { " 이름은 같지만 위하고 업체코드가 다릅니다." } else { "" }
}

enum Match {
    Known(Office),
    /// 새 장부. true면 이름이 같은 장부가 모두 다른 위하고 업체의 것
    New(Office, bool),
    Choose(Vec<(Office, Option<String>)>),
}

pub(super) fn kind_names(kinds: &[&str]) -> String {
    kinds.iter().filter_map(|key| KEYS.iter().position(|k| k == key).map(|i| TYPES[i])).collect::<Vec<_>>().join(" · ")
}

const STEP_LABELS: [&str; 7] =
    ["월별 급여대장", "일용직", "중도퇴사자", "사업소득", "기타소득", "퇴직소득", "이자배당소득"];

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
        let Some(i) = KEYS
            .iter()
            .position(|k| *k == kind)
            .filter(|i| if *i == 0 { self.months.contains(&month) } else { month == 0 })
        else {
            return;
        };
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
        if self.is_busy() {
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
        self.basis().label()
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
            if let Some(saved) = self.other_basis(&office, year)? {
                self.ask = Some(ask::Ask::open(office, year, saved, self.basis()));
                return Ok(());
            }
            self.open_book(office, year)?;
            self.show_setup = false;
            return Ok(());
        }
        self.create_book(office, year, "저장된 장부가 없는 연도입니다.").map(|_| ())
    }

    fn create_book(&mut self, office: Office, year: i32, detail: &str) -> Result<bool, String> {
        let text = format!(
            "[{}] {} · {}년 장부를 새로 만듭니다.\n신고 주기: {}\n\n신고 주기와 지급 방식을 나중에 바꾸려면 자료를 모두 새로 받아야 합니다. 다르면 ‘아니요’를 누르고 신고 주기를 고른 뒤 다시 하세요.\n\n{detail}",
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
        let mut sheets = self.queued.sheets.clone();
        let sorted = b.sort_settlement(&mut sheets)?;
        let extra = if sorted {
            format!("{extra}\n급여대장과 비교해 전년도 연말정산현황으로 보았습니다.")
        } else {
            extra.to_string()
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
        let year = self.selected()?.ledger().year;
        let zero = files.sheets.iter().filter(|s| s.zero_pay());
        let zero = zero.map(|s| if s.payroll_year < year { 0 } else { s.month }).collect();
        let result = self.change(Change::Import(self.period, Batch { files: &sheets, mapped, ..Default::default() }));
        if result.is_err() {
            self.queued = files;
        } else {
            self.tell_zero_pay(zero);
        }
        result
    }

    pub(super) fn start_fetch(&mut self) {
        let kinds = fetch_kinds(&self.chosen);
        if self.fetch.wait.is_some() {
            return;
        }
        if kinds.is_empty() {
            if self.tax_on && self.book.is_some() {
                self.fetch = Fetch::default();
                self.error.clear();
                self.begin_tax();
            }
            return;
        }
        self.retry = None;
        self.begin_fetch(kinds, None);
        self.fetch.tax.wanted = self.tax_on;
    }

    /// 받는 중에 사용자가 멈춘다. 받은 파일은 장부에 넣지 않고 도우미가 지운다.
    pub(super) fn stop_fetch(&mut self) {
        if self.fetch.wait.take().is_none() {
            return;
        }
        self.wehago().link.stop();
        self.fetch.status.clear();
        let replaced = self.drop_replacement();
        let text = if replaced {
            "받기를 멈췄습니다. 저장된 장부는 그대로입니다."
        } else if std::mem::take(&mut self.fetch.tax.running) {
            "원장 받기를 멈췄습니다. 급여 장부는 그대로입니다."
        } else {
            "받기를 멈췄습니다. 이번에 받은 파일은 장부에 넣지 않았습니다."
        };
        self.fetch.log.push((text.into(), true));
    }

    pub(super) fn retry_fetch(&mut self, r: Retry) {
        if self.fetch.wait.is_some() {
            return;
        }
        self.period = r.period;
        self.begin_fetch(r.kinds, Some(r.months));
    }

    /// 단추에 보이는 받을 연도. 장부가 열려 있으면 그 연도, 아니면 고른 연도이고 고르지 않았으면 위하고에 열린 연도다.
    /// 위하고 화면을 아직 모르면 None이고, 그때는 확인한 화면의 연도를 쓴다. [PAY-D31]
    pub(super) fn receive_year(&self) -> Option<i32> {
        match &self.book {
            Some(b) => Some(b.ledger().year),
            None => self.pick_year.or(self.open_site.as_ref().map(|(_, year)| *year)),
        }
    }

    fn begin_fetch(&mut self, kinds: Vec<&'static str>, only: Option<Vec<u32>>) {
        self.fetch = Fetch { kinds, only, year: self.receive_year(), ..Fetch::default() };
        self.error.clear();
        match self.wehago().link.probe() {
            Ok(()) => {
                self.fetch.wait = Some(Wait::page());
                self.fetch.status = "위하고의 업체 확인 중".into();
            }
            Err(e) => self.fail(e),
        }
    }

    /// 덮어쓰기를 그만둔다. 저장하지 않은 새 장부를 닫고 고른 신고 방식은 남긴다. [PAY-D24]
    fn drop_replacement(&mut self) -> bool {
        if self.fetch.replace.take().is_none() {
            return false;
        }
        self.book = None;
        self.retry = None;
        self.invalidate();
        self.show_setup = true;
        true
    }

    pub(super) fn fail(&mut self, mut text: String) {
        self.fetch.wait = None;
        if self.drop_replacement() {
            text.push_str(" 저장된 장부는 그대로입니다.");
        }
        self.fetch.log.push((text.clone(), true));
        self.error = text;
    }

    /// 위하고 업체코드로 장부를 찾는다. 연결하지 않은 장부는 이름이 같아도 저절로 잇지 않는다. [PAY-D33]
    fn match_site(&self, site: &ask::Site) -> Result<Match, String> {
        let links = self.db.as_ref().ok_or("장부를 여세요.")?.linked()?;
        if let Some((code, _)) = links.iter().find(|(_, c)| **c == site.company_code) {
            let office = self.offices.iter().find(|o| o.code == *code).cloned();
            return office
                .map(Match::Known)
                .ok_or_else(|| "연결된 장부를 찾지 못했습니다. Taxass를 다시 켜세요.".into());
        }
        let fresh = Office { code: self.next_code(), name: site.company.clone() };
        let same: Vec<_> = self
            .offices
            .iter()
            .filter(|o| same_name(&o.name, &site.company))
            .map(|o| (o.clone(), links.get(&o.code).cloned()))
            .collect();
        if site.separate || same.iter().all(|(_, linked)| linked.is_some()) {
            return Ok(Match::New(fresh, !site.separate && !same.is_empty()));
        }
        Ok(Match::Choose(same))
    }

    // fresh=true: 장부가 아직 없다. 만들지는 site()가 사용자 확인 후 정한다.
    pub(super) fn prepare_site(&mut self, office: Office, year: i32) -> Result<(Office, bool), String> {
        if self.fetch.target.is_some() {
            return Err("위하고 연결 확인이 중복되었습니다.".into());
        }
        let previous = self
            .book
            .as_ref()
            .filter(|b| b.office().code == office.code && b.ledger().year == year)
            .map(|b| (b.version(), self.period));
        if previous.is_none() && !self.db.as_ref().ok_or("장부를 여세요.")?.registered(&office, year)? {
            return Ok((office, true));
        }
        let alias = self.employer.clone();
        self.open_book(office.clone(), year)?;
        if let Some((v, p)) = previous {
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

    pub(super) fn basis(&self) -> Basis {
        Basis { semiannual: self.semiannual, deferred: self.deferred }
    }

    /// 열린 장부가 없을 때만 고른 신고 방식이 화면에 보인다. 그때 저장된 방식이 다르면 돌려준다. [PAY-D24]
    fn other_basis(&self, office: &Office, year: i32) -> Result<Option<Saved>, String> {
        if self.book.is_some() {
            return Ok(None);
        }
        let saved = self.db.as_ref().ok_or("장부를 여세요.")?.saved(&office.code, year)?;
        Ok(saved.filter(|s| Basis::from(s) != self.basis()))
    }

    /// linked: 방금 `연결하고 받기`를 눌러 받을지 다시 묻지 않는다.
    pub(super) fn site(&mut self, site: ask::Site, linked: bool) -> Result<(), String> {
        if site.company_code.is_empty() || !site.company_code.bytes().all(|b| b.is_ascii_digit()) {
            return Err("위하고 업체코드를 읽지 못했습니다. 위하고에서 업체를 다시 연 뒤 받으세요.".into());
        }
        let office = match self.match_site(&site)? {
            Match::Known(office) | Match::New(office, _) => office,
            Match::Choose(same) => {
                self.fetch.wait = None;
                let db = self.db.as_ref().ok_or("장부를 여세요.")?;
                let mut list = vec![];
                for (office, other) in same {
                    list.push((db.years(&office.code)?, office, other));
                }
                self.ask = Some(ask::Ask::link(list, site));
                return Ok(());
            }
        };
        if self.fetch.target.is_none()
            && let Some(saved) = self.other_basis(&office, site.year)?
        {
            self.fetch.wait = None;
            self.ask = Some(ask::Ask::differs(office, site, saved, self.basis()));
            return Ok(());
        }
        self.site_opened(site, linked)
    }

    pub(super) fn link_site(&mut self, office: &Office, site: ask::Site) -> Result<(), String> {
        self.link(office, &site.company_code)?;
        self.site(site, true)
    }

    pub(super) fn link(&mut self, office: &Office, company_code: &str) -> Result<(), String> {
        self.db.as_mut().ok_or("장부를 여세요.")?.link(&office.code, company_code)
    }

    /// 저장된 장부는 다 받은 뒤 `finish`에서 바꾼다. 그 전에는 `book`에만 새 장부를 둔다.
    pub(super) fn site_over(&mut self, office: Office, site: ask::Site) -> Result<(), String> {
        let basis = self.basis();
        let db = self.db.as_mut().ok_or("장부를 여세요.")?;
        let (b, old) = db.blank_over(&office.code, site.year, basis.semiannual, basis.deferred)?;
        self.code = office.code;
        self.company = office.name;
        self.year = site.year;
        self.employer = self.employers.get(&self.company);
        self.period = Period::All;
        self.book = Some(b);
        self.fetch.replace = Some(old);
        self.load_tax();
        self.years_of = None;
        self.view = View::Sources;
        self.show_setup = false;
        self.invalidate();
        self.fetch.kinds = fetch_kinds(&[true; 6]);
        self.fetch.only = None;
        let plan = self.plan(site)?;
        self.run_plan(plan)
    }

    pub(super) fn site_opened(&mut self, site: ask::Site, sure: bool) -> Result<(), String> {
        let (office, taken) = match self.match_site(&site)? {
            Match::Known(office) => (office, false),
            Match::New(office, taken) => (office, taken),
            Match::Choose(_) => return Err("위하고 업체와 연결할 장부를 다시 고르세요.".into()),
        };
        let (office, fresh) = self.prepare_site(office, site.year)?;
        if fresh {
            self.fetch.wait = None;
            let mut ask = ask::Ask::create(office, site, self.basis(), &self.fetch.kinds);
            if taken {
                ask.lead = "이름이 같은 저장된 장부는 다른 위하고 업체와 연결돼 있습니다.".into();
            }
            self.ask = Some(ask);
            return Ok(());
        }
        let plan = self.plan(site)?;
        if sure {
            return self.run_plan(plan);
        }
        self.fetch.wait = None;
        self.ask = Some(ask::Ask::receive(self.selected()?, self.period, plan));
        Ok(())
    }

    pub(super) fn site_new(&mut self, office: Office, site: ask::Site) -> Result<(), String> {
        self.open_book(office.clone(), site.year)?;
        self.link(&office, &site.company_code)?;
        self.show_setup = false;
        let plan = self.plan(site)?;
        self.run_plan(plan)
    }

    fn plan(&self, site: ask::Site) -> Result<ask::Plan, String> {
        let b = self.selected()?;
        let mut prior = crate::payroll_link::Prior {
            pay: b.ledger().deferred,
            next_month: b.ledger().monthly_deferred,
            ..Default::default()
        };
        let mut months = b.fetch_months(self.period)?;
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
        prior.daily = kinds.contains(&"daily") && b.fetch_prior_daily(self.period);
        prior.settlement = kinds.contains(&"exits") && b.fetch_settlement(self.period);
        Ok(ask::Plan { site, version: b.version(), kinds, months, prior })
    }

    pub(super) fn run_plan(&mut self, plan: ask::Plan) -> Result<(), String> {
        let ask::Plan { site, version, kinds, months, prior } = plan;
        self.fetch.company = site.company.clone();
        self.fetch.kinds = kinds.clone();
        self.fetch.months = months.clone();
        self.fetch.prior_daily = prior.daily;
        self.fetch.settlement = prior.settlement;
        self.wehago().link.run_scoped(prior, kinds, site.company, site.shown, site.year, site.tab_id, months)?;
        self.fetch.target = Some((version, self.period));
        self.fetch.wait = Some(Wait::page());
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
        let mut list = read(paths, None)?.sheets;
        // 업체코드로 확인하고 받았으므로 위하고에서 상호가 바뀌었어도 장부의 이름으로 넣는다. [PAY-D33]
        for s in list.iter_mut().filter(|s| !s.employer.is_empty() && same_name(&self.fetch.company, &s.employer)) {
            s.employer = b.office().name.clone();
        }
        // 전년도 12월 일용직은 올해 일용직과 따로 판단한다. 한쪽을 못 받아도 다른 쪽은 반영한다. [PAY-D19]
        let want_daily = self.fetch.prior_daily;
        let mut prior_daily: Vec<Sheet> = list
            .extract_if(.., |s| want_daily && s.kind == TYPES[1] && s.payroll_year == b.ledger().year - 1)
            .collect();
        if prior_daily.iter().any(|s| s.employer.is_empty()) || prior_daily.len() > 1 {
            return Err("다운로드 업체·연도 확인 실패".into());
        }
        let daily_state = results.get("dailyPrior").map(String::as_str);
        if daily_state != Some("got") {
            prior_daily.clear();
        }
        let daily_none = want_daily && daily_state == Some("none");
        // 도우미는 전년도·열린 연도·과거데이터로 모두 물어 비었을 때만 none이라 답한다. 사람이 넣어 둔 자료는 지우지 않는다.
        let empty_prior_daily = daily_none && b.prior_daily_missing(self.period);
        let daily_failed = want_daily && !daily_none && prior_daily.is_empty();
        // 옛 도우미는 답하지 않는다. 못 받아도 나머지는 그대로 반영하고 알리기만 한다. [PAY-D21]
        let want_settlement = self.fetch.settlement;
        let mut settlement: Vec<Sheet> = list
            .extract_if(.., |s| want_settlement && s.kind == SETTLEMENT && s.payroll_year == b.ledger().year - 1)
            .collect();
        let settlement_state = results.get("settlement").map(String::as_str);
        if settlement_state != Some("got") {
            settlement.clear();
        }
        let settlement_failed = want_settlement && settlement_state != Some("none") && settlement.is_empty();
        // 0원 대장은 빈 달과 같게 다루고 화면에 알린다. 끝나지 않은 달과 전년도 12월은 아래에서 미입력으로 남는다. [EXT-D03]
        let year = b.ledger().year;
        let zero: Vec<u32> = list
            .extract_if(.., |s| {
                same_name(&b.office().name, &s.employer)
                    && s.zero_pay()
                    && (s.payroll_year == year || (want.contains(&0) && s.month == 12 && s.payroll_year == year - 1))
            })
            .map(|s| if s.payroll_year == year { s.month } else { 0 })
            .collect();
        let empty = [empty, &zero].concat();
        let kind_of = |s: &Sheet| TYPES.iter().position(|t| *t == s.kind).map(|i| KEYS[i]);
        let mut supplied: Vec<&str> = vec![];
        for s in &list {
            let k = kind_of(s).ok_or("지원하지 않는 유형")?;
            let prior =
                s.kind == MONTHLY && want.contains(&0) && s.month == 12 && s.payroll_year == b.ledger().year - 1;
            if (s.payroll_year != b.ledger().year && !prior) || s.employer.is_empty() {
                return Err("다운로드 업체·연도 확인 실패".into());
            }
            supplied.push(k);
        }
        let mut types = Vec::new();
        let state = |k: &str| results.get(k).map(String::as_str);
        let filed = supplied.clone();
        for k in results
            .keys()
            .filter(|k| !matches!(k.as_str(), "monthly" | "dailyPrior" | "settlement") && state(k) == Some("none"))
        {
            let i = KEYS.iter().position(|t| *t == k).ok_or("자료 없음 유형을 확인하세요.")?;
            types.push(i);
            supplied.push(KEYS[i]);
        }
        let attributed = |s: &Sheet| if s.payroll_year == year { s.month } else { 0 };
        let mut pay: Vec<_> =
            list.iter().filter(|s| s.kind == MONTHLY).map(attributed).chain(empty.iter().copied()).collect();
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
        let now = today();
        // 전년도 12월이 비었다는 답은 0으로 넣지 않고 사람이 확인하게 둔다. 결과 4행이 조용히 빠지는 것을 막는다. [EXT-D03]
        let (waiting, empty): (Vec<u32>, Vec<u32>) =
            empty.iter().filter(|_| pay_known).partition(|m| **m == 0 || unfinished(year, **m, now));
        let (prior_empty, later): (Vec<u32>, Vec<u32>) = waiting.iter().partition(|m| **m == 0);
        let keep = |k: &str| if k == "monthly" { pay_known } else { !failed.contains(&k) };
        let mut files: Vec<Sheet> = list.into_iter().filter(|s| kind_of(s).is_some_and(keep)).collect();
        files.append(&mut prior_daily);
        files.append(&mut settlement);
        types.retain(|i| keep(KEYS[*i]));
        let retry = (!failed.is_empty() || !missing.is_empty() || daily_failed).then(|| Retry {
            code: b.office().code.clone(),
            year: b.ledger().year,
            period: self.period,
            kinds: KEYS
                .iter()
                .copied()
                .filter(|k| {
                    failed.contains(k) || (*k == "monthly" && !missing.is_empty()) || (*k == "daily" && daily_failed)
                })
                .collect(),
            months: missing,
        });
        // 저장된 장부를 덮어쓸 때는 하나라도 못 받으면 바꾸지 않는다. [PAY-D24]
        if self.fetch.replace.is_some() {
            let mut lost: Vec<String> = retry.iter().map(Retry::describe).collect();
            if settlement_failed {
                lost.push("전년도 연말정산현황".into());
            }
            if !lost.is_empty() {
                return Err(format!("받지 못한 자료가 있어 덮어쓰지 않았습니다: {}.", lost.join(" · ")));
            }
            if files.is_empty() && empty.is_empty() && types.is_empty() {
                return Err("받은 자료가 없어 덮어쓰지 않았습니다.".into());
            }
        }
        if !prior_empty.is_empty() {
            self.fetch.log.push((
                "위하고에 전년도 12월 급여대장이 없거나 금액이 모두 0입니다. 위하고를 전년도로 바꿔 확인하세요. 실제로 급여가 없었으면 ‘빠진 달은 급여 없음으로 확인’을 누르세요.".into(),
                true,
            ));
        }
        if daily_none {
            self.fetch.log.push((
                if empty_prior_daily {
                    "위하고에 전년도 12월 일용직이 없거나 금액이 모두 0이라 없음으로 넣었습니다."
                } else {
                    "위하고에 전년도 12월 일용직이 없거나 금액이 모두 0이지만, 장부에 있던 전년도 12월 일용직은 그대로 두었습니다."
                }
                .into(),
                false,
            ));
        }
        if !later.is_empty() {
            self.fetch.log.push((
                format!(
                    "{}월은 아직 끝나지 않았고 급여대장이 없어 반영하지 않았습니다. 이미 넣은 값은 그대로 두고 빈 달은 미입력으로 남깁니다. 급여가 없는 달이면 ‘빠진 달은 급여 없음으로 확인’을 누르세요.",
                    month_list(&later)
                ),
                false,
            ));
        }
        if files.is_empty() && empty.is_empty() && types.is_empty() && !empty_prior_daily {
            self.retry = retry;
            self.tell_zero_pay(zero);
            if self.retry.is_none() && (!waiting.is_empty() || daily_none) {
                return Ok(());
            }
            return Err(match &self.retry {
                Some(r) => format!("받은 자료가 없습니다: {}. ‘다시 받기’를 누르세요.", r.describe()),
                None => "반영할 자료가 없습니다.".into(),
            });
        }
        self.change(Change::Import(
            self.period,
            Batch {
                files: &files,
                empty_pay: &empty,
                empty_types: &types,
                empty_prior_daily,
                mapped: true,
                both_residences: true,
            },
        ))?;
        self.tell_zero_pay(zero);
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
            let (later, past): (Vec<u32>, Vec<u32>) =
                missing.into_iter().partition(|m| *m != 0 && unfinished(year, *m, now));
            let mut unmet = vec![];
            if !past.is_empty() {
                let asked = requested.contains(&"monthly");
                unmet.push((asked, format!("급여대장이 아직 없는 달이 있습니다: {}월", month_list(&past))));
            }
            if b.prior_daily_missing(self.period) {
                unmet.push((true, "전년도 12월 일용직을 확인하세요.".into()));
            }
            if settlement_failed {
                unmet.push((
                    true,
                    format!(
                        "전년도 연말정산현황을 받지 못했습니다. 위하고 연말정산현황(계속근무자) 엑셀의 이름을 ‘{}-연말정산-{}.xlsx’로 바꿔 이 화면에 넣으세요.",
                        b.ledger().employer,
                        year - 1
                    ),
                ));
            }
            if !later.is_empty() {
                let months = month_list(&later);
                unmet.push((false, format!("{months}월은 아직 끝나지 않아 급여대장을 미입력으로 두었습니다.")));
            }
            let tail = if unmet.is_empty() { "  빠진 달 없음" } else { "" };
            let version = b.version();
            self.received = Some((version, format!("✓ {}가지를 모두 받아 장부에 넣었습니다.{tail}", requested.len())));
            self.unmet = unmet;
        }
        Ok(())
    }

    pub(super) fn poll_fetch(&mut self) {
        // 받기를 시키지 않았으면 소식을 꺼내지 않는다. 부가세 화면이 같은 연결로 받는 중일 수 있다.
        let Some((w, wait)) = self.wehago.as_ref().zip(self.fetch.wait.as_mut()) else {
            return;
        };
        for e in wait.poll(&w.link, &mut self.fetch.status, &mut self.fetch.log) {
            if self.fetch.wait.is_none() {
                break;
            }
            if self.fetch.tax.running {
                if let Err(e) = self.tax_event(e) {
                    self.tax_failed(e);
                }
                continue;
            }
            let r = match e {
                Event::Site { company, company_code, year: shown, tab_id } => {
                    let year = self.fetch.year.unwrap_or(shown);
                    self.site(ask::Site { company, company_code, year, shown, tab_id, separate: false }, false)
                }
                Event::Failed(e) => Err(e),
                Event::Progress { kind, month, state } => {
                    self.fetch.mark(&kind, month, &state);
                    Ok(())
                }
                Event::Done { files, empty, results, .. } => {
                    self.fetch.wait = None;
                    let done = self.finish(&files, &empty, &results);
                    if done.is_ok() && self.fetch.tax.wanted {
                        self.begin_tax();
                    }
                    done
                }
                _ => continue,
            };
            if let Err(e) = r {
                self.fail(e);
            }
        }
    }
}
