//! 거래처 원장 대조. 거래처별 초기이월과 계정별 원장을 읽어 거래처마다 마감 잔액을
//! 유형(마감월 발생분·두 달 뒤 정산·기초이월 그대로·이상거래)으로 나누고, 거래처 원장을
//! 인쇄용 HTML과 전달용 엑셀로 만든다. 원본 BN8624/ledger(WebView2 + axum)의 계산·엑셀 코드를
//! 그대로 옮기고, 창이 부르던 요청 처리(파일 개수·용량 확인, 선택, 파일 이름)는 함수로 둔다.

#[cfg(test)]
mod fixture;
pub mod import;
pub mod model;
pub mod output;
pub mod receivables;
pub mod review;

use anyhow::{Result, bail, ensure};
use model::ResultRow;
pub use output::Report;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_FILE_MIB: usize = 64;
pub const MAX_FILE: usize = MAX_FILE_MIB * 1024 * 1024;
/// 원장이 한도를 넘을 때 할 일. 옛 `.xls`는 압축되지 않고, 대조에는 점검할 계정만 있으면 된다.
pub const TOO_LARGE_HINT: &str =
    ".xls 파일이면 엑셀에서 .xlsx로 다시 저장하거나, 점검할 계정만 골라 원장을 내려받으세요.";

/// 넣은 두 파일(순서 상관없음)을 대조한다. 파일 종류는 열을 읽어 구분한다.
pub fn review_files(files: Vec<Vec<u8>>) -> Result<Report> {
    review_named(files, ["첫 번째 파일", "두 번째 파일"], None)
}

#[derive(Clone)]
pub struct DirectReview {
    pub company: String,
    pub company_code: String,
    pub gisu: u32,
    pub start: chrono::NaiveDate,
    pub end: chrono::NaiveDate,
    pub cutoff: Option<chrono::NaiveDate>,
}

fn review_named(files: Vec<Vec<u8>>, names: [&str; 2], direct: Option<&DirectReview>) -> Result<Report> {
    ensure!(files.len() <= 2, "엑셀 파일 두 개를 넣으세요.");
    for bytes in &files {
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_FILE,
            "엑셀 파일은 하나당 {MAX_FILE_MIB}MB 이하여야 합니다. {TOO_LARGE_HINT}"
        );
    }
    let files: [Vec<u8>; 2] =
        files.try_into().map_err(|_| anyhow::anyhow!("거래처별 초기이월과 계정별 원장을 넣으세요."))?;
    import::parse_named(files, names, direct).map(Report::from)
}

/// 디스크의 두 파일을 읽어 대조한다. 용량은 읽기 전에 본다.
pub fn review_paths(paths: &[impl AsRef<Path>]) -> Result<Report> {
    read_paths(paths, None)
}

pub fn review_direct_paths(paths: &[impl AsRef<Path>], request: &DirectReview) -> Result<Report> {
    read_paths(paths, Some(request))
}

fn read_paths(paths: &[impl AsRef<Path>], direct: Option<&DirectReview>) -> Result<Report> {
    ensure!(paths.len() <= 2, "엑셀 파일 두 개를 넣으세요.");
    ensure!(paths.len() == 2, "거래처별 초기이월과 계정별 원장을 넣으세요.");
    let mut files = Vec::with_capacity(2);
    let mut sources = Vec::with_capacity(2);
    let mut names = Vec::with_capacity(2);
    for path in paths {
        let path = path.as_ref();
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        let mut bytes = Vec::new();
        open_bounded(path, &name)?.read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_FILE, "{name}의 용량이 파일당 {MAX_FILE_MIB}MB를 초과합니다. {TOO_LARGE_HINT}");
        sources.push(SourceVersion { path: path.to_owned(), digest: Sha256::digest(&bytes).into() });
        names.push(name);
        files.push(bytes);
    }
    let mut report = review_named(files, [&names[0], &names[1]], direct)?;
    report.sources = sources;
    Ok(report)
}

fn open_bounded(path: &Path, name: &str) -> Result<std::io::Take<std::fs::File>> {
    let file = std::fs::File::open(path).map_err(|e| anyhow::anyhow!("{name}을(를) 읽을 수 없습니다: {e}"))?;
    ensure!(
        file.metadata()?.len() <= MAX_FILE as u64,
        "{name}의 용량이 파일당 {MAX_FILE_MIB}MB를 초과합니다. {TOO_LARGE_HINT}"
    );
    Ok(file.take(MAX_FILE as u64 + 1))
}

#[derive(Clone)]
pub(crate) struct SourceVersion {
    path: PathBuf,
    digest: [u8; 32],
}

impl SourceVersion {
    fn current(&self) -> Result<bool> {
        let mut input = open_bounded(&self.path, &self.path.display().to_string())?;
        let mut digest = Sha256::new();
        let mut buf = [0; 32 * 1024];
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            digest.update(&buf[..n]);
        }
        Ok(input.limit() > 0 && <[u8; 32]>::from(digest.finalize()) == self.digest)
    }
}

/// 대조에 읽은 원본들. 저장·인쇄 직전에 `check`로 그 뒤 바뀌거나 지워지지 않았는지 본다.
#[derive(Clone, Default)]
pub struct Sources(Vec<SourceVersion>);

impl Sources {
    pub(crate) fn of<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Result<Self> {
        let one = |path: &Path| -> Result<SourceVersion> {
            let mut bytes = Vec::new();
            open_bounded(path, &path.display().to_string())?.read_to_end(&mut bytes)?;
            Ok(SourceVersion { path: path.to_owned(), digest: Sha256::digest(&bytes).into() })
        };
        paths.into_iter().map(one).collect::<Result<_>>().map(Self)
    }

    pub fn check(&self) -> Result<()> {
        for source in &self.0 {
            ensure!(
                source.current().unwrap_or(false),
                "{} 파일이 대조한 뒤 바뀌었거나 읽을 수 없습니다. 원본을 확인하고 다시 대조하세요.",
                source.path.file_name().unwrap_or_default().to_string_lossy()
            );
        }
        Ok(())
    }
}

impl Report {
    pub fn unmarked_sheets(&self) -> &[String] {
        &self.unmarked_sheets
    }

    pub fn needs_company_confirmation(&self) -> bool {
        !self.unmarked_sheets.is_empty() && !self.acknowledged
    }

    pub fn sources_changed(&self) -> bool {
        self.stale.get()
    }

    fn check_sources(&self) -> Result<()> {
        if !self.stale.get() && self.sources.iter().any(|s| !s.current().unwrap_or(false)) {
            self.stale.set(true);
        }
        ensure!(!self.stale.get(), "입력 파일이 바뀌었거나 읽을 수 없습니다. 원장을 다시 대조하세요.");
        Ok(())
    }

    /// Confirms only this report and the exact input bytes used for its preview.
    pub fn confirm_company(&mut self) -> Result<()> {
        self.check_sources()?;
        self.acknowledged = true;
        Ok(())
    }

    /// Check again after modal dialogs, immediately before delivering the output.
    pub fn check_output(&self) -> Result<()> {
        self.check_sources()?;
        ensure!(!self.needs_company_confirmation(), "회사명 없는 데이터 탭을 이 회사 자료로 포함할지 확인하세요.");
        Ok(())
    }
}

/// 거래처 원장 키(`계정:거래처코드`)로 고른 줄. 하나도 없거나 현재 검토에 없는 키가 있으면 오류.
pub fn selected<'a>(report: &'a Report, keys: &[String]) -> Result<Vec<&'a ResultRow>> {
    let keys: BTreeSet<_> = keys.iter().map(String::as_str).collect();
    if keys.is_empty() || keys.len() > report.rows.len() {
        bail!("출력할 거래처원장을 선택하세요.");
    }
    let found: Vec<_> = report.rows.iter().filter(|r| keys.contains(r.vendor.key().as_str())).collect();
    ensure!(found.len() == keys.len(), "선택한 거래처원장을 현재 검토에서 찾을 수 없습니다.");
    Ok(found)
}

fn name_part(text: &str) -> String {
    let safe = |ch: char| {
        if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '"' | '<' | '>' | '|' | '?' | '*') { '_' } else { ch }
    };
    text.chars().take(42).map(safe).collect()
}

/// 고른 거래처 원장의 전달용 엑셀과 저장 파일 이름.
pub fn ledger_xlsx(report: &Report, keys: &[String]) -> Result<(Vec<u8>, String)> {
    report.check_output()?;
    let chosen = selected(report, keys)?;
    let first = &chosen[0].vendor;
    let stem = if chosen.iter().all(|r| r.vendor.code == first.code) {
        format!("{}_{}_거래처원장", first.code, name_part(&first.name))
    } else if chosen.len() == report.rows.len() {
        "전체_거래처원장".into()
    } else {
        "선택_거래처원장".into()
    };
    let company = name_part(report.company.trim());
    let owner = if company.is_empty() { company } else { format!("{company}_") };
    let name = format!("{owner}{stem}_{}.xlsx", report.period.end.format("%Y-%m"));
    Ok((output::excel(report, &chosen)?, name))
}

/// 고른 거래처 원장의 A4 세로 인쇄 HTML.
pub fn print_page(report: &Report, keys: &[String]) -> Result<String> {
    report.check_output()?;
    let chosen = selected(report, keys)?;
    Ok(output::print_html(report, &chosen))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{self, OPENING, RECENT, TRUNCATED};
    use crate::model::Category;
    use crate::output::LineKind;

    fn keys(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| key.to_string()).collect()
    }

    fn analyzed() -> Report {
        let [ledger, openings] = fixture::books("검증 거래처").unwrap();
        review_files(vec![openings, ledger]).unwrap()
    }

    fn message<T>(result: Result<T>) -> String {
        match result {
            Ok(_) => panic!("expected an error"),
            Err(e) => format!("{e:#}"),
        }
    }

    #[test]
    fn review_lists_balances_unassigned_postings_and_truncations() {
        let report = analyzed();
        assert_eq!(report.company, "출력검증");
        assert_eq!(report.period.start.to_string(), "2026-01-01");
        assert_eq!(report.period.end.to_string(), "2026-11-30");
        let rows: Vec<_> = report.rows.iter().map(|row| (row.vendor.key(), row.category, row.balance)).collect();
        assert_eq!(
            rows,
            [
                (RECENT.to_string(), Category::Recent, 1000),
                (OPENING.to_string(), Category::Opening, 5000),
                (TRUNCATED.to_string(), Category::Review, 200)
            ]
        );
        let truncation = &report.rows[2].truncations[0];
        assert_eq!(truncation.difference(), 200);
        assert_eq!(truncation.charges[0].source.row, 11);
        assert_eq!(truncation.payment.source.row, 12);
        assert_eq!(report.unassigned[0].transaction.credit, 100);
        assert_eq!(report.unassigned[0].transaction.source.row, 10);
        let balances: Vec<_> = report.balances.values().copied().collect();
        assert_eq!(balances, [5000, 1100]);
    }

    #[test]
    fn vendor_detail_lists_ledger_lines() {
        let report = analyzed();
        let row = &selected(&report, &keys(&[RECENT])).unwrap()[0];
        assert_eq!(row.vendor.account.name(), "공사미수금");
        let lines = output::ledger_lines(&row.vendor);
        let kinds: Vec<_> = lines.iter().map(|line| line.kind).collect();
        assert_eq!(kinds, [LineKind::Transaction, LineKind::Month, LineKind::Cumulative]);
        assert_eq!(lines[0].balance, Some(1000));
    }

    #[test]
    fn save_and_print_use_the_selected_ledgers() {
        let report = analyzed();
        let (bytes, name) = ledger_xlsx(&report, &keys(&[RECENT])).unwrap();
        assert!(bytes.starts_with(b"PK"));
        assert_eq!(name, "출력검증_000789_검증 거래처_거래처원장_2026-11.xlsx");
        let (_, name) = ledger_xlsx(&report, &keys(&[RECENT, OPENING])).unwrap();
        assert_eq!(name, "출력검증_선택_거래처원장_2026-11.xlsx");

        let html = print_page(&report, &keys(&[RECENT])).unwrap();
        assert!(html.contains("[000789] 검증 거래처"));
        assert!(html.contains("window.print()"), "기본 브라우저에서 인쇄 단추가 동작해야 한다");
    }

    fn sheets(bytes: Vec<u8>) -> Vec<String> {
        use calamine::Reader;
        calamine::open_workbook_auto_from_rs(std::io::Cursor::new(bytes)).unwrap().sheet_names()
    }

    #[test]
    fn saves_and_prints_typed_and_anomaly_ledgers_together() {
        let report = analyzed();
        // 전체 원장: 유형별 거래 다음 이상거래.
        let every = keys(&[RECENT, OPENING, TRUNCATED]);
        let (bytes, name) = ledger_xlsx(&report, &every).unwrap();
        assert_eq!(name, "출력검증_전체_거래처원장_2026-11.xlsx");
        assert_eq!(sheets(bytes), ["000789 112 검증 거래처", "000123 108 이월 거래처", "000456 112 절사 거래처",]);
        let html = print_page(&report, &every).unwrap();
        for vendor in ["[000789] 검증 거래처", "[000123] 이월 거래처", "[000456] 절사 거래처"] {
            assert!(html.contains(vendor), "{vendor}");
        }
    }

    #[test]
    #[ignore = "requires scripts/large-fixture.py output"]
    fn large_upload_and_export() -> anyhow::Result<()> {
        let [ledger, opening] = fixture::large_books()?;
        let report = review_files(vec![ledger, opening])?;
        assert_eq!(report.zero, 1000);
        assert_eq!(report.rows[0].balance, fixture::LARGE_BALANCE);
        let every: Vec<_> = report.rows.iter().map(|row| row.vendor.key()).collect();
        let (bytes, name) = ledger_xlsx(&report, &every)?;
        assert!(name.ends_with(fixture::LARGE_EXPORT), "{name}");
        fixture::check_large_export(bytes)
    }

    #[test]
    fn file_names_drop_characters_windows_forbids() {
        let [ledger, openings] = fixture::books("A/B:C*?").unwrap();
        let report = review_files(vec![ledger, openings]).unwrap();
        let (_, name) = ledger_xlsx(&report, &keys(&[RECENT])).unwrap();
        assert_eq!(name, "출력검증_000789_A_B_C___거래처원장_2026-11.xlsx");
    }

    #[test]
    fn rejects_bad_uploads_and_selections() {
        let [ledger, openings] = fixture::books("검증 거래처").unwrap();
        assert_eq!(message(review_files(vec![ledger.clone()])), "거래처별 초기이월과 계정별 원장을 넣으세요.");
        assert_eq!(
            message(review_files(vec![ledger.clone(), openings.clone(), ledger.clone()])),
            "엑셀 파일 두 개를 넣으세요."
        );
        assert_eq!(
            message(review_files(vec![ledger.clone(), ledger.clone()])),
            "거래처별 초기이월과 계정별 원장을 하나씩 넣으세요."
        );
        let report = analyzed();
        assert_eq!(message(ledger_xlsx(&report, &[])), "출력할 거래처원장을 선택하세요.");
        assert_eq!(
            message(print_page(&report, &keys(&["112:999999"]))),
            "선택한 거래처원장을 현재 검토에서 찾을 수 없습니다."
        );
    }

    #[test]
    fn oversized_files_get_a_way_forward() {
        let [ledger, _] = fixture::books("검증 거래처").unwrap();
        let oversized = vec![0; MAX_FILE + 1];
        assert_eq!(
            message(review_files(vec![ledger, oversized])),
            format!("엑셀 파일은 하나당 64MB 이하여야 합니다. {TOO_LARGE_HINT}")
        );
    }

    #[test]
    fn reads_the_two_files_from_disk_in_any_order() {
        let dir = std::env::temp_dir().join(format!("ledger-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let [ledger, openings] = fixture::books("검증 거래처").unwrap();
        let (a, b) = (dir.join("원장.xlsx"), dir.join("초기이월.xlsx"));
        std::fs::write(&a, ledger).unwrap();
        std::fs::write(&b, openings).unwrap();
        let report = review_paths(&[&a, &b]).unwrap();
        assert_eq!(report.rows.len(), 3);
        let missing = dir.join("없음.xlsx");
        assert!(message(review_paths(&[&a, &missing])).starts_with("없음.xlsx을(를) 읽을 수 없습니다"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
