//! Independent read-only final review. Parser faults (including release panic=abort)
//! must not close Taxass or disturb any other tax workflow.
use crate::payroll_link::{Link, Returns, VatReturn, Wehago};
use crate::saved_returns::Lookup;
use crate::{style, widgets};
use chrono::NaiveDate;
use eframe::egui;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
use vat::review::filed::{self, Filed};
use vat::review::{Preview, Report};

#[path = "vat_review_budget.rs"]
mod budget;

const FLAG: &str = "--vat-return-review-worker";
/// 원천징수이행상황신고서 읽기. 급여 화면의 대조 창이 쓴다. [PAY-D20]
const WITHHOLDING: &str = "--withholding-return-review-worker";
/// 녹색 칸을 채워 저장한 결과 엑셀과 위하고에 저장된 신고서. 신고서는 표준 입력으로 받는다. [VAT-D06]
const FILED: &str = "--vat-filed-review-worker";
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
    } else if flag.as_deref() == Some(std::ffi::OsStr::new(FILED)) {
        serde_json::to_vec(&match (args.next(), args.next()) {
            (Some(x), None) => budget::install().and_then(|()| {
                let (company, period, filed): (String, String, Vec<Filed>) =
                    serde_json::from_reader(std::io::stdin().lock()).map_err(|_| UNREADABLE)?;
                filed::compare_file(Path::new(&x), &company, &period, &filed)
            }),
            _ => Err("결과 엑셀 하나가 필요합니다.".into()),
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
    serde_json::from_slice(&isolated(WITHHOLDING, &[p], None)?).map_err(|_| UNREADABLE)?
}
fn load(x: &Path, p: &Path) -> Result<Preview, String> {
    // 시험 실행 파일에는 작업 프로세스가 없어 같은 판독을 바로 부른다. 프로세스 경로는 tests/vat_return_review.rs가 본다.
    if cfg!(test) {
        return vat::review::prepare(x, p);
    }
    serde_json::from_slice(&isolated(FLAG, &[x, p], None)?).map_err(|_| UNREADABLE)?
}
#[derive(Clone)]
struct Ask {
    company: String,
    period: String,
    filed: Vec<Filed>,
}
fn load_filed(x: &Path, ask: &Ask) -> Result<Vec<Report>, String> {
    if cfg!(test) {
        return filed::compare_file(x, &ask.company, &ask.period, &ask.filed);
    }
    let input = serde_json::to_vec(&(&ask.company, &ask.period, &ask.filed)).map_err(|e| e.to_string())?;
    serde_json::from_slice(&isolated(FILED, &[x], Some(input))?).map_err(|_| UNREADABLE)?
}
fn isolated(flag: &str, files: &[&Path], input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    let exe = std::env::current_exe().map_err(|_| "프로그램 경로 조회 실패")?;
    let mut cmd = Command::new(exe);
    cmd.arg(flag)
        .args(files)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().map_err(|_| "대조 프로세스를 시작할 수 없습니다.")?;
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        std::thread::spawn(move || stdin.write_all(&bytes));
    }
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
/// 화면에 나온 결과. `xlsx`는 저장할 때와 같은 결과 엑셀이다.
pub struct Source {
    pub company: String,
    pub period: String,
    pub dates: (NaiveDate, NaiveDate),
    pub xlsx: Vec<u8>,
}
type Reports = Receiver<Result<Vec<Report>, String>>;
/// 가져온 신고서와 결과 하나씩. 신고서와 순서가 같다.
struct Found {
    ask: Ask,
    reports: Vec<Report>,
    chosen: usize,
    /// 놓은 결과 엑셀로 비교했으면 그 이름
    book: Option<String>,
    problem: Option<String>,
    refile: Option<(String, Reports)>,
}
enum State {
    Fetching,
    Comparing(Ask, Reports),
    Found(Box<Found>),
    Missing,
    Failed(String),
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
    source: Option<Source>,
    lookup: Lookup,
    wanted: bool,
    /// 새 대조의 표를 처음 그릴 때 맨 위로 올린다. 표의 스크롤은 egui가 창을 닫아도 기억한다.
    top: bool,
}
impl Default for Dialog {
    fn default() -> Self {
        Self {
            state: State::Pick,
            xlsx: None,
            pdf: None,
            open: false,
            source: None,
            lookup: Lookup::default(),
            wanted: false,
            top: true,
        }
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
fn signed(n: i128) -> String {
    format!("{}{}", if n > 0 { "+" } else { "" }, super::vat_tab::money(n.into()))
}
fn labelled(r: VatReturn) -> Filed {
    let kind = match (r.count, r.late) {
        (0, false) => "정기".into(),
        (0, true) => "기한후".into(),
        (n, false) => format!("수정 {n}차"),
        (n, true) => format!("기한후 수정 {n}차"),
    };
    Filed { label: kind, cells: r.cells }
}
fn receive<T>(rx: &Receiver<Result<T, String>>) -> Option<Result<T, String>> {
    match rx.try_recv() {
        Ok(r) => Some(r),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("판독이 중단되었습니다.".into())),
    }
}
fn same_company(a: &str, b: &str) -> bool {
    a.split_whitespace().flat_map(str::chars).eq(b.split_whitespace().flat_map(str::chars))
}
impl Dialog {
    pub fn is_busy(&self) -> bool {
        self.lookup.is_busy()
            || matches!(&self.state, State::Loading(_) | State::Comparing(..))
            || matches!(&self.state, State::Found(f) if f.refile.is_some())
    }

    /// 창을 연 뒤 화면의 업체·기간·설정이 바뀌어 보이는 대조가 지금 결과의 것이 아님
    pub fn is_stale(&self, now: Option<(String, String)>) -> bool {
        self.open && self.source.as_ref().is_some_and(|s| now != Some((s.company.clone(), s.period.clone())))
    }

    pub fn close(&mut self, link: &Link) {
        self.lookup.stop(link);
        self.open = false;
    }

    /// 지금 화면의 결과와 견줄 신고서를 위하고에서 가져온다.
    pub fn start(&mut self, source: Result<Source, String>) {
        // 도는 조회는 새로 시작할 때 멈춘다. 여기서 버리면 연결이 계속 바쁜 것으로 남는다.
        *self = Self { open: true, lookup: std::mem::take(&mut self.lookup), ..Self::default() };
        match source {
            Ok(s) => (self.state, self.source, self.wanted) = (State::Fetching, Some(s), true),
            Err(e) => self.state = State::Failed(e),
        }
    }

    /// 저장한 결과 엑셀과 신고서 PDF를 직접 고른다.
    fn pick(&mut self) {
        *self = Self { open: true, ..Self::default() }
    }

    pub fn tick(&mut self, ctx: &egui::Context, w: &Wehago) {
        self.fetch(ctx, w);
        self.settle();
    }

    fn fetch(&mut self, ctx: &egui::Context, w: &Wehago) {
        let Some(source) = &self.source else { return };
        if std::mem::take(&mut self.wanted)
            && let Err(e) = self.lookup.start(w, |link| link.probe_vat())
        {
            self.state = State::Failed(e);
        }
        let done = self.lookup.poll(&w.link, |company, _, year, tab| {
            let ask = format!(
                "위하고 상호 '{company}'와 Taxass 업체 '{}'의 이름이 다릅니다. 같은 업체입니까?",
                source.company
            );
            if !same_company(company, &source.company) && !super::vat_tab::confirm("업체명 불일치", &ask) {
                return Err("업체가 달라 신고서를 가져오지 않았습니다.".into());
            }
            w.link.run_vat_returns(company, year, tab, source.dates)
        });
        match done {
            Some(Ok(Returns::Vat(list))) if list.is_empty() => self.state = State::Missing,
            Some(Ok(Returns::Vat(list))) => {
                let filed: Vec<Filed> = list.into_iter().map(labelled).collect();
                let ask = Ask { company: source.company.clone(), period: source.period.clone(), filed: filed.clone() };
                let xlsx = source.xlsx.clone();
                let rx = background(ctx, move || filed::compare(&xlsx, &filed));
                self.state = State::Comparing(ask, rx);
            }
            Some(Ok(Returns::Pay(_))) => self.state = State::Failed("다른 신고서가 왔습니다. 다시 가져오세요.".into()),
            Some(Err(e)) => self.state = State::Failed(e),
            None => {}
        }
        if self.lookup.is_busy() {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
    }

    fn settle(&mut self) {
        if let State::Comparing(_, rx) = &self.state
            && let Some(done) = receive(rx)
            && let State::Comparing(ask, _) = std::mem::replace(&mut self.state, State::Missing)
        {
            self.state = match done {
                Ok(reports) => {
                    let chosen = reports.len().saturating_sub(1);
                    State::Found(Box::new(Found { ask, reports, chosen, book: None, problem: None, refile: None }))
                }
                Err(e) => State::Failed(e),
            };
        }
        if let State::Found(f) = &mut self.state
            && let Some((name, rx)) = &f.refile
            && let Some(done) = receive(rx)
        {
            match done {
                Ok(reports) => (f.reports, f.book, f.problem) = (reports, Some(name.clone()), None),
                Err(e) => f.problem = Some(e),
            }
            f.refile = None;
        }
    }

    /// 창 안에서 `다시 가져오기`를 눌렀으면 true. 그때의 화면 결과로 `start`를 다시 부른다.
    pub fn show(&mut self, ctx: &egui::Context, w: &Wehago) -> bool {
        if !self.open {
            return false;
        }
        self.tick(ctx, w);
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
        let again = egui::Window::new("부가세 · 신고서 대조")
            .open(&mut open)
            .default_width(840.)
            .resizable(true)
            .show(ctx, |ui| self.contents(ui))
            .and_then(|r| r.inner)
            .unwrap_or_default();
        self.open &= open;
        if !self.open || !matches!(self.state, State::Fetching) {
            self.lookup.stop(&w.link);
        }
        again
    }

    /// 창이 열려 있을 때 끌어다 놓은 파일. 부가세 화면은 이때 파일을 받지 않으므로 여기서 받지 않으면 사라진다.
    fn take_files(&mut self, ctx: &egui::Context, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        if let State::Found(f) = &mut self.state
            && let [file] = files.as_slice()
            && file.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsx"))
        {
            let (file, ask) = (file.clone(), f.ask.clone());
            let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            f.refile = Some((name, background(ctx, move || load_filed(&file, &ask))));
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
        self.state = State::Loading(background(ctx, move || load(&x, &p)));
    }

    fn head(&self, ui: &mut egui::Ui, tail: &str) {
        if let Some(s) = &self.source {
            let text = format!("{} · {} · {} ~ {} · {tail}", s.company, s.period, s.dates.0, s.dates.1);
            ui.label(egui::RichText::new(text).color(style::MUTED));
        }
    }

    fn contents(&mut self, ui: &mut egui::Ui) -> bool {
        match &mut self.state {
            State::Fetching | State::Comparing(..) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("위하고에서 신고서를 가져오는 중입니다. {}", self.lookup.status));
                });
                if ui.button("닫기").clicked() {
                    self.open = false;
                }
                return false;
            }
            State::Found(_) => self.head(ui, "위하고에서 가져옴"),
            _ => {}
        }
        let web = matches!(self.state, State::Found(_) | State::Missing | State::Failed(_));
        match &mut self.state {
            State::Fetching | State::Comparing(..) => {}
            State::Failed(e) => {
                widgets::strip(ui, Some(false), e, None);
            }
            State::Missing => {
                let period = self.source.as_ref().map_or("", |s| &s.period);
                let text = format!(
                    "위하고에 저장된 {period} 신고서가 없습니다. 위하고에서 신고서를 저장한 뒤 다시 가져오세요."
                );
                widgets::strip(ui, None, &text, None);
            }
            State::Found(f) => {
                ui.horizontal_wrapped(|ui| {
                    for (i, r) in f.ask.filed.iter().enumerate() {
                        ui.selectable_value(&mut f.chosen, i, &r.label);
                    }
                    if f.refile.is_some() {
                        ui.spinner();
                    }
                });
                if let Some(e) = &f.problem {
                    ui.colored_label(style::ERROR, e);
                }
                ui.label(match &f.book {
                    Some(name) => format!("놓은 엑셀 {name}의 값으로 비교했습니다."),
                    None => "녹색 칸은 0으로 보고 비교했습니다. 녹색 칸을 채워 저장한 결과 엑셀을 이 창에 끌어다 놓으면 그 값으로 다시 비교합니다.".into(),
                });
                if let Some(r) = f.reports.get(f.chosen) {
                    show_report(ui, r, std::mem::take(&mut self.top));
                }
            }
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
                    self.pick();
                }
            }
            State::Done(report) => {
                let id = &report.identity;
                ui.strong(format!("{} · {}", id.return_name, id.period));
                show_report(ui, report, std::mem::take(&mut self.top));
                if ui.button("파일 다시 선택").clicked() {
                    self.pick();
                }
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let again = ui.button(if web { "다시 가져오기" } else { "위하고에서 가져오기" }).clicked();
            if web && ui.button("PDF로 대조").clicked() {
                self.pick();
            }
            if ui.button("닫기").clicked() {
                self.open = false;
            }
            again
        })
        .inner
    }
}

fn background<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Receiver<Result<T, String>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(work());
        ctx.request_repaint();
    });
    rx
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

fn show_report(ui: &mut egui::Ui, report: &Report, top: bool) {
    let id = &report.identity;
    if id.workbook_validation != "완료" {
        ui.colored_label(
            crate::style::ERROR,
            format!("집계표 저장 당시 검산 {}: 금액 일치와 별도로 검토하세요.", id.workbook_validation),
        );
    }
    let missing = report.rows.iter().filter(|r| r.difference().is_none()).count();
    let diff = report.rows.iter().filter(|r| r.difference().is_some_and(|d| d != 0)).count();
    let settled = id.workbook_validation == "완료" && id.workbook_alerts.is_empty();
    match diff + missing {
        0 if report.outside.is_empty() && !settled => {
            widgets::strip(ui, Some(true), "비교한 금액은 모두 같습니다.", None)
        }
        0 if report.outside.is_empty() => widgets::strip(ui, Some(true), "신고서와 결과의 금액이 모두 같습니다.", None),
        0 => widgets::strip(ui, None, "비교한 금액은 모두 같습니다. 별도로 확인할 항목이 있습니다.", None),
        n => {
            let text = format!("{}개 금액 가운데 {n}개가 다르거나 비교할 수 없습니다.", report.rows.len());
            widgets::strip(ui, Some(false), &text, None)
        }
    };
    for (check, detail) in &id.workbook_alerts {
        widgets::strip(ui, Some(false), &format!("{check} 확인 필요 · {detail}"), None);
    }
    ui.label(format!(
        "대조 {}개 · 금액 차이 {}개 · 비교 불가 {}개 · 별도 검토 {}개",
        report.rows.len(),
        diff,
        missing,
        report.outside.len()
    ));
    ui.label("차이 = Taxass − 신고서(원). 항목 합계만 비교합니다. 공제 자격·부속명세·신고 전체의 적정성은 판정하지 않습니다.");
    let mut area = egui::ScrollArea::both().max_height(410.).min_scrolled_height(410.);
    if top {
        area = area.scroll_offset(egui::Vec2::ZERO);
    }
    area.show(ui, |ui| {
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
                        ui.colored_label(crate::style::ERROR, signed(n));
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
        let mut out = ctx.run_ui(input, |ui| _ = dialog.contents(ui));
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
        let w = crate::payroll_link::shared();
        let ctx = egui::Context::default();
        let wait = |view: &mut Dialog| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while view.is_busy() {
                let mut out = ctx.run_ui(Default::default(), |ui| _ = view.show(ui.ctx(), &w));
                out.textures_delta.clear();
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        for drops in [vec![vec![xlsx.clone(), pdf.clone()]], vec![vec![pdf.clone()], vec![xlsx.clone()]]] {
            let mut view = Dialog::default();
            view.pick();
            for files in drops {
                assert!(matches!(view.state, State::Pick));
                view.take_files(&ctx, files);
            }
            wait(&mut view);
            assert!(matches!(view.state, State::Check(_)));
            let mut out = ctx.run_ui(Default::default(), |ui| _ = view.show(ui.ctx(), &w));
            out.textures_delta.clear();
            assert!(format!("{:?}", out.shapes).contains("이 신고서로 대조"));
            view.take_files(&ctx, vec![dir.join("other-name.pdf")]);
            wait(&mut view);
            assert!(matches!(&view.state, State::Error(e) if e.contains("사업장명 불일치")));
        }
        let mut view = Dialog::default();
        view.pick();
        view.take_files(&ctx, vec!["그림.png".into()]);
        assert!(matches!(view.state, State::Error(_)));
    }
    #[test]
    fn differences_show_their_sign_and_commas() {
        assert_eq!([signed(-1_234_567), signed(7), signed(1_000)], ["-1,234,567", "+7", "+1,000"]);
    }

    #[test]
    fn equal_amounts_do_not_hide_a_source_that_still_needs_checking() {
        let p = vat::review::prepare_bytes(
            include_bytes!("../../vat/tests/review-fixtures/finalized.xlsx"),
            include_bytes!("../../vat/tests/review-fixtures/one-won.pdf"),
        )
        .unwrap();
        let mut report = p.confirm();
        for row in &mut report.rows {
            row.workbook = Ok(0);
            row.pdf = Ok(0);
        }
        report.outside.clear();
        report.identity.workbook_validation = "완료".into();
        let ctx = egui::Context::default();
        let seen = |report: &Report| {
            let mut out = ctx.run_ui(Default::default(), |ui| show_report(ui, report, true));
            out.textures_delta.clear();
            format!("{:?}", out.shapes)
        };
        assert!(seen(&report).contains("신고서와 결과의 금액이 모두 같습니다."));
        report.identity.workbook_alerts = vec![("위하고 월계 대조".into(), "합계와 비교하세요.".into())];
        let text = seen(&report);
        assert!(text.contains("비교한 금액은 모두 같습니다.") && !text.contains("신고서와 결과의 금액이 모두"));
        assert!(text.contains("위하고 월계 대조 확인 필요 · 합계와 비교하세요."));
    }

    #[test]
    fn a_new_comparison_starts_at_the_top_of_the_table() {
        let done = || {
            let p = vat::review::prepare_bytes(
                include_bytes!("../../vat/tests/review-fixtures/finalized.xlsx"),
                include_bytes!("../../vat/tests/review-fixtures/one-won.pdf"),
            )
            .unwrap();
            Dialog { state: State::Done(p.confirm()), open: true, ..Default::default() }
        };
        let ctx = egui::Context::default();
        let head = |view: &mut Dialog, events| {
            paint(view, &ctx, events).iter().find(|(s, _)| s == "신고서 항목").map(|(_, p)| p.y)
        };
        let mut view = done();
        let at_top = head(&mut view, vec![]).unwrap();
        let over = Pos2::new(60., at_top + 100.);
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -300.),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Default::default(),
        };
        head(&mut view, vec![Event::PointerMoved(over)]);
        head(&mut view, vec![wheel]);
        for _ in 0..30 {
            head(&mut view, vec![]);
        }
        assert!(head(&mut view, vec![]).is_none_or(|y| y < at_top - 50.), "보던 대조는 내린 자리에 머문다");
        assert_eq!(head(&mut done(), vec![]), Some(at_top));
    }

    // [VAT-D06]
    #[test]
    fn saved_returns_are_compared_with_the_result_on_screen() {
        use crate::payroll_link::{Event as News, Link};
        let (link, mut sent) = Link::connected();
        let link = std::sync::Arc::new(link);
        let w = Wehago { link: link.clone(), extension: Ok(PathBuf::new()), register_error: None };
        let source = || Source {
            company: "가상상사".into(),
            period: "2026년 1기 예정".into(),
            dates: ("2026-01-01".parse().unwrap(), "2026-03-31".parse().unwrap()),
            xlsx: include_bytes!("../../vat/tests/review-fixtures/finalized.xlsx").to_vec(),
        };
        let ctx = egui::Context::default();
        let seen = |view: &mut Dialog| {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                let mut out = ctx.run_ui(Default::default(), |ui| _ = view.show(ui.ctx(), &w));
                out.textures_delta.clear();
                if !matches!(view.state, State::Comparing(..)) {
                    return format!("{:?}", out.shapes);
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let done = || News::Done {
            files: vec![],
            todo: vec![],
            empty: vec![],
            results: Default::default(),
            notes: vec![],
            trial: Default::default(),
            range: None,
        };
        let fetch = |view: &mut Dialog, list: Vec<VatReturn>| {
            view.start(Ok(source()));
            seen(view);
            link.push_for_test(News::Site {
                company: "가상 상사".into(),
                company_code: "1000001".into(),
                year: 2026,
                tab_id: 7,
            });
            seen(view);
            link.push_for_test(News::Returns(Returns::Vat(list)));
            link.push_for_test(done());
            seen(view);
            // 창은 내용이 바뀐 다음 그리기에서 커진다.
            seen(view);
            seen(view)
        };
        let filed = |count| VatReturn { count, late: false, cells: [("3004".to_string(), "1".to_string())].into() };
        let mut view = Dialog::default();
        let text = fetch(&mut view, vec![filed(0), filed(1)]);
        assert!(sent.try_recv().unwrap().contains("probeVat"));
        let run = sent.try_recv().unwrap();
        assert!(["runVatReturns", "20260101", "20260331"].iter().all(|s| run.contains(s)), "{run}");
        for s in ["정기", "수정 1차", "위하고에서 가져옴", "다시 가져오기", "PDF로 대조", "녹색 칸은 0으로"]
        {
            assert!(text.contains(s), "{s}");
        }
        assert!(matches!(&view.state, State::Found(f) if f.chosen == 1), "가장 나중 신고서를 먼저 보인다");
        assert!(view.is_stale(None) && !view.is_stale(Some(("가상상사".into(), "2026년 1기 예정".into()))));

        assert!(fetch(&mut view, vec![]).contains("위하고에 저장된 2026년 1기 예정 신고서가 없습니다"));

        view.start(Ok(source()));
        seen(&mut view);
        view.start(Ok(source()));
        seen(&mut view);
        assert!(view.lookup.is_busy(), "가져오는 중에 다시 눌러도 새로 시작한다");
        view.close(&link);
        assert!(link.probe_vat().is_ok(), "창을 닫으면 연결이 풀린다");
    }
}
