//! 원천징수이행상황신고서 PDF와 장부의 대조 창(사용자 2026-12-24 시안 승인). 신고서 값은 보여 주기만 한다. [PAY-D20]
use super::*;
use payroll::compare::{Comparison, Filed, FiledRow, compare};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use vat::review::withholding::Withholding;

enum State {
    Pick,
    Loading(Receiver<Result<Withholding, String>>),
    Read(Withholding),
    Error(String),
}

pub(super) struct Dialog {
    pub(super) open: bool,
    state: State,
}

impl Default for Dialog {
    fn default() -> Self {
        Self { open: false, state: State::Pick }
    }
}

fn filed(r: &Withholding) -> Filed {
    Filed {
        amended: r.amended,
        semiannual: r.semiannual,
        earned: r.earned,
        paid: r.paid,
        rows: r
            .rows
            .iter()
            .map(|x| FiledRow { code: x.code.clone(), values: [x.people.clone(), x.pay.clone(), x.tax.clone()] })
            .collect(),
    }
}

/// 신고서가 이 장부의 것일 때만 대조한다. `period`가 전체가 아니면 그 기간의 신고서여야 한다.
fn check(r: &Withholding, b: &Book, employer: &str, period: Period) -> Result<Comparison, String> {
    let office = &b.office().name;
    if !r.belongs_to(office) && (employer.trim().is_empty() || !r.belongs_to(employer)) {
        return Err(format!("신고서의 업체는 ‘{}’, 장부는 ‘{office}’입니다. 대조하지 않았습니다.", r.name));
    }
    let c = compare(b, &filed(r))?;
    if period != Period::All && period != c.period {
        return Err(format!(
            "이 PDF는 {} 신고서이고 지금 고른 기간은 {}입니다. 대조하지 않았습니다.",
            c.period.label(),
            period.label()
        ));
    }
    Ok(c)
}

fn won(v: &Result<i64, String>) -> String {
    v.as_ref().map_or_else(|_| "읽지 못함".into(), |n| payroll::num(*n))
}

impl Dialog {
    pub(super) fn start(&mut self) {
        *self = Self { open: true, state: State::Pick };
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        book: &Book,
        employer: &str,
        period: Period,
        dropped: &[PathBuf],
    ) {
        if !self.open {
            return;
        }
        if !dropped.is_empty() {
            let pdf = |p: &&PathBuf| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
            match (dropped, dropped.iter().find(pdf)) {
                ([_], Some(p)) => self.read(ctx, p.clone()),
                _ => self.state = State::Error("원천징수이행상황신고서 PDF 하나만 놓으세요.".into()),
            }
        }
        if let State::Loading(rx) = &self.state {
            match rx.try_recv() {
                Ok(Ok(r)) => self.state = State::Read(r),
                Ok(Err(e)) => self.state = State::Error(e),
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => self.state = State::Error("판독이 중단되었습니다.".into()),
            }
        }
        let mut open = true;
        egui::Window::new("원천세 신고서 대조")
            .open(&mut open)
            .default_width(600.0)
            .resizable(true)
            .show(ctx, |ui| self.contents(ui, book, employer, period));
        self.open &= open;
    }

    fn read(&mut self, ctx: &egui::Context, pdf: PathBuf) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::vat_review::withholding(&pdf));
            ctx.request_repaint();
        });
        self.state = State::Loading(rx);
    }

    fn contents(&mut self, ui: &mut egui::Ui, book: &Book, employer: &str, period: Period) {
        let l = book.ledger();
        let mut pick = "신고서 PDF 선택";
        match &self.state {
            State::Pick => {
                ui.label(
                    "위하고에서 PDF로 저장한 원천징수이행상황신고서(정기·기한후·수정신고)를 고르거나 이 창에 끌어다 놓으세요.",
                );
                ui.label(RichText::new("장부와 비교만 합니다. PDF의 값은 장부에 넣지 않습니다.").color(style::MUTED));
            }
            State::Loading(_) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("이 PC에서 신고서를 읽는 중입니다.");
                });
                return;
            }
            State::Error(e) => {
                widgets::strip(ui, Some(false), e, None);
                pick = "다른 PDF 선택";
            }
            State::Read(r) => {
                pick = "다른 PDF 선택";
                match check(r, book, employer, period) {
                    Err(e) => {
                        widgets::strip(ui, Some(false), &e, None);
                    }
                    Ok(c) => {
                        let mut head = format!(
                            "{} · {}년 {} · {}",
                            book.office().name,
                            l.year,
                            c.period.label(),
                            if l.semiannual { "반기 신고" } else { "매월 신고" }
                        );
                        if l.semiannual {
                            head.push_str(if l.deferred { " · 익월지급" } else { " · 당월지급" });
                        }
                        let kind = if r.amended { "수정신고" } else { "정기신고(기한후 포함)" };
                        head.push_str(&format!(" · {kind} · {}과 비교", c.basis));
                        ui.label(RichText::new(head).color(style::MUTED));
                        show(ui, &c);
                    }
                }
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(pick).clicked()
                && let Some(p) = rfd::FileDialog::new().add_filter("신고서 PDF", &["pdf"]).pick_file()
            {
                self.read(ui.ctx(), p);
            }
            if ui.button("닫기").clicked() {
                self.open = false;
            }
        });
    }
}

fn show(ui: &mut egui::Ui, c: &Comparison) {
    match c.differing() {
        0 => widgets::strip(ui, Some(true), "신고서의 총지급액과 소득세가 장부와 모두 같습니다.", None),
        n => widgets::strip(
            ui,
            Some(false),
            &format!("{}개 항목 가운데 {n}개가 다르거나 비교할 수 없습니다.", c.lines.len()),
            None,
        ),
    };
    for note in &c.notes {
        ui.add(egui::Label::new(RichText::new(format!("· {note}")).color(style::ERROR)).wrap());
    }
    ui.add_space(4.0);
    egui::ScrollArea::vertical().max_height(430.0).show(ui, |ui| {
        egui::Grid::new("withholding-return").num_columns(5).min_col_width(70.0).spacing([22.0, 6.0]).show(ui, |ui| {
            let right = |ui: &mut egui::Ui, text: RichText| {
                // 폭을 못 박지 않으면 열이 글자에 맞춰 줄거나 창 끝까지 벌어진다.
                let size = egui::vec2(105.0, ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.set_min_size(size);
                    ui.label(text);
                });
            };
            ui.strong("신고서 항목");
            ui.label("");
            for h in ["인원(참고)", "총지급액", "소득세"] {
                right(ui, RichText::new(h).strong());
            }
            ui.end_row();
            for line in &c.lines {
                let name = format!("{} {}", line.code, line.label);
                if line.matches() {
                    ui.label(name);
                    ui.colored_label(style::OK, "같음");
                    for (i, v) in line.filed.iter().enumerate() {
                        right(ui, RichText::new(won(v)).color(if i == 0 { style::MUTED } else { style::INK }));
                    }
                    ui.end_row();
                    continue;
                }
                ui.strong(name);
                ui.label("장부");
                right(ui, RichText::new(line.book[0].map(payroll::num).unwrap_or_default()).color(style::MUTED));
                for v in &line.book[1..] {
                    right(ui, RichText::new(v.map_or_else(|| "모름".into(), payroll::num)));
                }
                ui.end_row();
                ui.label("");
                ui.label("신고서");
                for (i, v) in line.filed.iter().enumerate() {
                    right(ui, RichText::new(won(v)).color(if i == 0 { style::MUTED } else { style::INK }));
                }
                ui.end_row();
                ui.label("");
                ui.colored_label(style::ERROR, "차이");
                ui.label("");
                for i in [1, 2] {
                    let (text, color) = match line.difference(i) {
                        Some(0) => ("0".into(), style::MUTED),
                        Some(n) => (payroll::num(n), style::ERROR),
                        None => ("비교 불가".into(), style::ERROR),
                    };
                    right(ui, RichText::new(text).color(color));
                }
                ui.end_row();
            }
        });
    });
    ui.label(
        RichText::new("차이 = 장부 − 신고서. 지방소득세는 이 신고서에 없어 대조하지 않습니다.")
            .small()
            .color(style::MUTED),
    );
}

#[cfg(test)]
impl Dialog {
    pub(super) fn with(r: Withholding) -> Self {
        Self { open: true, state: State::Read(r) }
    }
}
