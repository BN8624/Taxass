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
    let mut out = ctx.run_ui(input, |ui| tab.ui(ui));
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
    view.print(&ctx, keys);
    assert!(view.review.is_none());
    assert!(view.error.contains("다시 대조"), "{}", view.error);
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
