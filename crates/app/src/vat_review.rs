//! Independent read-only final review. Parser faults (including release panic=abort)
//! must not close Taxass or disturb any other tax workflow.
use eframe::egui;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
use vat::review::{Preview, Report};

#[path = "vat_review_budget.rs"]
mod budget;

const FLAG: &str = "--vat-return-review-worker";
/// 원천징수이행상황신고서 읽기. 급여 화면의 대조 창이 쓴다. [PAY-D20]
const WITHHOLDING: &str = "--withholding-return-review-worker";
const UNREADABLE: &str = "파일 판독 결과를 확인할 수 없습니다.";
pub(crate) fn worker() -> bool {
    let mut args = std::env::args_os().skip(1);
    let flag = args.next();
    let bytes = if flag.as_deref() == Some(std::ffi::OsStr::new(FLAG)) {
        serde_json::to_vec(&match (args.next(), args.next(), args.next()) {
            (Some(x), Some(p), None) => {
                budget::install().and_then(|()| vat::review::prepare(Path::new(&x), Path::new(&p)))
            }
            _ => Err("두 입력 파일이 필요합니다.".into()),
        })
    } else if flag.as_deref() == Some(std::ffi::OsStr::new(WITHHOLDING)) {
        serde_json::to_vec(&match (args.next(), args.next()) {
            (Some(p), None) => budget::install().and_then(|()| vat::review::withholding::read(Path::new(&p))),
            _ => Err("신고서 PDF 하나가 필요합니다.".into()),
        })
    } else {
        return false;
    };
    if let Ok(bytes) = bytes {
        let _ = std::io::stdout().lock().write_all(&bytes);
    }
    true
}
pub(crate) fn withholding(p: &Path) -> Result<vat::review::withholding::Withholding, String> {
    if cfg!(test) {
        return vat::review::withholding::read(p);
    }
    serde_json::from_slice(&isolated(WITHHOLDING, &[p])?).map_err(|_| UNREADABLE)?
}
fn load(x: &Path, p: &Path) -> Result<Preview, String> {
    // 시험 실행 파일에는 작업 프로세스가 없어 같은 판독을 바로 부른다. 프로세스 경로는 tests/vat_return_review.rs가 본다.
    if cfg!(test) {
        return vat::review::prepare(x, p);
    }
    serde_json::from_slice(&isolated(FLAG, &[x, p])?).map_err(|_| UNREADABLE)?
}
fn isolated(flag: &str, files: &[&Path]) -> Result<Vec<u8>, String> {
    let exe = std::env::current_exe().map_err(|_| "프로그램 경로 조회 실패")?;
    let mut cmd = Command::new(exe);
    cmd.arg(flag).args(files).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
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
    read.join().map_err(|_| "결과 수신 실패")?.map_err(|_| "결과 읽기 실패".into())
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
    pub fn is_busy(&self) -> bool {
        matches!(self.state, State::Loading(_))
    }

    pub fn start(&mut self) {
        *self = Self { open: true, ..Self::default() }
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        self.take_files(ctx, ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect()));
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

    /// 창이 열려 있을 때 끌어다 놓은 파일. 부가세 화면은 이때 파일을 받지 않으므로 여기서 받지 않으면 사라진다.
    fn take_files(&mut self, ctx: &egui::Context, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        let mut taken = false;
        for file in files {
            let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase());
            let slot = match ext.as_deref() {
                Some("xlsx" | "xlsm") => &mut self.xlsx,
                Some("pdf") => &mut self.pdf,
                _ => continue,
            };
            *slot = Some(file);
            taken = true;
        }
        if taken {
            self.compare(ctx);
        } else {
            self.state = State::Error("결과 엑셀(.xlsx)이나 신고서 PDF만 놓을 수 있습니다.".into());
        }
    }

    /// 두 파일이 다 있으면 읽기 시작한다. 하나뿐이면 나머지를 고르는 화면에 머문다.
    fn compare(&mut self, ctx: &egui::Context) {
        let (Some(x), Some(p)) = (self.xlsx.clone(), self.pdf.clone()) else {
            self.state = State::Pick;
            return;
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(load(&x, &p));
            ctx.request_repaint();
        });
        self.state = State::Loading(rx);
    }

    fn contents(&mut self, ui: &mut egui::Ui) {
        match &self.state {
            State::Pick | State::Error(_) => {
                ui.label("저장한 Taxass 결과 엑셀과 일반과세자 신고서 PDF를 선택하거나 이 창에 끌어다 놓으세요. 빈 녹색 칸은 0으로 봅니다.");
                ui.label("지원: 2026. 3. 20. 개정 본지 1쪽, 텍스트 PDF. 파일을 수정하거나 전송하지 않습니다.");
                if let State::Error(e) = &self.state {
                    ui.colored_label(crate::style::ERROR, e);
                }
                let changed_xlsx = pick(ui, "결과 엑셀 선택", &["xlsx", "xlsm"], &mut self.xlsx);
                let changed_pdf = pick(ui, "신고서 PDF 선택", &["pdf"], &mut self.pdf);
                if changed_xlsx || changed_pdf {
                    self.compare(ui.ctx());
                }
            }
            State::Loading(_) => {
                ui.spinner();
                ui.label("이 PC에서 두 파일을 읽는 중입니다.");
            }
            State::Check(pre) => {
                let id = &pre.identity;
                ui.strong("사업장명과 신고기간이 일치합니다. 이 신고서로 대조할까요?");
                ui.label(format!("{} · {} · {}", id.return_name, id.dates, id.kind));
                if ui.button("이 신고서로 대조").clicked()
                    && let State::Check(p) = std::mem::replace(&mut self.state, State::Pick)
                {
                    self.state = State::Done(p.confirm());
                }
                if ui.button("파일 다시 선택").clicked() {
                    self.start();
                }
            }
            State::Done(report) => {
                show_report(ui, report);
                if ui.button("파일 다시 선택").clicked() {
                    self.start();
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
    ui.strong(format!("{} · {}", id.return_name, id.period));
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
        assert!(labels.iter().any(|(s, _)| s.contains("가상상사") && s.contains("2026-01-01")));
        assert!(!labels.iter().any(|(s, _)| s.contains("000-00-00000") || s.contains("사업자등록번호")));
        assert!(!labels.iter().any(|(s, _)| s == "차이(원)"));
        let pos = labels.iter().find(|(s, _)| s == "이 신고서로 대조").unwrap().1;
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

    #[test]
    fn files_dropped_on_the_open_dialog_are_compared() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../vat/tests/review-fixtures");
        let (xlsx, pdf) = (dir.join("finalized.xlsx"), dir.join("one-won.pdf"));
        let ctx = egui::Context::default();
        let wait = |view: &mut Dialog| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while view.is_busy() {
                let mut out = ctx.run_ui(Default::default(), |ui| view.show(ui.ctx()));
                out.textures_delta.clear();
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        for drops in [vec![vec![xlsx.clone(), pdf.clone()]], vec![vec![pdf.clone()], vec![xlsx.clone()]]] {
            let mut view = Dialog::default();
            view.start();
            for files in drops {
                assert!(matches!(view.state, State::Pick));
                view.take_files(&ctx, files);
            }
            wait(&mut view);
            assert!(matches!(view.state, State::Check(_)));
            let mut out = ctx.run_ui(Default::default(), |ui| view.show(ui.ctx()));
            out.textures_delta.clear();
            assert!(format!("{:?}", out.shapes).contains("이 신고서로 대조"));
            view.take_files(&ctx, vec![dir.join("other-name.pdf")]);
            wait(&mut view);
            assert!(matches!(&view.state, State::Error(e) if e.contains("사업장명 불일치")));
        }
        let mut view = Dialog::default();
        view.start();
        view.take_files(&ctx, vec!["그림.png".into()]);
        assert!(matches!(view.state, State::Error(_)));
    }
}
