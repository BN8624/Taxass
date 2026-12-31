use super::{Card, Status, amounts, reason};
use crate::{paths, payroll_tab::print};
use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use eframe::egui::{self, Ui};
use rust_xlsxwriter::{Format, FormatAlign, FormatBorder, Workbook};
use std::{collections::BTreeSet, io::Write, path::Path};

#[derive(Default)]
pub(super) struct Output {
    job: Option<print::Job>,
    copy: Option<tempfile::TempDir>,
}

impl Output {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn poll(&mut self) {
        if let Some(done) = print::poll(&mut self.job) {
            self.copy = None;
            if let Err(e) = done {
                error(&e);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn buttons(
        &mut self,
        ui: &mut Ui,
        cards: &[&Card],
        [owner, account]: [Option<&str>; 2],
        month: NaiveDate,
        sources: &[&Path],
        read: &ledger::Sources,
        plain: bool,
    ) {
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            let printing = ui
                .add_enabled(!self.busy(), egui::Button::new("인쇄"))
                .on_hover_text("기본 프린터 · 코니카 트레이 1")
                .clicked();
            let saving = ui.button("엑셀 저장").clicked();
            if self.busy() {
                ui.spinner();
                ui.label("인쇄를 보내는 중입니다.");
            }
            if !printing && !saving {
                return;
            }
            let name = owner.unwrap_or("엑셀 원장");
            let mut title = title(name, account, month);
            if plain {
                title = plain_title(&title, cards);
            }
            let mut run = || -> Result<()> {
                if printing {
                    if rfd::MessageDialog::new()
                        .set_title("카드미수금 인쇄")
                        .set_description(format!("{title}\n카드사 표만 기본 프린터로 인쇄할까요? (코니카 트레이 1)"))
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show()
                        != rfd::MessageDialogResult::Yes
                    {
                        return Ok(());
                    }
                    let dir = tempfile::tempdir()?;
                    let file = dir.path().join("카드미수금.xlsx");
                    std::fs::write(&file, workbook(cards, &title, plain)?)?;
                    unchanged(read)?;
                    self.job = Some(print::start(ui.ctx(), &file));
                    self.copy = Some(dir);
                } else {
                    let filename = format!("카드미수금_{}_{}.xlsx", paths::file_name_part(name), month.format("%Y-%m"));
                    let Some(mut path) =
                        rfd::FileDialog::new().add_filter("엑셀", &["xlsx"]).set_file_name(filename).save_file()
                    else {
                        return Ok(());
                    };
                    if path.extension().is_none() {
                        path.set_extension("xlsx");
                    }
                    ensure!(
                        path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsx")),
                        "xlsx 파일로 저장하세요."
                    );
                    ensure!(!sources.iter().any(|s| paths::same_file(&path, s)), "원본과 다른 파일명을 선택하세요.");
                    let exists = path.try_exists()?;
                    if exists
                        && rfd::MessageDialog::new()
                            .set_title("엑셀 저장")
                            .set_description(format!("{} 파일을 교체할까요?", path.display()))
                            .set_buttons(rfd::MessageButtons::YesNo)
                            .show()
                            != rfd::MessageDialogResult::Yes
                    {
                        return Ok(());
                    }
                    save(&path, exists, &workbook(cards, &title, plain)?, read)?;
                }
                Ok(())
            };
            if let Err(e) = run() {
                error(&format!("{e:#}"));
            }
        });
    }
}

/// 창을 닫은 뒤 실제로 내보내기 직전에 부른다. 창이 떠 있는 동안에도 원본이 바뀔 수 있다.
fn unchanged(read: &ledger::Sources) -> Result<()> {
    read.check()
}

fn save(path: &Path, exists: bool, bytes: &[u8], read: &ledger::Sources) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("저장 폴더를 확인하세요.")?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    unchanged(read)?;
    if exists { temp.persist(path) } else { temp.persist_noclobber(path) }
        .context("저장하지 못했습니다. 엑셀에서 파일이 열려 있는지 확인하세요.")?;
    Ok(())
}

fn error(text: &str) {
    rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("카드미수금").set_description(text).show();
}

/// account는 원장과 이름이 다른 매입내역 계정이다. 같으면 None.
fn title(name: &str, account: Option<&str>, month: NaiveDate) -> String {
    let account = account.map(|a| format!(" (매입내역 {a})")).unwrap_or_default();
    format!("카드미수금 · {name}{account} · {} 말  (원)", month.format("%Y년 %m월"))
}

/// 원장 없는 표에는 확인 사유 줄이 없으므로 확인할 것이 있으면 제목에 적는다.
fn plain_title(title: &str, cards: &[&Card]) -> String {
    let title = title.replacen("카드미수금", "카드미수금(지급예정일)", 1);
    if cards.iter().all(|c| c.status == Status::Matched) {
        title
    } else {
        title.replacen("  (원)", " · 매입내역 확인 필요  (원)", 1)
    }
}

fn workbook(cards: &[&Card], title: &str, plain: bool) -> Result<Vec<u8>> {
    ensure!(!cards.is_empty(), "출력할 카드사가 없습니다.");
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    let dates = cards.iter().copied().filter_map(amounts).flat_map(|a| a.keys().copied()).collect::<BTreeSet<_>>();
    let base = Format::new()
        .set_font_name("맑은 고딕")
        .set_font_size(12)
        .set_font_color(0x000000u32)
        .set_border(FormatBorder::Thin)
        .set_border_color(0xCCCCCCu32)
        .set_align(FormatAlign::VerticalCenter)
        .set_shrink();
    let center = base.clone().set_align(FormatAlign::Center);
    let edge = 0x555555u32;
    let key = center.clone().set_bold();
    let head = key.clone().set_background_color(0xF2F2F2u32).set_border_top_color(edge);
    let money = base.clone().set_num_format("#,##0;-#,##0;0").set_align(FormatAlign::Right).set_indent(1);
    let subtotal = money.clone().set_bold();
    let diff = subtotal.clone().set_background_color(0xE2E2E2u32).set_font_color(0x9C1515u32);
    let width = cards.len().min(5) as u16 + u16::from(cards.len().is_multiple_of(5) || cards.len() < 5);
    ws.set_name("카드미수금")?
        .set_landscape()
        .set_paper_size(9)
        .set_print_center_horizontally(true)
        .set_margins(0.28, 0.28, 0.32, 0.32, 0.1, 0.1)
        .set_screen_gridlines(false);
    ws.set_column_width(0, 18)?;
    ws.set_column_range_width(1, width, if width == 6 { 18. } else { 21. })?;
    ws.merge_range(0, 0, 0, width, title, &key.clone().set_font_size(18).set_border(FormatBorder::None))?;
    ws.set_row_height(0, 38.)?;
    ws.set_row_height(1, 7.)?;
    let mut row = 2;
    let complete = cards.iter().all(|c| amounts(c).is_some());
    for (n, block) in cards.chunks(5).enumerate() {
        let last = (n + 1) * 5 >= cards.len();
        let total_col = block.len() as u16 + 1;
        let border = |fmt: &Format, col: u16| {
            let mut f = fmt.clone();
            if col == 0 {
                f = f.set_border_left_color(edge);
            }
            if col == total_col - u16::from(!last) {
                f = f.set_border_right_color(edge);
            }
            if last && col == total_col {
                f = f.set_border_left(FormatBorder::Medium).set_border_left_color(edge);
            }
            f
        };
        ws.set_row_height(row, 28.)?;
        ws.write_string_with_format(row, 0, "거래일자", &border(&head, 0))?;
        for (i, c) in block.iter().enumerate() {
            ws.write_string_with_format(row, i as u16 + 1, &c.name, &border(&head, i as u16 + 1))?;
        }
        if last {
            ws.write_string_with_format(
                row,
                total_col,
                if complete { "전체 합계" } else { "전체 합계 (일부)" },
                &border(&head, total_col),
            )?;
        }
        row += 1;
        for date in &dates {
            ws.set_row_height(row, 25.)?;
            ws.write_string_with_format(row, 0, date.format("%m/%d").to_string(), &border(&center, 0))?;
            let value = |c: &&Card| amounts(c).and_then(|a| a.get(date)).copied();
            for (i, c) in block.iter().enumerate() {
                let col = i as u16 + 1;
                if let Some(v) = value(c) {
                    let mismatch = c.scheduled.is_some() && c.reverse.as_ref().is_some_and(|r| r.get(date) != Some(&v));
                    ws.write_number_with_format(
                        row,
                        col,
                        v as f64,
                        &border(if mismatch { &diff } else { &money }, col),
                    )?;
                } else {
                    ws.write_blank(row, col, &border(&money, col))?;
                }
            }
            if last {
                ws.write_number_with_format(
                    row,
                    total_col,
                    cards.iter().filter_map(value).sum::<i64>() as f64,
                    &border(&subtotal, total_col),
                )?;
            }
            row += 1;
        }
        for &(i, label) in super::labels(plain) {
            ws.set_row_height(row, 26.)?;
            let border = |fmt: &Format, col: u16| {
                let f = border(fmt, col);
                if plain { f.set_border_bottom_color(edge) } else { f }
            };
            ws.write_string_with_format(row, 0, label, &border(if i == 2 { &center } else { &key }, 0))?;
            for j in 0..block.len() + usize::from(last) {
                let total = j == block.len();
                let value = if total {
                    cards.iter().map(|c| super::metric(c, i)).sum::<Option<i64>>()
                } else {
                    super::metric(block[j], i)
                };
                let col = j as u16 + 1;
                if let Some(v) = value {
                    let fmt = match (i, v) {
                        (2, 0) => &money,
                        (2, _) => &diff,
                        _ => &subtotal,
                    };
                    ws.write_number_with_format(row, col, v as f64, &border(fmt, col))?;
                } else {
                    ws.write_string_with_format(row, col, super::missing(i, total), &border(&key, col))?;
                }
            }
            row += 1;
        }
        if plain {
            row += 1;
            ws.set_row_height(row - 1, 16.)?;
            continue;
        }
        ws.set_row_height(row, 26.)?;
        ws.write_string_with_format(row, 0, "확인 사유", &border(&center, 0).set_border_bottom_color(edge))?;
        for (i, c) in block.iter().enumerate() {
            let ok = c.status == Status::Matched;
            ws.write_string_with_format(
                row,
                i as u16 + 1,
                reason(&c.status).0,
                &border(if ok { &center } else { &key }, i as u16 + 1).set_border_bottom_color(edge),
            )?;
        }
        if last {
            let count = cards.iter().filter(|c| c.status != Status::Matched).count();
            ws.write_string_with_format(
                row,
                total_col,
                if count == 0 { "정상".into() } else { format!("확인 {count}개사") },
                &border(if count == 0 { &center } else { &key }, total_col).set_border_bottom_color(edge),
            )?;
        }
        row += 2;
        ws.set_row_height(row - 1, 16.)?;
    }
    ws.set_print_area(0, 0, row - 2, width)?.set_print_fit_to_pages(1, if row <= 31 { 1 } else { 0 });
    payroll::output::single_sheet_tray1(&wb.save_to_buffer()?).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read};

    #[test]
    fn the_title_names_a_differently_named_account() {
        let month = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        assert_eq!(title("가상상사", None, month), "카드미수금 · 가상상사 · 2026년 11월 말  (원)");
        assert_eq!(
            title("가상상사", Some("가상물산"), month),
            "카드미수금 · 가상상사 (매입내역 가상물산) · 2026년 11월 말  (원)"
        );
    }

    #[test]
    fn a_table_without_a_ledger_has_only_the_scheduled_total_and_says_what_to_check() -> Result<()> {
        let day = NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();
        let mut card = Card {
            name: "비씨카드".into(),
            balance: None,
            reverse: None,
            forward: None,
            scheduled: Some([(day, 700)].into()),
            late_cancels: vec![],
            payments: vec![],
            issues: vec![],
            status: Status::Matched,
        };
        let base = title("가상상사", None, day);
        assert_eq!(plain_title(&base, &[&card]), "카드미수금(지급예정일) · 가상상사 · 2026년 11월 말  (원)");
        card.status = Status::Check;
        assert!(plain_title(&base, &[&card]).ends_with("2026년 11월 말 · 매입내역 확인 필요  (원)"));
        let mut zip = zip::ZipArchive::new(Cursor::new(workbook(&[&card], "제목", true)?))?;
        let mut words = String::new();
        zip.by_name("xl/sharedStrings.xml")?.read_to_string(&mut words)?;
        assert!(words.contains("지급예정 미수금"));
        for gone in ["원장 잔액", "차액", "확인 사유", "미확정"] {
            assert!(!words.contains(gone), "{gone}");
        }
        Ok(())
    }

    #[test]
    fn nothing_is_saved_when_a_source_changed_after_the_comparison() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (source, out) = (dir.path().join("거래처원장.xlsx"), dir.path().join("결과.xlsx"));
        let mut book = Workbook::new();
        book.add_worksheet()
            .write_row(0, 0, ["회사명: 가상상사", "2026-01-01 ~ 2026-11-30"])?
            .write_row(1, 0, ["거래처", "전기(월)이월", "차변", "대변", "잔액"])?
            .write_row(2, 0, ["국민카드", "0", "1000", "0", "1000"])?;
        book.save(&source)?;
        let month = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        let read = ledger::receivables::partner_ledger(&source, month)?.source;
        save(&out, false, b"old", &read)?;
        std::fs::write(&source, "다른 내용")?;
        assert!(save(&out, true, b"new", &read).is_err());
        std::fs::remove_file(&source)?;
        assert!(save(&out, true, b"new", &read).is_err());
        assert_eq!(std::fs::read(&out)?, b"old");
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn landscape_tray_and_both_blocks_share_dates_and_totals() -> Result<()> {
        let date = NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();
        let names = [
            "비씨카드",
            "국민카드",
            "삼성카드",
            "하나카드",
            "현대카드",
            "신한카드",
            "롯데카드",
            "농협카드",
            "우리카드",
        ];
        let cards = names
            .iter()
            .enumerate()
            .map(|(i, &name)| {
                let v = (i as i64 + 1) * 10000;
                Card {
                    name: name.into(),
                    balance: Some(v),
                    reverse: Some([(date + chrono::Days::new((i % 3) as u64), v)].into()),
                    forward: None,
                    scheduled: None,
                    late_cancels: vec![],
                    payments: vec![],
                    issues: vec![],
                    status: Status::Matched,
                }
            })
            .collect::<Vec<_>>();
        let all = cards.iter().collect::<Vec<_>>();
        for (count, col, sum) in [(9, "F", 450000), (8, "E", 360000)] {
            let bytes = workbook(&all[..count], "카드미수금 · 예시상사 · 2026년 11월 말  (원)", false)?;
            if let Some(dir) = std::env::var_os("TAXASS_MATRIX_SAMPLE_DIR") {
                std::fs::write(std::path::PathBuf::from(dir).join(format!("sample{count}.xlsx")), &bytes)?;
            }
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
            let mut tray = vec![];
            archive.by_name("xl/printerSettings/printerSettings1.bin")?.read_to_end(&mut tray)?;
            assert_eq!(i16::from_le_bytes([tray[88], tray[89]]), 257);
            let mut read = |name: &str| -> Result<String> {
                let mut xml = String::new();
                archive.by_name(name)?.read_to_string(&mut xml)?;
                Ok(xml)
            };
            let styles = read("xl/styles.xml")?;
            assert!(styles.contains("FFF2F2F2") && styles.contains("style=\"medium\""));
            assert!(!styles.contains("FF244A73") && !styles.contains("FFD7E9FD"));
            let sheet = read("xl/worksheets/sheet1.xml")?;
            assert!(sheet.contains("orientation=\"landscape\"") && sheet.contains("paperSize=\"9\""));
            assert!(sheet.contains("r:id=\"rPrinter\""));
            assert!(read("xl/worksheets/_rels/sheet1.xml.rels")?.contains("printerSettings1.bin"));
            let cell = |address: &str| {
                sheet
                    .split_once(&format!("r=\"{address}\""))
                    .unwrap()
                    .1
                    .split_once("<v>")
                    .unwrap()
                    .1
                    .split_once("</v>")
                    .unwrap()
                    .0
            };
            for row in 4..=6 {
                assert_eq!(cell(&format!("A{row}")), cell(&format!("A{}", row + 9)));
            }
            assert_eq!(cell(&format!("{col}13")), "120000");
            assert_eq!(cell(&format!("{col}16")), sum.to_string());
            assert_eq!(cell(&format!("{col}17")), sum.to_string());
            assert_eq!(cell(&format!("{col}18")), "0");
        }
        Ok(())
    }
}
