//! 받기·장부 열기 전에 묻는 창. 신고 방식이 저장된 장부와 다르면 덮어쓸지 고르게 한다. [PAY-D24]
use super::*;
use payroll::filing::Saved;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Basis {
    pub semiannual: bool,
    pub deferred: bool,
}

impl From<&Saved> for Basis {
    fn from(s: &Saved) -> Self {
        Self { semiannual: s.semiannual, deferred: s.deferred }
    }
}

impl Basis {
    pub fn label(self) -> &'static str {
        match (self.semiannual, self.deferred) {
            (false, false) => "월별 신고 · 당월지급",
            (false, true) => "월별 신고 · 익월지급",
            (true, false) => "반기 신고 · 당월지급",
            (true, true) => "반기 신고 · 익월지급",
        }
    }

    /// 단추에 쓸 이름(조사 `(으)로`까지). 신고 주기가 같으면 지급 방식만 말한다.
    fn with(self, other: Basis) -> &'static str {
        match (self.semiannual == other.semiannual, self.semiannual, self.deferred) {
            (true, _, false) => "당월지급으로",
            (true, _, true) => "익월지급으로",
            (false, false, _) => "월별 신고로",
            (false, true, _) => "반기 신고로",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Site {
    pub company: String,
    /// 받을 연도(장부의 연도)
    pub year: i32,
    /// 위하고 화면에 열린 연도. 탭이 그대로인지 확인할 때만 쓴다. [PAY-D31]
    pub shown: i32,
    pub tab_id: i64,
}

pub(super) struct Plan {
    pub site: Site,
    pub version: Version,
    pub kinds: Vec<&'static str>,
    pub months: Vec<u32>,
    pub prior: payroll_link::Prior,
}

enum Then {
    Receive(Plan),
    Differs(Office, Site),
    Create(Office, Site),
    Open(Office, i32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Answer {
    Go,
    Overwrite,
    Cancel,
}

pub(super) struct Ask {
    pub title: String,
    pub lead: String,
    pub rows: Vec<(&'static str, String)>,
    pub tail: String,
    pub buttons: Vec<(String, Answer)>,
    then: Then,
}

/// `전체`는 고른 기간의 일곱 가지를 빠짐없이 받을 때만 쓴다.
fn material(b: &Book, period: Period, plan: &Plan) -> String {
    let full_pay = b.fetch_months(period).is_ok_and(|m| m == plan.months);
    let mut extra = vec![];
    if (plan.months.contains(&0) && plan.months.len() > 1) || plan.prior.daily {
        extra.push("전년도 12월분");
    }
    if plan.prior.settlement {
        extra.push("연말정산");
    }
    let mut text = if full_pay && plan.kinds.len() == KEYS.len() {
        "전체".to_string()
    } else {
        let name = |k: &&str| match KEYS.iter().position(|x| x == k) {
            Some(0) if full_pay => "급여대장".into(),
            Some(0) if plan.months == [0] => "전년도 12월 급여대장".into(),
            Some(0) => {
                let months: Vec<_> = plan.months.iter().filter(|m| **m > 0).map(|m| format!("{m}월")).collect();
                format!("급여대장 {}", months.join("·"))
            }
            Some(i) => TYPES[i].to_string(),
            None => String::new(),
        };
        plan.kinds.iter().map(name).collect::<Vec<_>>().join(", ")
    };
    if !extra.is_empty() {
        text.push_str(&format!(" ({} 포함)", extra.join("·")));
    }
    text
}

fn saved_day(utc: &str) -> String {
    use chrono::Datelike;
    let local = local_time(utc);
    match chrono::NaiveDate::parse_from_str(local.get(..10).unwrap_or_default(), "%Y-%m-%d") {
        Ok(d) if d.year() == today().year() => format!("{}/{}", d.month(), d.day()),
        Ok(d) => format!("{}/{}/{}", d.year(), d.month(), d.day()),
        Err(_) => local,
    }
}

impl Ask {
    pub fn receive(b: &Book, period: Period, plan: Plan) -> Self {
        let l = b.ledger();
        let basis = Basis { semiannual: l.semiannual, deferred: l.pays_next_month() };
        let draft = if b.draft().is_some() { " 정정" } else { "" };
        Self {
            title: format!("[{}] {} · {}년 {}{draft}", b.office().code, b.office().name, l.year, period.label()),
            lead: String::new(),
            rows: vec![("신고 방식", basis.label().into()), ("받을 자료", material(b, period, &plan))],
            tail: "위하고에 열린 회사가 이 업체가 맞습니까?".into(),
            buttons: vec![("받기".into(), Answer::Go), ("취소".into(), Answer::Cancel)],
            then: Then::Receive(plan),
        }
    }

    pub fn create(office: Office, site: Site, basis: Basis, kinds: &[&str]) -> Self {
        let all = kinds.len() == KEYS.len();
        Self {
            title: format!("{} · {}년 새 장부", office.name, site.year),
            lead: String::new(),
            rows: vec![
                ("신고 방식", basis.label().into()),
                ("받을 자료", if all { "전체".into() } else { receive::kind_names(kinds) }),
            ],
            tail: "신고 방식을 나중에 바꾸려면 자료를 모두 새로 받아야 합니다. 다르면 ‘취소’를 누르고 고친 뒤 다시 받으세요."
                .into(),
            buttons: vec![("받기".into(), Answer::Go), ("취소".into(), Answer::Cancel)],
            then: Then::Create(office, site),
        }
    }

    fn compare(office: &Office, year: i32, saved: &Saved, chosen: Basis, then: Then) -> Self {
        Self {
            title: format!("[{}] {} · {year}년", office.code, office.name),
            lead: "이 업체는 저장된 장부가 있고, 신고 방식이 다릅니다.".into(),
            rows: vec![
                ("저장된 장부", format!("{} ({} 저장)", Basis::from(saved).label(), saved_day(&saved.changed))),
                ("지금 고른 것", chosen.label().into()),
            ],
            tail: if saved.guarded {
                "마감한 장부라 덮어쓸 수 없습니다. (당초 신고값 보호)".into()
            } else {
                String::new()
            },
            buttons: vec![],
            then,
        }
    }

    pub fn differs(office: Office, site: Site, saved: Saved, chosen: Basis) -> Self {
        let old = Basis::from(&saved);
        let mut ask = Self::compare(&office, site.year, &saved, chosen, Then::Differs(office.clone(), site));
        if !saved.guarded {
            ask.buttons.push((format!("{} 덮어쓰기", chosen.with(old)), Answer::Overwrite));
        }
        ask.buttons.push((format!("저장된 {} 받기", old.with(chosen)), Answer::Go));
        ask.buttons.push(("취소".into(), Answer::Cancel));
        ask
    }

    pub fn open(office: Office, year: i32, saved: Saved, chosen: Basis) -> Self {
        let old = Basis::from(&saved);
        let mut ask = Self::compare(&office, year, &saved, chosen, Then::Open(office.clone(), year));
        if !saved.guarded {
            ask.tail = format!("{} 바꾸려면 장부를 열지 말고 ‘위하고에서 받기’를 누르세요.", chosen.with(old));
        }
        ask.buttons = vec![(format!("저장된 {} 열기", old.with(chosen)), Answer::Go), ("취소".into(), Answer::Cancel)];
        ask
    }
}

impl PayrollTab {
    pub(super) fn ask_ui(&mut self, ctx: &egui::Context) {
        let Some(ask) = &self.ask else { return };
        let mut answer = None;
        let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(20);
        egui::Modal::new(egui::Id::unique("payroll-ask")).frame(frame).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(RichText::new(&ask.title).font(style::bold(16.0)));
            ui.add_space(8.0);
            if !ask.lead.is_empty() {
                ui.label(&ask.lead);
                ui.add_space(8.0);
            }
            egui::Grid::new("payroll-ask-rows").num_columns(2).spacing([18.0, 6.0]).show(ui, |ui| {
                for (name, value) in &ask.rows {
                    ui.label(RichText::new(*name).color(style::MUTED));
                    ui.strong(value);
                    ui.end_row();
                }
            });
            if !ask.tail.is_empty() {
                ui.add_space(8.0);
                ui.label(&ask.tail);
            }
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (name, a) in ask.buttons.iter().rev() {
                    if ui.button(name).clicked() {
                        answer = Some(*a);
                    }
                }
            });
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            answer = Some(Answer::Cancel);
        }
        if let Some(a) = answer {
            self.answer(a);
        }
    }

    pub(super) fn answer(&mut self, answer: Answer) {
        let Some(ask) = self.ask.take() else { return };
        let r = match (ask.then, answer) {
            (Then::Open(..), Answer::Cancel) => return,
            (Then::Open(office, year), _) => {
                let r = self.open_book(office, year);
                self.show_setup &= r.is_err();
                return self.notify(r);
            }
            (Then::Create(..), Answer::Cancel) => {
                self.show_setup = true;
                Err("장부를 만들지 않았습니다. 신고 주기를 고른 뒤 다시 받으세요.".into())
            }
            (_, Answer::Cancel) => Err("자료를 받지 않았습니다.".into()),
            (Then::Create(office, site), _) => self.site_new(office, site),
            (Then::Receive(plan), _) => self.run_plan(plan),
            (Then::Differs(office, site), Answer::Overwrite) => self.site_over(office, site),
            (Then::Differs(_, site), _) => self.site_opened(site, true),
        };
        if let Err(e) = r {
            self.fail(e);
        }
    }
}
