use super::*;
use anyhow::Result;
use egui::{Event, Pos2, Shape};
#[path = "../../ledger/tests/support/company_books.rs"]
mod fixture;

fn frame(tab: &mut LedgerTab, ctx: &egui::Context, events: Vec<Event>) -> Vec<(String, Pos2)> {
    let input = egui::RawInput {
        events,
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1100., 800.))),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        tab.tick(ui.ctx());
        tab.ui(ui)
    });
    out.textures_delta.clear();
    fn collect(shape: &Shape, hits: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Text(t) => hits.push((t.galley.job.text.clone(), t.pos + t.galley.rect.center().to_vec2())),
            Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, hits);
                }
            }
            _ => {}
        }
    }
    let mut hits = vec![];
    for s in &out.shapes {
        collect(&s.shape, &mut hits);
    }
    hits
}

#[test]
fn confirm_in_preview_and_reject_an_overwritten_source() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("계정원장.xlsx");
    let b = dir.path().join("초기이월.xlsx");
    std::fs::write(&a, fixture::book(false, &[Some("갑"), None], false)?)?;
    std::fs::write(&b, fixture::book(true, &[Some("갑"), Some("갑")], false)?)?;
    let mut view = LedgerTab::default();
    let ctx = egui::Context::default();
    crate::style::install(&ctx);
    view.take_files(vec![b, a.clone()]);
    view.start(&ctx);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while view.is_busy() {
        view.poll();
        assert!(std::time::Instant::now() < deadline, "원장 미리보기 대기 시간 초과");
        std::thread::yield_now();
    }
    let labels = frame(&mut view, &ctx, vec![]);
    assert!(labels.iter().any(|(s, _)| s == "계정원장.xlsx / 자료2"), "{labels:?}");
    let keys = vec!["112:000001".to_owned()];
    assert!(ledger::ledger_xlsx(&view.review.as_ref().unwrap().report, &keys).is_err());
    let pos = labels.iter().find(|(s, _)| s == "이 회사 자료로 포함").unwrap().1;
    let click = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(&mut view, &ctx, vec![Event::PointerMoved(pos), click(true)]);
    frame(&mut view, &ctx, vec![click(false)]);
    let labels = frame(&mut view, &ctx, vec![]);
    assert!(!labels.iter().any(|(s, _)| s == "이 회사 자료로 포함"));
    assert!(ledger::ledger_xlsx(&view.review.as_ref().unwrap().report, &keys)?.0.starts_with(b"PK"));
    // A stale print attempt must return to intake, not launch the browser.
    std::fs::write(&a, fixture::book(false, &[None, Some("갑")], false)?)?;
    view.print(keys);
    assert!(view.review.is_none());
    assert!(view.error.contains("다시 대조"), "{}", view.error);
    Ok(())
}

#[test]
fn saving_never_starts_in_the_folder_that_is_cleared() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ledger = dir.path().join("원장.xlsx");
    let opening = dir.path().join("이월.xlsx");
    std::fs::write(&ledger, fixture::book(false, &[Some("갑"), Some("갑")], false)?)?;
    std::fs::write(&opening, fixture::book(true, &[Some("갑"), Some("갑")], false)?)?;
    let files = vec![ledger, opening];
    let report = ledger::review_paths(&files)?;
    let mut tab = LedgerTab { review: Some(Review::new(report, &files)), files, ..Default::default() };
    let received = crate::paths::received_dir();
    let started = |tab: &mut LedgerTab| {
        let mut seen = None;
        tab.save_with(&egui::Context::default(), vec!["112:000001".into()], |_, d| {
            seen = Some(d.map(std::path::Path::to_path_buf));
            None
        });
        seen.expect("저장 창까지 가지 않음")
    };
    assert_eq!(started(&mut tab).as_deref(), Some(dir.path()), "직접 넣은 파일은 그 파일의 폴더");
    tab.files[0] = received.join("Taxass 거래처원장").join("가상 1-2").join("가상-계정별원장.xlsx");
    assert!(started(&mut tab).is_none_or(|d| !d.starts_with(&received)));
    Ok(())
}

#[test]
fn replacing_a_confirmed_input_while_choosing_a_filename_keeps_existing_output() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ledger = dir.path().join("원장.xlsx");
    let opening = dir.path().join("이월.xlsx");
    let destination = dir.path().join("보존.xlsx");
    std::fs::write(&ledger, fixture::book(false, &[Some("갑"), None], false)?)?;
    std::fs::write(&opening, fixture::book(true, &[Some("갑"), Some("갑")], false)?)?;
    std::fs::write(&destination, b"keep")?;
    let files = vec![ledger, opening.clone()];
    let mut report = ledger::review_paths(&files)?;
    report.confirm_company()?;
    let mut tab = LedgerTab { review: Some(Review::new(report, &files)), files, ..Default::default() };
    let replacement = fixture::book(true, &[Some("다른회사"), Some("다른회사")], false)?;
    tab.save_with(&egui::Context::default(), vec!["112:000001".into()], |_, _| {
        std::fs::write(&opening, replacement).unwrap();
        Some(destination.clone())
    });
    assert!(tab.error.contains("다시 대조"), "{}", tab.error);
    assert!(tab.review.is_none());
    assert_eq!(std::fs::read(destination)?, b"keep");
    Ok(())
}

#[test]
fn direct_receipt_chooses_nonzero_accounts_and_runs_the_existing_review() -> Result<()> {
    use crate::payroll_link::{Event as Reply, LedgerAccount, LedgerSite, Link, Trial, Wehago};
    use std::sync::Arc;
    let (link, mut rx) = Link::connected();
    let link = Arc::new(link);
    let mut tab = LedgerTab {
        wehago: Some(Wehago { link: link.clone(), extension: Ok(PathBuf::new()), register_error: None }),
        company: "가상상사".into(),
        gisu: "45".into(),
        manual: true,
        ..Default::default()
    };
    let ctx = egui::Context::default();
    crate::style::install(&ctx);
    let click = |tab: &mut LedgerTab, label: &str| {
        frame(tab, &ctx, vec![]);
        let labels = frame(tab, &ctx, vec![]);
        let pos = labels.iter().find(|(s, _)| s == label).unwrap_or_else(|| panic!("{label} {labels:?}")).1;
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(tab, &ctx, vec![Event::PointerMoved(pos), button(true)]);
        frame(tab, &ctx, vec![button(false)]);
    };
    click(&mut tab, "위하고에서 받기");
    let probe: serde_json::Value = serde_json::from_str(&rx.try_recv()?)?;
    assert_eq!(probe["type"], "probeLedger");
    assert_eq!(probe["gisu"], 45);
    assert_eq!(probe["company"], "가상상사");
    let site = LedgerSite {
        company_code: "7000001".into(),
        company: "가상상사".into(),
        gisu: 45,
        tab_id: 7,
        from: "2026-10-01".parse()?,
        to: "2027-09-30".parse()?,
        accounts: vec![
            LedgerAccount::fit("10800", "외상매출금", 5000),
            LedgerAccount::fit("25300", "미지급금", 3000),
            LedgerAccount::fit("11200", "미수금", 0),
            LedgerAccount {
                selectable: false,
                note: "어음·차입금 계정은 직접 받기에서 뺍니다.".into(),
                ..LedgerAccount::fit("29300", "장기차입금", 9000)
            },
        ],
    };
    link.push_for_test(Reply::LedgerAccounts(site.clone()));
    frame(&mut tab, &ctx, vec![]);
    let labels = frame(&mut tab, &ctx, vec![]);
    assert!(labels.iter().any(|(s, _)| s == "2개 선택"), "{labels:?}");
    let at = |name: &str| labels.iter().position(|(s, _)| s == name).unwrap();
    assert!(at("[25300] 미지급금") < at("그 밖의 계정 · 필요하면 체크하세요"), "{labels:?}");
    assert!(at("그 밖의 계정 · 필요하면 체크하세요") < at("[11200] 미수금"));
    assert!(labels.iter().any(|(s, _)| s.contains("대조 마감월")));
    click(&mut tab, "전체 선택");
    assert!(frame(&mut tab, &ctx, vec![]).iter().any(|(s, _)| s == "3개 선택"));
    click(&mut tab, "[29300] 장기차입금");
    let labels = frame(&mut tab, &ctx, vec![]);
    assert!(labels.iter().any(|(s, _)| s == "3개 선택"), "고를 수 없는 계정은 눌러도 선택되지 않는다");
    assert!(labels.iter().any(|(s, _)| s.contains("어음·차입금")));
    click(&mut tab, "[11200] 미수금");
    click(&mut tab, "자동 · 마지막 거래월");
    click(&mut tab, "2026-11-30");
    click(&mut tab, "선택한 계정 받기");
    let run: serde_json::Value = serde_json::from_str(&rx.try_recv()?)?;
    assert_eq!(run["type"], "runLedger");
    assert_eq!(run["codes"], serde_json::json!(["10800", "25300"]));
    assert_eq!(run["gisu"], 45);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct");
    link.push_for_test(Reply::Done {
        files: vec![dir.join("가상상사-계정별원장-9월말.xlsx"), dir.join("가상상사-초기이월-9월말.xlsx")],
        todo: vec![],
        empty: vec![],
        results: Default::default(),
        notes: vec!["가짜 시산표 경고".into()],
        trial: Trial::Noted,
        range: None,
    });
    let finish = |tab: &mut LedgerTab| {
        frame(tab, &ctx, vec![]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while tab.is_busy() {
            tab.poll();
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
    };
    finish(&mut tab);
    let report = &tab.review.as_ref().unwrap().report;
    assert_eq!(report.period.start, site.from);
    assert_eq!(report.period.end.to_string(), "2026-11-30");
    assert_eq!(report.balances.values().copied().collect::<Vec<_>>(), [5700, 3000]);
    assert_eq!(report.coverage.first().map(String::as_str), Some("가짜 시산표 경고"), "시산표 대조 결과는 안내 맨 앞");
    let request = tab.direct.clone().unwrap().request;
    let files = tab.files.clone();
    // 초록 줄은 문구와 상관없이 요청한 계정 수가 맞는 일치 값에서만 나온다.
    let old = "위하고 합계잔액시산표와 받은 원장의 기말 잔액이 2개 계정 모두 같습니다.";
    for (note, trial, green) in [
        ("새 문구", Trial::Match(2), true),
        (old, Trial::Match(1), false),
        (old, Trial::Unknown, false),
        (old, Trial::Noted, false),
        (old, Trial::Differs, false),
    ] {
        tab.change_files();
        tab.fetch = Some(fetch::Fetch::Receiving {
            wait: crate::receiving::Wait::ledger(),
            status: String::new(),
            request: request.clone(),
            accounts: 2,
        });
        link.push_for_test(Reply::Done {
            files: files.clone(),
            todo: vec![],
            empty: vec![],
            results: Default::default(),
            notes: vec![note.into()],
            trial,
            range: None,
        });
        finish(&mut tab);
        let shown = frame(&mut tab, &ctx, vec![]);
        let has = |text: &str| shown.iter().any(|(s, _)| s.contains(text));
        assert_eq!(has("✓ 시산표와 2개 계정 잔액이 모두 같습니다."), green, "{trial:?} {shown:?}");
        assert_eq!(has(note), !green, "{trial:?} {shown:?}");
        assert_eq!(
            has("확인하지 못했습니다"),
            !green && !matches!(trial, Trial::Noted | Trial::Differs),
            "{trial:?} {shown:?}"
        );
        assert!(tab.review.as_ref().unwrap().report.coverage.iter().any(|l| l == note), "엑셀 안내에는 남는다");
    }
    tab.change_files();
    click(&mut tab, "위하고에서 받기");
    link.push_for_test(Reply::LedgerAccounts(LedgerSite { gisu: 46, ..site }));
    frame(&mut tab, &ctx, vec![]);
    assert!(!tab.is_busy());
    assert!(tab.error.contains("다릅니다"));
    assert_eq!(rx.len(), 1);
    Ok(())
}

#[test]
fn the_open_company_is_received_without_typing() {
    use crate::payroll_link::{Link, Wehago};
    let (link, mut rx) = Link::connected();
    let link = std::sync::Arc::new(link);
    let mut tab = LedgerTab {
        wehago: Some(Wehago { link: link.clone(), extension: Ok(PathBuf::new()), register_error: None }),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    crate::style::install(&ctx);
    let hits = frame(&mut tab, &ctx, vec![]);
    assert!(!hits.iter().any(|(s, _)| s == "위하고에서 받기"), "{hits:?}");
    link.show_for_test(serde_json::json!({"access":true, "tabs":1, "mains":1, "company":"가상상사", "gisu":16, "companyCode":"0000000"}));
    frame(&mut tab, &ctx, vec![]);
    let hits = frame(&mut tab, &ctx, vec![]);
    assert!(hits.iter().any(|(s, _)| s == "가상상사 · 제16기"), "{hits:?}");
    let pos = hits.iter().find(|(s, _)| s == "위하고에서 받기").unwrap().1;
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(&mut tab, &ctx, vec![Event::PointerMoved(pos), button(true)]);
    frame(&mut tab, &ctx, vec![button(false)]);
    let probe: serde_json::Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
    assert_eq!(
        (&probe["type"], &probe["company"], &probe["gisu"], &probe["companyCode"]),
        (&"probeLedger".into(), &"가상상사".into(), &16.into(), &"0000000".into())
    );
}
