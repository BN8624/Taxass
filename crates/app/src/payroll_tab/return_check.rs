//! 원천징수이행상황신고서와 장부의 대조 창. 위하고에 저장된 신고서를 조회해 오고(사용자 2026-12-28 시안 승인), PDF는 보조다.
//! 신고서 값은 보여 주기만 한다. [PAY-D20] [PAY-D25]
use super::receive::Tie;
use super::*;
use crate::payroll_link::{PayReturn, Returns};
use crate::saved_returns::Lookup;
use payroll::compare::{Comparison, Filed, FiledRow, compare};
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use vat::review::withholding::{Row, Withholding};

enum State {
    /// 위하고에서 가져오는 중. 진행은 `lookup`에 있다.
    Fetching,
    /// 가져온 신고서. 지급월·차수 순서다.
    Found(Vec<Saved>),
    Failed(String),
    Pick,
    Loading(Receiver<Result<Withholding, String>>),
    Read(Withholding),
    Error(String),
}

struct Saved {
    period: Period,
    label: String,
    form: Withholding,
}

pub(super) struct Dialog {
    pub(super) open: bool,
    state: State,
    lookup: Lookup,
    /// 가져오기를 시켜야 함
    wanted: bool,
    /// 이 창을 연 장부. 장부를 바꾸면 창을 닫는다.
    owner: Option<(String, i32)>,
    /// 고른 신고서. 없으면 보이는 것 가운데 가장 나중 것이다.
    chosen: Option<usize>,
    marks: Option<Marks>,
    /// 한번에 마감하려고 고른 기간. 저절로 고르지 않는다. [PAY-D26]
    picked: Vec<Period>,
    /// `고른 달 마감`을 누름. 확인과 마감은 급여 탭이 한다.
    asked: bool,
    notice: Option<(bool, String)>,
    /// 전년도 장부의 사원별 소득세. 창을 열거나 다시 가져올 때 한 번 읽는다. [PAY-D29]
    prior: Option<Option<Vec<(String, i64)>>>,
    /// 장부와 위하고 업체코드의 연결. `prior`와 함께 읽는다. [PAY-D33]
    links: Result<BTreeMap<String, String>, String>,
    /// 연결할지 물어야 하는 위하고 업체(상호, 업체코드)
    unlinked: Option<(String, String)>,
}

impl Default for Dialog {
    fn default() -> Self {
        Self {
            open: false,
            state: State::Pick,
            lookup: Lookup::default(),
            wanted: false,
            owner: None,
            chosen: None,
            marks: None,
            picked: vec![],
            asked: false,
            notice: None,
            prior: None,
            links: Ok(BTreeMap::new()),
            unlinked: None,
        }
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

/// 장부 연도의 신고서를 지급월·차수 순서로 둔다. 업체는 조회할 때 확인했으므로 장부의 이름을 쓴다.
fn saved(mut list: Vec<PayReturn>, office: &str) -> Vec<Saved> {
    list.sort_by_key(|r| (r.paid, r.earned, r.report % 2, r.count, r.report));
    // 같은 귀속월의 정기·기한후 신고를 지급월마다 나눠 낼 수 있다(연말정산 뒤 인정상여). 장부는 귀속월 하나라 더해서 본다. [PAY-D28]
    let mut merged: Vec<(PayReturn, usize)> = vec![];
    for r in list {
        let first = |x: &PayReturn| !x.semiannual && matches!(x.report, 0 | 2);
        let same = |x: &PayReturn| first(x) && first(&r) && x.earned == r.earned && x.paid != r.paid;
        let Some((x, n)) = merged.iter_mut().find(|(x, _)| same(x)) else {
            merged.push((r, 1));
            continue;
        };
        for (code, values) in r.rows {
            match x.rows.iter_mut().find(|(c, _)| *c == code) {
                Some((_, sum)) => sum.iter_mut().zip(values).for_each(|(a, b)| *a += b),
                None => x.rows.push((code, values)),
            }
        }
        x.paid = r.paid;
        *n += 1;
    }
    let one = |(r, n): (PayReturn, usize)| {
        let period = match (r.semiannual, r.paid.1) {
            (true, ..=6) => Period::First,
            (true, _) => Period::Second,
            _ => Period::Month(r.earned.1 as u8),
        };
        let kind = match r.report {
            0 => "정기".into(),
            1 => format!("수정 {}차", r.count),
            2 => "기한후".into(),
            _ => format!("기한후 수정 {}차", r.count),
        };
        let row = |(code, [people, pay, tax]): (String, [i64; 3])| Row {
            code,
            people: Ok(people),
            pay: Ok(pay),
            tax: Ok(tax),
        };
        Saved {
            period,
            label: format!("{} {kind}{}", period.label(), if n > 1 { format!(" · {n}건 합계") } else { String::new() }),
            form: Withholding {
                name: office.into(),
                representative: None,
                semiannual: r.semiannual,
                amended: r.report % 2 == 1,
                earned: r.earned,
                paid: r.paid,
                rows: r.rows.into_iter().map(row).collect(),
            },
        }
    };
    merged.into_iter().map(one).collect()
}

type Withheld<'a> = Option<&'a [(String, i64)]>;

/// 한 신고기간의 대조 결과. 마감은 당초 신고값을 잠그는 일이라 수정신고서는 보지 않는다. [PAY-D26]
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    /// 정기·기한후 신고서가 모두 장부와 같음. 알릴 것이 있으면 true
    Same(bool),
    Differs(usize),
    /// 금액은 같지만 장부에 다 들어오지 않은 자료가 있음. 미입력 0원과 0원 신고서도 여기다.
    Incomplete,
    /// 업체·연도가 달라 대조하지 못함
    Refused,
    /// 수정신고서만 있음
    OnlyAmended,
    Missing,
}

fn mark(list: &[Saved], p: Period, b: &Book, employer: &str, prior: Withheld) -> Mark {
    let of: Vec<_> = list.iter().filter(|s| s.period == p).collect();
    if of.is_empty() {
        return Mark::Missing;
    }
    let first: Vec<_> = of.iter().filter(|s| !s.form.amended).map(|s| check(&s.form, b, employer, p, prior)).collect();
    if first.is_empty() {
        return Mark::OnlyAmended;
    }
    let Ok(all) = first.into_iter().collect::<Result<Vec<_>, _>>() else { return Mark::Refused };
    match all.iter().map(Comparison::differing).max() {
        Some(0) if all.iter().any(|c| !c.missing.is_empty()) => Mark::Incomplete,
        Some(0) => Mark::Same(all.iter().any(|c| !c.notes.is_empty())),
        n => Mark::Differs(n.unwrap_or(0)),
    }
}

/// 장부가 바뀔 때만 다시 대조한다.
struct Marks {
    version: Version,
    employer: String,
    each: Vec<(Period, Mark)>,
}

/// 화면에서 고른 기간의 신고서. 신고 주기가 장부와 다른 것은 감추지 않고 까닭을 보인다.
fn shown(list: &[Saved], period: Period, semiannual: bool) -> Vec<usize> {
    (0..list.len())
        .filter(|&i| period == Period::All || list[i].period == period || list[i].form.semiannual != semiannual)
        .collect()
}

/// 신고서가 이 장부의 것일 때만 대조한다. `period`가 전체가 아니면 그 기간의 신고서여야 한다.
fn check(r: &Withholding, b: &Book, employer: &str, period: Period, prior: Withheld) -> Result<Comparison, String> {
    let office = &b.office().name;
    if !r.belongs_to(office) && (employer.trim().is_empty() || !r.belongs_to(employer)) {
        return Err(format!("신고서의 업체는 ‘{}’, 장부는 ‘{office}’입니다. 대조하지 않았습니다.", r.name));
    }
    let c = compare(b, &filed(r), prior)?;
    if period != Period::All && period != c.period {
        return Err(format!(
            "이 신고서는 {} 것이고 지금 고른 기간은 {}입니다. 대조하지 않았습니다.",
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
        *self = Self {
            open: true,
            state: State::Fetching,
            wanted: true,
            lookup: std::mem::take(&mut self.lookup),
            ..Self::default()
        };
    }

    pub(super) fn is_busy(&self) -> bool {
        self.lookup.is_busy()
    }

    pub(super) fn close(&mut self, link: &crate::payroll_link::Link) {
        self.lookup.stop(link);
        self.open = false;
    }

    /// 마감하려고 고른 기간. 한 번 물으면 비운다.
    pub(super) fn take_asked(&mut self) -> Option<Vec<Period>> {
        std::mem::take(&mut self.asked).then(|| self.picked.clone())
    }

    pub(super) fn closed(&mut self, periods: &[Period], r: Result<(), String>) {
        self.notice = Some(match r {
            Ok(()) => {
                self.picked.clear();
                (true, format!("{} 마감했습니다.", names(periods)))
            }
            Err(e) => (false, format!("마감하지 않았습니다. 고른 기간은 모두 그대로입니다.\n{e}")),
        });
    }

    fn remark(&mut self, book: &Book, employer: &str) {
        let State::Found(list) = &self.state else { return };
        let version = book.version();
        if self.marks.as_ref().is_some_and(|m| m.version == version && m.employer == employer) {
            return;
        }
        let each: Vec<_> = book
            .periods()
            .into_iter()
            .map(|p| (p, mark(list, p, book, employer, self.prior.as_ref().and_then(|p| p.as_deref()))))
            .collect();
        self.picked.retain(|p| !book.locked(*p) && each.iter().any(|(q, m)| q == p && matches!(m, Mark::Same(_))));
        self.marks = Some(Marks { version, employer: employer.into(), each });
    }

    pub(super) fn fetch(&mut self, w: &Wehago, book: &Book, employer: &str) {
        let (office, year) = (&book.office().name, book.ledger().year);
        if std::mem::take(&mut self.wanted) {
            self.owner = Some((book.office().code.clone(), year));
            self.chosen = None;
            self.state = match self.lookup.start(w, |link| link.probe()) {
                Ok(()) => State::Fetching,
                Err(e) => State::Failed(e),
            };
        }
        let (links, unlinked) = (&self.links, &mut self.unlinked);
        let done = self.lookup.poll(&w.link, |company, company_code, shown, tab| {
            let same = |name: &str| !name.trim().is_empty() && super::receive::same_name(name, company);
            let named = same(office) || same(employer);
            let tie = super::receive::tie(links.as_ref().map_err(Clone::clone)?, &book.office().code, company_code, named);
            if tie == Tie::Unasked {
                *unlinked = Some((company.into(), company_code.into()));
                return Err("위하고 업체와 연결하지 않아 신고서를 가져오지 않았습니다.".into());
            }
            if tie == Tie::Different {
                let why = super::receive::other_code(named);
                return Err(format!("위하고에 열린 업체는 ‘{company}’, 장부는 ‘{office}’입니다.{why} 위하고에서 이 업체의 인사 메인화면을 연 뒤 다시 가져오세요."));
            }
            w.link.run_pay_returns(company, shown, tab, year)
        });
        match done {
            Some(Ok(Returns::Pay(list))) => {
                self.state = State::Found(saved(list, office));
                self.marks = None;
            }
            Some(Ok(Returns::Vat(_))) => self.state = State::Failed("다른 신고서가 왔습니다. 다시 가져오세요.".into()),
            Some(Err(e)) => self.state = State::Failed(e),
            None => {}
        }
    }

    pub(super) fn take_unlinked(&mut self) -> Option<(String, String)> {
        self.unlinked.take()
    }

    pub(super) fn fail(&mut self, why: String) {
        self.state = State::Failed(why);
    }

    /// `show` 전에 부른다. 창을 열 때 한 번만 읽는다. [PAY-D29]
    pub(super) fn load_prior(&mut self, db: Option<&Store>, book: &Book) {
        if !self.open || self.prior.is_some() {
            return;
        }
        if let Some(db) = db {
            self.links = db.linked();
        }
        self.prior = Some(match db.map(|db| db.withheld(&book.office().code, book.ledger().year - 1)) {
            Some(Ok(found)) => found,
            Some(Err(e)) => {
                self.notice = Some((false, format!("전년도 장부를 읽지 못했습니다. {e}")));
                None
            }
            None => None,
        });
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        book: &Book,
        employer: &str,
        period: Period,
        dropped: &[PathBuf],
        w: &Wehago,
    ) {
        if !self.open {
            return;
        }
        let owner = (book.office().code.clone(), book.ledger().year);
        if self.owner.as_ref().is_some_and(|o| *o != owner) {
            return self.close(&w.link);
        }
        self.fetch(w, book, employer);
        if self.lookup.is_busy() {
            ctx.request_repaint_after(Duration::from_millis(300));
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
        self.remark(book, employer);
        let mut open = true;
        egui::Window::new("급여 · 신고서 대조")
            .open(&mut open)
            .default_width(660.0)
            .resizable(true)
            .show(ctx, |ui| self.contents(ui, book, employer, period));
        if !(self.open && open) {
            self.close(&w.link);
        } else if self.lookup.is_busy() && !matches!(self.state, State::Fetching) {
            self.lookup.stop(&w.link);
        }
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
        let prior = self.prior.clone().flatten();
        let prior = prior.as_deref();
        let mut pick = Some("신고서 PDF 선택");
        match &self.state {
            State::Fetching => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("위하고에서 신고서를 가져오는 중입니다. {}", self.lookup.status));
                });
                pick = None;
            }
            State::Failed(e) => {
                widgets::strip(ui, Some(false), e, None);
                pick = None;
            }
            State::Found(list) => {
                pick = None;
                let l = book.ledger();
                let seen = shown(list, period, l.semiannual);
                let when = if period == Period::All { String::new() } else { format!(" {}", period.label()) };
                match seen.last() {
                    None => {
                        let text = format!(
                            "위하고에 저장된 {}년{when} 신고서가 없습니다. 위하고에서 신고서를 저장한 뒤 다시 가져오세요.",
                            l.year
                        );
                        widgets::strip(ui, None, &text, None);
                    }
                    Some(&last) => {
                        let now = self.chosen.filter(|i| seen.contains(i)).unwrap_or(last);
                        let shown_period = list[now].period;
                        let each = self.marks.as_ref().map_or(&[][..], |m| &m.each);
                        let each: Vec<_> =
                            each.iter().copied().filter(|(p, _)| period == Period::All || *p == period).collect();
                        let same = each.iter().filter(|(_, m)| matches!(m, Mark::Same(_))).count();
                        let filed = each.iter().filter(|(_, m)| *m != Mark::Missing).count();
                        let unit = if l.semiannual { "반기" } else { "달" };
                        ui.label(
                            RichText::new(format!(
                                "{} · {}년 · {} 신고 · 신고서가 있는 {unit} {filed}개 중 {same}개가 장부와 같음",
                                book.office().name,
                                l.year,
                                if l.semiannual { "반기" } else { "매월" }
                            ))
                            .color(style::MUTED),
                        );
                        ui.add_space(4.0);
                        let free = |p: Period, m: Mark| {
                            matches!(m, Mark::Same(_)) && !book.locked(p) && book.draft().is_none()
                        };
                        let lit: Vec<_> = each.iter().map(|(p, _)| self.picked.contains(p)).collect();
                        tiles(ui, "return-periods", &each, &lit, |ui, &(p, m)| {
                            let latest = seen.iter().rev().copied().find(|&i| list[i].period == p);
                            let mut on = self.picked.contains(&p);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                let check = egui::Checkbox::without_text(&mut on);
                                if ui.add_enabled(free(p, m), check).changed() {
                                    self.picked.retain(|q| *q != p);
                                    if on {
                                        self.picked.push(p);
                                    }
                                    self.notice = None;
                                }
                                let name = RichText::new(p.label()).strong();
                                let name = egui::Button::selectable(latest.is_some() && p == shown_period, name);
                                if ui.add_enabled(latest.is_some(), name).clicked() {
                                    self.chosen = latest;
                                }
                            });
                            let amended = list.iter().any(|s| s.period == p && s.form.amended);
                            let (text, color) = match m {
                                Mark::Same(noted) => {
                                    let head = if amended { "정기 같음" } else { "같음" };
                                    let tail = if noted { " · 안내 있음" } else { "" };
                                    (format!("{head}{tail}"), style::OK)
                                }
                                Mark::Differs(n) => {
                                    (format!("{}{n}개 다름", if amended { "정기 " } else { "" }), style::ERROR)
                                }
                                Mark::Incomplete => ("장부 자료 빠짐".into(), style::ERROR),
                                Mark::Refused => ("대조 못 함".into(), style::ERROR),
                                Mark::OnlyAmended => ("정기신고서 없음".into(), style::MUTED),
                                Mark::Missing => ("신고서 없음".into(), style::MUTED),
                            };
                            let (text, color) = match (book.locked(p), m) {
                                (true, Mark::Differs(_) | Mark::Incomplete | Mark::Refused) => {
                                    (format!("마감 · {text}"), color)
                                }
                                (true, _) => ("마감됨".into(), style::MUTED),
                                _ => (text, color),
                            };
                            ui.label(RichText::new(text).small().color(color));
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let can: Vec<_> = each.iter().filter(|(p, m)| free(*p, *m)).map(|(p, _)| *p).collect();
                            let all = egui::Button::new(format!("같은 {unit} 모두 선택"));
                            if ui.add_enabled(!can.is_empty(), all).clicked() {
                                self.picked = can.clone();
                                self.notice = None;
                            }
                            // 화면에 보이지 않는 기간은 마감하지 않는다.
                            self.picked.retain(|p| can.contains(p));
                            self.picked.sort_by_key(|p| book.periods().iter().position(|q| q == p));
                            let n = self.picked.len();
                            let text = if n == 0 {
                                format!("고른 {unit} 마감")
                            } else {
                                format!("고른 {n}개 {unit} 마감")
                            };
                            if ui.add_enabled(n > 0, widgets::main_button(&text)).clicked() {
                                self.asked = true;
                            }
                            let hint = if let Some(p) = book.draft() {
                                format!("{} 정정 중에는 마감할 수 없습니다", p.label())
                            } else {
                                names(&self.picked)
                            };
                            ui.label(RichText::new(hint).color(style::MUTED));
                        });
                        if let Some((good, text)) = &self.notice {
                            ui.add_space(4.0);
                            widgets::strip(ui, Some(*good), text, None);
                        }
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            for &i in &seen {
                                if (list[i].period == shown_period || list[i].form.semiannual != l.semiannual)
                                    && ui.selectable_label(i == now, &list[i].label).clicked()
                                {
                                    self.chosen = Some(i);
                                }
                            }
                        });
                        ui.add_space(4.0);
                        verdict(ui, &list[now].form, "위하고에서 가져옴", book, employer, period, prior);
                    }
                }
            }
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
                pick = Some("다른 PDF 선택");
            }
            State::Read(r) => {
                pick = Some("다른 PDF 선택");
                let kind = if r.amended { "수정신고" } else { "정기신고(기한후 포함)" };
                verdict(ui, r, kind, book, employer, period, prior);
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let again = if pick.is_some() { "위하고에서 가져오기" } else { "다시 가져오기" };
            if !matches!(self.state, State::Fetching) && ui.button(again).clicked() {
                self.start();
            }
            if pick.is_none() && ui.button("PDF로 대조").clicked() {
                self.state = State::Pick;
            }
            if let Some(pick) = pick
                && ui.button(pick).clicked()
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

fn verdict(
    ui: &mut egui::Ui,
    r: &Withholding,
    kind: &str,
    book: &Book,
    employer: &str,
    period: Period,
    prior: Withheld,
) {
    let l = book.ledger();
    match check(r, book, employer, period, prior) {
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
            head.push_str(if l.pays_next_month() { " · 익월지급" } else { " · 당월지급" });
            head.push_str(&format!(" · {kind} · {}과 비교", c.basis));
            ui.label(RichText::new(head).color(style::MUTED));
            show(ui, &c);
        }
    }
}

fn show(ui: &mut egui::Ui, c: &Comparison) {
    match c.differing() {
        0 if !c.missing.is_empty() => widgets::strip(
            ui,
            Some(false),
            &format!("장부에 다 들어오지 않은 자료가 있어 신고서와 같다고 볼 수 없습니다: {}", c.missing.join(", ")),
            None,
        ),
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
    egui::ScrollArea::vertical().max_height(320.0).min_scrolled_height(320.0).show(ui, |ui| {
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
                    if c.missing.is_empty() {
                        ui.colored_label(style::OK, "같음");
                    } else {
                        ui.colored_label(style::MUTED, "금액만 같음");
                    }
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
        Self { open: true, state: State::Read(r), ..Self::default() }
    }
    pub(super) fn found(list: Vec<PayReturn>) -> Self {
        Self { open: true, state: State::Found(saved(list, "가상상사")), ..Self::default() }
    }
}
