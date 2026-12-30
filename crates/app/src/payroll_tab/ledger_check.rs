//! 회계 원장 받기와 결과 표시: 표 위 한 줄, 다른 칸 색, 환급 표(사용자 2026-12-24 시안 승인). [PAY-D22]
use super::*;
use payroll::tax::{self, Books, Report, WITHHELD};
use std::collections::HashMap;

/// 원장이 없는 장부의 맨 위 한 줄(사용자 2026-12-29 시안 승인)
pub(super) const NOT_RECEIVED: &str = "원장을 받지 않아 대조하지 않음";

/// 표를 그릴 때 원장과 다른 칸: (행, 열) → `Report::diffs` 순서
pub(super) type Marks = HashMap<(usize, usize), usize>;

/// 지금 표와 원장을 맞춰 본 결과. 표를 새로 그릴 때마다 다시 만든다.
#[derive(Default)]
pub(super) struct Checked {
    pub(super) report: Report,
    /// 시트마다 다른 칸
    pub(super) marks: Vec<Marks>,
    pub(super) list: bool,
    /// 눌러서 근거를 펴 둔 칸과 창을 띄울 자리
    pub(super) shown: Option<(usize, egui::Pos2)>,
    verified: bool,
}

impl Checked {
    pub(super) fn new(l: &Ledger, prior: Option<&Ledger>, books: &Books, cells: &Sheets) -> Self {
        let report = tax::check_with(l, prior, books);
        let mut marks = vec![Marks::new(); cells.len()];
        for (i, d) in report.diffs.iter().enumerate() {
            if let Some((s, r, c)) = tax::locate(cells, d) {
                marks[s].insert((r, c), i);
            }
        }
        Self { report, marks, verified: books.verified, ..Self::default() }
    }

    /// 맨 위 한 줄. 원장이 없는 달이나 합계를 확인하지 못한 원장을 `모두 같음`에 숨기지 않는다.
    pub(super) fn line(&self) -> (Option<bool>, String) {
        let r = &self.report;
        let mut parts = Vec::new();
        if !r.diffs.is_empty() {
            parts.push(format!("원장과 세금 {}칸 다름", r.diffs.len()));
        }
        if !r.unsure.is_empty() {
            if r.diffs.is_empty() && r.compared > 0 {
                parts.push("세금 칸은 원장과 같음".into());
            }
            parts.push(format!("확인할 것 {}건", r.unsure.len()));
        }
        let clean = parts.is_empty();
        if clean {
            parts.push(if r.compared == 0 { "원장과 맞춰 볼 세금이 없습니다" } else { "원장과 모두 같음" }.into());
        }
        if !r.no_ledger.is_empty() {
            parts.push(format!("{}월은 원장 없음", ranges(&r.no_ledger)));
        }
        if !r.unposted.is_empty() {
            parts.push(format!("{}는 원장 없음", r.unposted.join("·")));
        }
        if !r.notes.is_empty() {
            parts.push(format!("안내 {}건", r.notes.len()));
        }
        if !self.verified {
            parts.push("원장 합계를 확인하지 못함".into());
        }
        let good = if !r.diffs.is_empty() {
            Some(false)
        } else {
            (clean && r.compared > 0 && r.no_ledger.is_empty() && r.unposted.is_empty() && self.verified)
                .then_some(true)
        };
        (good, parts.join(" · "))
    }

    pub(super) fn strip_ui(&mut self, ui: &mut egui::Ui) {
        let (good, text) = self.line();
        let rows = !self.report.diffs.is_empty() || !self.report.unsure.is_empty();
        let any = rows || !self.report.notes.is_empty();
        let button = any.then_some(if self.list { "접기" } else { "보기" });
        if widgets::strip(ui, good, &text, button) {
            self.list = !self.list;
        }
        if self.list && any {
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("payroll_tax_list").max_height(130.).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 18.;
                for note in &self.report.notes {
                    ui.label(format!("· {note}"));
                }
                if !rows {
                    return;
                }
                egui::Grid::new("payroll_tax_diffs").striped(true).spacing([22., 3.]).show(ui, |ui| {
                    for h in ["구분", "내용", "급여 자료", "원장", "차이"] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for d in &self.report.diffs {
                        ui.colored_label(style::ERROR, "다름");
                        ui.label(d.label()).on_hover_text(basis(&d.from));
                        for v in [d.payroll, d.ledger, d.payroll - d.ledger] {
                            amount(ui, &payroll::num(v));
                        }
                        ui.end_row();
                    }
                    for u in &self.report.unsure {
                        ui.colored_label(style::MUTED, "확인할 것");
                        ui.label(format!("{} {} · {}", u.date.format("%-m/%-d"), u.account, u.memo));
                        amount(ui, "");
                        amount(ui, &payroll::num(u.amount));
                        amount(ui, "");
                        ui.end_row();
                    }
                });
            });
        }
        ui.add_space(4.0);
    }

    /// 누른 칸의 근거를 그 칸 옆에 보인다. 다른 곳을 누르면 닫힌다.
    pub(super) fn window(&mut self, ctx: &egui::Context, clicked: Option<(usize, egui::Pos2)>) {
        self.shown = clicked.or(self.shown);
        let Some((i, at)) = self.shown else { return };
        let Some(d) = self.report.diffs.get(i) else { return };
        let window = egui::Window::new(d.label())
            .id(egui::Id::unique(("payroll_tax_cell", i)))
            .default_pos(at)
            .title_bar(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.spacing_mut().interact_size.y = 20.;
                egui::Grid::new("payroll_tax_cell_grid").spacing([24., 3.]).show(ui, |ui| {
                    for (name, v, color) in [
                        ("급여 자료", d.payroll, style::INK),
                        ("원장", d.ledger, style::INK),
                        ("차이", d.payroll - d.ledger, style::ERROR),
                    ] {
                        ui.colored_label(color, name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(payroll::num(v)).font(style::bold(14.)).color(color))
                        });
                        ui.end_row();
                    }
                });
                ui.label(RichText::new(basis(&d.from)).small().color(style::MUTED));
            });
        let outside = window.is_some_and(|w| w.response.clicked_elsewhere());
        if clicked.is_none() && outside {
            self.shown = None;
        }
    }

    pub(super) fn refund_ui(&self, ui: &mut egui::Ui) {
        let won = |v: i64| if v == 0 { "-".to_string() } else { payroll::num(v) };
        let mut rows =
            vec![["환급", "전년도에서 넘어옴", "올해 발생", "충당", "환급받음", "남은 금액"].map(String::from)];
        for (name, r) in ["국세", "지방세"].into_iter().zip(self.report.refund) {
            rows.push([name.into(), won(r.carried), won(r.arose), won(r.offset), won(r.received), won(r.left())]);
        }
        let font =
            |r: usize, c: usize| if r == 0 || c == 0 { style::bold(13.) } else { egui::FontId::proportional(13.) };
        let mut widths = [70f32; 6];
        for (r, row) in rows.iter().enumerate() {
            for (c, text) in row.iter().enumerate() {
                let size = ui.painter().layout_no_wrap(text.clone(), font(r, c), style::INK).size();
                widths[c] = widths[c].max(size.x + 28.);
            }
        }
        const HEIGHT: f32 = 28.;
        let size = egui::vec2(widths.iter().sum(), HEIGHT * rows.len() as f32);
        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        for (r, row) in rows.iter().enumerate() {
            let mut x = area.left();
            for (c, text) in row.iter().enumerate() {
                let at = egui::pos2(x, area.top() + HEIGHT * r as f32);
                let cell = egui::Rect::from_min_size(at, egui::vec2(widths[c], HEIGHT));
                let fill = match (r, c) {
                    (0, _) => style::ACCENT_SOFT,
                    (_, 5) => Color32::from_rgb(225, 241, 234),
                    _ => Color32::WHITE,
                };
                ui.painter().rect(cell, 0., fill, egui::Stroke::new(1., style::LINE), egui::StrokeKind::Middle);
                let (at, align) = if r == 0 || c == 0 {
                    (cell.center(), egui::Align2::CENTER_CENTER)
                } else {
                    (cell.right_center() - egui::vec2(12., 0.), egui::Align2::RIGHT_CENTER)
                };
                ui.painter().text(at, align, text, font(r, c), style::INK);
                x += widths[c];
            }
        }
        let (note, color) = match self.report.missing {
            0 => ("원장에서 자동으로 채움".to_string(), style::MUTED),
            v => (
                format!("넘어온 환급 중 {}원은 원장에서 근거를 찾지 못해 쓴 금액으로 셈했습니다", payroll::num(v)),
                style::ERROR,
            ),
        };
        ui.label(RichText::new(note).small().color(color));
    }
}

/// 시트 탭 이름 뒤에 다른 칸 수를 빨갛게 붙인다.
pub(super) fn tab_label(ui: &egui::Ui, name: &str, wrong: usize) -> egui::WidgetText {
    if wrong == 0 {
        return name.into();
    }
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.append(name, 0., egui::TextFormat::simple(font.clone(), style::INK));
    job.append(&wrong.to_string(), 6., egui::TextFormat::simple(style::bold(font.size), style::ERROR));
    job.into()
}

fn basis(from: &str) -> String {
    if from.is_empty() { "이 칸에 맞는 원장 전표가 없습니다.".into() } else { from.into() }
}

fn amount(ui: &mut egui::Ui, text: &str) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(text));
}

/// 10·11·12 → `10~12`
fn ranges(months: &[u32]) -> String {
    let mut out: Vec<(u32, u32)> = vec![];
    for &m in months {
        match out.last_mut() {
            Some((_, end)) if *end + 1 == m => *end = m,
            _ => out.push((m, m)),
        }
    }
    let text = |(a, b): (u32, u32)| if a == b { a.to_string() } else { format!("{a}~{b}") };
    out.into_iter().map(text).collect::<Vec<_>>().join("·")
}

/// 원장 줄을 받는 단계
#[derive(Default)]
pub(super) struct TaxFetch {
    /// 급여 자료를 다 받은 뒤 원장도 받는다.
    pub(super) wanted: bool,
    pub(super) running: bool,
    book: Option<payroll_link::TaxBook>,
}

impl PayrollTab {
    pub(super) fn load_tax(&mut self) {
        self.tax = match (&self.db, &self.book) {
            (Some(db), Some(b)) => db.tax_books(&b.office().code, b.ledger().year).unwrap_or_default(),
            _ => None,
        };
    }

    /// 급여 자료를 이미 넣은 뒤이므로 원장을 못 받아도 급여는 그대로 둔다.
    pub(super) fn begin_tax(&mut self) {
        self.fetch.tax = TaxFetch { running: true, ..Default::default() };
        match self.wehago().link.probe_tax() {
            Ok(()) => {
                self.fetch.wait = Some(Wait::ledger());
                self.fetch.status = "회계 화면의 업체 확인 중".into();
            }
            Err(e) => self.tax_failed(e),
        }
    }

    pub(super) fn tax_failed(&mut self, why: String) {
        self.fetch.wait = None;
        self.fetch.tax.running = false;
        let text = if self.fetch.target.is_some() && self.received_text().is_some() {
            format!(
                "원장을 받지 못했습니다. 급여 자료는 모두 받았습니다.\n{}",
                why.replace("다시 받아 주세요", "원장만 다시 받아 주세요")
            )
        } else {
            format!("원장을 받지 못했습니다. 급여 장부는 그대로입니다. {why}")
        };
        self.fetch.log.push((text.clone(), true));
        if self.error.is_empty() {
            self.error = text;
        }
    }

    pub(super) fn tax_event(&mut self, e: Event) -> Result<(), String> {
        match e {
            Event::Site { company, company_code, year, tab_id } => {
                let b = self.selected()?;
                let (office, calendar) = (b.office().clone(), b.ledger().year);
                let named = receive::same_name(&office.name, &company);
                let links = self.db.as_ref().ok_or("장부를 여세요.")?.linked()?;
                match receive::tie(&links, &office.code, &company_code, named) {
                    receive::Tie::Same => {}
                    receive::Tie::Unasked => {
                        self.fetch.wait = None;
                        self.fetch.tax.running = false;
                        self.ask_tie(office, company, company_code, ask::After::Ledger);
                        return Ok(());
                    }
                    receive::Tie::Different => {
                        return Err(format!(
                            "위하고 회계 화면의 업체는 ‘{company}’, 장부는 ‘{}’입니다.{}",
                            office.name,
                            receive::other_code(named)
                        ));
                    }
                }
                self.wehago().link.run_tax(&company, year, tab_id, calendar)?;
                self.fetch.wait = Some(Wait::ledger());
                self.fetch.status = "원장 받는 중".into();
            }
            Event::TaxBook(book) => self.fetch.tax.book = Some(book),
            Event::Done { .. } => {
                let got = self.fetch.tax.book.take().ok_or("원장 자료가 오지 않았습니다.")?;
                let mut books = Books::new(got.from, got.to, got.verified, today(), got.lines);
                books.fiscal = Some((got.gisu, got.start));
                books.opening = Some(got.opening);
                let b = self.selected()?;
                let (version, year) = (b.version(), b.ledger().year);
                self.db.as_ref().ok_or("장부를 여세요.")?.save_tax_books(&b.office().code, b.ledger().year, &books)?;
                self.tax = Some(books);
                self.preview = None;
                self.fetch.wait = None;
                self.fetch.tax.running = false;
                self.fetch.log.push(("원장을 저장했습니다.".into(), false));
                // 급여 자료와 함께 받았으면 이미 보이는 받은 결과 줄을 그대로 둔다. [PAY-D34]
                if self.fetch.target.is_none() || self.received_text().is_none() {
                    self.unmet.clear();
                    self.received = Some((version, format!("원장을 받았습니다 · {year}년")));
                }
            }
            Event::Failed(why) => return Err(why),
            _ => {}
        }
        Ok(())
    }

    /// 월별 진행 표의 맨 아래 줄
    pub(super) fn tax_row(&self, ui: &mut egui::Ui, busy: bool) {
        use chrono::Datelike;
        ui.label("원장");
        for m in 1..=12u32 {
            let (text, color) = match &self.tax {
                _ if busy && self.fetch.tax.running => ("받는 중", style::ACCENT),
                None => ("·", style::MUTED),
                Some(b) => {
                    let has = |l: &tax::Line| {
                        l.account == WITHHELD && l.date.year() == self.year && l.date.month() == m && l.credit != 0
                    };
                    if b.lines.iter().any(has) { ("반영", style::OK) } else { ("없음", style::MUTED) }
                }
            };
            ui.label(RichText::new(text).small().color(color));
        }
        ui.end_row();
    }
}
