//! 연결 진단: 도우미 연결·사이트 권한·탭 상태를 모아 가장 먼저 고칠 것 하나를 알려 주고, 결과를 글로 복사한다.
//! 복사한 글은 메신저로 오가므로 업체명·탭 제목·Windows 사용자 이름을 넣지 않는다(도우미도 개수와 종류만 보낸다).

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use crate::payroll_link::{self, Seen, Want};
use crate::style;

/// 연결 도우미는 1초마다 파이프를 찾으므로 두 브라우저가 다 붙을 만큼은 기다린다.
const SETTLE: Duration = Duration::from_millis(1500);
const LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Payroll,
    Vat,
    Ledger,
    Card,
}

impl Target {
    fn label(self) -> &'static str {
        match self {
            Target::Payroll => "급여",
            Target::Vat => "부가세",
            Target::Ledger => "거래처 원장",
            Target::Card => "카드매출",
        }
    }
}

/// 카드매출 통로의 상태(급여 통로와 따로 이어진다).
pub struct CardPipe {
    pub browsers: Vec<String>,
    pub error: Option<String>,
}

pub struct Input {
    pub extension_error: Option<String>,
    pub register_error: Option<String>,
    pub pipe_error: Option<String>,
    pub expected: String,
    pub browsers: Vec<Seen>,
    pub card: Option<CardPipe>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    Good,
    Bad,
    Unknown,
    Info,
}

impl Mark {
    fn label(self) -> &'static str {
        match self {
            Mark::Good => "정상",
            Mark::Bad => "문제",
            Mark::Unknown => "확인 불가",
            Mark::Info => "참고",
        }
    }

    fn color(self) -> Color32 {
        match self {
            Mark::Good => style::OK,
            Mark::Bad => style::ERROR,
            Mark::Unknown => Color32::from_rgb(190, 120, 20),
            Mark::Info => style::MUTED,
        }
    }
}

pub struct Report {
    target: Target,
    lines: Vec<(Mark, String)>,
    /// 고칠 것이 없으면 None.
    advice: Option<String>,
}

const NOTHING_WRONG: &str =
    "연결에서는 문제를 찾지 못했습니다. 다시 받아 보고, 또 안 되면 이 결과와 오류 문구를 함께 보내 주세요.";

/// 브라우저 하나를 살핀다. 막힌 곳이 있으면 (진행한 정도, 해결 방법)을 돌려준다.
fn inspect(target: Target, b: &Seen, expected: &str, lines: &mut Vec<(Mark, String)>) -> Option<(u8, String)> {
    let mut stuck = None;
    let mut line = |mark, text: String| lines.push((mark, format!("{} · {text}", b.browser)));
    match b.version.as_deref() {
        Some(v) if v == expected => line(Mark::Good, format!("도우미 버전 {v}")),
        Some(v) => {
            let v = if v.is_empty() { "0.6 이전" } else { v };
            line(Mark::Bad, format!("도우미 버전 {v} (필요한 버전 {expected})"));
            return Some((
                1,
                "도우미가 예전 버전입니다. 크롬은 chrome://extensions, 엣지는 edge://extensions 에서 Taxass 도우미의 새로고침(↻)을 누르세요.".into(),
            ));
        }
        None => line(Mark::Unknown, "도우미 버전을 받지 못함".into()),
    }
    let Some(answer) = &b.answer else {
        line(Mark::Unknown, "도우미가 진단에 답하지 않음".into());
        return Some((0, "브라우저를 완전히 껐다 켜고 30초쯤 뒤 다시 진단하세요.".into()));
    };
    let (site, state) = match target {
        Target::Card => ("카드매출", &answer["card"]),
        Target::Payroll => ("위하고", Want::Payroll.select(&answer["wehago"])),
        Target::Vat | Target::Ledger => ("위하고", Want::Ledger.select(&answer["wehago"])),
    };
    if state["access"] != true {
        line(Mark::Bad, format!("{site} 사이트 접근 권한 꺼짐"));
        line(Mark::Unknown, format!("{site} 탭 (권한이 없어 볼 수 없음)"));
        // 권한이 꺼진 쪽에 탭이 열려 있을 수 있으므로 다른 브라우저의 탭 없음보다 먼저 알린다.
        return Some((
            3,
            format!(
                "{} 확장 프로그램 목록에서 Taxass 도우미의 '세부정보'를 열고 '사이트 액세스'의 {site} 사이트를 허용하세요.",
                b.browser
            ),
        ));
    }
    line(Mark::Good, format!("{site} 사이트 접근 권한"));
    let tabs = state["tabs"].as_u64().unwrap_or(0);
    if tabs == 0 {
        line(Mark::Bad, format!("{site} 탭 없음"));
        let all = answer["windows"].as_u64().zip(answer["allTabs"].as_u64());
        if let Some((windows, tabs)) = all {
            line(Mark::Info, format!("도우미가 보는 창 {windows}개, 탭 {tabs}개 (모든 사이트)"));
        }
        let open = if target == Target::Card {
            "cardsales.or.kr에 로그인해 탭을 열어 두세요."
        } else {
            "위하고 T에서 업체를 열어 메인화면에 두세요."
        };
        let compare = if all.is_some() {
            " 위의 창·탭 수가 화면에 보이는 수와 다르면 도우미가 다른 브라우저·프로필에 연결된 것이고, 같으면 이 결과를 보내 주세요."
        } else {
            ""
        };
        return Some((
            2,
            format!(
                "도우미가 설치된 브라우저로 {open} 이미 열려 있다면 시크릿 창이거나, 도우미가 없는 브라우저·프로필에서 연 것입니다.{compare}"
            ),
        ));
    }
    line(Mark::Good, format!("{site} 탭 {tabs}개"));
    let asleep = state["asleep"].as_u64().unwrap_or(0);
    let unreadable = state["unreadable"].as_u64().unwrap_or(0);
    if unreadable > 0 {
        line(Mark::Bad, format!("{site} 탭 {unreadable}개를 읽을 수 없음"));
        return Some((
            4,
            format!("{site} 탭에 오류 화면이 떠 있는지 보고, 새로고침(F5)해 정상으로 보이면 다시 시도하세요."),
        ));
    }
    if asleep > 0 && target == Target::Card {
        line(Mark::Info, format!("{site} 탭 {asleep}개가 절전 상태 (받을 때 도우미가 다시 불러옴)"));
    } else if asleep > 0 {
        line(Mark::Bad, format!("{site} 탭 {asleep}개가 절전 상태"));
        return Some((4, format!("{site} 탭을 한 번 눌러 화면이 다시 보이면 다시 시도하세요.")));
    }
    if target == Target::Card {
        return None;
    }
    let mut bad = |rank, seen: &str, advice: &str| {
        line(Mark::Bad, seen.into());
        stuck = Some((rank, advice.to_string()));
    };
    match (state["mains"].as_u64().unwrap_or(0), state["screen"].as_str()) {
        (0, _) => bad(4, "업체 메인화면 없음", "위하고 탭을 업체 메인화면으로 돌려 두세요."),
        (2.., _) => {
            let kind = if target == Target::Payroll { "인사" } else { "회계" };
            bad(5, "업체 메인화면이 여러 개", &format!("받을 {kind} 메인화면 하나만 남기고 중복된 탭을 닫으세요."))
        }
        (_, Some("term")) if target == Target::Payroll => bad(
            5,
            "메인화면 인식됨, 기수가 표시된 회계 화면",
            "급여는 연도가 표시된 메인화면에서 받습니다. 위하고에서 인사 메인화면을 여세요.",
        ),
        (_, Some("year")) if target == Target::Vat => bad(
            5,
            "메인화면 인식됨, 연도가 표시된 인사 화면",
            "부가세는 기수가 표시된 메인화면에서 받습니다. 위하고에서 회계 메인화면을 여세요.",
        ),
        (_, Some("term")) => line(Mark::Good, "메인화면 인식됨 (기수 표시)".into()),
        (_, Some("year")) => line(Mark::Good, "메인화면 인식됨 (연도 표시)".into()),
        _ => bad(
            5,
            "메인화면의 업체·연도를 읽지 못함",
            "위하고 화면을 새로고침(F5)하고 업체와 연도가 표시되면 다시 진단하세요.",
        ),
    }
    stuck
}

pub fn examine(target: Target, input: &Input) -> Report {
    let mut lines = Vec::new();
    let mut first: Option<String> = None;
    let mut app_problem = |lines: &mut Vec<_>, what: &str, error: &Option<String>, advice: &str| match error {
        None => lines.push((Mark::Good, what.to_string())),
        Some(e) => {
            lines.push((Mark::Bad, format!("{what}: {e}")));
            first.get_or_insert_with(|| advice.to_string());
        }
    };
    app_problem(
        &mut lines,
        "도우미 파일 준비",
        &input.extension_error,
        "도우미 파일을 만들지 못했습니다. Taxass를 껐다 켜고, 그래도 같으면 이 결과를 보내 주세요.",
    );
    app_problem(
        &mut lines,
        "브라우저에 Taxass 등록",
        &input.register_error,
        "브라우저에 Taxass를 등록하지 못했습니다. Taxass를 껐다 켜고, 그래도 같으면 이 결과를 보내 주세요.",
    );
    const TWICE: &str = "Taxass가 하나 더 켜져 있을 수 있습니다. Taxass를 모두 끄고 하나만 다시 켜세요.";
    app_problem(&mut lines, "Taxass 연결 통로", &input.pipe_error, TWICE);
    if let Some(card) = &input.card {
        app_problem(&mut lines, "카드매출 연결 통로", &card.error, TWICE);
    }

    const CONNECT: &str = "도우미가 연결되지 않았습니다. 확장 프로그램 목록에서 Taxass 도우미가 켜져 있는지 보고, Taxass를 켜 둔 채 브라우저를 완전히 껐다 켠 뒤 30초쯤 기다리세요. 도우미가 목록에 없으면 급여 화면의 '설치 방법'대로 설치하세요.";
    if input.browsers.is_empty() {
        lines.push((Mark::Bad, "도우미 연결 안 됨".into()));
        lines.push((Mark::Unknown, "사이트 접근 권한과 탭 (도우미가 연결돼야 볼 수 있음)".into()));
        first.get_or_insert_with(|| CONNECT.into());
    } else {
        let names: Vec<_> = input.browsers.iter().map(|b| b.browser.as_str()).collect();
        lines.push((Mark::Good, format!("도우미 연결됨: {}", names.join(", "))));
        if names.len() > 1 {
            lines.push((Mark::Info, format!("도우미가 {}곳에 연결돼 있어 받을 화면이 열린 쪽을 씁니다", names.len())));
        }
        // 한 곳이라도 받을 준비가 됐으면 정상이다. 아니면 가장 많이 진행된 쪽의 막힌 곳을 알린다.
        let stuck: Vec<_> = input.browsers.iter().map(|b| inspect(target, b, &input.expected, &mut lines)).collect();
        if stuck.iter().all(Option::is_some)
            && let Some((_, advice)) = stuck.into_iter().flatten().max_by_key(|(rank, _)| *rank)
        {
            first.get_or_insert(advice);
        }
    }
    if let Some(card) = &input.card {
        if card.browsers.is_empty() {
            lines.push((Mark::Bad, "카드매출 부분 연결 안 됨".into()));
            first.get_or_insert_with(|| CONNECT.into());
        } else {
            lines.push((Mark::Good, format!("카드매출 부분 연결됨: {}", card.browsers.join(", "))));
        }
    }
    Report { target, lines, advice: first }
}

impl Report {
    pub fn text(&self) -> String {
        let mut out = format!("[Taxass 연결 진단] {}\nTaxass {}\n", self.target.label(), crate::VERSION);
        for (mark, text) in &self.lines {
            out += &format!("- {}: {text}\n", mark.label());
        }
        out += &format!("할 일: {}\n", self.advice.as_deref().unwrap_or(NOTHING_WRONG));
        hide_user(&out, &std::env::var("USERPROFILE").unwrap_or_default())
    }
}

/// 오류 문구에 든 경로에서 Windows 사용자 폴더를 가린다.
fn hide_user(text: &str, home: &str) -> String {
    if home.is_empty() { text.to_string() } else { text.replace(home, "%USERPROFILE%") }
}

/// 화면마다 하나씩 두는 [연결 진단] 단추와 결과 창.
#[derive(Default)]
pub struct Panel {
    since: Option<Instant>,
    round: u64,
    report: Option<Report>,
    copied: bool,
}

impl Panel {
    pub fn ui(&mut self, ui: &mut egui::Ui, target: Target) {
        if ui
            .small_button("연결 진단")
            .on_hover_text("도우미 연결·권한·탭 상태를 확인하고 해결 방법을 알려 줍니다")
            .clicked()
        {
            self.begin();
        }
        if let Some(since) = self.since {
            self.wait(target, since);
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        if self.since.is_some() || self.report.is_some() {
            self.window(ui.ctx(), target);
        }
    }

    fn begin(&mut self) {
        *self = Self {
            since: Some(Instant::now()),
            round: payroll_link::shared().link.begin_diagnosis(),
            ..Self::default()
        };
    }

    fn wait(&mut self, target: Target, since: Instant) {
        let w = payroll_link::shared();
        let browsers = w.link.diagnose(self.round);
        let card = (target == Target::Card).then(|| {
            let bridge = cardsales::bridge::start();
            CardPipe { browsers: bridge.browsers(), error: bridge.error() }
        });
        let answered = !browsers.is_empty() && browsers.iter().all(|b| b.answer.is_some());
        if since.elapsed() < if answered { SETTLE } else { LIMIT } {
            return;
        }
        self.since = None;
        self.report = Some(examine(
            target,
            &Input {
                extension_error: w.extension.err(),
                register_error: w.register_error,
                pipe_error: w.link.error(),
                expected: payroll::extension::version().into(),
                browsers,
                card,
            },
        ));
    }

    fn window(&mut self, ctx: &egui::Context, target: Target) {
        let (mut close, mut again) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("diagnose")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(RichText::new(format!("연결 진단 · {}", target.label())).font(style::bold(16.0)));
            ui.add_space(4.0);
            let Some(report) = &self.report else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("도우미와 탭을 확인하는 중…");
                });
                close = ui.button("닫기").clicked();
                return;
            };
            let (fill, color) = match report.advice {
                Some(_) => (Color32::from_rgb(0xFD, 0xF0, 0xF1), style::ERROR),
                None => (style::ACCENT_SOFT, style::OK),
            };
            egui::Frame::new().fill(fill).corner_radius(6.0).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let text = report.advice.as_deref().unwrap_or(NOTHING_WRONG);
                ui.add(egui::Label::new(RichText::new(text).color(color).strong()).wrap());
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for (mark, text) in &report.lines {
                    ui.horizontal_top(|ui| {
                        ui.add_sized(
                            [64.0, 18.0],
                            egui::Label::new(RichText::new(mark.label()).small().strong().color(mark.color())),
                        );
                        ui.add(egui::Label::new(text).wrap());
                    });
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(if self.copied { "복사됨" } else { "진단 결과 복사" }).clicked() {
                    ui.ctx().copy_text(report.text());
                    self.copied = true;
                }
                again = ui.button("다시 진단").clicked();
                close = ui.button("닫기").clicked();
            });
            ui.label(
                RichText::new("복사한 결과에는 업체명과 탭 제목이 들어가지 않습니다.").small().color(style::MUTED),
            );
        });
        if again {
            self.begin();
        } else if close || modal.should_close() {
            *self = Self::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn seen(browser: &str, wehago: Value) -> Seen {
        let answer = json!({"wehago": wehago, "card": {"access": true, "tabs": 1}});
        Seen { browser: browser.into(), version: Some("1.0".into()), answer: Some(answer) }
    }

    fn ready(screen: &str) -> Value {
        json!({"access": true, "tabs": 1, "mains": 1, "screen": screen})
    }

    fn input(browsers: Vec<Seen>) -> Input {
        Input {
            extension_error: None,
            register_error: None,
            pipe_error: None,
            expected: "1.0".into(),
            browsers,
            card: None,
        }
    }

    fn advice(target: Target, browsers: Vec<Seen>) -> String {
        examine(target, &input(browsers)).advice.unwrap_or_default()
    }

    #[test]
    fn mixed_tabs_only_report_problems_for_the_requested_task() {
        let mut both = json!({"payroll": ready("year"), "accounting": ready("term")});
        both["payroll"]["asleep"] = json!(1);
        assert!(advice(Target::Payroll, vec![seen("Chrome", both.clone())]).contains("눌러"));
        for target in [Target::Vat, Target::Ledger] {
            assert_eq!(advice(target, vec![seen("Chrome", both.clone())]), "");
        }
    }

    #[test]
    fn each_blocked_step_gets_its_own_advice() {
        use Target::*;
        assert!(advice(Payroll, vec![]).contains("도우미가 연결되지 않았습니다"));
        let off = json!({"access": false, "tabs": 0, "mains": 0, "screen": null});
        for (target, wehago, expected) in [
            (Payroll, off, "사이트 액세스"),
            (Payroll, json!({"access": true, "tabs": 0, "mains": 0}), "시크릿 창"),
            (Payroll, json!({"access": true, "tabs": 1, "mains": 0}), "메인화면으로 돌려"),
            (Payroll, json!({"access": true, "tabs": 2, "mains": 2}), "하나만 남기고"),
            (Payroll, json!({"access": true, "tabs": 1, "mains": 1, "screen": null}), "새로고침(F5)"),
            (Payroll, ready("term"), "인사 메인화면"),
            (Vat, ready("year"), "회계 메인화면"),
        ] {
            let got = advice(target, vec![seen("Chrome", wehago)]);
            assert!(got.contains(expected), "{expected}: {got}");
        }
        for (target, screen) in [(Payroll, "year"), (Vat, "term"), (Ledger, "term"), (Ledger, "year")] {
            assert_eq!(advice(target, vec![seen("Chrome", ready(screen))]), "");
        }
        let silent = Seen { browser: "Edge".into(), version: Some("1.0".into()), answer: None };
        assert!(advice(Payroll, vec![silent]).contains("껐다 켜고"));
        let old = Seen { browser: "Edge".into(), version: Some("0.9".into()), answer: None };
        assert!(advice(Payroll, vec![old]).contains("예전 버전"));
    }

    #[test]
    fn a_missing_tab_shows_how_much_the_helper_can_see() {
        let text = |counts: Option<(u64, u64)>| {
            let mut b = seen("Chrome", json!({"access": true, "tabs": 0, "mains": 0}));
            if let Some((windows, tabs)) = counts {
                let answer = b.answer.as_mut().unwrap();
                (answer["windows"], answer["allTabs"]) = (json!(windows), json!(tabs));
            }
            examine(Target::Payroll, &input(vec![b])).text()
        };
        let old = text(None);
        assert!(!old.contains("도우미가 보는 창") && !old.contains("위의 창·탭 수"), "{old}");
        let new = text(Some((2, 9)));
        assert!(new.contains("도우미가 보는 창 2개, 탭 9개") && new.contains("위의 창·탭 수"), "{new}");
    }

    #[test]
    fn one_ready_browser_is_enough_and_otherwise_the_closest_one_is_explained() {
        let none = || seen("Edge", json!({"access": true, "tabs": 0, "mains": 0}));
        assert_eq!(advice(Target::Payroll, vec![none(), seen("Chrome", ready("year"))]), "");
        let off = seen("Chrome", json!({"access": false, "tabs": 0, "mains": 0}));
        assert!(advice(Target::Payroll, vec![none(), off]).contains("사이트 액세스"));
        let away = seen("Chrome", json!({"access": true, "tabs": 1, "mains": 0}));
        assert!(advice(Target::Payroll, vec![none(), away]).contains("메인화면으로 돌려"));
    }

    #[test]
    fn a_tab_that_cannot_be_read_is_a_problem_and_a_sleeping_card_tab_is_not() {
        let card = |state: Value| {
            let b =
                Seen { browser: "Chrome".into(), version: Some("1.0".into()), answer: Some(json!({ "card": state })) };
            let mut i = input(vec![b]);
            i.card = Some(CardPipe { browsers: vec!["Chrome".into()], error: None });
            examine(Target::Card, &i)
        };
        let broken = card(json!({"access": true, "tabs": 1, "asleep": 0, "unreadable": 1}));
        assert!(broken.advice.as_ref().unwrap().contains("새로고침(F5)"));
        let asleep = card(json!({"access": true, "tabs": 1, "asleep": 1, "unreadable": 0}));
        assert!(asleep.advice.is_none() && asleep.text().contains("절전 상태"));
        let mut wehago = ready("year");
        wehago["asleep"] = json!(1);
        assert!(advice(Target::Payroll, vec![seen("Chrome", wehago)]).contains("한 번 눌러"));
    }

    #[test]
    fn card_needs_its_own_pipe_and_ignores_wehago() {
        let mut i = input(vec![seen("Chrome", json!({"access": false}))]);
        i.card = Some(CardPipe { browsers: vec![], error: None });
        assert!(examine(Target::Card, &i).advice.unwrap().contains("도우미가 연결되지 않았습니다"));
        i.card = Some(CardPipe { browsers: vec!["Chrome".into()], error: None });
        assert!(examine(Target::Card, &i).advice.is_none());
    }

    #[test]
    fn copied_text_names_the_problem_without_the_windows_user() {
        let mut i = input(vec![]);
        i.pipe_error = Some("통로 오류".into());
        let text = examine(Target::Payroll, &i).text();
        assert!(
            text.contains("문제: Taxass 연결 통로: 통로 오류") && text.contains("할 일: Taxass가 하나 더"),
            "{text}"
        );
        assert_eq!(hide_user(r"C:\Users\kim\a: 거부", r"C:\Users\kim"), r"%USERPROFILE%\a: 거부");
    }
}
