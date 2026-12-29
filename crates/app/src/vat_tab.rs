//! 부가세 집계 화면. 원본 Tally 앱의 업체 설정, 매입매출장 처리, 과세기간 선택, 결과 보기·저장을 옮겼다.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText};
use rust_decimal::Decimal;
use vat::core::{CheckRow, CheckValue, block_title, cell_total};
use vat::parse::QueryHeader;
use vat::{CompanySettings, INDUSTRIES, ProcessingResult, SettingsStore, Transaction};

use crate::ime::hangul_edit;
use crate::payroll_link::{Screen, Want, Wehago};
use crate::style;
use crate::widgets::{self, Notice};

mod fetch;

/// 결과 요약의 합계를 두 단으로 나누는 너비. 1280 창의 본문은 약 970이다.
const RESULT_WIDE: f32 = 940.0;
const EXCEL_EXTENSIONS: [&str; 2] = ["xlsx", "xlsm"];

/// 결과 요약 표. heads 줄(묶음 제목)만 옅은 강조색으로 칠한다. 빈 줄로 묶음 사이를 띄울 수 있게 줄의 최소 높이를 낮춘다.
fn summary_grid(id: impl std::hash::Hash + std::fmt::Debug, heads: Vec<usize>) -> egui::Grid {
    egui::Grid::new(id)
        .spacing([6.0, 2.0])
        .min_row_height(4.0)
        .with_row_color(move |row, _| heads.contains(&row).then_some(style::ACCENT_SOFT))
}

fn right_head(ui: &mut egui::Ui, text: &str) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(text).strong()));
}

/// 업체 설정 입력 칸(새 업체 추가와 설정 수정에 같이 쓴다)
struct CompanyForm {
    /// 수정 중이면 원래 업체명
    editing: Option<String>,
    /// 저장한 뒤 바로 다시 처리할지(구분요망에서 계정 예외를 추가할 때)
    reprocess: bool,
    note: String,
    /// 저장하지 못한 까닭. 이 창이 화면을 덮으므로 창 안에 보인다.
    error: String,
    /// 위하고 회계 메인화면의 상호를 기다리는 새 업체 창. 사용자가 업체명을 고치면 그만둔다.
    await_name: bool,
    name: String,
    industry: &'static str,
    fixed: String,
    overrides: String,
    vehicle: String,
    vendor: String,
    personal: String,
    card_deduction: bool,
}

impl Default for CompanyForm {
    fn default() -> Self {
        Self {
            editing: None,
            reprocess: false,
            note: String::new(),
            error: String::new(),
            await_name: false,
            name: String::new(),
            industry: "기본",
            fixed: String::new(),
            overrides: String::new(),
            vehicle: "차량유지비, 주유, 수리, 타이어, 세차, 자동차".into(),
            vendor: String::new(),
            personal: "개인사용, 가사용, 사적, 가사".into(),
            card_deduction: false,
        }
    }
}

fn split(v: &str) -> Vec<String> {
    v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

impl CompanyForm {
    fn edit(s: &CompanySettings) -> Self {
        let industry = INDUSTRIES.iter().copied().find(|i| *i == s.industry).unwrap_or("기본");
        Self {
            editing: Some(s.name.clone()),
            name: s.name.clone(),
            industry,
            fixed: s.fixed_asset_codes.iter().cloned().collect::<Vec<_>>().join(", "),
            overrides: s
                .override_order
                .iter()
                .map(|code| format!("{code}={}", s.account_overrides[code]))
                .collect::<Vec<_>>()
                .join(", "),
            vehicle: s.vehicle_keywords.join(", "),
            vendor: s.vendor_keywords.join(", "),
            personal: s.personal_keywords.join(", "),
            card_deduction: s.card_deduction_eligible,
            ..Self::default()
        }
    }

    fn build(&self) -> Result<CompanySettings, String> {
        let mut overrides = Vec::new();
        for item in split(&self.overrides) {
            let Some((code, category)) = item.split_once('=') else {
                return Err(format!("계정 예외는 코드=열 형식이어야 합니다. 입력={item}"));
            };
            overrides.push((code.trim().to_string(), category.trim().to_string()));
        }
        CompanySettings::new(
            &self.name,
            self.industry,
            split(&self.fixed),
            overrides,
            split(&self.vehicle),
            split(&self.vendor),
            split(&self.personal),
            self.card_deduction,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputKind {
    Manual,
    Direct,
}

struct CompanyName {
    core: String,
    form: Option<&'static str>,
    office: Option<&'static str>,
}

impl CompanyName {
    fn from_label(label: &str) -> Self {
        const MARKERS: &[(&str, &str)] = &[
            ("주식회사", "주식회사"),
            ("(주)", "주식회사"),
            ("㈜", "주식회사"),
            ("（주）", "주식회사"),
            ("유한회사", "유한회사"),
            ("유한책임회사", "유한책임회사"),
            ("합자회사", "합자회사"),
            ("합명회사", "합명회사"),
            ("(본점)", "본점"),
            ("（본점）", "본점"),
            ("(지점)", "지점"),
            ("（지점）", "지점"),
        ];
        let compact: String = label.split_whitespace().collect();
        let mut core = compact.as_str();
        let (mut form, mut office) = (None, None);
        while let Some((rest, tag)) = MARKERS.iter().find_map(|&(marker, tag)| {
            core.strip_prefix(marker).or_else(|| core.strip_suffix(marker)).map(|rest| (rest, tag))
        }) {
            let field = if matches!(tag, "본점" | "지점") { &mut office } else { &mut form };
            if rest.is_empty() || field.replace(tag).is_some() {
                return Self { core: compact, form: None, office: None };
            }
            core = rest;
        }
        Self { core: core.to_owned(), form, office }
    }

    fn reconcile(&mut self, other: Self) -> bool {
        if self.core != other.core
            || self.form.zip(other.form).is_some_and(|(a, b)| a != b)
            || self.office.zip(other.office).is_some_and(|(a, b)| a != b)
        {
            return false;
        }
        self.form = self.form.or(other.form);
        self.office = self.office.or(other.office);
        true
    }
}

/// 처리한 결과와 그때의 파일·업체·설정(재처리 필요 판정용)
struct Processed {
    file: PathBuf,
    source_digest: [u8; 32],
    source_stale: bool,
    input_kind: InputKind,
    query_header: QueryHeader,
    /// 머리말 조회기간 밖의 거래가 있을 때의 안내. 그 거래를 빼고 저장하지 않는다.
    outside_range: Option<String>,
    manual_checks_confirmed: bool,
    /// 위하고 월계와 같다고 확인되지 않은 채 받은 원장. 과세기간을 바꿔도 결과에 남긴다. [VAT-D02]
    unmatched: bool,
    company: String,
    settings: CompanySettings,
    source: Vec<Transaction>,
    result: ProcessingResult,
}

impl Processed {
    fn load(file: PathBuf, settings: CompanySettings, input_kind: InputKind) -> Result<Self, String> {
        let bytes = std::fs::read(&file).map_err(|e| format!("매입매출장을 읽을 수 없습니다: {e}"))?;
        let source_digest = Sha256::digest(&bytes).into();
        let (source, query_header) = match input_kind {
            InputKind::Manual => vat::parse::parse_manual_workbook_bytes(&bytes)?,
            InputKind::Direct => (vat::parse::parse_workbook_bytes(&bytes)?, QueryHeader::default()),
        };
        let outside_range = outside_range(&source, &query_header);
        let result = vat::process_transactions(&source, &settings, None)?;
        Ok(Self {
            file,
            source_digest,
            source_stale: false,
            input_kind,
            query_header,
            outside_range,
            manual_checks_confirmed: false,
            unmatched: false,
            company: settings.name.clone(),
            settings,
            source,
            result,
        })
    }

    // Only check on an action: never read the user's ledger on every UI frame.
    fn verify_source(&mut self) -> Result<(), String> {
        if !self.source_stale && file_digest(&self.file).is_ok_and(|now| now == self.source_digest) {
            return Ok(());
        }
        self.source_stale = true;
        Err("매입매출장이 바뀌었거나 읽을 수 없습니다. 처리 시작을 다시 실행하세요.".into())
    }

    fn select_period(&mut self, period: vat::Period) -> Result<(), String> {
        self.verify_source()?;
        if self.result.period != Some(period) {
            self.result = vat::process_transactions(&self.source, &self.settings, Some(period))?;
            self.manual_checks_confirmed = false;
            self.note_unmatched();
        }
        Ok(())
    }

    fn mark_unmatched(&mut self) {
        self.unmatched = true;
        self.note_unmatched();
    }

    fn note_unmatched(&mut self) {
        if self.unmatched {
            let row = CheckRow {
                check: "위하고 월계 대조".into(),
                status: "확인 필요",
                expected: CheckValue::Empty,
                actual: CheckValue::Text("확인하지 못함".into()),
                difference: CheckValue::Empty,
                detail: "받은 거래의 건수·금액이 위하고 월계와 같은지 확인하지 못했습니다. 위하고 매입매출장의 합계와 비교하세요.".into(),
            };
            self.result.validation.insert(0, row);
        }
    }

    fn unmatched_message(&self) -> Option<String> {
        self.unmatched.then(|| format!(
            "거래 {}건을 받았지만 위하고 월계와 같은지 확인하지 못했습니다.\n자세한 기록을 보고 위하고 매입매출장의 합계와 비교하세요.",
            money(self.source.len().into())
        ))
    }

    fn range_error(&self) -> Option<String> {
        if self.outside_range.is_some() {
            return self.outside_range.clone();
        }
        let range = self.query_header.range?;
        let period = self.result.period?;
        (!period.covered_by(range)).then(|| format!(
            "원장 조회기간({} ~ {})이 {} 전체를 포함하지 않습니다. 기간 전체 원장을 다시 받거나 과세기간을 바꾸세요.",
            range.0, range.1, period.label()
        ))
    }

    fn pending_checks(&self) -> Vec<CheckRow> {
        let mut checks = Vec::new();
        if self.input_kind != InputKind::Manual || self.manual_checks_confirmed {
            return checks;
        }
        let mut owner = CompanyName::from_label(&self.company);
        for name in &self.query_header.companies {
            if !owner.reconcile(CompanyName::from_label(name)) {
                checks.push(CheckRow {
                    check: "업체명".into(),
                    status: "확인 필요",
                    expected: CheckValue::Text(self.company.clone()),
                    actual: CheckValue::Text(name.clone()),
                    difference: CheckValue::Empty,
                    detail: format!("원장 머리말의 업체 [{name}]와 선택한 업체 [{}]가 다릅니다.", self.company),
                });
            }
        }
        let unknown = if self.query_header.unreadable {
            Some(("조회기간을 읽지 못함", "머리말만으로는"))
        } else if self.query_header.range.is_none() {
            Some(("조회기간이 없음", "머리말에 조회기간이 없어 파일만으로는"))
        } else {
            None
        };
        if let Some((actual, why)) = unknown {
            checks.push(CheckRow {
                check: "조회기간".into(),
                status: "확인 필요",
                expected: CheckValue::Empty,
                actual: CheckValue::Text(actual.into()),
                difference: CheckValue::Empty,
                detail: format!("{actual}. {why} 선택한 과세기간 전체를 포함하는지 알 수 없습니다."),
            });
        }
        if !self.result.empty_months.is_empty() {
            let months = self.result.empty_months.join(", ");
            checks.push(CheckRow {
                check: "무거래 월".into(),
                status: "확인 필요",
                expected: CheckValue::Empty,
                actual: CheckValue::Text(months.clone()),
                difference: CheckValue::Empty,
                detail: format!("{months}: 매입·매출이 모두 0건입니다."),
            });
        }
        checks
    }

    fn pending_message(&self) -> Option<String> {
        Self::check_message(&self.pending_checks())
    }

    fn check_message(checks: &[CheckRow]) -> Option<String> {
        (!checks.is_empty()).then(|| checks.iter().map(|c| c.detail.as_str()).collect::<Vec<_>>().join("\n"))
    }

    fn confirm_manual_checks(&mut self, ask: impl FnOnce(&str) -> bool) -> Result<bool, String> {
        self.verify_source()?;
        if let Some(message) = self.range_error() {
            return Err(message);
        }
        let mut checks = self.pending_checks();
        if let Some(message) = Self::check_message(&checks) {
            if !ask(&message) {
                return Ok(false);
            }
            for check in &mut checks {
                check.status = "확인함";
            }
            self.result.validation.extend(checks);
            self.manual_checks_confirmed = true;
        }
        Ok(true)
    }

    fn export_to(&mut self, path: &Path) -> Result<(), String> {
        if let Some(message) = self.range_error().or_else(|| self.pending_message()) {
            return Err(message);
        }
        let bytes = vat::workbook_bytes(&self.result)?;
        self.verify_source()?;
        if crate::paths::same_file(path, &self.file) {
            return Err("매입매출장 원본과 다른 이름으로 저장하세요.".into());
        }
        vat::export::save_workbook_bytes(&bytes, path)
    }
}

fn outside_range(source: &[Transaction], header: &QueryHeader) -> Option<String> {
    let (from, to) = header.range?;
    let rows: Vec<_> = source.iter().filter(|t| t.date < from || t.date > to).collect();
    if rows.is_empty() {
        return None;
    }
    let mut shown: Vec<_> = rows.iter().take(3).map(|t| format!("{}행 {}", t.source_row, t.date)).collect();
    if rows.len() > shown.len() {
        shown.push("…".into());
    }
    Some(format!(
        "원장 조회기간({from} ~ {to}) 밖의 거래가 {}건 있습니다({}). 원장을 다시 받아 넣으세요.",
        rows.len(),
        shown.join(", ")
    ))
}

fn file_digest(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buf[..n]);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum View {
    #[default]
    Work,
    Result,
}

/// 위하고에서 받은 파일과 그때의 업체. 내용이 받은 그대로일 때만 받은 원장으로 다시 처리한다. [VAT-D07]
struct DirectSource {
    file: PathBuf,
    company: String,
    digest: Option<[u8; 32]>,
}

pub struct VatTab {
    view: View,
    store: SettingsStore,
    /// 업체 설정 파일에서 읽은 업체들. 설정을 바꾸는 곳과 처리 결과를 쓰는 동작 앞에서 다시 읽는다.
    companies: BTreeMap<String, CompanySettings>,
    company: String,
    file: Option<PathBuf>,
    direct_source: Option<DirectSource>,
    /// 사용자가 고른 과세기간. 같은 파일을 다시 처리해도 지키고, 새 파일이면 비운다. [VAT-D07]
    picked_period: Option<vat::Period>,
    /// 위하고 월계와 같다고 확인되지 않은 채 받은 파일. ‘처리 시작’으로 다시 처리해도 알린다.
    unmatched_file: Option<PathBuf>,
    processed: Option<Processed>,
    status: String,
    /// 제목 아래 결과 줄(받음·저장·문제)
    notice: Option<Notice>,
    form: Option<CompanyForm>,
    review: crate::vat_review::Dialog,
    wehago: Option<Wehago>,
    diagnose: crate::diagnose::Panel,
    fetch: fetch::Fetch,
}

impl Default for VatTab {
    fn default() -> Self {
        let mut tab = Self {
            view: View::default(),
            store: SettingsStore::new(crate::paths::companies_file()),
            companies: BTreeMap::new(),
            company: String::new(),
            file: None,
            direct_source: None,
            picked_period: None,
            unmatched_file: None,
            processed: None,
            status: "업체와 엑셀 파일을 선택하세요.".into(),
            notice: None,
            form: None,
            review: Default::default(),
            wehago: None,
            diagnose: Default::default(),
            fetch: fetch::Fetch::default(),
        };
        tab.refresh_companies();
        // 개발용 빌드에서만: 화면 시험 때 매입매출장을 미리 고른다(배포 빌드에는 없다).
        #[cfg(debug_assertions)]
        if let Some(p) = std::env::var_os("TAXASS_VAT_FILE") {
            tab.file = Some(PathBuf::from(p));
        }
        tab
    }
}

pub(crate) fn confirm(title: &str, text: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(text)
        .set_level(rfd::MessageLevel::Warning)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// 파이썬 `f"{Decimal:,}"`: 정수부에 쉼표
pub fn money(d: Decimal) -> String {
    let d = d.normalize();
    let text = d.abs().to_string();
    let (int, frac) = text.split_once('.').map_or((text.as_str(), ""), |(a, b)| (a, b));
    let mut out = String::new();
    if d.is_sign_negative() && !d.is_zero() {
        out.push('-');
    }
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    out
}

/// 업체 설정 비교: 계정 예외의 입력 순서는 보지 않는다(원본은 dict 비교).
fn same_settings(a: &CompanySettings, b: &CompanySettings) -> bool {
    a.to_json() == b.to_json() || {
        let mut x = a.clone();
        let mut y = b.clone();
        x.override_order.sort();
        y.override_order.sort();
        x == y
    }
}

impl VatTab {
    pub fn is_busy(&self) -> bool {
        self.fetch.wait.is_some() || self.review.is_busy()
    }

    fn refresh_companies(&mut self) {
        if let Err(e) = self.reload_companies() {
            self.notice = Notice::bad(e);
        }
    }

    fn reload_companies(&mut self) -> Result<(), String> {
        self.companies = self.store.load_all()?;
        if !self.companies.contains_key(&self.company) {
            self.company = self.companies.keys().next().cloned().unwrap_or_default();
        }
        Ok(())
    }

    /// 처리 뒤 파일·업체·업체 설정이 그대로인지(화면마다 부르므로 파일은 읽지 않는다)
    fn is_current(&self) -> bool {
        let Some(p) = &self.processed else { return false };
        let Some(current) = self.companies.get(&self.company) else { return false };
        !p.source_stale
            && Some(&p.file) == self.file.as_ref()
            && p.company == self.company
            && same_settings(&p.settings, current)
    }

    fn check_current(&mut self, action: &str) -> Result<(), String> {
        // 저장 창 전후, 과세기간을 바꿀 때마다 디스크에서 읽는다.
        self.reload_companies()?;
        if self.processed.is_none() {
            return Err("먼저 엑셀 파일을 처리하세요.".into());
        }
        if !self.is_current() {
            return Err(format!(
                "처리한 뒤 파일·업체·업체 설정이 바뀌었습니다. 처리 시작을 다시 실행한 뒤 {action}세요."
            ));
        }
        Ok(())
    }

    fn require_current(&mut self, action: &str) -> bool {
        if let Err(error) = self.check_current(action) {
            self.notice = Notice::bad(error);
            return false;
        }
        true
    }

    fn choose_file(&mut self, path: PathBuf) {
        let ok = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXCEL_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)));
        if !ok {
            self.notice = Notice::bad(".xlsx 또는 .xlsm 매입매출장을 선택하세요.");
            return;
        }
        self.notice = None;
        self.processed = None;
        self.picked_period = None;
        self.file = Some(path);
    }

    fn process(&mut self) {
        if self.company.is_empty() {
            self.notice = Notice::bad("업체 설정을 먼저 추가하고 선택하세요.");
            return;
        }
        let Some(file) = self.file.clone() else {
            self.notice = Notice::bad("매입매출장 엑셀을 선택하세요.");
            return;
        };
        let settings = self.settings_for_file(&file);
        let input_kind = self.input_kind(&file);
        self.process_file(file, settings, input_kind);
    }

    fn input_kind(&self, file: &Path) -> InputKind {
        let received = self.direct_source.as_ref().is_some_and(|d| {
            (d.file == file || crate::paths::same_file(&d.file, file))
                && d.digest.is_some()
                && file_digest(file).ok() == d.digest
        });
        if received { InputKind::Direct } else { InputKind::Manual }
    }

    fn settings_for_file(&self, file: &Path) -> Result<CompanySettings, String> {
        if let Some(DirectSource { file: source, company, .. }) = &self.direct_source
            && company != &self.company
            && (file == source || crate::paths::same_file(file, source))
        {
            return Err(format!(
                "이 매입매출장은 '{company}' 업체로 받은 파일입니다. 그 업체를 선택하거나 다른 원장을 고르세요."
            ));
        }
        self.store.get(&self.company)
    }

    fn process_file(&mut self, file: PathBuf, settings: Result<CompanySettings, String>, input_kind: InputKind) {
        self.processed = None;
        self.notice = None;
        let picked = self.picked_period;
        let loaded = settings.and_then(|s| {
            Processed::load(file.clone(), s, input_kind)
                .and_then(|mut p| {
                    if let Some(period) = picked.filter(|x| p.result.periods.contains(x)) {
                        p.select_period(period)?;
                    }
                    Ok(p)
                })
                .map_err(|e| format!("{e}\n위하고에서 다시 받거나 다른 엑셀을 골라 주세요."))
        });
        match loaded {
            Ok(mut p) => {
                if self.unmatched_file.as_ref().is_some_and(|f| *f == file || crate::paths::same_file(f, &file)) {
                    p.mark_unmatched();
                }
                // 화면의 '재처리 필요' 판단이 방금 읽은 설정과 같은 값을 보게 한다.
                self.companies.insert(p.company.clone(), p.settings.clone());
                self.processed = Some(p);
                self.update_status();
                self.warn_review();
            }
            Err(e) => {
                self.status = "처리하지 못했습니다. 이전 결과는 지웠습니다.".into();
                self.notice = Notice::bad(e);
            }
        }
    }

    fn change_period(&mut self, label: &str) {
        if !self.require_current("과세기간을 바꾸") {
            return;
        }
        let Some(p) = &mut self.processed else { return };
        let Some(period) = p.result.periods.iter().find(|x| x.label() == label).copied() else { return };
        match p.select_period(period) {
            Ok(()) => {
                self.picked_period = Some(period);
                self.notice = None;
                self.update_status();
                self.warn_review();
            }
            Err(e) => self.notice = Notice::bad(e),
        }
    }

    fn update_status(&mut self) {
        let Some(p) = &self.processed else { return };
        let r = &p.result;
        let in_period = r.rows.iter().filter(|x| x.in_period).count();
        self.status = format!(
            "{} · 업종 {} · 기간 안 {}건 · 불공 후보 {}건",
            r.period.map(|x| x.label()).unwrap_or_else(|| "과세기간 없음".into()),
            r.profile.name,
            money(Decimal::from(in_period)),
            money(Decimal::from(r.candidates.len()))
        );
    }

    /// 업종에 맞지 않는 상품·원재료 계정이 있으면 알리고, 의도한 계정이면 계정 예외로 추가하게 한다.
    fn warn_review(&mut self) {
        let Some(p) = &self.processed else { return };
        let r = &p.result;
        if r.review.is_empty() {
            return;
        }
        let codes: std::collections::BTreeSet<String> =
            r.review.iter().map(|&i| r.rows[i].t.account_code.trim().to_string()).collect();
        let codes: Vec<String> = codes.into_iter().collect();
        let add = confirm(
            "구분요망",
            &format!(
                "{} 업종에 맞지 않는 계정 {} 매입이 {}건 있습니다. 계정과목 구분이 잘못되었을 수 있습니다.\n\
                 저장한 엑셀의 구분요망 시트에서 확인하세요.\n\n\
                 의도한 계정이면 '예'를 누르세요. 업체 설정의 계정 예외에 {}을(를) 넣은 설정 수정 창을 엽니다. \
                 저장하면 바로 다시 처리합니다.",
                r.profile.name,
                codes.join(", "),
                money(Decimal::from(r.review.len())),
                codes.iter().map(|c| format!("{c}=기타")).collect::<Vec<_>>().join(", ")
            ),
        );
        if !add {
            return;
        }
        let mut form = CompanyForm::edit(&p.settings);
        let extra: Vec<String> = codes.iter().map(|c| format!("{c}=기타")).collect();
        form.overrides = split(&form.overrides).into_iter().chain(extra).collect::<Vec<_>>().join(", ");
        form.reprocess = true;
        form.note = format!(
            "계정 예외에 {}을(를) 넣었습니다. 기타가 아닌 열(예: {})로 넣으려면 = 뒤를 바꾸세요.",
            codes.iter().map(|c| format!("{c}=기타")).collect::<Vec<_>>().join(", "),
            r.profile.first_label
        );
        self.form = Some(form);
    }

    fn delete_company(&mut self) {
        let name = self.company.clone();
        if name.is_empty() || !confirm("업체 설정 삭제", &format!("{name} 업체 설정을 삭제할까요?")) {
            return;
        }
        self.notice = None;
        match self.store.delete(&name) {
            Ok(()) => self.refresh_companies(),
            Err(e) => self.notice = Notice::bad(e),
        }
    }

    /// 원본 Tally 등 다른 곳의 companies.json에서 업체 설정을 가져온다.
    fn import_companies(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("가져올 업체 설정 파일(companies.json) 선택")
            .add_filter("업체 설정", &["json"])
            .pick_file()
        else {
            return;
        };
        match self.store.import(&path) {
            Ok((added, skipped)) => {
                let mut text = format!("업체 설정 {}개를 가져왔습니다.", added.len());
                if !added.is_empty() {
                    text.push_str(&format!("\n{}", added.join(", ")));
                }
                if !skipped.is_empty() {
                    text.push_str(&format!(
                        "\n이미 있는 업체 {}개는 그대로 두었습니다.\n{}",
                        skipped.len(),
                        skipped.join(", ")
                    ));
                }
                self.notice = Notice::ok(text);
                self.refresh_companies();
            }
            Err(e) => self.notice = Notice::bad(e),
        }
    }

    fn save(&mut self) {
        if !self.require_current("저장하") {
            return;
        }
        let Some(p) = &mut self.processed else { return };
        match p.confirm_manual_checks(|message| {
            confirm(
                "수동 원장 확인",
                &format!("{message}\n\n원본에서 위 항목을 확인했으면 '예'를 눌러 저장을 계속하세요."),
            )
        }) {
            Ok(true) => {}
            Ok(false) => return,
            Err(message) => {
                self.notice = Notice::bad(message);
                return;
            }
        }
        if !p.result.validation_passed
            && !confirm(
                "검산 실패",
                "미집계 유형·미분류 등 검산 실패 항목이 있습니다. 실패 상태를 포함한 검토용 엑셀을 저장할까요?",
            )
        {
            return;
        }
        let period = p.result.period.map(|x| x.label().replace(' ', "_")).unwrap_or_else(|| "기간없음".into());
        let mut dialog = rfd::FileDialog::new()
            .set_title("결과 엑셀 저장")
            .add_filter("Excel 통합 문서", &["xlsx"])
            .set_file_name(format!("{}_{period}_부가세_집계.xlsx", crate::paths::file_name_part(&self.company)));
        if let Some(dir) = crate::paths::save_dir(&p.file) {
            dialog = dialog.set_directory(dir);
        }
        let Some(mut path) = dialog.save_file() else { return };
        if path.extension().is_none() {
            path.set_extension("xlsx");
        }
        // The source and external settings may have changed while the native save dialog was open.
        if !self.require_current("저장하") {
            return;
        }
        let Some(p) = self.processed.as_mut() else { return };
        match p.export_to(&path) {
            Ok(()) => self.notice = Notice::ok(format!("결과 엑셀을 저장했습니다.  {}", path.display())),
            Err(e) => self.notice = Notice::bad(format!("결과 엑셀을 저장하지 못했습니다. {e}")),
        }
    }

    /// 신고서와 비교할 지금 화면의 결과. 저장한 엑셀과 같은 양식으로 만들어 같은 계산으로 읽는다. [VAT-D06]
    /// 저장할 때와 같은 확인을 거친다.
    fn return_source(&mut self) -> Result<crate::vat_review::Source, String> {
        let current = self.is_current();
        let p = self.processed.as_mut().filter(|_| current).ok_or(
            "먼저 이 업체의 매입매출장을 받아 처리하세요. 저장해 둔 결과 엑셀은 신고서 PDF와 대조할 수 있습니다.",
        )?;
        let asked = p.confirm_manual_checks(|message| {
            confirm(
                "수동 원장 확인",
                &format!("{message}\n\n원본에서 위 항목을 확인했으면 '예'를 눌러 대조를 계속하세요."),
            )
        })?;
        if !asked {
            return Err("수동 원장 확인을 마치지 않아 대조하지 않았습니다.".into());
        }
        let period = p.result.period.ok_or("과세기간을 고르세요.")?;
        Ok(crate::vat_review::Source {
            company: p.company.clone(),
            period: period.label(),
            dates: period.dates().ok_or("과세기간을 확인하세요.")?,
            xlsx: vat::workbook_bytes(&p.result)?,
        })
    }

    fn start_review(&mut self) {
        let source = self.return_source();
        self.review.start(source);
    }

    /// 처리한 업체와 과세기간. 다시 처리해야 하면 None이다.
    fn result_key(&self) -> Option<(String, String)> {
        let p = self.processed.as_ref().filter(|_| self.is_current())?;
        Some((p.company.clone(), p.result.period?.label()))
    }

    pub fn tabs(&mut self, ui: &mut egui::Ui) {
        crate::shell::tabs(ui, &mut self.view, &[(View::Work, "자료 받기·처리"), (View::Result, "결과 요약")]);
    }

    /// 받기와 신고서 조회의 소식 처리. 화면이 보이지 않아도 부른다. [EXT-D14]
    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.fetch.wait.is_some() {
            self.poll_fetch(ctx);
        }
        if self.review.is_busy()
            && let Some(w) = &self.wehago
        {
            self.review.tick(ctx, w);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self.review.open
            && let Some(first) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()))
        {
            self.choose_file(first);
        }
        if self.fetch.wait.is_none() {
            self.form_ui(&ctx);
        }
        let wehago = self.wehago().clone();
        if self.review.is_stale(self.result_key()) {
            self.review.close(&wehago.link);
        }
        if self.review.show(&ctx, &wehago) {
            self.start_review();
        }
        self.wehago();
        self.poll_fetch(&ctx);

        ui.add_space(6.0);
        self.notices_ui(ui);
        match self.view {
            View::Work => self.input_ui(ui),
            View::Result => self.period_ui(ui),
        }
        ui.add_space(6.0);
        self.status_ui(ui);
        ui.separator();
        match self.view {
            View::Work => self.log_ui(ui),
            View::Result => self.result_ui(ui),
        }
    }

    /// 결과 줄과, 받은 원장을 쓰는 동안 계속 남는 월계 경고
    fn notices_ui(&mut self, ui: &mut egui::Ui) {
        if self.notice.as_ref().is_some_and(|n| n.ui(ui)) {
            self.start_fetch();
        }
        let unmatched = self.processed.as_ref().and_then(Processed::unmatched_message).and_then(Notice::bad);
        if unmatched.is_some_and(|n| Notice { again: true, ..n }.ui(ui)) {
            self.start_fetch();
        }
    }

    fn input_ui(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).fill(Color32::WHITE).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new("vat-input").num_columns(3).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("업체");
                let mut picked = self.company.clone();
                let can_choose = self.fetch.wait.is_none();
                ui.add_enabled_ui(can_choose, |ui| {
                    egui::ComboBox::from_id_salt("vat-company")
                        .width(320.0)
                        .selected_text(if picked.is_empty() {
                            "업체 설정을 추가하세요".to_string()
                        } else {
                            picked.clone()
                        })
                        .show_ui(ui, |ui| {
                            for c in self.companies.keys() {
                                ui.selectable_value(&mut picked, c.clone(), c);
                            }
                        });
                });
                if picked != self.company {
                    self.notice = None;
                    self.company = picked;
                }
                ui.add_enabled_ui(can_choose, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("새 업체").clicked() {
                            self.new_company();
                        }
                        let has = !self.company.is_empty();
                        if ui.add_enabled(has, egui::Button::new("설정 수정")).clicked() {
                            match self.store.get(&self.company) {
                                Ok(s) => self.form = Some(CompanyForm::edit(&s)),
                                Err(e) => self.notice = Notice::bad(e),
                            }
                        }
                        if ui.add_enabled(has, egui::Button::new("삭제")).clicked() {
                            self.delete_company();
                        }
                        if ui
                            .button("설정 가져오기")
                            .on_hover_text("예전 Tally의 data/companies.json에서 업체 설정을 가져옵니다")
                            .clicked()
                        {
                            self.import_companies();
                        }
                    });
                });
                ui.end_row();

                if let Some(p) = &self.file {
                    ui.label("매입매출장");
                    ui.label(RichText::new(file_name(p)).strong().color(style::ACCENT));
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            self.intake_buttons(ui);
            ui.add_space(4.0);
            self.fetch_ui(ui);
            if self.processed.is_some() {
                ui.add_space(6.0);
                self.period_ui(ui);
            }
        });
    }

    /// 다음에 누를 단추 하나만 파랗게 앞에 둔다: 파일이 없으면 받기, 있으면 처리 시작.
    fn intake_buttons(&mut self, ui: &mut egui::Ui) {
        let ready = self.file.is_some();
        ui.horizontal(|ui| {
            if ready && ui.add(crate::widgets::main_button("처리 시작")).clicked() {
                self.process();
            }
            let name = "위하고에서 받기";
            let receive = if ready { egui::Button::new(name) } else { crate::widgets::main_button(name) };
            if self.fetch.wait.is_some() {
                if ui.button("멈추기").clicked() {
                    self.stop_fetch();
                }
            } else if ui
                .add(receive)
                .on_hover_text("크롬의 위하고 회계 메인화면(기수 표시)에서 매입매출장을 받습니다")
                .clicked()
            {
                self.start_fetch();
            }
            if !ready {
                ui.label(RichText::new("또는 엑셀을 끌어 놓기").color(style::MUTED));
            }
            if ui.button("엑셀 선택").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .set_title("매입매출장 선택")
                    .add_filter("Excel 통합 문서", &EXCEL_EXTENSIONS)
                    .pick_file()
            {
                self.choose_file(p);
            }
            if !ready && self.fetch.wait.is_none() {
                ui.label(RichText::new("파일이 들어오면 ‘처리 시작’이 나옵니다").small().color(style::MUTED));
            }
        });
    }

    fn period_ui(&mut self, ui: &mut egui::Ui) {
        let Some(p) = &self.processed else { return };
        let mut chosen: Option<String> = None;
        ui.horizontal(|ui| {
            ui.label("과세기간");
            let current = p.result.period.map(|x| x.label()).unwrap_or_default();
            egui::ComboBox::from_id_salt("vat-period").width(240.0).selected_text(current.clone()).show_ui(ui, |ui| {
                for period in &p.result.periods {
                    let label = period.label();
                    if ui.selectable_label(label == current, &label).clicked() && label != current {
                        chosen = Some(label);
                    }
                }
            });
        });
        if self.view == View::Work {
            ui.label(RichText::new("기본 과세기간은 원장의 마지막 거래월 기준입니다. 검산 완료는 기말까지 자료가 모두 수집됐다는 뜻이 아닙니다.").small().color(style::MUTED));
        }
        if let Some(label) = chosen {
            self.change_period(&label);
        }
    }

    fn status_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (banner, color) = match &self.processed {
                None => ("아직 처리한 결과가 없습니다.", style::MUTED),
                Some(_) if !self.is_current() => ("재처리 필요", style::ERROR),
                Some(p) if p.range_error().is_some() => ("조회기간 불일치 · 저장 불가", style::ERROR),
                Some(p) if p.pending_message().is_some() && !p.result.validation_passed => {
                    ("검산 실패 · 수동 원장 확인 필요", style::ERROR)
                }
                Some(p) if p.pending_message().is_some() => ("수동 원장 확인 필요", style::ERROR),
                Some(p) if p.result.validation_passed => ("검산 완료", style::OK),
                Some(_) => ("검산 실패", style::ERROR),
            };
            ui.label(RichText::new(banner).strong().color(color));
            ui.label(RichText::new(&self.status).color(style::MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let save = egui::Button::new(RichText::new("결과 엑셀 저장").strong().color(Color32::WHITE))
                    .fill(style::ACCENT);
                if ui.add_enabled(self.processed.is_some(), save).clicked() {
                    self.save();
                }
                if ui.button("신고서 대조").clicked() {
                    self.start_review();
                }
            });
        });
        if self.processed.is_some() && !self.is_current() {
            ui.label(
                RichText::new("파일·업체·업체 설정이 바뀌었습니다. 처리 시작을 다시 실행하세요.")
                    .small()
                    .color(style::ERROR),
            );
        }
    }

    fn result_ui(&self, ui: &mut egui::Ui) {
        let Some(p) = &self.processed else {
            ui.label(
                RichText::new(
                    "원본 파일은 이 PC에서만 처리되며 서버나 외부 API로 전송되지 않습니다. \
                     불공·의제·공통 안분·경감·예정·가산세 등은 저장한 엑셀의 녹색 칸에 입력하세요.",
                )
                .color(style::MUTED),
            );
            return;
        };
        let r = &p.result;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 16.0;
            ui.style_mut().text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
            let wide = ui.available_width() >= RESULT_WIDE;
            egui::Frame::new()
                .fill(Color32::WHITE)
                .stroke(egui::Stroke::new(1.0, style::LINE))
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // 넓은 창에서는 합계를 두 단으로 나눠 스크롤 없이 보이게 한다.
            let rows = |blocks: &[(&'static str, Vec<vat::core::Column>)]| blocks.iter().map(|(_, c)| c.len() + 1).sum::<usize>();
            let half = if !wide {
                r.layout.len()
            } else {
                (1..=r.layout.len())
                    .min_by_key(|&n| rows(&r.layout[..n]).max(rows(&r.layout[n..])))
                    .unwrap_or(0)
            };
            let parts: Vec<_> = [&r.layout[..half], &r.layout[half..]].into_iter().filter(|b| !b.is_empty()).collect();
            ui.spacing_mut().item_spacing.x = 18.0;
            ui.columns(parts.len() + 1, |cols| {
              for (n, blocks) in parts.iter().enumerate() {
                let left = &mut cols[n];
                let (mut heads, mut row) = (vec![], 0);
                for (i, (_, columns)) in blocks.iter().enumerate() {
                    if i > 0 {
                        row += 1;
                    }
                    heads.push(row);
                    row += 1 + columns.len();
                }
                let mut lines = vec![];
                let grid = summary_grid(("vat-blocks", n), heads).show(left, |ui| {
                    for (i, (block, columns)) in blocks.iter().enumerate() {
                        if i > 0 {
                            ui.allocate_space(egui::vec2(1.0, 4.0));
                            ui.end_row();
                        }
                        let names = if columns.iter().all(|c| c.kind == "amount") {
                            ["", "합계금액", ""]
                        } else {
                            ["매수", "공급가액", "세액"]
                        };
                        ui.label(RichText::new(block_title(block)).strong());
                        for name in names {
                            right_head(ui, name);
                        }
                        ui.end_row();
                        for column in columns {
                            let labels: Vec<String> = if column.sum_of.is_empty() {
                                vec![column.label.clone()]
                            } else {
                                column.sum_of.clone()
                            };
                            let bold = !column.sum_of.is_empty();
                            let text = |s: String| if bold { RichText::new(s).strong() } else { RichText::new(s) };
                            let label = ui.label(text(format!("  {}", column.label)));
                            if bold {
                                lines.push(label.rect.top() - 1.0);
                            }
                            let right = |ui: &mut egui::Ui, s: String| {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(text(s))
                                });
                            };
                            if column.kind == "amount" {
                                right(ui, String::new());
                                right(ui, money(cell_total(&r.cells, block, &labels, "total")));
                                right(ui, String::new());
                            } else {
                                right(ui, money(cell_total(&r.cells, block, &labels, "count")));
                                right(ui, money(cell_total(&r.cells, block, &labels, "supply")));
                                right(ui, money(cell_total(&r.cells, block, &labels, "tax")));
                            }
                            ui.end_row();
                        }
                    }
                });
                for y in lines {
                    left.painter().hline(grid.response.rect.x_range(), y, egui::Stroke::new(1.0, style::LINE));
                }
              }
                let right_col = &mut cols[parts.len()];
                summary_grid("vat-summary", vec![0]).show(right_col, |ui| {
                    ui.label(RichText::new("요약").strong());
                    right_head(ui, "공급가액");
                    right_head(ui, "세액");
                    ui.end_row();
                    for row in &r.summary {
                        let bold = ["purchase", "taxable", "final", "payable"].contains(&row.key);
                        let text = |s: String| if bold { RichText::new(s).strong() } else { RichText::new(s) };
                        ui.label(text(row.label.to_string()));
                        for v in [row.supply, row.tax] {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(text(v.map(money).unwrap_or_default()))
                            });
                        }
                        ui.end_row();
                    }
                });
                right_col.label(
                    RichText::new("입력 칸은 0으로 계산했습니다. 최종 금액은 저장한 엑셀에서 확인하세요.")
                        .small()
                        .color(style::MUTED),
                );
                if r.settings.card_deduction_eligible {
                    right_col.label(
                        RichText::new("카드공제는 연 1,000만원까지입니다. 올해 앞선 신고에서 받은 카드공제가 있으면 저장한 엑셀의 요약 맨 아래 ‘올해 이미 받은 카드공제’ 칸에 입력하세요.")
                            .small()
                            .color(style::ERROR),
                    );
                }
                right_col.add_space(10.0);
                right_col.label(RichText::new("검산").strong());
                if let Some(message) = p.range_error() {
                    right_col.label(RichText::new(format!("[저장 불가] {message}")).small().color(style::ERROR));
                }
                if let Some(message) = p.pending_message() {
                    right_col.label(RichText::new(format!("[확인 필요] {message}")).small().color(style::ERROR));
                }
                for c in &r.validation {
                    let color = match c.status {
                        "통과" => style::OK,
                        "실패" | "확인 필요" => style::ERROR,
                        _ => style::MUTED,
                    };
                    let actual = match &c.actual {
                        vat::core::CheckValue::Dec(d) => money(*d),
                        other => other.display(),
                    };
                    let mut line = format!("[{}] {}: {actual}", c.status, c.check);
                    if !c.detail.is_empty() {
                        line.push_str(&format!(" · {}", c.detail));
                    }
                    right_col.label(RichText::new(line).small().color(color));
                }
            });
            });
        });
    }

    /// 전에 읽어 둔 상호는 그 사이 업체를 바꿨을 수 있어 버리고 다시 묻는다.
    fn new_company(&mut self) {
        self.wehago().link.look_again();
        self.form = Some(CompanyForm { await_name: true, ..CompanyForm::default() });
    }

    fn fill_open_company(&mut self, ctx: &egui::Context) {
        let Some((form, w)) = self.form.as_mut().filter(|f| f.await_name).zip(self.wehago.as_ref()) else { return };
        match w.link.screen(Want::Ledger) {
            // 연도가 있으면 인사 메인화면이다. 부가세는 회계 메인화면에서만 받는다.
            Screen::Open(open) if open.year.is_none() => {
                form.name = open.company;
                form.await_name = false;
            }
            _ => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
        }
    }

    fn form_ui(&mut self, ctx: &egui::Context) {
        self.fill_open_company(ctx);
        let Some(form) = &mut self.form else { return };
        let mut close: Option<bool> = None;
        egui::Modal::new(egui::Id::unique("vat-company-form")).show(ctx, |ui| {
            ui.set_width(560.0);
            let title = if form.editing.is_some() { "업체 설정 수정" } else { "새 업체 설정" };
            ui.label(RichText::new(title).size(17.0).strong());
            if !form.error.is_empty() {
                widgets::strip(ui, Some(false), &form.error, None);
            }
            if !form.note.is_empty() {
                ui.label(RichText::new(&form.note).color(style::ACCENT));
            }
            ui.add_space(6.0);
            egui::Grid::new("vat-form").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("업체명");
                let before = form.name.clone();
                hangul_edit(ui, egui::TextEdit::singleline(&mut form.name).desired_width(360.0));
                form.await_name &= form.name == before;
                ui.end_row();
                ui.label("업종");
                egui::ComboBox::from_id_salt("vat-industry").selected_text(form.industry).show_ui(ui, |ui| {
                    for i in INDUSTRIES {
                        ui.selectable_value(&mut form.industry, i, i);
                    }
                });
                ui.end_row();
                for (label, value, hangul) in [
                    ("고정자산 계정코드 · 쉼표 구분", &mut form.fixed, false),
                    ("계정 예외 · 예: 899=도급", &mut form.overrides, false),
                    ("불공 후보 차량 키워드", &mut form.vehicle, true),
                    ("불공 후보 거래처 키워드", &mut form.vendor, true),
                    ("불공 후보 사업 무관 키워드", &mut form.personal, true),
                ] {
                    ui.label(label);
                    let edit = egui::TextEdit::singleline(value).desired_width(360.0);
                    if hangul {
                        hangul_edit(ui, edit);
                    } else {
                        ui.add(edit);
                    }
                    ui.end_row();
                }
                ui.label("");
                ui.checkbox(
                    &mut form.card_deduction,
                    "카드매출 세액공제 대상 · 과세 결제 합계의 13/1000, 연 1,000만원·납부세액 한도",
                );
                ui.end_row();
                ui.label("");
                ui.label(
                    RichText::new("법인과 직전연도 공급가액 10억원 초과 개인사업자는 대상이 아닙니다.")
                        .small()
                        .color(style::MUTED),
                );
                ui.end_row();
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ok =
                        egui::Button::new(RichText::new("저장").strong().color(Color32::WHITE)).fill(style::ACCENT);
                    if ui.add(ok).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        close = Some(true);
                    }
                    if ui.button("취소").clicked() {
                        close = Some(false);
                    }
                });
            });
        });
        match close {
            Some(true) => match form.build() {
                Ok(settings) => {
                    let saved = match &form.editing {
                        Some(old) => self.store.replace(old, &settings),
                        None if self.companies.contains_key(&settings.name) => {
                            Err(format!("같은 이름의 업체 설정이 이미 있습니다. 업체명={}", settings.name))
                        }
                        None => self.store.save(&settings),
                    };
                    if let Err(e) = saved {
                        form.error = e;
                        return;
                    }
                    self.notice = None;
                    let reprocess = form.reprocess;
                    self.form = None;
                    self.refresh_companies();
                    self.company = settings.name;
                    if reprocess {
                        self.process();
                    }
                }
                Err(e) => form.error = e,
            },
            Some(false) => self.form = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Give both real workbooks the same ZIP length, without changing their worksheet content.
    fn padded_xlsx(bytes: &[u8], size: usize) -> Vec<u8> {
        let mut out = bytes.to_vec();
        let n = out.len();
        assert_eq!(&out[n - 22..n - 18], b"PK\x05\x06");
        assert_eq!(&out[n - 2..], &[0, 0]);
        out[n - 2..].copy_from_slice(&u16::try_from(size - n).unwrap().to_le_bytes());
        out.resize(size, 32);
        out
    }

    #[test]
    fn same_path_replaced_workbook_cannot_export_or_change_period() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("매입매출장.xlsx");
        let dest = dir.path().join("결과.xlsx");
        let a = include_bytes!("../../vat/tests/fixtures/ledger_0_기본.xlsx");
        let b = include_bytes!("../../vat/tests/fixtures/ledger_1_건설.xlsx");
        let size = a.len().max(b.len());
        fs::write(&input, padded_xlsx(a, size)).unwrap();
        let settings = CompanyForm { name: "가상".into(), ..CompanyForm::default() }.build().unwrap();
        let mut review = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
        let mut other_review = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
        let period = review.result.periods[0];
        review.select_period(period).unwrap();
        review.export_to(&dest).unwrap();
        let written = fs::read(&dest).unwrap();
        let old = fs::metadata(&input).unwrap().modified().unwrap();
        fs::write(&input, padded_xlsx(b, size)).unwrap();
        fs::File::options()
            .write(true)
            .open(&input)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old))
            .unwrap();
        assert_eq!(fs::metadata(&input).unwrap().modified().unwrap(), old);
        let exported = review.export_to(&dest);
        let switched = other_review.select_period(period);
        assert!(exported.is_err() && switched.is_err(), "원장 교체 뒤 저장·기간 변경 결과: {exported:?}, {switched:?}");
        assert_eq!(fs::read(&dest).unwrap(), written);
        let mut updated = Processed::load(input.clone(), settings, InputKind::Manual).unwrap();
        assert_ne!(updated.source, review.source);
        updated.export_to(&dest).unwrap();
        // Compare the actual worksheet XML, not a timestamp in the ZIP.
        fn sheet(bytes: Vec<u8>) -> String {
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
            let mut out = String::new();
            archive.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut out).unwrap();
            out
        }
        assert_ne!(sheet(fs::read(dest).unwrap()), sheet(written));
        fs::remove_file(input).unwrap();
        assert!(updated.select_period(period).is_err());
    }

    fn synthetic_ledger(path: &Path, heading: &str, dates: &[&str]) {
        let mut book = rust_xlsxwriter::Workbook::new();
        let note = book.add_worksheet();
        note.write_string(0, 0, "조회기간: 1999.01.01 ~ 1999.02.01").unwrap();
        note.write_string(1, 0, "회사명: B").unwrap();
        let ws = book.add_worksheet();
        let header_row = heading.lines().count() as u32;
        for (row, line) in heading.lines().enumerate() {
            for (col, cell) in line.split('\t').enumerate() {
                ws.write_string(row as u32, col as u16, cell).unwrap();
            }
        }
        for (col, item) in vat::parse::REQUIRED_COLUMNS.iter().enumerate() {
            ws.write_string(header_row, col as u16, if *item == "계정코드" { "Code" } else { item }).unwrap();
        }
        for (i, date) in dates.iter().enumerate() {
            let row = ["매출", date, "가상거래처", "품목", "0", "0", "0", "11.과세", "40100", "상품매출", "", ""];
            for (col, value) in row.into_iter().enumerate() {
                ws.write_string(header_row + 1 + i as u32, col as u16, value).unwrap();
            }
        }
        book.save(path).unwrap();
    }

    #[test]
    fn manual_missing_month_does_not_export_without_consent() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("입력.xlsx");
        let dest = dir.path().join("출력.xlsx");
        synthetic_ledger(&input, "조회기간: 2026.04.01 ~ 2026.06.30", &["2026-04-02", "2026-05-03"]);
        let settings = CompanySettings::basic("가상", "기본").unwrap();
        let mut p = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
        assert!(p.result.validation_passed);
        let err = p.export_to(&dest).expect_err("6월 거래 누락은 금액 검산과 별도로 확인해야 한다");
        assert!(err.contains("2026-06") && !dest.exists());
        assert!(!p.confirm_manual_checks(|_| false).unwrap());
        assert!(p.export_to(&dest).is_err());
        assert!(p.confirm_manual_checks(|message| message.contains("2026-06")).unwrap());
        p.export_to(&dest).unwrap();
        let grids = vat::parse::read_grids(&dest).unwrap();
        let checks = grids.iter().find(|sheet| sheet.name == "검산").unwrap();
        let string = |label: &str| vat::parse::Value::Str(label.into());
        assert!(checks.rows.iter().any(|row| row.contains(&string("무거래 월"))
            && row.contains(&string("확인함"))
            && row.contains(&string("2026-06"))));
        assert!(p.confirm_manual_checks(|_| panic!("같은 입력·기간에서 재확인")).unwrap());
        let quarter = p.result.period.unwrap();
        p.select_period(vat::Period { kind: "확정6", ..quarter }).unwrap();
        p.select_period(quarter).unwrap();
        assert!(p.export_to(&dest).unwrap_err().contains("2026-06"));
        assert!(p.confirm_manual_checks(|_| true).unwrap());
        synthetic_ledger(&input, "조회기간: 2026.04.01 ~ 2026.06.30", &["2026-04-03", "2026-05-04"]);
        assert!(p.export_to(&dest).unwrap_err().contains("다시"));
        let mut fresh = Processed::load(input, settings, InputKind::Manual).unwrap();
        assert!(fresh.export_to(&dest).unwrap_err().contains("2026-06"));
    }

    #[test]
    fn manual_period_compares_full_days_and_only_the_transaction_sheet_heading() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("입력.xlsx");
        let dest = dir.path().join("출력.xlsx");
        let dates = ["2026-04-02", "2026-05-03", "2026-06-04"];
        let settings = CompanySettings::basic("가상", "기본").unwrap();
        for heading in [
            "조회기간 : 2026.04.02 ~ 2026.06.30",
            "기간: 2026-04-01 ~ 2026-06-29",
            "회사명: 가상 | 조회기간: 20260401 ~ 20260629",
            "기간 : 2026년 01월 01일 ~ 2026년 06월 29일",
            "기간 2026년 1기 확정\n조회기간: 2026.04.01 ~ 2026.06.29",
            "조회기간: 2026.04.01 ~ 2026.06.29\n기간 2026년 1기 확정",
        ] {
            synthetic_ledger(&input, heading, &dates);
            let mut p = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
            assert!(p.export_to(&dest).unwrap_err().contains("조회기간") && !dest.exists());
            assert!(p.confirm_manual_checks(|_| panic!("짧은 조회기간을 확인으로 우회")).is_err());
        }
        for heading in [
            "기간: 2026.06.30 ~ 2026.01.01",
            "기간 2026년 1기 확정 | 조회기간: 2026.01.01~2026.06.30 | 기간: 2026.01.02~2026.06.30",
        ] {
            synthetic_ledger(&input, heading, &dates);
            assert!(
                Processed::load(input.clone(), settings.clone(), InputKind::Manual).err().unwrap().contains("조회기간")
            );
        }
        for heading in [
            "기간 : 2026년 01월 01일 ~ 2026년 06월 30일",
            "기간 : 2026.01.01 ~ 2026.06.30",
            "기간 : 2026/01/01~2026/06/30",
            "기간\t2026.01.01\t~\t2026.06.30",
            "조회기간 : 2026.04.01 ~ 2026.06.30",
            "회사명: 가상 | 조회기간: 20260401 ~ 20260630",
        ] {
            synthetic_ledger(&input, heading, &dates);
            let mut p = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
            assert!(p.confirm_manual_checks(|_| panic!("금액 0이지만 매월 거래가 있음")).unwrap());
            p.export_to(&dest).unwrap();
        }
    }

    #[test]
    fn a_row_outside_the_heading_range_blocks_the_export() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("입력.xlsx");
        let dest = dir.path().join("출력.xlsx");
        let settings = CompanySettings::basic("가상", "기본").unwrap();
        let heading = "조회기간: 2026.04.01 ~ 2026.06.30";
        let load = |heading: &str, extra: &[&str], kind| {
            let dates = [&["2026-04-01", "2026-05-03", "2026-06-30"], extra].concat();
            synthetic_ledger(&input, heading, &dates);
            Processed::load(input.clone(), settings.clone(), kind).unwrap()
        };
        for date in ["2026-03-31", "2026-07-01", "2025-05-03", "2027-05-03"] {
            let mut p = load(heading, &[date], InputKind::Manual);
            let quarter = p.result.periods.iter().find(|q| q.label() == "2026년 1기 확정").copied().unwrap();
            p.select_period(quarter).unwrap();
            let err = p.export_to(&dest).unwrap_err();
            assert!(err.contains("밖의 거래가 1건") && err.contains(&format!("6행 {date}")), "{err}");
            assert!(p.confirm_manual_checks(|_| panic!("기간 밖 거래를 확인으로 우회")).is_err());
            assert!(!dest.exists());
        }
        let many = load(heading, &["2026-07-01", "2026-07-02", "2026-07-03", "2026-07-04"], InputKind::Manual);
        let err = many.range_error().unwrap();
        assert!(err.contains("4건") && err.contains('…') && !err.contains("2026-07-04"), "{err}");
        // 조회기간 안이면 다른 과세기간의 거래가 있어도 저장된다.
        let mut year = load("조회기간: 2026.01.01 ~ 2026.12.31", &["2026-07-01", "2026-12-31"], InputKind::Manual);
        let quarter = year.result.periods.iter().find(|q| q.label() == "2026년 1기 확정").copied().unwrap();
        year.select_period(quarter).unwrap();
        assert!(year.confirm_manual_checks(|_| true).unwrap());
        year.export_to(&dest).unwrap();
        assert!(load(heading, &["2026-07-01"], InputKind::Direct).range_error().is_none());
    }

    #[test]
    fn manual_company_mismatch_shares_one_confirmation_with_period_and_records_it() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("입력.xlsx");
        let dest = dir.path().join("출력.xlsx");
        let dates = ["2026-04-02", "2026-05-03", "2026-06-04"];
        synthetic_ledger(&input, "회사명：\tB", &dates);
        let settings = CompanySettings::basic("A", "기본").unwrap();
        let mut p = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
        std::fs::write(&dest, b"previous").unwrap();
        assert!(
            !p.confirm_manual_checks(|msg| {
                assert!(
                    msg.contains("업체") && msg.contains("A") && msg.contains("B") && msg.contains("조회기간이 없음")
                );
                false
            })
            .unwrap()
        );
        assert!(p.export_to(&dest).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"previous");
        assert!(p.confirm_manual_checks(|_| true).unwrap());
        assert!(p.confirm_manual_checks(|_| panic!("같은 원장·업체·기간에서 두 번 확인")).unwrap());
        p.export_to(&dest).unwrap();
        let grids = vat::parse::read_grids(&dest).unwrap();
        let checks = grids.iter().find(|sheet| sheet.name == "검산").unwrap();
        let v = |s: &str| vat::parse::Value::Str(s.into());
        assert!(checks.rows.iter().any(|row| ["업체명", "확인함", "A", "B"].iter().all(|s| row.contains(&v(s)))));
        let period = p.result.period.unwrap();
        p.select_period(vat::Period { kind: "확정6", ..period }).unwrap();
        assert!(p.export_to(&dest).unwrap_err().contains("업체"));
        let mut direct = Processed::load(input, settings, InputKind::Direct).unwrap();
        assert!(direct.confirm_manual_checks(|_| panic!("직접 받기에는 수동 확인이 필요 없음")).unwrap());
    }

    #[test]
    fn manual_company_only_compares_labeled_data_headers_and_legal_name_variants() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("B.xlsx");
        let dest = dir.path().join("출력.xlsx");
        let dates = ["2026-04-02", "2026-05-03", "2026-06-04"];
        let settings = CompanySettings::basic("(주)A B", "기본").unwrap();
        for (label, needs_company) in [
            ("", false),
            ("거래처명: B", false),
            ("거래처 회사명: B", false),
            ("사업장명: 주식회사 AB", false),
            ("상호명\tAB㈜", false),
            ("매입매출장 | 회사명: AB(주)", false),
            ("회사명: A-B", true),
            ("회사명: AB;C", true),
            ("회사명: AB 지점", true),
            ("회사명: AB\n상호: B", true),
            ("회사명: AB 상호: B", true),
            ("조회기간: 2026.04.01 ~ 2026.06.30 회사명: B", true),
        ] {
            synthetic_ledger(&input, &format!("{label}\n조회기간: 2026.04.01 ~ 2026.06.30"), &dates);
            let mut p = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
            if needs_company {
                assert!(p.export_to(&dest).unwrap_err().contains("업체"), "{label}");
                assert!(p.confirm_manual_checks(|s| s.contains("업체")).unwrap());
            } else {
                assert!(p.confirm_manual_checks(|m| panic!("{label}: {m}")).unwrap());
            }
            p.export_to(&dest).unwrap();
        }
    }

    #[test]
    fn manual_company_uses_explicit_header_fields_and_requires_confirmation_for_conflicting_qualifiers() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("input.xlsx");
        let output = dir.path().join("output.xlsx");
        let dates = ["2026-04-02", "2026-05-03", "2026-06-04"];
        for (selected, label, ask) in [
            ("A", "A  주소: X", false),
            ("A", "A (본점)", false),
            ("A(지점)", "A", false),
            ("A", "유한회사 A", false),
            ("A", "A 유한책임회사", false),
            ("합자회사 A", "A", false),
            ("A 합명회사", "A", false),
            ("유한책임회사 A(본점)", "A (본점) 유한책임회사", false),
            ("A", "B  소재지： A", true),
            ("A(본점)", "A(지점)", true),
            ("주식회사 A", "A 유한회사", true),
            ("A", "A 주소 B", true),
            ("AB", "A(지점)B", true),
            ("A", "주식회사 A\n상호: A 유한회사", true),
        ] {
            synthetic_ledger(&input, &format!("상호: {label}\n조회기간: 2026.04.01 ~ 2026.06.30"), &dates);
            let settings = CompanySettings::basic(selected, "기본").unwrap();
            let mut p = Processed::load(input.clone(), settings, InputKind::Manual).unwrap();
            if ask {
                std::fs::write(&output, b"previous").unwrap();
                assert!(p.export_to(&output).unwrap_err().contains("업체"), "{selected} / {label}");
                assert_eq!(std::fs::read(&output).unwrap(), b"previous");
                assert!(p.confirm_manual_checks(|msg| msg.contains("업체")).unwrap());
            } else {
                assert!(p.confirm_manual_checks(|m| panic!("{selected} / {label}: {m}")).unwrap());
            }
            p.export_to(&output).unwrap();
        }
    }

    #[test]
    fn manual_ledger_without_a_period_heading_asks_once_before_saving() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("입력.xlsx");
        let dest = dir.path().join("출력.xlsx");
        let dates = ["2026-04-02", "2026-05-03", "2026-06-04"];
        let settings = CompanySettings::basic("가상", "기본").unwrap();
        for heading in ["", "매입매출장"] {
            synthetic_ledger(&input, heading, &dates);
            let mut p = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
            assert!(p.export_to(&dest).unwrap_err().contains("조회기간이 없음") && !dest.exists());
            assert!(!p.confirm_manual_checks(|_| false).unwrap());
            assert!(p.export_to(&dest).is_err() && !dest.exists());
            assert!(p.confirm_manual_checks(|msg| msg.contains("조회기간이 없음")).unwrap());
            assert!(p.confirm_manual_checks(|_| panic!("같은 입력·기간에서 재확인")).unwrap());
            p.export_to(&dest).unwrap();
            let grids = vat::parse::read_grids(&dest).unwrap();
            let checks = grids.iter().find(|sheet| sheet.name == "검산").unwrap();
            let string = |s: &str| vat::parse::Value::Str(s.into());
            assert!(
                checks
                    .rows
                    .iter()
                    .any(|row| row.contains(&string("조회기간이 없음")) && row.contains(&string("확인함")))
            );
            std::fs::remove_file(&dest).unwrap();
            let mut direct = Processed::load(input.clone(), settings.clone(), InputKind::Direct).unwrap();
            assert!(direct.confirm_manual_checks(|_| panic!("직접 받기에 수동 확인을 요구함")).unwrap());
        }
    }

    #[test]
    fn unreadable_manual_heading_requires_one_confirmation_for_the_same_source_and_period() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("입력.xlsx");
        let dest = dir.path().join("출력.xlsx");
        let heading = "기간 2026년 1기 확정";
        let dates = ["2026-04-02", "2026-05-03", "2026-06-04"];
        synthetic_ledger(&input, heading, &dates);
        let settings = CompanySettings::basic("가상", "기본").unwrap();
        let mut p = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
        assert!(p.export_to(&dest).unwrap_err().contains("조회기간을 읽지 못함"));
        assert!(!p.confirm_manual_checks(|_| false).unwrap());
        assert!(p.export_to(&dest).is_err() && !dest.exists());
        assert!(p.confirm_manual_checks(|msg| msg.contains("조회기간을 읽지 못함")).unwrap());
        assert!(p.confirm_manual_checks(|_| panic!("같은 입력·기간에서 재확인")).unwrap());
        p.export_to(&dest).unwrap();
        let grids = vat::parse::read_grids(&dest).unwrap();
        let checks = grids.iter().find(|sheet| sheet.name == "검산").unwrap();
        let string = |s: &str| vat::parse::Value::Str(s.into());
        assert!(checks.rows.iter().any(|row| row.contains(&string("조회기간")) && row.contains(&string("확인함"))));
        assert!(!checks.rows.iter().any(|row| row.contains(&string("무거래 월")) && row.contains(&string("확인함"))));
        let quarter = p.result.period.unwrap();
        p.select_period(vat::Period { kind: "확정6", ..quarter }).unwrap();
        assert!(
            p.confirm_manual_checks(|msg| msg.contains("조회기간을 읽지 못함") && msg.contains("2026-01")).unwrap()
        );
        p.select_period(quarter).unwrap();
        assert!(p.export_to(&dest).unwrap_err().contains("조회기간을 읽지 못함"));
        assert!(p.confirm_manual_checks(|_| true).unwrap());
        synthetic_ledger(&input, "기간: 형식 미확인", &dates);
        assert!(p.export_to(&dest).unwrap_err().contains("다시"));
        let mut fresh = Processed::load(input.clone(), settings.clone(), InputKind::Manual).unwrap();
        assert!(fresh.export_to(&dest).unwrap_err().contains("조회기간을 읽지 못함"));
        let mut direct = Processed::load(input, settings, InputKind::Direct).unwrap();
        assert!(direct.confirm_manual_checks(|_| panic!("직접 받기에 수동 확인을 요구함")).unwrap());
        direct.export_to(&dest).unwrap();
    }

    #[test]
    fn money_like_python() {
        assert_eq!(money(Decimal::from(1234567)), "1,234,567");
        assert_eq!(money(Decimal::from(-1000)), "-1,000");
        assert_eq!(money(Decimal::ZERO), "0");
        assert_eq!(money("1234.50".parse().unwrap()), "1,234.5");
    }

    #[test]
    fn company_form_parses_overrides() {
        let mut f = CompanyForm { name: "가상".into(), ..CompanyForm::default() };
        f.overrides = "899=도급, 777 = 기타".into();
        let s = f.build().unwrap();
        assert_eq!(s.account_overrides["899"], "도급");
        assert_eq!(s.account_overrides["777"], "기타");
        f.overrides = "899".into();
        assert!(f.build().unwrap_err().contains("코드=열"));
    }
}
