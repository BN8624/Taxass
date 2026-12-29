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
    /// 위하고 업체코드 [PAY-D33]
    pub company_code: String,
    /// 받을 연도(장부의 연도)
    pub year: i32,
    /// 위하고 화면에 열린 연도. 탭이 그대로인지 확인할 때만 쓴다. [PAY-D31]
    pub shown: i32,
    pub tab_id: i64,
    /// 이름이 같은 장부가 있어도 새 장부를 만들기로 함
    pub separate: bool,
}

/// 받기가 아닌 곳에서 연결한 뒤 이어서 할 일
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum After {
    Returns,
    Ledger,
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
    /// 장부(None은 새 장부)를 골라 연결하고 받기
    Link(Vec<Option<Office>>, Site),
    Tie(Office, String, After),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Answer {
    Go,
    /// 다른 업체이므로 새 장부
    Separate,
    Overwrite,
    Cancel,
}

pub(super) struct Ask {
    pub title: String,
    pub lead: String,
    pub rows: Vec<(&'static str, String)>,
    pub tail: String,
    pub buttons: Vec<(String, Answer)>,
    /// 하나를 골라야 할 때의 줄. false면 고를 수 없다.
    pub choices: Vec<(String, bool)>,
    pub picked: Option<usize>,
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

fn book_line(office: &Office, years: &[i32]) -> String {
    let mut years = years.to_vec();
    years.sort_unstable();
    let years: Vec<_> = years.iter().map(|y| format!("{y}년")).collect();
    format!("코드 {} · {} · {}", office.code, office.name, years.join(", "))
}

const LINK_TITLE: &str = "위하고 업체 연결 확인";
const LINK_LEAD: &str = "이 장부를 지금 열린 위하고 업체와 연결할까요? 한 번만 묻습니다.";

impl Ask {
    /// 이름이 같은 장부가 있지만 위하고 업체와 연결한 적이 없을 때. list는 (연도들, 장부, 이미 연결된 다른 위하고 업체) [PAY-D33]
    pub fn link(list: Vec<(Vec<i32>, Office, Option<String>)>, site: Site) -> Self {
        let seen = format!("{} · 업체코드 {}", site.company, site.company_code);
        let cancel = ("취소".into(), Answer::Cancel);
        let go = ("연결하고 받기".into(), Answer::Go);
        if let [(years, office, None)] = list.as_slice() {
            return Self {
                title: LINK_TITLE.into(),
                lead: LINK_LEAD.into(),
                rows: vec![("위하고", seen), ("저장된 장부", book_line(office, years))],
                tail: String::new(),
                buttons: vec![cancel, ("다른 업체입니다 · 새 장부".into(), Answer::Separate), go],
                choices: vec![],
                picked: Some(0),
                then: Then::Link(vec![Some(office.clone())], site),
            };
        }
        let mut choices: Vec<_> = list
            .iter()
            .map(|(years, office, other)| match other {
                Some(c) => (format!("코드 {} · {} · 다른 위하고 업체({c})와 연결됨", office.code, office.name), false),
                None => (book_line(office, years), true),
            })
            .collect();
        choices.push(("새 장부 만들기".into(), true));
        let offices = list.into_iter().map(|(_, office, _)| Some(office)).chain([None]).collect();
        Self {
            title: LINK_TITLE.into(),
            lead: "지금 열린 위하고 업체의 장부를 고르세요. 한 번만 묻습니다.".into(),
            rows: vec![("위하고", seen)],
            tail: String::new(),
            buttons: vec![cancel, go],
            choices,
            picked: None,
            then: Then::Link(offices, site),
        }
    }

    pub fn tie(office: Office, years: &[i32], company: &str, company_code: String, after: After) -> Self {
        let go = if after == After::Returns { "연결하고 가져오기" } else { "연결하고 받기" };
        Self {
            title: LINK_TITLE.into(),
            lead: LINK_LEAD.into(),
            rows: vec![
                ("위하고", format!("{company} · 업체코드 {company_code}")),
                ("저장된 장부", book_line(&office, years)),
            ],
            tail: String::new(),
            buttons: vec![("취소".into(), Answer::Cancel), (go.into(), Answer::Go)],
            choices: vec![],
            picked: None,
            then: Then::Tie(office, company_code, after),
        }
    }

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
            choices: vec![],
            picked: None,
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
            choices: vec![],
            picked: None,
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
            choices: vec![],
            picked: None,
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
        let Some(ask) = &mut self.ask else { return };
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
            if !ask.choices.is_empty() {
                ui.add_space(8.0);
                for (i, (text, free)) in ask.choices.iter().enumerate() {
                    let on = ask.picked == Some(i);
                    if ui.add_enabled(*free, egui::RadioButton::new(on, text)).clicked() {
                        ask.picked = Some(i);
                    }
                }
            }
            if !ask.tail.is_empty() {
                ui.add_space(8.0);
                ui.label(&ask.tail);
            }
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (name, a) in ask.buttons.iter().rev() {
                    let unpicked = *a == Answer::Go && !ask.choices.is_empty() && ask.picked.is_none();
                    if ui.add_enabled(!unpicked, egui::Button::new(name)).clicked() {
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

    /// 신고서 대조·원장 받기에서 아직 연결하지 않은 장부를 만났을 때 묻는다.
    pub(super) fn ask_tie(&mut self, office: Office, company: String, company_code: String, after: After) {
        let years = self.db.as_ref().and_then(|db| db.years(&office.code).ok()).unwrap_or_default();
        self.ask = Some(Ask::tie(office, &years, &company, company_code, after));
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
            (Then::Tie(office, code, after), Answer::Go) => match (self.link(&office, &code), after) {
                (Ok(()), After::Returns) => return self.return_check.start(),
                (Ok(()), After::Ledger) => return self.begin_tax(),
                (Err(e), After::Returns) => return self.return_check.fail(e),
                (Err(e), After::Ledger) => return self.tax_failed(e),
            },
            (Then::Tie(_, _, After::Ledger), _) => return self.tax_failed("위하고 업체와 연결하지 않았습니다.".into()),
            (Then::Tie(..), _) => return,
            (_, Answer::Cancel) => Err("자료를 받지 않았습니다.".into()),
            (Then::Link(offices, site), a) => {
                let picked = ask.picked.and_then(|i| offices.into_iter().nth(i));
                match (a, picked) {
                    (Answer::Go, Some(Some(office))) => self.link_site(&office, site),
                    (Answer::Separate, _) | (Answer::Go, Some(None)) => {
                        self.site(Site { separate: true, ..site }, false)
                    }
                    _ => Err("연결할 장부를 고르지 않았습니다.".into()),
                }
            }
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
