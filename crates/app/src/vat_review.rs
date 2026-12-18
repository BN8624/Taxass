//! Independent read-only final review. Parser faults (including release panic=abort)
//! must not close Taxass or disturb any other tax workflow.
use eframe::egui;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
use vat::review::{Preview, Report};

const FLAG: &str = "--vat-return-review-worker";
pub(crate) fn worker() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(FLAG)) {
        return false;
    }
    let result = match (args.next(), args.next(), args.next()) {
        (Some(x), Some(p), None) => vat::review::prepare(Path::new(&x), Path::new(&p)),
        _ => Err("두 입력 파일이 필요합니다.".into()),
    };
    if let Ok(bytes) = serde_json::to_vec(&result) {
        let _ = std::io::stdout().lock().write_all(&bytes);
    }
    true
}
fn load(x: &Path, p: &Path) -> Result<Preview, String> {
    let exe = std::env::current_exe().map_err(|_| "프로그램 경로 조회 실패")?;
    let mut cmd = Command::new(exe);
    cmd.arg(FLAG).arg(x).arg(p).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().map_err(|_| "대조 프로세스를 시작할 수 없습니다.")?;
    let stdout = child.stdout.take().ok_or("결과 수신 실패")?;
    let read = std::thread::spawn(move || {
        let mut b = Vec::new();
        stdout.take(128 * 1024).read_to_end(&mut b).map(|_| b)
    });
    let deadline = Instant::now() + Duration::from_secs(50);
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                if !exit.success() {
                    return Err("파일 판독 실패: 본문 텍스트가 있는 지원 서식을 선택하세요.".into());
                }
                break;
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("파일 판독 제한 시간을 넘었습니다. 대조하지 않았습니다.".into());
            }
        }
    }
    let bytes = read.join().map_err(|_| "결과 수신 실패")?.map_err(|_| "결과 읽기 실패")?;
    serde_json::from_slice(&bytes).map_err(|_| "파일 판독 결과를 확인할 수 없습니다.")?
}
enum State {
    Pick,
    Loading(Receiver<Result<Preview, String>>),
    Check(Preview),
    Done(Report),
    Error(String),
}
pub struct Dialog {
    state: State,
    xlsx: Option<PathBuf>,
    pdf: Option<PathBuf>,
    pub open: bool,
}
impl Default for Dialog {
    fn default() -> Self {
        Self { state: State::Pick, xlsx: None, pdf: None, open: false }
    }
}
fn filename(x: &Option<PathBuf>) -> String {
    x.as_ref().and_then(|p| p.file_name()).map_or_else(|| "선택 안 함".into(), |f| f.to_string_lossy().into_owned())
}
fn display(x: &Result<i64, String>) -> String {
    match x {
        Ok(n) => super::vat_tab::money((*n).into()),
        Err(s) => format!("비교 불가: {s}"),
    }
}
impl Dialog {
    pub fn start(&mut self) {
        *self = Self { open: true, ..Self::default() }
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        if let State::Loading(rx) = &self.state {
            match rx.try_recv() {
                Ok(Ok(p)) => self.state = State::Check(p),
                Ok(Err(e)) => self.state = State::Error(e),
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => self.state = State::Error("판독이 중단되었습니다.".into()),
            }
        }
        let mut open = true;
        egui::Window::new("최종 신고서 대조")
            .open(&mut open)
            .default_width(840.)
            .resizable(true)
            .show(ctx, |ui| self.contents(ui));
        self.open = open;
    }

    fn contents(&mut self, ui: &mut egui::Ui) {
        match &self.state {
            State::Pick | State::Error(_) => {
                ui.label("녹색 칸 입력을 마치고 저장한 Taxass 결과 엑셀과 일반과세자 신고서 PDF를 선택하세요.");
                ui.label("지원: 2026. 3. 20. 개정 본지 1쪽, 텍스트 PDF. 파일을 수정하거나 전송하지 않습니다.");
                if let State::Error(e) = &self.state {
                    ui.colored_label(crate::style::ERROR, e);
                }
                if pick(ui, "결과 엑셀 선택", &["xlsx", "xlsm"], &mut self.xlsx)
                    | pick(ui, "신고서 PDF 선택", &["pdf"], &mut self.pdf)
                {
                    self.state = State::Pick;
                }
                let ready = self.xlsx.is_some() && self.pdf.is_some();
                if ui.add_enabled(ready, egui::Button::new("신고서 정보 확인")).clicked()
                    && let (Some(x), Some(p)) = (self.xlsx.clone(), self.pdf.clone())
                {
                    let (tx, rx) = mpsc::channel();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(load(&x, &p));
                        ctx.request_repaint();
                    });
                    self.state = State::Loading(rx);
                }
            }
            State::Loading(_) => {
                ui.spinner();
                ui.label("이 PC에서 두 파일을 읽는 중입니다.");
            }
            State::Check(pre) => {
                let id = &pre.identity;
                ui.strong("사업장 이름 일치 · 같은 사업자라는 자동 확인은 아닙니다.");
                ui.label(format!(
                    "집계표: {} / {} / 저장 당시 검산 {}",
                    id.workbook_name, id.period, id.workbook_validation
                ));
                ui.label(format!("신고서: {} / 사업자등록번호 {}", id.return_name, id.business_number));
                ui.label(format!("신고기간: {} · {} · PDF {}쪽 중 본지 1쪽만 대조", id.dates, id.kind, id.pages));
                ui.label("집계표에는 등록번호·정기/수정 구분이 없습니다. 위 정보가 검토할 정기 신고서와 같은지 확인하세요. 수정신고서는 지원하지 않습니다.");
                if ui.button("이 사업자의 정기 신고서임을 확인하고 금액 대조").clicked()
                    && let State::Check(p) = std::mem::replace(&mut self.state, State::Pick)
                {
                    self.state = State::Done(p.confirm());
                }
                if ui.button("파일 다시 선택").clicked() {
                    self.state = State::Pick;
                }
            }
            State::Done(report) => {
                show_report(ui, report);
                if ui.button("파일 다시 선택").clicked() {
                    self.state = State::Pick;
                }
            }
        }
    }
}

fn pick(ui: &mut egui::Ui, label: &str, exts: &[&str], file: &mut Option<PathBuf>) -> bool {
    ui.horizontal(|ui| {
        let mut changed = false;
        if ui.button(label).clicked()
            && let Some(p) = rfd::FileDialog::new().add_filter(label, exts).pick_file()
        {
            *file = Some(p);
            changed = true;
        }
        ui.label(filename(file));
        changed
    })
    .inner
}

fn show_report(ui: &mut egui::Ui, report: &Report) {
    let id = &report.identity;
    ui.strong(format!("{} ({}) · {} · 담당자 확인", id.return_name, id.business_number, id.period));
    if id.workbook_validation != "완료" {
        ui.colored_label(
            crate::style::ERROR,
            format!("집계표 저장 당시 검산 {}: 금액 일치와 별도로 검토하세요.", id.workbook_validation),
        );
    }
    let missing = report.rows.iter().filter(|r| r.difference().is_none()).count();
    let diff = report.rows.iter().filter(|r| r.difference().is_some_and(|d| d != 0)).count();
    ui.label(format!(
        "대조 {}개 · 금액 차이 {}개 · 비교 불가 {}개 · 별도 검토 {}개",
        report.rows.len(),
        diff,
        missing,
        report.outside.len()
    ));
    ui.label("차이 = Taxass − 신고서(원). 항목 합계만 비교합니다. 공제 자격·부속명세·신고 전체의 적정성은 판정하지 않습니다.");
    egui::ScrollArea::both().max_height(410.).show(ui, |ui| {
        egui::Grid::new("vat-return-rows").striped(true).show(ui, |ui| {
            for h in ["신고서 항목", "Taxass", "위하고 신고서", "차이(원)"] {
                ui.strong(h);
            }
            ui.end_row();
            for row in &report.rows {
                ui.label(&row.item);
                ui.label(display(&row.workbook));
                ui.label(display(&row.pdf));
                match row.difference() {
                    None => {
                        ui.colored_label(crate::style::MUTED, "비교 불가");
                    }
                    Some(0) => {
                        ui.label("0");
                    }
                    Some(n) => {
                        ui.colored_label(crate::style::ERROR, format!("{n:+}"));
                    }
                }
                ui.end_row();
            }
        });
        if !report.outside.is_empty() {
            ui.collapsing(format!("별도 확인할 비대응 항목 {}개", report.outside.len()), |ui| {
                for msg in &report.outside {
                    ui.colored_label(crate::style::ERROR, msg);
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Pos2, Shape};
    fn paint(dialog: &mut Dialog, ctx: &egui::Context, events: Vec<Event>) -> Vec<(String, Pos2)> {
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1100., 800.))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| dialog.contents(ui));
        out.textures_delta.clear(); // Headless: no renderer consumes the font atlas.
        fn collect(s: &Shape, out: &mut Vec<(String, Pos2)>) {
            match s {
                Shape::Text(t) => out.push((t.galley.job.text.clone(), t.pos + t.galley.rect.center().to_vec2())),
                Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut labels = vec![];
        for s in &out.shapes {
            collect(&s.shape, &mut labels);
        }
        labels
    }
    #[test]
    fn user_must_click_confirmation_before_the_amount_table_appears() {
        let p = vat::review::prepare_bytes(
            include_bytes!("../../vat/tests/review-fixtures/finalized.xlsx"),
            include_bytes!("../../vat/tests/review-fixtures/one-won.pdf"),
        )
        .unwrap();
        let mut view = Dialog { state: State::Check(p), open: true, ..Default::default() };
        let ctx = egui::Context::default();
        let labels = paint(&mut view, &ctx, vec![]);
        assert!(labels.iter().any(|(s, _)| s.contains("000-00-00000")));
        assert!(!labels.iter().any(|(s, _)| s == "차이(원)"));
        let pos = labels.iter().find(|(s, _)| s.starts_with("이 사업자의 정기")).unwrap().1;
        let click = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        paint(&mut view, &ctx, vec![Event::PointerMoved(pos), click(true)]);
        paint(&mut view, &ctx, vec![click(false)]);
        let labels = paint(&mut view, &ctx, vec![]);
        assert!(labels.iter().any(|(s, _)| s.contains("금액 차이 1개")), "{labels:?}");
    }
}
