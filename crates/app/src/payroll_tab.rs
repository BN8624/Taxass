//! 급여·소득 집계 화면. 원천 파일 선택, 급여 미리보기와 실물 대조 안내, 저장.
//!
//! 신고서·연말 조정 칸(D1, H23~H25, I23·J23)은 결과 엑셀에서 사람이 채우므로 앱에서 받지 않는다.

// 월 번호(1~12)를 원본과 같은 첨자로 쓴다.
#![allow(clippy::needless_range_loop)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};
use payroll::{LABELS, Ledger, Sheet, num_opt};

use crate::employer_names::EmployerNames;
use crate::payroll_link::{self, Event, Link};
use crate::{paths, style};

/// 결과 엑셀 작성 안내의 (구분, 내용) 줄
type GuideLines = Vec<(String, String)>;

/// 월별 신고에서 급여 지급 시기 안내(익월지급은 반기 신고에서만 고른다)
const MONTHLY_PAY_HINT: &str = "월별 신고는 지급 시기와 상관없이 급여대장의 귀속월로 집계합니다.";
/// 상태 줄 끝의 저장 가능 안내(익월지급에 전년도 12월이 없으면 화면에서 바꿔 보인다)
const READY: &str = "   |   결과 엑셀을 저장할 수 있습니다.";
/// 미리보기에 보이는 급여 열(결과 양식의 열 번호). 사람이 판단할 부분은 급여뿐이고,
/// 일용직·사업소득·기타소득은 결과 엑셀에만 넣고 화면에 표로 띄우지 않는다.
const PREVIEW_COLS: [usize; 10] = [2, 3, 5, 6, 7, 8, 9, 10, 11, 12];
/// 위하고에서 받을 수 있는 자료: (확장 프로그램의 키, 화면 이름). 업체마다 있는 자료가 달라 고르게 한다.
/// 중도퇴사자는 급여가 있을 때만 필요하므로 급여대장을 고르면 함께 받는다(`fetch_kinds`).
const FETCH_KINDS: [(&str, &str); 5] = [
    ("monthly", "급여대장(중도퇴사자 포함)"),
    ("daily", "일용직"),
    ("business", "사업소득"),
    ("other", "기타소득"),
    ("retirement", "퇴직소득"),
];

/// 고른 자료를 확장 프로그램에 보낼 키로 바꾼다.
fn fetch_kinds(chosen: &[bool; 5]) -> Vec<&'static str> {
    let mut kinds = Vec::new();
    for (on, (key, _)) in chosen.iter().zip(FETCH_KINDS) {
        if *on {
            kinds.push(key);
            if key == "monthly" {
                kinds.push("exits");
            }
        }
    }
    kinds
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Sources,
    Summary,
}

pub struct PayrollTab {
    files: BTreeMap<String, Sheet>,
    ledger: Option<Ledger>,
    view: View,
    status: String,
    /// 신고 주기: 반기면 true(반기별 집계), 월별이면 false(월별 집계)
    semiannual: bool,
    /// 반기 신고의 급여 지급 시기: 익월지급(귀속월 다음 달 지급)이면 true. 월별 신고에서는 쓰지 않고
    /// (`Self::deferred_pay`), 반기로 돌아오면 고른 값 그대로다.
    deferred: bool,
    /// 결과 엑셀 A1과 파일 이름에 쓸 업체명. 처음엔 기억한 이름 또는 파일명의 사업장명.
    employer: String,
    /// 업체명을 채운 급여대장 파일명의 사업장명(다른 업체 자료가 들어오면 다시 채운다)
    employer_source: Option<String>,
    employers: EmployerNames,
    /// 요약 화면에 보일 결과 엑셀 작성 안내의 줄(확인 사항·확인할 사원). 신고 주기·지급 시기를 바꾸면 다시 만든다.
    guide: Option<((bool, bool), GuideLines)>,
    /// 위하고에서 받는 확장 프로그램 설치 안내를 펼쳤는지
    show_extension: bool,
    /// 위하고 연결: 화면을 처음 그릴 때 연결 도우미를 등록하고 확장 프로그램 파일을 풀고 파이프를 연다.
    wehago: Option<Wehago>,
    /// 위하고에서 받기 진행
    fetch: Fetch,
    /// 이번에 받은 묶음에서 직접 확인해야 하는 자료
    todo: Vec<String>,
    /// 위하고에서 받을 자료(`FETCH_KINDS` 순서). 처음엔 아무것도 고르지 않는다.
    chosen: [bool; 5],
    /// 위하고에서 급여가 없다고 확인한 달(급여대장을 고르지 않고 받았으면 1~12월 전부)
    fetched_empty: Vec<u32>,
    /// 손으로 넣을 때: 급여대장이 빠진 달을 급여 없는 달로 보고 집계할지(사람이 직접 체크한다)
    missing_is_empty: bool,
}

/// 크롬 확장 프로그램과의 연결 준비 결과
struct Wehago {
    link: Arc<Link>,
    /// 확장 프로그램을 풀어 둔 폴더
    extension: Result<PathBuf, String>,
    /// 연결 도우미 등록 실패 이유
    register_error: Option<String>,
}

/// 위하고에서 받기 진행 상태와 기록
#[derive(Default)]
struct Fetch {
    /// 받기를 시켰거나 받는 중이면 시작 시각
    since: Option<Instant>,
    /// 위하고 탭이 받기를 시작했다고 답했는지
    started: bool,
    status: String,
    /// (줄, 손으로 확인할 줄인지)
    log: Vec<(String, bool)>,
    /// 이번에 받게 한 자료의 키(`fetch_kinds`)
    kinds: Vec<&'static str>,
}

impl Default for PayrollTab {
    fn default() -> Self {
        Self {
            files: BTreeMap::new(),
            ledger: None,
            view: View::Sources,
            status: "같은 사업장·연도의 월별 급여대장 12개를 선택하세요. 일용직·사업소득·기타소득·중도퇴사자·퇴직소득은 자료가 있는 것만 추가합니다."
                .into(),
            semiannual: true,
            deferred: false,
            employer: String::new(),
            employer_source: None,
            employers: EmployerNames::new(paths::payroll_employers_file()),
            guide: None,
            show_extension: false,
            wehago: None,
            fetch: Fetch::default(),
            todo: Vec::new(),
            chosen: [false; 5],
            fetched_empty: Vec::new(),
            missing_is_empty: false,
        }
    }
}

fn alert(text: &str) {
    rfd::MessageDialog::new().set_title("파일 확인").set_description(text).set_level(rfd::MessageLevel::Warning).show();
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn records(has: bool, n: i64) -> String {
    if has { format!("{n}건") } else { "미입력".into() }
}

impl PayrollTab {
    /// 전년도 12월(익월지급용)을 뺀 월별 급여대장 수
    fn monthly_count(files: &BTreeMap<String, Sheet>) -> usize {
        Self::current_months(files.values()).len()
    }

    /// 가장 최근 연도의 바로 앞 연도 12월 급여대장이면 익월지급용 전년도 12월로 본다.
    fn is_prior_december<'a>(all: impl Iterator<Item = &'a Sheet> + Clone, s: &Sheet) -> bool {
        let year = all.filter(|x| x.kind == payroll::MONTHLY).map(|x| x.payroll_year).max().unwrap_or(0);
        s.kind == payroll::MONTHLY && s.payroll_year == year - 1 && s.month == 12
    }

    fn current_months<'a>(all: impl Iterator<Item = &'a Sheet> + Clone) -> Vec<&'a Sheet> {
        all.clone().filter(|s| s.kind == payroll::MONTHLY && !Self::is_prior_december(all.clone(), s)).collect()
    }

    fn has_prior_december(files: &BTreeMap<String, Sheet>) -> bool {
        files.values().any(|s| Self::is_prior_december(files.values(), s))
    }

    /// 급여대장이 빠진 달(전년도 12월은 보지 않는다)
    fn missing_months(files: &BTreeMap<String, Sheet>) -> Vec<u32> {
        let have: Vec<u32> = Self::current_months(files.values()).iter().map(|s| s.month).collect();
        (1..=12).filter(|m| !have.contains(m)).collect()
    }

    /// 급여 없는 달로 집계할 달: 사람이 체크했으면 빠진 달 모두, 아니면 위하고에서 급여가 없다고 확인한 달만.
    fn no_pay_for(files: &BTreeMap<String, Sheet>, missing_is_empty: bool, fetched: &[u32]) -> Vec<u32> {
        let missing = Self::missing_months(files);
        if missing_is_empty { missing } else { missing.into_iter().filter(|m| fetched.contains(m)).collect() }
    }

    /// 급여대장과 급여 없는 달이 합쳐 12개월이면 집계한다. 모자라면 아직 집계하지 않는다.
    fn build_ledger(files: &BTreeMap<String, Sheet>, no_pay: &[u32]) -> Result<Option<Ledger>, String> {
        if files.is_empty() || Self::monthly_count(files) + no_pay.len() != 12 {
            return Ok(None);
        }
        let sources: Vec<Sheet> = files.values().cloned().collect();
        Ledger::build_with_no_pay(&sources, no_pay).map(Some)
    }

    /// 자료를 바꾸고(빼기, 급여 없는 달 체크) 다시 집계한다.
    fn set_files(&mut self, next: BTreeMap<String, Sheet>) -> Result<(), String> {
        let no_pay = Self::no_pay_for(&next, self.missing_is_empty, &self.fetched_empty);
        self.ledger = Self::build_ledger(&next, &no_pay)?;
        self.files = next;
        self.update_status();
        Ok(())
    }

    /// 새로 고른 파일을 지금 자료에 넣는다. 12개월을 한꺼번에 고르면 새로 시작하되, 먼저 넣은
    /// 같은 업체의 바로 앞 연도 12월 급여대장(익월지급용)은 남긴다.
    fn merge(files: &BTreeMap<String, Sheet>, list: Vec<Sheet>, download: bool) -> (BTreeMap<String, Sheet>, bool) {
        let batch = Self::current_months(list.iter());
        // 자동 수신은 한 달만 받아도 새 묶음이다. 이전 자료로 빈 달이나 실패한 유형을 채우지 않는다.
        let replace = download || (batch.len() == 12 && Self::monthly_count(files) > 0);
        let mut next = if replace {
            let prior = |s: &&Sheet| {
                s.kind == payroll::MONTHLY
                    && s.month == 12
                    && batch
                        .first()
                        .is_some_and(|new| s.payroll_year == new.payroll_year - 1 && s.employer == new.employer)
            };
            files.values().filter(prior).map(|s| (s.slot(), s.clone())).collect()
        } else {
            files.clone()
        };
        for s in list {
            next.insert(s.slot(), s);
        }
        (next, replace)
    }

    /// 파일 이름 `업체-유형-연도.xlsx`(위하고 확장이 붙이는 이름)에서 업체와 연도를 읽는다.
    /// 일용직·사업·기타소득 등은 파일 안에 업체가 없으므로 이름이 이 꼴일 때만 업체를 알 수 있다.
    fn named_employer(s: &Sheet) -> Option<(String, i32)> {
        let stem = s.path.file_stem()?.to_str()?;
        let (prefix, year) = stem.rsplit_once('-')?;
        let (employer, kind) = prefix.rsplit_once('-')?;
        if year.len() != 4 || !payroll::TYPES.contains(&kind) || kind == payroll::MONTHLY {
            return None;
        }
        Some((employer.to_string(), year.parse().ok()?))
    }

    /// 업체명 비교용: 띄어쓰기·기호와 `주식회사`·`(주)` 표기 차이는 무시한다.
    fn employer_key(name: &str) -> String {
        name.replace("주식회사", "")
            .replace("(주)", "")
            .replace('㈜', "")
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect()
    }

    /// 급여대장과 이름으로 업체·연도를 알 수 있는 다른 자료가 같은 업체·연도인지 본다(다른 업체 자료가 섞여 저장되지 않게).
    fn same_employer(files: &BTreeMap<String, Sheet>) -> Result<(), String> {
        let months = Self::current_months(files.values());
        let Some(first) = months.first() else { return Ok(()) };
        for s in files.values().filter(|s| s.kind != payroll::MONTHLY) {
            let Some((employer, year)) = Self::named_employer(s) else { continue };
            if Self::employer_key(&employer) != Self::employer_key(&first.employer) || year != first.payroll_year {
                return Err(format!(
                    "{}은(는) {employer} {year}년 자료인데, 넣어 둔 급여대장은 {} {}년 자료입니다. 같은 업체·연도의 자료만 함께 넣을 수 있습니다. 다른 업체로 바꾸려면 그 업체의 급여대장 12개월을 먼저 넣으세요.",
                    file_name(&s.path),
                    first.employer,
                    first.payroll_year
                ));
            }
        }
        Ok(())
    }

    /// 원본 `Import`: 파일을 읽어 자리(월·유형)에 넣고, 12개월이 모이면 집계한다.
    pub fn import(&mut self, paths: Vec<PathBuf>, expected: Option<&str>) {
        if let Err(e) = self.try_import(&paths, expected, None) {
            alert(&e);
        }
    }

    /// `fetched`: 위하고에서 받은 묶음이면 그때 급여가 없다고 확인한 달(직접 고른 파일이면 None).
    fn try_import(&mut self, paths: &[PathBuf], expected: Option<&str>, fetched: Option<&[u32]>) -> Result<(), String> {
        let download = fetched.is_some();
        if paths.is_empty() {
            return Ok(());
        }
        let list = paths.iter().map(|p| Sheet::read(p)).collect::<Result<Vec<_>, _>>()?;
        // 확장이 붙인 '업체-유형-연도.xlsx'에만 적용한다. 직접 고른 파일은 머리글을 따른다.
        if download {
            for sheet in &list {
                let stem = sheet.path.file_stem().and_then(|v| v.to_str()).unwrap_or_default();
                if let Some((prefix, year)) = stem.rsplit_once('-')
                    && year.len() == 4
                    && year.bytes().all(|b| b.is_ascii_digit())
                    && let Some((_, kind)) = prefix.rsplit_once('-')
                    && payroll::TYPES.contains(&kind)
                    && kind != payroll::MONTHLY
                    && kind != sheet.kind
                {
                    return Err(format!(
                        "{kind} 파일의 머리글이 {} 자료입니다. 위하고에서 다시 받아 주세요.",
                        sheet.kind
                    ));
                }
            }
        }
        if let Some(kind) = expected
            && list.iter().any(|s| s.kind != kind)
        {
            return Err(format!("{kind} 원천 파일을 선택하세요."));
        }
        let mut slots: Vec<String> = list.iter().map(Sheet::slot).collect();
        slots.sort();
        slots.dedup();
        if slots.len() != list.len() {
            return Err("같은 월의 급여대장 또는 같은 유형의 집계 파일을 중복 선택했습니다.".into());
        }
        let manual_months = !download && list.iter().any(|s| s.kind == payroll::MONTHLY);
        let (next, replace) = Self::merge(&self.files, list, download);
        Self::same_employer(&next)?;
        // 새 묶음이면 급여 없는 달 체크를 푼다. 급여대장을 손으로 넣으면 위하고 확인분 대신 사람이 정한다.
        let missing_is_empty = !replace && self.missing_is_empty;
        let fetched: Vec<u32> = match fetched {
            Some(f) => f.to_vec(),
            None if replace || manual_months => Vec::new(),
            None => self.fetched_empty.clone(),
        };
        let no_pay = Self::no_pay_for(&next, missing_is_empty, &fetched);
        let result = Self::build_ledger(&next, &no_pay)?;
        if replace {
            self.todo.clear();
        } else {
            self.todo.retain(|kind| if kind == payroll::MONTHLY { result.is_none() } else { !slots.contains(kind) });
        }
        self.files = next;
        self.ledger = result;
        self.fetched_empty = fetched;
        self.missing_is_empty = missing_is_empty;
        self.fill_employer();
        self.update_status();
        self.view = if self.ledger.is_some() { View::Summary } else { View::Sources };
        Ok(())
    }

    /// 상태 줄: 넣은 파일과 집계 결과에서 만든다(파일을 넣거나 뺄 때마다).
    fn update_status(&mut self) {
        self.guide = None;
        let Some(l) = &self.ledger else {
            self.status = format!(
                "{}개 선택됨. 남은 월별 급여대장을 추가하세요. 급여가 없는 달이면 아래 '빠진 달은 급여 없음'을 체크합니다.",
                self.files.len()
            );
            return;
        };
        let prior = if l.has_prior_december() { " + 전년도 12월" } else { "" };
        let months = match l.no_pay.len() {
            0 => "급여대장 12개월".to_string(),
            12 => "급여대장 없음(급여 없는 업체)".to_string(),
            n => format!(
                "급여대장 {}개월(급여 없는 달 {})",
                12 - n,
                l.no_pay.iter().map(|m| format!("{m}월")).collect::<Vec<_>>().join("·")
            ),
        };
        self.status = format!(
            "{months}{prior} · 일용직 {} · 사업소득 {} · 기타소득 {} · 중도퇴사자 {} · 퇴직소득 {}{READY}",
            records(l.has_daily, l.day_records),
            records(l.has_business, l.biz_records),
            records(l.has_other, l.other_records),
            if l.exits_given { format!("{}명", l.exits.len()) } else { "미입력".to_string() },
            if self.files.contains_key(payroll::RETIREMENT) {
                format!("{}명", l.exits.iter().filter(|x| x.retirement.is_some()).count())
            } else {
                "미입력".to_string()
            }
        );
    }

    /// 다른 업체(파일명의 사업장명)의 급여대장이 들어오면 업체명 칸을 그 업체의 이름으로 채운다.
    fn fill_employer(&mut self) {
        let Some(l) = &self.ledger else { return };
        if self.employer_source.as_deref() != Some(l.employer.as_str()) {
            // 파일을 넣기 전에 직접 적은 이름은 그대로 둔다.
            if self.employer_source.is_some() || self.employer.trim().is_empty() {
                self.employer = self.employers.get(&l.employer);
            }
            self.employer_source = Some(l.employer.clone());
        }
    }

    /// 선택 사항인 자료(일용직·사업소득 등 유형, 또는 전년도 12월 급여대장의 자리)를 뺀다.
    fn remove(&mut self, slot: &str) {
        let mut next = self.files.clone();
        next.remove(slot);
        if let Err(e) = self.set_files(next) {
            alert(&e);
        }
    }

    fn pick(&mut self, expected: Option<&str>) {
        let title = match expected {
            None => "원천 엑셀 선택".to_string(),
            Some(k) => format!("{k} 엑셀 선택"),
        };
        let dialog = rfd::FileDialog::new().set_title(&title).add_filter("Excel 통합 문서", &["xlsx"]);
        let paths = if expected.is_none() || expected == Some(payroll::MONTHLY) {
            dialog.pick_files().unwrap_or_default()
        } else {
            dialog.pick_file().into_iter().collect()
        };
        self.import(paths, expected);
    }

    /// 결과에 쓸 지급 시기: 익월지급은 반기 신고에서만 집계한다.
    fn deferred_pay(&self) -> bool {
        self.semiannual && self.deferred
    }

    /// 고른 신고 주기·지급 시기를 넣은 장부
    fn configured(&self, ledger: &Ledger) -> Ledger {
        let mut ledger = ledger.clone();
        ledger.semiannual = self.semiannual;
        ledger.deferred = self.deferred_pay();
        ledger
    }

    fn save(&mut self) {
        let Some(ledger) = &self.ledger else { return };
        let mut ledger = self.configured(ledger);
        if ledger.deferred && !ledger.has_prior_december() {
            return alert(&payroll::prior_december_missing(&ledger));
        }
        let employer = self.employer.trim();
        // 업체명을 기억하지 못해도 결과 저장은 계속한다(저장 뒤 상태 줄에 알린다).
        let remembered = if !ledger.employer.is_empty() && !employer.is_empty() {
            self.employers.save(&ledger.employer, employer).err()
        } else {
            None
        };
        if !employer.is_empty() {
            ledger.employer = employer.to_string();
        }
        let ledger = &ledger;
        let year = ledger.year;
        let name = if ledger.employer.is_empty() {
            format!("최종결과물_{year}.xlsx")
        } else {
            format!("{}_최종결과물_{year}.xlsx", paths::file_name_part(&ledger.employer))
        };
        let mut dialog = rfd::FileDialog::new()
            .set_title("결과 엑셀 저장")
            .add_filter("Excel 통합 문서", &["xlsx"])
            .set_file_name(name);
        if let Some(dir) = self.files.values().next().and_then(|s| s.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(mut path) = dialog.save_file() else { return };
        if path.extension().is_none() {
            path.set_extension("xlsx");
        }
        let sources: Vec<Sheet> = self.files.values().cloned().collect();
        match payroll::save(&path, ledger, &sources, true) {
            Ok(()) => {
                self.status = match remembered {
                    None => format!("저장 완료 · {}", file_name(&path)),
                    Some(e) => format!("저장 완료 · {} · 업체명은 기억하지 못했습니다: {e}", file_name(&path)),
                };
                rfd::MessageDialog::new()
                    .set_title("급여·소득 집계")
                    .set_description(format!(
                        "결과를 저장했습니다.\n{}\n\n원천에 없는 항목은 ‘작성 안내’에서 확인하세요.",
                        path.display()
                    ))
                    .set_level(rfd::MessageLevel::Info)
                    .show();
            }
            Err(e) => alert(&e),
        }
    }

    /// 처음 한 번: 크롬이 Taxass를 급여 연결 도우미로 찾게 등록하고, 확장 프로그램 파일을 풀고, 파이프를 연다.
    fn wehago(&mut self) -> &Wehago {
        self.wehago.get_or_insert_with(|| {
            let dir = paths::extension_dir();
            Wehago {
                link: payroll_link::start(),
                extension: payroll::extension::write_extension(&dir).map(|()| dir).map_err(|e| e.to_string()),
                register_error: payroll_link::register().err().map(|e| format!("{e:#}")),
            }
        })
    }

    /// 위하고 탭에 받기를 시킨다.
    fn start_fetch(&mut self) {
        let prior = self.deferred_pay();
        let kinds = fetch_kinds(&self.chosen);
        self.fetch = Fetch { kinds: kinds.clone(), ..Fetch::default() };
        match self.wehago().link.run(prior, &kinds) {
            Ok(()) => {
                self.fetch.since = Some(Instant::now());
                self.fetch.status = "위하고 탭에 받기를 부탁하는 중".into();
            }
            Err(e) => self.fetch.log.push((e, true)),
        }
    }

    /// 확장 프로그램이 알려 온 것을 반영한다. 다 받으면 받은 파일을 바로 넣는다.
    fn poll_fetch(&mut self) {
        let Some(w) = &self.wehago else { return };
        let mut done = None;
        for e in w.link.take_events() {
            if self.fetch.since.is_none() {
                break;
            }
            match e {
                Event::Started => {
                    self.fetch.started = true;
                    self.fetch.status = "받는 중".into();
                }
                Event::Refused(m) | Event::Failed(m) => {
                    self.fetch.since = None;
                    self.fetch.status.clear();
                    self.fetch.log.push((m, true));
                }
                Event::Status(t) => self.fetch.status = t,
                Event::Log { text, bad } => self.fetch.log.push((text, bad)),
                Event::Done { files, todo, empty } => {
                    self.fetch.since = None;
                    self.fetch.status.clear();
                    // 급여대장을 받지 않았으면 급여 없는 업체로 보고 12개월 모두 급여 없음으로 집계한다.
                    let empty = if self.fetch.kinds.contains(&"monthly") { empty } else { (1..=12).collect() };
                    done = Some((files, todo, empty));
                }
            }
        }
        // 위하고 탭이 끝내 답하지 않으면(탭이 멈춤 등) 기다림을 푼다.
        if let Some(at) = self.fetch.since
            && !self.fetch.started
            && at.elapsed() > Duration::from_secs(30)
        {
            self.fetch.since = None;
            self.fetch.status.clear();
            self.fetch.log.push(("위하고 탭이 답하지 않습니다. 탭을 새로 고친 뒤 다시 눌러 주세요.".into(), true));
        }
        if let Some((files, todo, empty)) = done {
            if files.is_empty() {
                self.fetch.log.push(("받은 파일이 없어 기존 자료를 유지했습니다.".into(), true));
            } else if let Err(e) = self.try_import(&files, None, Some(&empty)) {
                self.fetch.log.push((format!("받은 파일을 넣지 못해 기존 자료를 유지했습니다. {e}"), true));
            } else {
                self.todo = todo;
                if !self.todo.is_empty() {
                    self.fetch.log.push((format!("직접 확인할 자료 · {}", self.todo.join(", ")), true));
                }
                self.fetch.log.push((format!("받은 파일 {}개를 넣었습니다.", files.len()), false));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.wehago();
        self.poll_fetch();
        // 연결 상태와 받기 진행은 작업 스레드가 알리지 않고 바뀌므로 주기적으로 다시 그린다.
        ctx.request_repaint_after(Duration::from_millis(if self.fetch.since.is_some() { 300 } else { 1000 }));
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() {
            self.import(dropped, None);
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());

        ui.add_space(6.0);
        // 익월지급인데 전년도 12월이 없으면 저장이 막히므로 상태 줄도 그렇게 알린다.
        let status = match &self.ledger {
            Some(l) if self.deferred_pay() && !l.has_prior_december() => {
                self.status.replace(READY, "   |   익월지급은 전년도 12월 급여대장을 넣어야 저장할 수 있습니다.")
            }
            _ => self.status.clone(),
        };
        ui.label(RichText::new(status).color(style::MUTED));
        if !self.todo.is_empty() {
            ui.colored_label(
                style::ERROR,
                format!("위하고에서 받지 못한 자료를 확인하세요 · {}", self.todo.join(", ")),
            );
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.view, View::Sources, RichText::new("원천 파일").strong());
            let summary = ui.add_enabled(
                self.ledger.is_some(),
                egui::Button::selectable(self.view == View::Summary, RichText::new("월별 집계").strong()),
            );
            if summary.clicked() {
                self.view = View::Summary;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = self.ledger.is_some();
                let save = egui::Button::new(RichText::new("결과 엑셀 저장").strong().color(Color32::WHITE))
                    .fill(style::ACCENT);
                if ui.add_enabled(ready, save).clicked() {
                    self.save();
                }
            });
        });
        ui.separator();
        match self.view {
            View::Sources => self.sources_ui(ui, hovering),
            View::Summary => self.summary_ui(ui),
        }
    }

    fn sources_ui(&mut self, ui: &mut egui::Ui, hovering: bool) {
        let stroke = if hovering {
            egui::Stroke::new(2.0, style::ACCENT)
        } else {
            egui::Stroke::new(1.0, Color32::from_gray(190))
        };
        egui::Frame::new()
            .fill(if hovering { style::ACCENT_SOFT } else { Color32::WHITE })
            .stroke(stroke)
            .corner_radius(8.0)
            .inner_margin(16.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("신고 주기").strong());
                    ui.add_space(8.0);
                    ui.radio_value(&mut self.semiannual, true, "반기");
                    ui.radio_value(&mut self.semiannual, false, "월별");
                    ui.add_space(8.0);
                    let hint = if self.semiannual {
                        "결과 엑셀에 반기별 시트(상·하반기 소계 포함)를 만듭니다."
                    } else {
                        "결과 엑셀에 월별 시트(1~12월, 반기 소계 없음)를 만듭니다."
                    };
                    ui.add(egui::Label::new(RichText::new(hint).small().color(style::MUTED)).wrap());
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("급여 지급").strong());
                    ui.add_space(8.0);
                    // 월별에서는 당월지급으로 보이되, 반기에서 고른 값은 바꾸지 않는다.
                    let mut deferred = self.deferred_pay();
                    ui.radio_value(&mut deferred, false, "당월지급");
                    ui.add_enabled_ui(self.semiannual, |ui| {
                        ui.radio_value(&mut deferred, true, "익월지급").on_disabled_hover_text(MONTHLY_PAY_HINT);
                    });
                    if self.semiannual {
                        self.deferred = deferred;
                    }
                    ui.add_space(8.0);
                    let hint = if !self.semiannual {
                        MONTHLY_PAY_HINT
                    } else if self.deferred {
                        "귀속월 다음 달 지급. 전년도 12월 급여대장도 함께 넣습니다. 급여는 귀속월 기준(전년12월 / 1~5월 / 계 / 6~11월 / 계 / 12월 / 총계)."
                    } else {
                        "1월분 급여를 1월에 지급하는 경우(귀속월 = 지급월)."
                    };
                    ui.add(egui::Label::new(RichText::new(hint).small().color(style::MUTED)).wrap());
                });
                if self.deferred_pay()
                    && let Some(l) = &self.ledger
                    && !l.has_prior_december()
                {
                    ui.label(
                        RichText::new(format!("⚠ {}", payroll::prior_december_missing(l))).color(Color32::from_rgb(190, 60, 40)),
                    );
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("업체명").strong());
                    ui.add_space(22.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.employer)
                            .desired_width(220.0)
                            .hint_text("급여대장 파일명의 사업장명"),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("결과 엑셀 A1과 파일 이름에 씁니다. 고친 이름은 다음에도 기억합니다.")
                            .small()
                            .color(style::MUTED),
                    );
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let pick_all =
                        egui::Button::new(RichText::new("엑셀 파일 선택").strong().color(Color32::WHITE)).fill(style::ACCENT);
                    if ui.add(pick_all).clicked() {
                        self.pick(None);
                    }
                    let busy = self.fetch.since.is_some();
                    let any = self.chosen.contains(&true);
                    let fetch = egui::Button::new(RichText::new("위하고에서 받기").strong().color(Color32::WHITE)).fill(style::ACCENT);
                    let hint = if any {
                        "크롬에 열어 둔 위하고 T 업체 메인화면에서 아래에 고른 자료를 받아 바로 넣습니다."
                    } else {
                        "아래에서 받을 자료를 고르세요."
                    };
                    if ui.add_enabled(!busy && any, fetch).on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
                        self.start_fetch();
                    }
                    if busy {
                        ui.spinner();
                        ui.label(RichText::new(&self.fetch.status).color(style::ACCENT));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let busy = self.fetch.since.is_some();
                    ui.label(RichText::new("받을 자료").small().color(style::MUTED));
                    for (on, (_, name)) in self.chosen.iter_mut().zip(FETCH_KINDS) {
                        ui.add_enabled(!busy, egui::Checkbox::new(on, name));
                    }
                    if ui.add_enabled(!busy, egui::Button::new("전체 선택").small()).clicked() {
                        self.chosen = [true; 5];
                    }
                });
                ui.label(RichText::new("파일을 한꺼번에 끌어 놓거나 유형별로 나누어 선택하세요.").small().color(style::MUTED));
                self.extension_ui(ui);
                ui.add_space(8.0);
                let mut pick: Option<&'static str> = None;
                let mut remove: Option<String> = None;
                let prior_slot =
                    self.files.values().find(|s| Self::is_prior_december(self.files.values(), s)).map(Sheet::slot);
                egui::Grid::new("payroll-sources").num_columns(3).spacing([16.0, 10.0]).show(ui, |ui| {
                    for kind in payroll::TYPES {
                        ui.label(RichText::new(kind).strong());
                        let group: Vec<&Sheet> = self.files.values().filter(|s| s.kind == kind).collect();
                        let text = if group.is_empty() {
                            RichText::new("선택 전").color(style::MUTED)
                        } else if kind == payroll::MONTHLY {
                            let current = Self::current_months(group.iter().copied());
                            let mut months: Vec<u32> = current.iter().map(|s| s.month).collect();
                            months.sort_unstable();
                            let list = months.iter().map(|m| format!("{m}월")).collect::<Vec<_>>().join(", ");
                            let prior = if Self::has_prior_december(&self.files) { " + 전년도 12월" } else { "" };
                            RichText::new(format!("{} / 12개월{prior}   ·   {list}", current.len())).color(style::INK)
                        } else {
                            RichText::new(file_name(&group[0].path)).color(style::INK)
                        };
                        let has = !group.is_empty();
                        ui.allocate_ui_with_layout(
                            egui::vec2(520.0, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(520.0);
                                ui.add(egui::Label::new(text).truncate());
                            },
                        );
                        ui.horizontal(|ui| {
                            if ui.button("선택").clicked() {
                                pick = Some(kind);
                            }
                            if kind != payroll::MONTHLY && has && ui.button("빼기").clicked() {
                                remove = Some(kind.to_string());
                            }
                            if kind == payroll::MONTHLY
                                && let Some(slot) = &prior_slot
                                && ui.button("전년도 12월 빼기").clicked()
                            {
                                remove = Some(slot.clone());
                            }
                        });
                        ui.end_row();
                    }
                });
                let missing = Self::missing_months(&self.files);
                if !self.files.is_empty() && !missing.is_empty() {
                    let list = missing.iter().map(|m| format!("{m}월")).collect::<Vec<_>>().join(", ");
                    let fetched: Vec<&u32> = missing.iter().filter(|m| self.fetched_empty.contains(m)).collect();
                    if !self.missing_is_empty && !fetched.is_empty() {
                        let list = fetched.iter().map(|m| format!("{m}월")).collect::<Vec<_>>().join(", ");
                        ui.label(RichText::new(format!("위하고에서 급여 없는 달로 확인: {list}")).small().color(style::MUTED));
                    }
                    let mut on = self.missing_is_empty;
                    if ui
                        .checkbox(&mut on, format!("빠진 달({list})은 급여 없음으로 집계"))
                        .on_hover_text("그 달 급여대장이 없는 업체일 때만 체크합니다. 체크하면 빠진 달의 급여를 0으로 넣어 결과를 만듭니다.")
                        .changed()
                    {
                        self.missing_is_empty = on;
                        if let Err(e) = self.set_files(self.files.clone()) {
                            self.missing_is_empty = !on;
                            let _ = self.set_files(self.files.clone());
                            alert(&e);
                        } else if self.ledger.is_some() {
                            self.view = View::Summary;
                        }
                    }
                }
                if let Some(kind) = pick {
                    self.pick(Some(kind));
                } else if let Some(slot) = remove {
                    self.remove(&slot);
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new("급여대장의 월은 파일명 끝의 연월(사업장명-YYYYMM.xlsx)로 구분합니다. 다른 자료는 유형별로 한 개씩 추가할 수 있습니다. 퇴직소득은 중도퇴사자 목록과 함께 넣으면 퇴사자 줄에 들어갑니다. 다른 업체로 바꿀 때는 그 업체의 급여대장 12개월을 먼저 넣으면 이전 자료가 비워집니다(일용직·사업·기타소득 파일에는 업체가 적혀 있지 않아 이름이 다르면 섞여도 알 수 없습니다).")
                        .small()
                        .color(style::MUTED),
                );
            });
    }

    /// 위하고에서 받기: 크롬 확장 프로그램 연결 상태, 받기 기록, 설치 안내('Taxass 도우미' 하나를 카드매출과 같이 쓴다).
    fn extension_ui(&mut self, ui: &mut egui::Ui) {
        let w = self.wehago();
        let (browser, error, register_error) = (w.link.browser(), w.link.error(), w.register_error.clone());
        let extension = w.extension.clone();
        ui.horizontal_wrapped(|ui| {
            if let Some(e) = error.or(register_error) {
                ui.label(RichText::new(format!("위하고 확장 프로그램 연결 불가: {e}")).color(style::ERROR).small());
            } else if let Some(b) = browser {
                ui.label(RichText::new(format!("● 위하고 확장 프로그램 연결됨 ({b})")).color(style::OK).small());
            } else {
                ui.label(
                    RichText::new("● 위하고 확장 프로그램 연결 안 됨").color(Color32::from_rgb(190, 120, 20)).small(),
                );
            }
            let label = if self.show_extension { "설치 방법 접기" } else { "설치 방법" };
            if ui.small_button(label).clicked() {
                self.show_extension = !self.show_extension;
            }
        });
        if !self.fetch.log.is_empty() {
            egui::Frame::new()
                .fill(Color32::WHITE)
                .stroke(egui::Stroke::new(1.0, style::LINE))
                .corner_radius(6.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().max_height(160.0).stick_to_bottom(true).show(ui, |ui| {
                        for (line, bad) in &self.fetch.log {
                            let text = RichText::new(line).small();
                            let text = if *bad { text.color(style::ERROR).strong() } else { text.color(style::INK) };
                            ui.add(egui::Label::new(text).wrap());
                        }
                    });
                });
        }
        if !self.show_extension {
            return;
        }
        egui::Frame::new().fill(style::ACCENT_SOFT).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let using = [
                "크롬에서 위하고 T에 로그인해 받을 업체·연도를 열고 메인화면에 둔 채 '위하고에서 받기'를 누릅니다.",
                "고른 자료(급여대장 1~12월(구분 2)과 중도퇴사자, 일용직, 사업·기타·퇴직소득)를 차례로 받아 다운로드\\Taxass 급여자료\\{업체} {연도} 폴더에 모으고 여기에 바로 넣습니다. 2분쯤 걸립니다. 크롬 창은 다른 창 뒤에 있어도 되지만 최소화하지 않으며, 끝날 때까지 위하고 탭을 건드리지 않습니다.",
                "빨간 줄(확인 필요)이 있으면 그 자료만 위하고에서 손으로 받아 넣습니다.",
            ];
            for s in using {
                ui.add(egui::Label::new(RichText::new(s).small()).wrap());
            }
            ui.add_space(4.0);
            ui.label(RichText::new("'Taxass 도우미' 확장 프로그램 설치(한 번만, 카드매출과 같은 확장)").strong());
            let steps = [
                "① 크롬 주소창에 chrome://extensions 를 넣습니다.",
                "② 오른쪽 위 '개발자 모드'를 켭니다.",
                "③ '압축해제된 확장 프로그램을 로드합니다'를 누르고 아래 폴더를 고릅니다.",
                "④ 30초쯤 기다리면 위에 '연결됨'이 뜹니다.",
                "Taxass를 새 버전으로 바꾼 뒤에는 chrome://extensions의 이 확장 프로그램에서 새로고침(↻)을 누릅니다.",
            ];
            for s in steps {
                ui.add(egui::Label::new(RichText::new(s).small()).wrap());
            }
            match extension {
                Ok(dir) => {
                    ui.add(egui::Label::new(RichText::new(dir.display().to_string()).monospace().small()).wrap());
                    ui.horizontal(|ui| {
                        if ui.small_button("폴더 열기").clicked() {
                            let _ = std::process::Command::new("explorer").arg(&dir).spawn();
                        }
                        if ui.small_button("폴더 위치 복사").clicked() {
                            ui.ctx().copy_text(dir.display().to_string());
                        }
                    });
                }
                Err(e) => {
                    ui.label(
                        RichText::new(format!("확장 프로그램 폴더를 만들지 못했습니다: {e}")).color(style::ERROR).small(),
                    );
                }
            }
        });
    }

    fn summary_ui(&mut self, ui: &mut egui::Ui) {
        let Some(ledger) = &self.ledger else { return };
        let key = (self.semiannual, self.deferred_pay());
        if self.guide.as_ref().is_none_or(|(k, _)| *k != key) {
            self.guide = Some((key, payroll::guide_lines(&self.configured(ledger))));
        }
        let guide = self.guide.as_ref().map(|(_, g)| g.as_slice()).unwrap_or_default();
        let lines = |key: &str| guide.iter().filter(move |(k, _)| k == key).map(|(_, v)| v).collect::<Vec<_>>();
        let (checks, notes) = (lines(payroll::CHECK_KEY), lines(payroll::REVIEW_KEY));
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("payroll-summary").striped(true).min_col_width(64.0).spacing([14.0, 6.0]).show(ui, |ui| {
                ui.label(RichText::new("월").strong());
                for c in PREVIEW_COLS {
                    ui.label(RichText::new(LABELS[c - 1]).strong().small());
                }
                ui.end_row();
                for m in 1..=12 {
                    ui.label(format!("{m}월"));
                    for c in PREVIEW_COLS {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(num_opt(ledger.v[m][c]));
                        });
                    }
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!(
                    "일용직 {} · 사업소득 {} · 기타소득 {}은(는) 결과 엑셀에 귀속월로 모아 넣습니다.",
                    records(ledger.has_daily, ledger.day_records),
                    records(ledger.has_business, ledger.biz_records),
                    records(ledger.has_other, ledger.other_records)
                ))
                .small()
                .color(style::MUTED),
            );
            ui.label(
                RichText::new("급여 인원은 지급액이 있는 사원만 세고, 중도퇴사는 마지막 등재월과 환급으로 추정합니다.")
                    .small()
                    .color(style::MUTED),
            );

            // 자료 확인 사항(결과 엑셀 '작성 안내'에도 같은 줄이 들어간다)
            let orange = Color32::from_rgb(196, 110, 0);
            if !checks.is_empty() {
                ui.add_space(12.0);
                ui.label(RichText::new(format!("자료 확인 사항 {}건", checks.len())).strong().color(orange));
                ui.label(
                    RichText::new("결과 엑셀의 ‘작성 안내’에도 같은 내용이 들어갑니다.").small().color(style::MUTED),
                );
                ui.add_space(4.0);
                for check in checks {
                    ui.label(RichText::new(format!("• {check}")).color(style::INK));
                }
            }

            // 급여대장 실물과 대조할 사원(결과 엑셀 '작성 안내'에도 같은 내용이 들어간다)
            ui.add_space(12.0);
            if notes.is_empty() {
                ui.label(RichText::new("급여대장만으로 판단하기 어려운 사원이 없습니다.").color(style::OK));
            } else {
                ui.label(RichText::new(format!("급여대장 실물과 대조할 사원 {}명", notes.len())).strong().color(orange));
                ui.label(
                    RichText::new("결과 엑셀의 ‘작성 안내’ 맨 아래에도 같은 내용이 들어갑니다. 실물과 다르면 해당 칸을 엑셀에서 고치세요.")
                        .small()
                        .color(style::MUTED),
                );
                ui.add_space(4.0);
                for note in notes {
                    ui.label(RichText::new(format!("• {note}")).color(style::INK));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/fixtures/full").join(name)
    }

    fn receive(tab: &mut PayrollTab, files: Vec<PathBuf>, todo: &[&str]) {
        receive_kinds(tab, files, todo, &fetch_kinds(&[true; 5]), &[]);
    }

    fn receive_kinds(tab: &mut PayrollTab, files: Vec<PathBuf>, todo: &[&str], kinds: &[&'static str], empty: &[u32]) {
        tab.fetch = Fetch { since: Some(Instant::now()), kinds: kinds.to_vec(), ..Fetch::default() };
        let done = Event::Done { files, todo: todo.iter().map(|s| s.to_string()).collect(), empty: empty.to_vec() };
        tab.wehago = Some(Wehago {
            link: Arc::new(Link::with_events(vec![Event::Started, done])),
            extension: Ok(PathBuf::new()),
            register_error: None,
        });
        tab.poll_fetch();
    }

    #[test]
    fn download_never_fills_gaps_from_previous_run() {
        let mut tab = PayrollTab::default();
        let months: Vec<_> = (1..=12).map(|m| fixture(&format!("가상상사-2024{m:02}.xlsx"))).collect();
        receive(&mut tab, months.clone(), &[]);
        assert!(tab.ledger.is_some());
        receive(&mut tab, vec![fixture("일용직급여.xlsx")], &[payroll::MONTHLY]);
        assert!(tab.ledger.is_none());
        assert_eq!(tab.files.len(), 1);
        receive(&mut tab, months.clone(), &[payroll::DAILY]);
        assert!(!tab.ledger.as_ref().unwrap().has_daily);
        assert_eq!(tab.todo, [payroll::DAILY]);
        tab.import(vec![fixture("일용직급여.xlsx")], None);
        assert!(tab.todo.is_empty());
        assert!(tab.ledger.as_ref().unwrap().has_daily);
        receive(&mut tab, months[..11].to_vec(), &[payroll::MONTHLY]);
        assert!(tab.ledger.is_none());
        tab.import(vec![months[11].clone()], None);
        assert!(tab.ledger.is_some());
        receive(&mut tab, months.clone(), &[payroll::OTHER]);
        tab.import(months, None);
        assert!(tab.todo.is_empty());
    }

    #[test]
    fn download_checks_type_in_generated_filename_only() {
        let mut tab = PayrollTab::default();
        let path = std::env::temp_dir().join(format!("가상-{}-사업소득-2024.xlsx", std::process::id()));
        std::fs::copy(fixture("일용직급여.xlsx"), &path).unwrap();
        receive(&mut tab, vec![path.clone()], &[]);
        let rejected = tab.files.is_empty() && tab.fetch.log.iter().any(|(_, bad)| *bad);
        tab.import(vec![path.clone()], None);
        std::fs::remove_file(path).unwrap();
        assert!(rejected);
        assert!(tab.files.contains_key(payroll::DAILY));
    }

    #[test]
    fn named_file_of_another_employer_or_year_is_refused() {
        let mut tab = PayrollTab::default();
        let months: Vec<_> = (1..=12).map(|m| fixture(&format!("가상상사-2024{m:02}.xlsx"))).collect();
        tab.import(months, None);
        assert!(tab.ledger.is_some());
        let dir = std::env::temp_dir().join(format!("taxass_mix_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let copy = |name: &str| {
            let p = dir.join(name);
            std::fs::copy(fixture("일용직급여.xlsx"), &p).unwrap();
            p
        };
        let (other, last_year, same) = (
            copy("가상다른-일용직-2024.xlsx"),
            copy("가상상사-일용직-2023.xlsx"),
            copy("(주) 가상 상사-일용직-2024.xlsx"),
        );
        assert!(tab.try_import(&[other], None, None).is_err());
        assert!(tab.try_import(&[last_year], None, None).is_err());
        assert!(!tab.files.contains_key(payroll::DAILY), "거절하면 넣어 둔 자료를 바꾸지 않는다");
        tab.try_import(&[same], None, None).unwrap();
        assert!(tab.ledger.as_ref().unwrap().has_daily);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn download_read_error_is_not_reported_as_imported() {
        let mut tab = PayrollTab::default();
        receive(&mut tab, vec![fixture("missing.xlsx")], &[]);
        assert!(tab.files.is_empty());
        assert!(matches!(tab.fetch.log.as_slice(), [(_, true)]));
    }

    fn month(employer: &str, year: i32, month: u32) -> Sheet {
        Sheet {
            path: PathBuf::from(format!("{employer}-{year}{month:02}.xlsx")),
            kind: payroll::MONTHLY,
            month,
            payroll_year: year,
            employer: employer.into(),
            date1904: false,
            rows: BTreeMap::new(),
        }
    }

    fn year(employer: &str, y: i32) -> Vec<Sheet> {
        (1..=12).map(|m| month(employer, y, m)).collect()
    }

    fn slots(files: &BTreeMap<String, Sheet>) -> Vec<(i32, u32)> {
        files.values().map(|s| (s.payroll_year, s.month)).collect()
    }

    #[test]
    fn prior_december_added_first_survives_the_twelve_months() {
        let (files, _) = PayrollTab::merge(&BTreeMap::new(), vec![month("가나", 2023, 12)], false);
        let (files, _) = PayrollTab::merge(&files, year("가나", 2024), true);
        assert_eq!(files.len(), 13);
        assert!(PayrollTab::has_prior_december(&files));
    }

    #[test]
    fn reloading_the_twelve_months_keeps_the_prior_december() {
        let mut first = year("가나", 2024);
        first.push(month("가나", 2023, 12));
        let (files, _) = PayrollTab::merge(&BTreeMap::new(), first, false);
        let (files, _) = PayrollTab::merge(&files, year("가나", 2024), false);
        assert_eq!(files.len(), 13);
        assert!(PayrollTab::has_prior_december(&files));
    }

    #[test]
    fn other_employer_or_distant_year_starts_fresh() {
        let mut first = year("가나", 2024);
        first.push(month("가나", 2023, 12));
        let (base, _) = PayrollTab::merge(&BTreeMap::new(), first, false);
        // 다음 해로 넘어가면 같은 업체의 그해 12월이 새 연도의 전년도 12월로 남는다.
        let (next_year, _) = PayrollTab::merge(&base, year("가나", 2025), false);
        let expected: Vec<_> = std::iter::once((2024, 12)).chain((1..=12).map(|m| (2025, m))).collect();
        assert_eq!(slots(&next_year), expected);
        let (two_years_later, _) = PayrollTab::merge(&base, year("가나", 2026), false);
        assert_eq!(slots(&two_years_later), (1..=12).map(|m| (2026, m)).collect::<Vec<_>>());
        let (other_employer, _) = PayrollTab::merge(&base, year("다라", 2024), false);
        assert_eq!(slots(&other_employer), (1..=12).map(|m| (2024, m)).collect::<Vec<_>>());
    }

    #[test]
    fn chosen_kinds_follow_the_extension_steps() {
        assert!(fetch_kinds(&[false; 5]).is_empty());
        assert_eq!(fetch_kinds(&[false, true, false, false, false]), ["daily"]);
        assert_eq!(fetch_kinds(&[true, false, false, false, true]), ["monthly", "exits", "retirement"]);
        let all = fetch_kinds(&[true; 5]);
        assert_eq!(all.len(), 6);
        let content = include_str!("../../payroll/extension/content.js");
        for key in all {
            assert!(content.contains(&format!("\"{key}\"],")), "확장 단계에 {key} 키가 있어야 한다");
        }
    }

    #[test]
    fn months_without_pay_come_from_wehago_or_from_the_checkbox() {
        let months: Vec<_> =
            (1..=12).filter(|m| *m != 3).map(|m| fixture(&format!("가상상사-2024{m:02}.xlsx"))).collect();
        // 위하고가 3월을 급여 없는 달로 알리면 바로 집계한다.
        let mut tab = PayrollTab::default();
        receive_kinds(&mut tab, months.clone(), &[], &fetch_kinds(&[true; 5]), &[3]);
        assert_eq!(tab.ledger.as_ref().unwrap().no_pay, [3]);
        assert!(tab.status.starts_with("급여대장 11개월(급여 없는 달 3월)"), "{}", tab.status);
        // 손으로 넣은 11개월은 사람이 체크해야만 집계한다.
        let mut tab = PayrollTab::default();
        tab.import(months, None);
        assert!(tab.ledger.is_none());
        tab.missing_is_empty = true;
        tab.set_files(tab.files.clone()).unwrap();
        assert_eq!(tab.ledger.as_ref().unwrap().no_pay, [3]);
        // 3월 급여대장을 넣으면 그 달은 급여 없음에서 빠진다.
        tab.import(vec![fixture("가상상사-202403.xlsx")], None);
        assert!(tab.ledger.as_ref().unwrap().no_pay.is_empty());
    }

    #[test]
    fn a_download_without_payroll_counts_twelve_months_without_pay() {
        let dir = std::env::temp_dir().join(format!("taxass-tab-no-payroll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let daily = dir.join("가상상사-일용직-2024.xlsx");
        std::fs::copy(fixture("일용직급여.xlsx"), &daily).unwrap();
        let mut tab = PayrollTab::default();
        receive_kinds(&mut tab, vec![daily], &[], &fetch_kinds(&[false, true, false, false, false]), &[]);
        std::fs::remove_dir_all(&dir).unwrap();
        let ledger = tab.ledger.as_ref().expect("일용직만으로 집계");
        assert_eq!(ledger.no_pay.len(), 12);
        assert!(ledger.has_daily);
        assert!(tab.status.starts_with("급여대장 없음"), "{}", tab.status);
    }
}
