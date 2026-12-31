use super::*;
use crate::payroll_link::Link;
use std::path::Path;
use std::sync::Arc;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/fixtures/full").join(name)
}
fn employee(code: &str) -> Office {
    Office { code: code.into(), name: "가상상사".into() }
}
fn tab() -> PayrollTab {
    let mut tab = PayrollTab {
        db: Some(Store::open(Path::new(":memory:")).unwrap()),
        employers: EmployerNames::new(PathBuf::new()),
        ..Default::default()
    };
    tab.open_book(employee("001"), 2024).unwrap();
    tab.link(&employee("001"), "1000001").unwrap();
    tab
}

/// 급여대장 말고는 위하고에 자료가 없다고 확인한 장부.
fn nothing_else(t: &mut PayrollTab) {
    let kinds = ["daily", "business", "other", "exits", "retirement", "interest"];
    receive(t, &kinds, vec![], &[], &[], &kinds);
    assert!(t.error.is_empty(), "{}", t.error);
}

fn poll(t: &mut PayrollTab, events: Vec<Event>) {
    t.wehago =
        Some(Wehago { link: Arc::new(Link::with_events(events)), extension: Ok(PathBuf::new()), register_error: None });
    t.poll_fetch();
    say(t);
}
fn say(t: &mut PayrollTab) {
    if ANSWER.with(|a| a.get()) {
        t.answer(ask::Answer::Go);
    }
}
fn receive(
    t: &mut PayrollTab,
    kinds: &[&'static str],
    files: Vec<PathBuf>,
    failed: &[&str],
    empty: &[u32],
    absent: &[&str],
) {
    let state = |k: &&str| {
        if failed.contains(k) {
            "check"
        } else if absent.contains(k) {
            "none"
        } else {
            "got"
        }
    };
    let results: Vec<_> = kinds.iter().map(|k| (*k, state(k))).collect();
    receive_states(t, kinds, files, empty, &results);
}
fn receive_states(
    t: &mut PayrollTab,
    kinds: &[&'static str],
    files: Vec<PathBuf>,
    empty: &[u32],
    results: &[(&str, &str)],
) {
    let b = t.selected().unwrap();
    let months = if kinds.contains(&"monthly") { b.fetch_months(t.period).unwrap() } else { vec![] };
    t.fetch = Fetch {
        wait: Some(Wait::page()),
        kinds: kinds.to_vec(),
        target: Some((b.version(), t.period)),
        months,
        ..Fetch::default()
    };
    poll(t, vec![Event::Started, done(files, empty, results)]);
}

fn done(files: Vec<PathBuf>, empty: &[u32], results: &[(&str, &str)]) -> Event {
    Event::Done {
        files,
        todo: vec![],
        empty: empty.to_vec(),
        results: results.iter().map(|(k, s)| (k.to_string(), s.to_string())).collect(),
        notes: vec![],
        trial: Default::default(),
        range: None,
    }
}

fn sal(m: u32) -> PathBuf {
    fixture(&format!("가상상사-2024{m:02}.xlsx"))
}

#[test]
fn download_checks_annual_type_employer_and_year_before_replacing() {
    let mut t = tab();
    let dir = std::env::temp_dir().join(format!("taxass-filing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let copy = |s: &str| {
        let p = dir.join(s);
        std::fs::copy(fixture("일용직급여.xlsx"), &p).unwrap();
        p
    };
    for name in ["가상상사-사업소득-2024.xlsx", "가상다른-일용직-2024.xlsx", "가상상사-일용직-2023.xlsx"]
    {
        receive(&mut t, &["daily"], vec![copy(name)], &[], &[], &[]);
        assert!(!t.selected().unwrap().ledger().has_daily);
        assert!(!t.error.is_empty());
    }
    receive(&mut t, &["daily"], vec![copy("가상상사-일용직-2024.xlsx")], &[], &[], &[]);
    let b = t.selected().unwrap();
    assert!(b.ledger().has_daily);
    // 일용직만 받은 경우 급여를 12개월 모두 없음으로 간주하지 않는다.
    assert_eq!(b.status()[0], [Status::Missing; 13]);
    let (_, _, name) = t.save_ready().expect("일용직만 받은 장부도 검토용 결과는 저장된다");
    assert!(name.ends_with("_원천_2024.xlsx"), "{name}");
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn partial_download_applies_what_arrived_and_retries_only_the_rest() {
    let mut t = tab();
    t.period = Period::First;
    let kinds = ["monthly", "exits", "daily", "retirement"];
    receive(&mut t, &kinds, vec![sal(2)], &["monthly", "retirement"], &[3, 4, 5, 6], &["exits", "daily"]);
    let b = t.selected().unwrap();
    assert_eq!(b.status()[0][1], Status::Missing);
    assert_eq!(b.status()[0][2], Status::Data);
    assert_eq!(b.status()[0][3], Status::Empty);
    assert_eq!(b.status()[1][1], Status::Empty);
    assert_eq!(b.status()[4][1], Status::Missing);
    let r = t.retry.clone().unwrap();
    assert_eq!(r.kinds, ["monthly", "exits", "retirement"]);
    assert_eq!(r.months, [1]);
    assert_eq!(r.period, Period::First);
    assert!(t.error.contains("다시 받기"), "{}", t.error);

    let (link, mut sent) = Link::connected();
    t.wehago = Some(Wehago { link: Arc::new(link), extension: Ok(PathBuf::new()), register_error: None });
    t.period = Period::All;
    t.retry_fetch(r);
    assert_eq!(t.period, Period::First);
    t.wehago.as_ref().unwrap().link.push_for_test(Event::Site {
        company: "가상상사".into(),
        company_code: "1000001".into(),
        year: 2024,
        tab_id: 7,
    });
    t.poll_fetch();
    say(&mut t);
    let msgs: Vec<serde_json::Value> =
        std::iter::from_fn(|| sent.try_recv().ok()).map(|m| serde_json::from_str(&m).unwrap()).collect();
    let run = msgs.iter().find(|m| m["type"] == "runScoped").expect("runScoped");
    assert_eq!(run["months"], serde_json::json!([1]));
    assert_eq!(run["kinds"], serde_json::json!(["monthly", "exits", "retirement"]));

    assert_eq!(t.fetch.months, [1]);
    let done = done(vec![sal(1)], &[], &[("monthly", "got"), ("exits", "none"), ("retirement", "none")]);
    t.wehago.as_ref().unwrap().link.push_for_test(done);
    t.poll_fetch();
    assert!(t.error.is_empty(), "{}", t.error);
    assert!(t.retry.is_none());
    assert_eq!(t.selected().unwrap().status()[0][1], Status::Data);
}
#[test]
fn a_state_the_app_does_not_know_is_never_taken_as_received_or_empty() {
    let daily = || {
        let p =
            std::env::temp_dir().join(format!("taxass-state-{}", std::process::id())).join("가상상사-일용직-2024.xlsx");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::copy(fixture("일용직급여.xlsx"), &p).unwrap();
        p
    };
    // 파일이 왔는데 상태가 없거나(예전 도우미) 모르거나 어긋남, 파일 없이 받음이라고 함
    for (files, states) in [
        (vec![daily()], vec![]),
        (vec![daily()], vec![("daily", "partial")]),
        (vec![daily()], vec![("daily", "")]),
        (vec![daily()], vec![("daily", "none")]),
        (vec![], vec![("daily", "got")]),
        (vec![], vec![("daily", "empty")]),
        (vec![], vec![]),
    ] {
        let mut t = tab();
        receive_states(&mut t, &["daily"], files, &[], &states);
        assert_eq!(t.selected().unwrap().status()[3][1], Status::Missing, "{states:?}");
        assert_eq!(t.retry.as_ref().unwrap().kinds, ["daily"], "{states:?}");
        assert!(t.error.contains("다시 받기"), "{states:?} {}", t.error);
    }
    // 급여대장은 모르는 상태면 한 달도 쓰지 않고 전부 다시 받는다.
    let mut t = tab();
    t.period = Period::First;
    receive_states(&mut t, &["monthly"], vec![sal(1), sal(2)], &[3, 4, 5, 6], &[("monthly", "partial")]);
    assert_eq!(t.selected().unwrap().status()[0], [Status::Missing; 13]);
    assert_eq!(t.retry.as_ref().unwrap().months, [1, 2, 3, 4, 5, 6]);
    // 알려진 실패나 말없이 끊긴 때는 달마다 확인한 것까지 쓴다.
    for states in [vec![("monthly", "failed")], vec![]] {
        let mut t = tab();
        t.period = Period::First;
        receive_states(&mut t, &["monthly"], vec![sal(1), sal(2)], &[3], &states);
        assert_eq!(t.selected().unwrap().status()[0][1..4], [Status::Data, Status::Data, Status::Empty]);
        assert_eq!(t.retry.as_ref().unwrap().months, [4, 5, 6]);
    }
    let mut f = Fetch::default();
    f.mark("daily", 0, "partial");
    assert_eq!(f.mark_at(KEYS.iter().position(|k| *k == "daily").unwrap(), 1), Some(receive::Mark::Check));
}
#[test]
fn retry_skips_what_was_confirmed_empty_after_the_download() {
    let mut t = tab();
    t.period = Period::First;
    let kinds = ["monthly", "exits", "business", "retirement"];
    receive(&mut t, &kinds, vec![sal(2)], &["사업소득", "중도퇴사자"], &[3, 4, 5, 6], &[]);
    let r = t.retry.clone().unwrap();
    assert_eq!(r.kinds, ["monthly", "business", "exits", "retirement"]);
    for k in [4, 5] {
        t.change(Change::Import(Period::First, Batch { empty_types: &[k], ..Default::default() })).unwrap();
    }
    let left = r.left(t.selected().unwrap()).unwrap();
    assert_eq!(left.kinds, ["monthly", "business"]);
    assert_eq!(left.months, [1]);
    t.change(Change::Import(Period::First, Batch { empty_pay: &[1], ..Default::default() })).unwrap();
    t.change(Change::Import(Period::First, Batch { empty_types: &[2], ..Default::default() })).unwrap();
    assert_eq!(r.left(t.selected().unwrap()), None);
}
#[test]
fn nothing_received_keeps_the_book_and_offers_retry() {
    let mut t = tab();
    t.period = Period::First;
    let before = t.selected().unwrap().version();
    receive(&mut t, &["daily"], vec![], &["전체"], &[], &[]);
    assert_eq!(before, t.selected().unwrap().version());
    assert_eq!(t.retry.as_ref().unwrap().kinds, ["daily"]);
    receive(&mut t, &["monthly"], vec![sal(2)], &[], &[3, 4, 5, 6], &[]);
    receive(&mut t, &["monthly"], vec![fixture("missing.xlsx")], &[], &[], &[]);
    assert!(!t.error.is_empty());
    receive(&mut t, &["daily"], vec![sal(2)], &[], &[], &[]);
    assert!(t.error.contains("요청"), "{}", t.error);
}
#[test]
fn missing_pay_needs_confirmation_and_manual_replacement_affects_one_month() {
    let mut t = tab();
    let s = Sheet::read(&sal(2)).unwrap();
    t.change(Change::Import(Period::First, Batch { files: &[s], ..Default::default() })).unwrap();
    let missing = t.selected().unwrap().missing(Period::First).unwrap();
    assert_eq!(missing, [1, 3, 4, 5, 6]);
    t.change(Change::Import(Period::First, Batch { empty_pay: &missing, ..Default::default() })).unwrap();
    t.render().unwrap();
    let token = t.preview.as_ref().unwrap().version.clone();
    t.preview.as_mut().unwrap().checked = true;
    t.change(Change::Import(Period::First, Batch { files: &[Sheet::read(&sal(3)).unwrap()], ..Default::default() }))
        .unwrap();
    assert_eq!(t.selected().unwrap().ledger().no_pay, [1, 4, 5, 6]);
    assert!(t.preview.is_none());
    assert!(t.change(Change::Close(Period::First, &token)).is_err());
}
#[test]
fn a_closed_period_is_excluded_from_import_and_double_checked_on_receipt() {
    let mut t = tab();
    t.change(Change::Import(
        Period::First,
        Batch { empty_pay: &[1, 2, 3, 4, 5, 6], empty_types: &[1, 2, 3, 4, 5, 6], ..Default::default() },
    ))
    .unwrap();
    t.render().unwrap();
    let v = t.preview.as_ref().unwrap().version.clone();
    t.change(Change::Close(Period::First, &v)).unwrap();
    t.period = Period::All;
    let full = (1..=12).map(sal).collect();
    receive(&mut t, &["monthly", "exits"], full, &[], &[], &["exits"]);
    assert!(t.error.contains("요청"));
    assert_eq!(t.selected().unwrap().status()[0][1], Status::Empty);
    receive(&mut t, &["monthly", "exits"], (7..=12).map(sal).collect(), &[], &[], &["exits"]);
    assert!(t.error.is_empty(), "{}", t.error);
    assert_eq!(t.selected().unwrap().status()[0][7], Status::Data);
    let denied = Batch { files: &[Sheet::read(&sal(1)).unwrap()], ..Default::default() };
    assert!(t.change(Change::Import(Period::All, denied)).is_err());
}
#[test]
fn manual_and_browser_path_create_the_same_result_sheet() {
    let mut auto = tab();
    let mut manual = tab();
    let files: Vec<_> = (1..=12).map(sal).collect();
    let read = files.iter().map(|p| Sheet::read(p).unwrap()).collect::<Vec<_>>();
    manual
        .change(Change::Import(Period::All, Batch { files: &read, empty_types: &[4], ..Default::default() }))
        .unwrap();
    receive(&mut auto, &["monthly", "exits"], files, &[], &[], &["exits"]);
    assert_eq!(auto.selected().unwrap().ledger(), manual.selected().unwrap().ledger());
    manual.render().unwrap();
    auto.render().unwrap();
    assert_eq!(manual.preview.unwrap().cells, auto.preview.unwrap().cells);
}
#[test]
fn duplicate_company_name_requires_choosing_the_code() {
    let mut t = tab();
    t.open_book(employee("002"), 2023).unwrap();
    t.open_book(employee("002"), 2024).unwrap();
    t.open_book(employee("003"), 2024).unwrap();
    t.book = None;
    t.fetch = Fetch { wait: Some(Wait::page()), kinds: vec!["daily"], ..Default::default() };
    ANSWER.with(|a| a.set(false));
    let site =
        |code: &str| Event::Site { company: "가상상사".into(), company_code: code.into(), year: 2024, tab_id: 7 };
    poll(&mut t, vec![site("1000005")]);
    let (title, rows, _, buttons) = shown(&t);
    assert_eq!((title.as_str(), rows[0].as_str()), ("위하고 업체 연결 확인", "위하고: 가상상사 · 업체코드 1000005"));
    assert_eq!(buttons, ["취소", "연결하고 받기"]);
    let choices = t.ask.as_ref().unwrap().choices.clone();
    let choice = |text: &str, free: bool| (text.to_string(), free);
    assert_eq!(
        choices,
        [
            choice("코드 001 · 가상상사 · 다른 위하고 업체(1000001)와 연결됨", false),
            choice("코드 002 · 가상상사 · 2023년, 2024년", true),
            choice("코드 003 · 가상상사 · 2024년", true),
            choice("새 장부 만들기", true),
        ]
    );
    egui::__run_test_ui(|ui| t.ui(ui));
    t.answer(ask::Answer::Go);
    assert!(t.book.is_none() && t.fetch.target.is_none() && !t.error.is_empty(), "고르지 않으면 받지 않는다");
    assert_eq!(t.db.as_ref().unwrap().linked().unwrap().len(), 1);

    let receive = |t: &mut PayrollTab, code: &str| {
        t.book = None;
        t.fetch = Fetch { wait: Some(Wait::page()), kinds: vec!["daily"], ..Default::default() };
        poll(t, vec![site(code)]);
    };
    receive(&mut t, "1000005");
    t.ask.as_mut().unwrap().picked = Some(1);
    t.error.clear();
    let (link, _sent) = Link::connected();
    t.wehago = Some(Wehago { link: Arc::new(link), extension: Ok(PathBuf::new()), register_error: None });
    t.answer(ask::Answer::Go);
    assert!(t.ask.is_none() && t.fetch.target.is_some(), "연결하고 바로 받는다: {}", t.error);
    assert_eq!(t.selected().unwrap().office().code, "002");

    // 그 뒤에는 묻지 않고 업체코드로 찾는다. 새 장부를 고르면 이름이 같아도 따로 만든다.
    receive(&mut t, "1000005");
    assert_eq!(shown(&t).0, "[002] 가상상사 · 2024년 전체");
    receive(&mut t, "1000006");
    t.ask.as_mut().unwrap().picked = Some(3);
    t.answer(ask::Answer::Go);
    assert_eq!(shown(&t).0, "가상상사 · 2024년 새 장부");
    assert_eq!(t.db.as_ref().unwrap().offices().unwrap().len(), 3, "묻기만 하고 만들지 않는다");
    ANSWER.with(|a| a.set(true));
    say(&mut t);
    assert_eq!(t.selected().unwrap().office().code, "4");
    assert_eq!(t.db.as_ref().unwrap().linked().unwrap()["4"], "1000006");
}
#[test]
fn an_unlinked_book_is_asked_about_once_and_never_joined_by_its_name_alone() {
    ANSWER.with(|a| a.set(false));
    let unlinked = || {
        let mut t = tab();
        t.db = Some(Store::open(Path::new(":memory:")).unwrap());
        t.open_book(employee("001"), 2024).unwrap();
        t
    };
    let mut t = unlinked();
    ask_site(&mut t, [true; 6]);
    let (title, rows, _, buttons) = shown(&t);
    assert_eq!(title, "위하고 업체 연결 확인");
    assert_eq!(rows, ["위하고: 가상상사 · 업체코드 1000001", "저장된 장부: 코드 001 · 가상상사 · 2024년"]);
    assert_eq!(buttons, ["취소", "다른 업체입니다 · 새 장부", "연결하고 받기"]);
    t.answer(ask::Answer::Cancel);
    assert!(t.db.as_ref().unwrap().linked().unwrap().is_empty() && t.fetch.target.is_none());

    ask_site(&mut t, [true; 6]);
    t.answer(ask::Answer::Separate);
    assert_eq!(shown(&t).0, "가상상사 · 2024년 새 장부");
    t.answer(ask::Answer::Go);
    assert_eq!(t.selected().unwrap().office().code, "2");
    let links = t.db.as_ref().unwrap().linked().unwrap();
    assert!(links.len() == 1 && links["2"] == "1000001");

    let mut t = unlinked();
    ask_site(&mut t, [true; 6]);
    t.answer(ask::Answer::Go);
    assert!(t.ask.is_none() && t.fetch.target.is_some());
    t.stop_fetch();
    let event =
        |code: &str, name: &str| Event::Site { company: name.into(), company_code: code.into(), year: 2024, tab_id: 7 };
    // 연결한 뒤 상호가 바뀌어도 같은 장부이고, 업체코드가 없거나 다르면 이름이 같아도 그 장부에 받지 않는다.
    for (code, name, title) in [
        ("1000001", "가상상사 개명", Some("[001] 가상상사 · 2024년 전체")),
        ("1000009", "가상상사", Some("가상상사 · 2024년 새 장부")),
        ("", "가상상사", None),
    ] {
        ask_site(&mut t, [true; 6]);
        t.ask = None;
        t.fetch.wait = Some(Wait::page());
        t.wehago().link.push_for_test(event(code, name));
        t.poll_fetch();
        assert_eq!(t.ask.as_ref().map(|a| a.title.as_str()), title, "{}", t.error);
    }
    assert!(t.error.contains("업체코드를 읽지 못했습니다"));
}
#[test]
fn a_wrong_link_is_cut_from_the_saved_list_without_touching_the_book() {
    let mut t = tab();
    t.open_book(employee("001"), 2023).unwrap();
    t.open_book(employee("002"), 2024).unwrap();
    let version = t.db.as_mut().unwrap().load(employee("001"), 2024, true, false).unwrap().version();
    t.view = View::Db;
    let count = |t: &mut PayrollTab| texts_at(t, 1400.).iter().filter(|s| *s == "연결 끊기").count();
    assert_eq!(count(&mut t), 1, "연결된 업체의 첫 줄에만 보인다");
    ANSWER.with(|a| a.set(false));
    t.unlink(&employee("001"), "1000001").unwrap();
    assert_eq!(count(&mut t), 1);
    ANSWER.with(|a| a.set(true));
    t.unlink(&employee("001"), "1000001").unwrap();
    assert_eq!(count(&mut t), 0);
    assert!(t.db.as_mut().unwrap().load(employee("001"), 2024, true, false).unwrap().version() == version);
}
#[test]
fn files_of_a_renamed_company_go_into_its_linked_book() {
    let mut t = tab();
    let dir = std::env::temp_dir().join(format!("taxass-renamed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("가상_개명-일용직-2024.xlsx");
    std::fs::copy(fixture("일용직급여.xlsx"), &path).unwrap();
    for (company, taken) in [("다른 상호", false), ("가상/개명", true)] {
        let b = t.selected().unwrap();
        t.fetch = Fetch {
            wait: Some(Wait::page()),
            kinds: vec!["daily"],
            target: Some((b.version(), t.period)),
            company: company.into(),
            ..Fetch::default()
        };
        t.error.clear();
        poll(&mut t, vec![Event::Started, done(vec![path.clone()], &[], &[("daily", "got")])]);
        assert_eq!(t.selected().unwrap().ledger().has_daily, taken, "{}", t.error);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn checks_against_wehago_ask_before_using_an_unlinked_book() {
    ANSWER.with(|a| a.set(false));
    let mut t = tab();
    t.db = Some(Store::open(Path::new(":memory:")).unwrap());
    t.open_book(employee("001"), 2024).unwrap();
    let (link, mut sent) = Link::connected();
    let link = Arc::new(link);
    t.wehago = Some(Wehago { link: link.clone(), extension: Ok(PathBuf::new()), register_error: None });
    let site =
        |code: &str| Event::Site { company: "가상상사".into(), company_code: code.into(), year: 2024, tab_id: 7 };
    let mut sent = move || std::iter::from_fn(|| sent.try_recv().ok()).collect::<String>();

    t.return_check.start();
    texts(&mut t);
    link.push_for_test(site("1000001"));
    texts(&mut t);
    assert_eq!(shown(&t).3, ["취소", "연결하고 가져오기"]);
    assert!(!sent().contains("runPayReturns"));
    t.answer(ask::Answer::Cancel);
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s.contains("연결하지 않아 신고서를 가져오지 않았습니다")), "{seen:?}");

    t.chosen = [false; 6];
    t.return_check.close(&link);
    t.start_fetch();
    link.push_for_test(site("1000001"));
    t.poll_fetch();
    t.answer(ask::Answer::Cancel);
    assert!(t.error.contains("연결하지 않았습니다") && !sent().contains("runTax"), "{}", t.error);
    t.start_fetch();
    link.push_for_test(site("1000001"));
    t.poll_fetch();
    t.answer(ask::Answer::Go);
    link.push_for_test(site("1000001"));
    t.poll_fetch();
    assert!(sent().contains("runTax") && t.error.is_empty(), "{}", t.error);
    t.stop_fetch();

    for (code, runs) in [("1000009", false), ("1000001", true)] {
        t.return_check.start();
        texts(&mut t);
        link.push_for_test(site(code));
        texts(&mut t);
        let seen = texts(&mut t);
        assert!(t.ask.is_none());
        assert_eq!(sent().contains("runPayReturns"), runs, "{seen:?}");
        assert_eq!(seen.iter().any(|s| s.contains("이름은 같지만 위하고 업체코드가 다릅니다")), !runs, "{seen:?}");
    }
}
#[test]
fn unknown_wehago_company_gets_the_next_code_and_the_chosen_cycle() {
    let mut t = tab();
    t.book = None;
    t.semiannual = false;
    t.fetch = Fetch { wait: Some(Wait::page()), kinds: vec!["daily"], ..Default::default() };
    ANSWER.with(|a| a.set(false));
    poll(
        &mut t,
        vec![Event::Site {
            company: "주식회사 가상업체을".into(),
            company_code: "1000002".into(),
            year: 2024,
            tab_id: 7,
        }],
    );
    ANSWER.with(|a| a.set(true));
    assert!(t.book.is_none());
    assert_eq!(t.db.as_ref().unwrap().offices().unwrap().len(), 1);

    t.fetch = Fetch { wait: Some(Wait::page()), kinds: vec!["daily"], ..Default::default() };
    poll(
        &mut t,
        vec![Event::Site {
            company: "주식회사 가상업체을".into(),
            company_code: "1000002".into(),
            year: 2024,
            tab_id: 7,
        }],
    );
    let b = t.selected().unwrap();
    assert_eq!(b.office(), &Office { code: "2".into(), name: "주식회사 가상업체을".into() });
    assert!(!b.ledger().semiannual);

    t.book = None;
    t.fetch = Fetch { wait: Some(Wait::page()), kinds: vec!["daily"], ..Default::default() };
    poll(
        &mut t,
        vec![Event::Site {
            company: "주식회사 가상업체을".into(),
            company_code: "1000002".into(),
            year: 2025,
            tab_id: 7,
        }],
    );
    assert_eq!(t.selected().unwrap().office().code, "2");
    assert_eq!(t.selected().unwrap().ledger().year, 2025);
    assert_eq!(t.db.as_ref().unwrap().offices().unwrap().len(), 2);
}
#[test]
fn dropped_excel_opens_or_creates_the_book_from_its_company_name() {
    let mut t = tab();
    t.book = None;
    t.import(vec![sal(1)], None);
    assert!(t.error.is_empty(), "{}", t.error);
    let b = t.selected().unwrap();
    assert_eq!(b.office().code, "001");
    assert_eq!(b.status()[0][1], Status::Data);
    assert!(t.queued.sheets.is_empty());

    let mut fresh = PayrollTab {
        db: Some(Store::open(Path::new(":memory:")).unwrap()),
        employers: EmployerNames::new(PathBuf::new()),
        ..Default::default()
    };
    fresh.init_db().unwrap();
    fresh.import(vec![sal(2)], None);
    assert!(fresh.error.is_empty(), "{}", fresh.error);
    let b = fresh.selected().unwrap();
    assert_eq!(b.office(), &Office { code: "1".into(), name: "가상상사".into() });
    assert_eq!(b.ledger().year, 2024);
    assert_eq!(b.status()[0][2], Status::Data);
}
#[test]
fn new_site_does_not_inherit_last_company_state() {
    let mut t = tab();
    let office = Office { code: "002".into(), name: "두번째".into() };
    t.open_book(office.clone(), 2024).unwrap();
    t.open_book(employee("001"), 2024).unwrap();
    t.fetch = Fetch { wait: Some(Wait::page()), kinds: vec!["daily"], ..Default::default() };
    assert_eq!(t.prepare_site(office.clone(), 2024).unwrap(), (office.clone(), false));
    assert_eq!(t.selected().unwrap().office(), &office);
    assert!(t.fetch.target.is_none());
}
#[test]
fn late_result_is_ignored_after_book_change() {
    let mut t = tab();
    t.fetch = Fetch {
        wait: Some(Wait::page()),
        kinds: vec!["daily"],
        target: Some((t.selected().unwrap().version(), Period::All)),
        ..Default::default()
    };
    t.open_book(employee("002"), 2024).unwrap();
    poll(&mut t, vec![done(vec![], &[], &[("daily", "none")])]);
    assert!(!t.selected().unwrap().ledger().has_daily);
    assert!(t.error.contains("장부"));
}
#[test]
fn both_tabs_render_without_a_browser_or_real_files() {
    let mut t = tab();
    poll(&mut t, vec![]);
    t.change(Change::Import(Period::First, Batch { files: &[Sheet::read(&sal(1)).unwrap()], ..Default::default() }))
        .unwrap();
    egui::__run_test_ui(|ui| t.ui(ui));
    t.view = View::Summary;
    egui::__run_test_ui(|ui| t.ui(ui));
    assert!(!t.preview.unwrap().cells.is_empty());
}
#[test]
fn received_interest_and_dividends_fill_the_book() {
    let mut t = tab();
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct/가상상사-이자배당소득-2024.xlsx");
    receive(&mut t, &["interest"], vec![path], &[], &[], &[]);
    assert!(t.error.is_empty() && t.retry.is_none(), "{} {:?}", t.error, t.fetch.log);
    let b = t.selected().unwrap();
    assert_eq!(b.ledger().payouts.len(), 6);
    assert!((1..=12).all(|m| b.status()[6][m] != Status::Missing));
    receive(&mut t, &["interest"], vec![], &["interest"], &[], &[]);
    assert!(t.retry.is_some(), "못 받으면 다시 받기로 남긴다");
    assert_eq!(t.selected().unwrap().ledger().payouts.len(), 6, "못 받으면 있던 값을 지우지 않는다");
}
#[test]
fn chosen_kinds_follow_the_extension_steps() {
    assert!(fetch_kinds(&[false; 6]).is_empty());
    assert_eq!(fetch_kinds(&[false, true, false, false, false, false]), ["daily"]);
    assert_eq!(fetch_kinds(&[true, false, false, false, true, true]), ["monthly", "exits", "retirement", "interest"]);
    let all = fetch_kinds(&[true; 6]);
    assert_eq!(all.len(), KEYS.len());
    let content = include_str!("../../../payroll/extension/content.js");
    for key in all {
        assert!(content.contains(&format!("\"{key}\"],")), "확장 단계에 {key} 키가 있어야 한다");
    }
}
#[test]
fn one_button_checks_or_clears_every_kind() {
    fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(t) => out.push((t.galley.job.text.clone(), t.galley.rect.translate(t.pos.to_vec2()))),
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    crate::style::install(&ctx);
    let frame = |t: &mut PayrollTab, events: Vec<egui::Event>| {
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100., 800.)));
        let mut full = ctx.run_ui(egui::RawInput { events, screen_rect, ..Default::default() }, |ui| t.ui(ui));
        full.textures_delta.clear();
        let mut out = vec![];
        full.shapes.iter().for_each(|s| collect(&s.shape, &mut out));
        out
    };
    let at = |shown: &[(String, egui::Rect)], text: &str| shown.iter().find(|(s, _)| s == text).map(|(_, r)| *r);
    let mut t = tab();
    t.chosen = [true, false, false, false, false, false];
    frame(&mut t, vec![]);
    for (name, other, after) in [("전체 선택", "전체 해제", true), ("전체 해제", "전체 선택", false)] {
        let shown = frame(&mut t, vec![]);
        let button = at(&shown, name).unwrap_or_else(|| panic!("{name}: {shown:?}"));
        assert!(at(&shown, other).is_none());
        let first = at(&shown, "급여대장").unwrap();
        assert!(button.right() < first.left() && button.y_range().contains(first.center().y), "급여대장 왼쪽 같은 줄");
        let pos = button.center();
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(&mut t, vec![egui::Event::PointerMoved(pos), click(true)]);
        frame(&mut t, vec![click(false)]);
        assert_eq!(t.chosen, [after; 6], "{name}");
    }
    assert!(at(&frame(&mut t, vec![]), "전체 선택").is_some());
}
#[test]
fn picking_a_company_offers_its_saved_years_and_a_new_year_needs_confirmation() {
    let mut t = tab();
    t.open_book(employee("001"), 2022).unwrap();
    t.book = None;
    t.year = 2026;
    t.pick_office(employee("001"));
    assert_eq!(t.years, [2024, 2022]);
    assert_eq!(t.year, 2022);
    let s = Sheet::read(&sal(1)).unwrap();
    t.open_book(employee("001"), 2024).unwrap();
    t.change(Change::Import(Period::All, Batch { files: &[s], ..Default::default() })).unwrap();
    t.book = None;
    t.pick_office(employee("001"));
    assert_eq!(t.year, 2024);
    t.open_typed().unwrap();
    assert_eq!(t.selected().unwrap().ledger().year, 2024);

    t.book = None;
    t.year = 2026;
    ANSWER.with(|a| a.set(false));
    t.open_typed().unwrap();
    ANSWER.with(|a| a.set(true));
    assert!(t.book.is_none());
    assert_eq!(t.db.as_ref().unwrap().years("001").unwrap(), [2024, 2022]);
    t.open_typed().unwrap();
    assert_eq!(t.selected().unwrap().ledger().year, 2026);

    t.book = None;
    t.company = "다른이름".into();
    assert!(t.open_typed().unwrap_err().contains("다른 업체"));
}
#[test]
fn db_view_is_locked_and_deleting_the_open_book_closes_it() {
    let mut t = tab();
    t.open_book(employee("001"), 2026).unwrap();
    t.view = View::Db;
    egui::__run_test_ui(|ui| t.ui(ui));
    let rows = t.db_rows.clone().unwrap();
    assert_eq!(rows.iter().map(|e| e.year).collect::<Vec<_>>(), [2024, 2026]);
    assert!(!t.db_unlocked);

    ANSWER.with(|a| a.set(false));
    t.delete_book(&rows[1]).unwrap();
    ANSWER.with(|a| a.set(true));
    assert!(t.book.is_some());
    t.delete_book(&rows[1]).unwrap();
    assert!(t.book.is_none());
    assert_eq!(t.db.as_ref().unwrap().years("001").unwrap(), [2024]);
    egui::__run_test_ui(|ui| t.ui(ui));
    assert_eq!(t.db_rows.as_ref().unwrap().len(), 1);

    t.db_unlocked = true;
    t.view = View::Sources;
    egui::__run_test_ui(|ui| t.ui(ui));
    assert!(!t.db_unlocked);
    assert_eq!(local_time("not a time"), "not a time");
}
#[test]
fn print_copy_is_the_saved_result_in_its_own_folder() {
    let mut t = tab();
    let s = Sheet::read(&sal(1)).unwrap();
    t.change(Change::Import(Period::All, Batch { files: &[s], ..Default::default() })).unwrap();
    let dir = std::env::temp_dir().join(format!("taxass-print-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let first = t.print_copy(&dir).unwrap();
    let second = t.print_copy(&dir).unwrap();
    assert!(second.file_name().unwrap().to_string_lossy().contains("_원천_2024_"), "{second:?}");
    assert!(!first.exists() || first == second, "이전 사본은 지운다");
    assert!(std::fs::metadata(&second).unwrap().len() > 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn printing_runs_behind_the_window_and_reports_when_it_ends() {
    let mut t = tab();
    t.change(Change::Import(Period::All, Batch { files: &[Sheet::read(&sal(1)).unwrap()], ..Default::default() }))
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = t.print_copy(dir.path()).unwrap();
    for (path, told, failed) in [(path, "모든 탭", false), (dir.path().join("없음.xlsx"), "", true)] {
        t.printing = Some(print::start(&egui::Context::default(), &path));
        for _ in 0..200 {
            t.poll_print();
            if t.printing.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(t.printing.is_none());
        assert!(t.status.starts_with(told) && t.status.is_empty() == failed, "{}", t.status);
        assert_eq!(!t.error.is_empty(), failed, "{}", t.error);
    }
}

#[test]
fn changed_queued_source_never_updates_the_book_after_confirmation() {
    let mut t = tab();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("가상상사-202401.xlsx");
    std::fs::copy(sal(1), &path).unwrap();
    ANSWER.with(|a| a.set(false));
    t.import(vec![path.clone(), sal(2)], None);
    ANSWER.with(|a| a.set(true));
    assert_eq!(t.queued.sheets.len(), 2);
    std::fs::copy(sal(3), &path).unwrap();
    let msg = t.manual(true).expect_err("changed source must be requeued");
    assert!(msg.contains("가상상사-202401.xlsx") && msg.contains("다시"), "{msg}");
    let b = t.selected().unwrap();
    assert_eq!(&b.status()[0][1..=2], &[Status::Missing; 2]);
    assert!(t.queued.sheets.is_empty(), "discard stale selection");
    std::fs::copy(sal(1), &path).unwrap();
    t.import(vec![path, sal(2)], None);
    assert_eq!(&t.selected().unwrap().status()[0][1..=2], &[Status::Data; 2]);
}
#[test]
fn stopping_a_fetch_cancels_it_and_ignores_files_that_arrive_late() {
    let mut t = tab();
    let (link, mut sent) = Link::connected();
    t.wehago = Some(Wehago { link: Arc::new(link), extension: Ok(PathBuf::new()), register_error: None });
    t.chosen = [true, false, false, false, false, false];
    t.start_fetch();
    let link = t.wehago.as_ref().unwrap().link.clone();
    link.push_for_test(Event::Site {
        company: "가상상사".into(),
        company_code: "1000001".into(),
        year: 2024,
        tab_id: 7,
    });
    t.poll_fetch();
    say(&mut t);
    let msgs = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>| -> Vec<serde_json::Value> {
        std::iter::from_fn(|| rx.try_recv().ok()).map(|m| serde_json::from_str(&m).unwrap()).collect()
    };
    let run = msgs(&mut sent).into_iter().find(|m| m["type"] == "runScoped").expect("runScoped");
    t.stop_fetch();
    assert!(t.fetch.wait.is_none());
    assert_eq!(msgs(&mut sent), [serde_json::json!({"type":"cancel", "id":run["id"], "reason":"user"})]);
    assert!(t.fetch.log.last().unwrap().0.contains("멈췄습니다"));
    link.push_for_test(done(vec![sal(1)], &[], &[("monthly", "got")]));
    t.poll_fetch();
    assert_eq!(t.selected().unwrap().status()[0][1], Status::Missing, "멈춘 뒤 온 파일은 넣지 않는다");
    t.stop_fetch();
    assert!(msgs(&mut sent).is_empty());
}

#[test]
fn audit_other_window_changed_the_book_so_output_is_not_current() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let mut first = tab();
    first.db = Some(Store::open(&path).unwrap());
    first.open_book(employee("001"), 2024).unwrap();
    let source = Sheet::read(&sal(1)).unwrap();
    first.change(Change::Import(Period::All, Batch { files: &[source], ..Default::default() })).unwrap();
    first.save_ready().unwrap();
    let mut other = Store::open(&path).unwrap();
    let mut fresh = other.load(employee("001"), 2024, false, false).unwrap();
    other.change(&mut fresh, Change::Import(Period::All, Batch { empty_pay: &[1], ..Default::default() })).unwrap();
    assert!(first.save_ready().is_err());
    let out = dir.path().join("print");
    assert!(first.print_copy(&out).is_err());
    assert!(!out.exists());
}

#[test]
fn months_that_have_not_ended_stay_unfilled_and_do_not_make_everyone_a_leaver() {
    TODAY.with(|t| t.set(chrono::NaiveDate::from_ymd_opt(2024, 8, 15)));
    for (todo, absent) in [(vec!["exits"], vec![]), (vec![], vec!["exits"])] {
        let mut t = tab();
        let failed = !todo.is_empty();
        receive(&mut t, &["monthly", "exits"], (1..=6).map(sal).collect(), &todo, &[7, 8, 9, 10, 11, 12], &absent);
        let b = t.selected().unwrap();
        assert_eq!(b.status()[0][7], Status::Empty, "끝난 달의 빈 응답은 급여 없음");
        assert_eq!(b.status()[0][8..], [Status::Missing; 5]);
        assert_eq!(b.ledger().v[8][3], None);
        assert_eq!(t.retry.is_some(), failed, "아직 오지 않은 달만으로는 다시 받기를 권하지 않는다");
        assert!(t.fetch.log.iter().any(|(l, _)| l.contains("미입력")), "{:?}", t.fetch.log);
    }
    TODAY.with(|t| t.set(chrono::NaiveDate::from_ymd_opt(2024, 7, 1)));
    let mut t = tab();
    receive(&mut t, &["monthly", "exits"], (1..=6).map(sal).collect(), &["exits"], &[7, 8, 9, 10, 11, 12], &[]);
    let stays = t.selected().unwrap().ledger().employees.iter().filter(|e| e.inferred_exit == Some(6)).count();
    assert_eq!(stays, 0, "오지 않은 달을 근거로 6월 퇴사를 추정하지 않는다");
    let before = t.selected().unwrap().version();
    t.fetch = Fetch {
        wait: Some(Wait::page()),
        kinds: vec!["monthly"],
        target: Some((before.clone(), t.period)),
        months: vec![7, 8, 9, 10, 11, 12],
        ..Fetch::default()
    };
    t.error.clear();
    t.finish(&[], &[7, 8, 9, 10, 11, 12], &[("monthly".into(), "none".into())].into()).unwrap();
    assert!(t.retry.is_none() && t.error.is_empty());
    assert_eq!(before, t.selected().unwrap().version());
    // 사람이 체크하면 끝나지 않은 달도 급여 없음으로 둔다.
    t.change(Change::Import(Period::All, Batch { empty_pay: &[12], ..Default::default() })).unwrap();
    assert_eq!(t.selected().unwrap().status()[0][12], Status::Empty);
    TODAY.with(|t| t.set(None));
}

#[test]
fn a_received_payroll_with_only_zero_amounts_is_no_pay() {
    let dir = std::env::temp_dir().join(format!("taxass-zero-pay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let zero = |name: &str| {
        let path = dir.join(name);
        let mut book = rust_xlsxwriter::Workbook::new();
        let sheet = book.add_worksheet();
        sheet.write_row(0, 0, ["사원코드", "사원명", "수당", "공제", "", "차인지급액"]).unwrap();
        sheet.write_row(1, 0, ["", "", "지급액계", "소득세", "지방소득세"]).unwrap();
        for (row, code, who) in [(2, "101", "가상일"), (3, "합계", "")] {
            sheet.write_row(row, 0, [code, who]).unwrap();
            sheet.write_row(row, 2, [0, 0, 0, 0]).unwrap();
        }
        book.save(&path).unwrap();
        path
    };
    TODAY.with(|t| t.set(chrono::NaiveDate::from_ymd_opt(2024, 12, 20)));
    let mut t = tab();
    let mut files: Vec<_> = (1..=11).filter(|m| *m != 6).map(sal).collect();
    files.extend([zero("가상상사-202406.xlsx"), zero("가상상사-202412.xlsx")]);
    receive(&mut t, &["monthly"], files, &[], &[], &[]);
    assert!(t.error.is_empty() && t.retry.is_none(), "{} {:?}", t.error, t.fetch.log);
    let status = t.selected().unwrap().status()[0];
    assert_eq!((status[5], status[6]), (Status::Data, Status::Empty));
    assert_eq!(status[12], Status::Missing, "끝나지 않은 달은 없음으로 정하지 않는다");
    let told = "6·12월 급여대장은 사원만 있고 금액이 모두 0입니다. 실제로 급여가 없었는지 위하고에서 확인하세요.";
    assert_eq!(t.zero_pay_text(), Some(told));
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == told));
    assert_eq!(unmet(&t, false), "12월은 아직 끝나지 않아 급여대장을 미입력으로 두었습니다.");
    assert_eq!((unmet(&t, true), t.received_text()), (String::new(), Some("✓ 1가지를 모두 받아 장부에 넣었습니다.")));
    assert!(seen.contains(&unmet(&t, false)), "{seen:?}");

    t.change(Change::Import(Period::All, Batch { empty_pay: &[12], ..Default::default() })).unwrap();
    assert!(t.zero_pay_text().is_none(), "장부가 바뀌면 지난 안내를 지운다");
    t.queued.sheets = vec![payroll::Sheet::read(&zero("가상상사-202407.xlsx")).unwrap()];
    t.manual(false).unwrap();
    assert_eq!(t.selected().unwrap().status()[0][7], Status::Empty);
    assert!(t.zero_pay_text().unwrap().starts_with("7월 급여대장은"), "직접 넣은 파일도 알린다");

    // 직접 넣은 전년도 12월 0원 대장도 받은 것처럼 미입력으로 두고 알린다.
    let mut t = tab();
    (t.semiannual, t.deferred) = (true, true);
    t.open_book(employee("002"), 2024).unwrap();
    t.queued.sheets = vec![payroll::Sheet::read(&zero("가상상사-202312.xlsx")).unwrap()];
    t.manual(false).unwrap();
    assert_eq!(t.selected().unwrap().status()[0][0], Status::Missing);
    assert!(t.zero_pay_text().unwrap().starts_with("전년도 12월 급여대장은"));
    TODAY.with(|t| t.set(None));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_with_two_source_sheets_is_refused_and_keeps_the_book() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("가상상사-202401.xlsx");
    let save = |sheets: &[&str]| {
        let mut book = rust_xlsxwriter::Workbook::new();
        for (n, kind) in sheets.iter().enumerate() {
            let sheet = book.add_worksheet();
            sheet.set_name(format!("{kind}{n}")).unwrap();
            match *kind {
                "급여" => {
                    sheet.write_row(0, 0, ["사원코드", "사원명"]).unwrap();
                    sheet.write_row(1, 2, ["지급액계", "소득세", "지방소득세"]).unwrap();
                    for (row, code, who) in [(2, "101", "가상일"), (3, "합계", "")] {
                        sheet.write_row(row, 0, [code, who]).unwrap();
                        sheet.write_row(row, 2, [1000, 10, 1]).unwrap();
                    }
                }
                "일용직" => {
                    sheet.write_row(0, 0, ["지급월", "총지급액(과세소득)"]).unwrap();
                }
                _ => {
                    sheet.write_string(0, 0, "안내").unwrap();
                }
            }
        }
        book.save(&path).unwrap();
        payroll::Sheet::read(&path)
    };
    let mut t = tab();
    t.queued.sheets = vec![save(&["안내", "급여"]).unwrap()];
    t.manual(false).unwrap();
    let before = t.selected().unwrap().version();
    assert_eq!(t.selected().unwrap().ledger().v[1][3], Some(1000));
    for two in [["급여", "급여"], ["급여", "일용직"]] {
        let error = save(&two).map(|_| ()).unwrap_err();
        assert!(error.contains("원천 시트 한 개를 식별할 수 없습니다"), "{error}");
        receive(&mut t, &["monthly"], vec![path.clone()], &[], &[], &[]);
        assert!(t.error.contains("원천 시트 한 개를"), "{}", t.error);
        assert_eq!(t.selected().unwrap().version(), before);
    }
}

#[test]
fn receiving_deferred_pay_also_brings_the_prior_december() {
    let dir = std::env::temp_dir().join(format!("taxass-prior-december-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let prior = dir.join("가상상사-202312.xlsx");
    std::fs::copy(sal(12), &prior).unwrap();
    let deferred = || {
        let mut t = tab();
        (t.semiannual, t.deferred) = (true, true);
        t.open_book(employee("002"), 2024).unwrap();
        t
    };
    let year = || (1..=12).map(sal).collect::<Vec<_>>();

    let mut t = deferred();
    let files = year().into_iter().chain([prior.clone()]).collect();
    receive(&mut t, &["monthly"], files, &[], &[], &[]);
    assert!(t.error.is_empty(), "{}", t.error);
    let b = t.selected().unwrap();
    assert_eq!(b.status()[0], [Status::Data; 13]);
    assert_eq!(b.ledger().v[0][3], b.ledger().v[12][3]);
    assert!(t.retry.is_none() && t.received.is_some());

    let mut t = deferred();
    receive(&mut t, &["monthly"], year(), &["monthly"], &[], &[]);
    let b = t.selected().unwrap();
    assert_eq!((b.status()[0][0], b.status()[0][12]), (Status::Missing, Status::Data));
    assert_eq!(t.retry.as_ref().unwrap().months, [0], "전년도 12월만 다시 받는다");

    let mut t = deferred();
    receive(&mut t, &["monthly"], year(), &[], &[0], &[]);
    assert_eq!(t.selected().unwrap().status()[0][0], Status::Missing);
    assert!(t.retry.is_none() && t.error.is_empty());
    assert!(t.fetch.log.iter().any(|(l, bad)| *bad && l.contains("전년도 12월")), "{:?}", t.fetch.log);

    let mut t = tab();
    receive(&mut t, &["monthly"], year().into_iter().chain([prior]).collect(), &[], &[], &[]);
    assert!(!t.error.is_empty(), "당월지급은 전년도 대장을 받지 않는다");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_december_not_entered_yet_in_january_is_still_asked_for_in_the_next_book() {
    TODAY.with(|t| t.set(chrono::NaiveDate::from_ymd_opt(2025, 1, 3)));
    let mut t = tab();
    (t.semiannual, t.deferred) = (true, true);
    t.open_book(employee("002"), 2024).unwrap();
    receive(&mut t, &["monthly"], (1..=11).map(sal).collect(), &[], &[0, 12], &[]);
    assert_eq!(t.selected().unwrap().status()[0][12], Status::Empty);

    t.open_book(employee("002"), 2025).unwrap();
    assert!(t.selected().unwrap().fetch_months(Period::First).unwrap().contains(&0));
    assert!(texts(&mut t).iter().any(|s| s == "전년도 12월 급여대장 필요"));

    t.open_book(employee("002"), 2024).unwrap();
    receive(&mut t, &["monthly"], (1..=12).map(sal).collect(), &[], &[0], &[]);
    t.open_book(employee("002"), 2025).unwrap();
    assert_eq!(t.selected().unwrap().status()[0][0], Status::Data);
    TODAY.with(|t| t.set(None));
}

fn texts(t: &mut PayrollTab) -> Vec<String> {
    texts_at(t, 800.)
}
fn texts_at(t: &mut PayrollTab, height: f32) -> Vec<String> {
    fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(s) => out.push(s.galley.job.text.clone()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    let mut out = vec![];
    for _ in 0..2 {
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100., height)));
        let mut full = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| t.ui(ui));
        full.textures_delta.clear();
        out.clear();
        full.shapes.iter().for_each(|s| collect(&s.shape, &mut out));
    }
    out
}

#[test]
fn the_top_line_shows_the_open_company_or_why_it_cannot_be_received() {
    let mut t = tab();
    t.book = None;
    let (link, _rx) = Link::connected();
    let link = Arc::new(link);
    t.wehago = Some(Wehago { link: link.clone(), extension: Ok(PathBuf::new()), register_error: None });
    let mut open =
        serde_json::json!({"access":true, "tabs":1, "mains":1, "company":"가상상사", "year":2026, "gisu":16});
    link.show_for_test(open.clone());
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "● 위하고에 열린 업체  가상상사"), "{seen:?}");
    assert!(seen.iter().any(|s| s == "반기 신고 · 당월지급"));
    assert!(!seen.iter().any(|s| s == "업체 코드"), "평소에는 입력 칸을 펴지 않는다");
    open["year"] = serde_json::Value::Null;
    link.show_for_test(open);
    t.show_setup = true;
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s.contains("지금 열린 화면은 회계입니다")), "{seen:?}");
    assert!(seen.iter().any(|s| s == "다시 확인"));
    assert!(seen.iter().any(|s| s == "업체 코드"));
}

// [PAY-D31]
#[test]
fn the_chosen_year_is_received_whatever_year_wehago_shows() {
    let mut t = tab();
    t.book = None;
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
    TODAY.with(|d| d.set(Some(today)));
    let (link, mut sent) = Link::connected();
    let link = Arc::new(link);
    t.wehago = Some(Wehago { link: link.clone(), extension: Ok(PathBuf::new()), register_error: None });
    let mut open = serde_json::json!({"access":true, "tabs":1, "mains":1, "company":"가상새로", "year":2025});
    let has = |seen: &[String], s: &str| seen.iter().any(|x| x == s);

    let seen = texts(&mut t);
    assert!(has(&seen, "위하고에서 받기") && t.receive_year().is_none(), "화면을 모르면 연도를 지어내지 않는다");
    link.show_for_test(open.clone());
    let seen = texts(&mut t);
    for s in ["2023년", "2024년", "2025년", "2026년", "다른 연도…", "위하고에서 2025년 받기"] {
        assert!(has(&seen, s), "{s} {seen:?}");
    }
    let ctx = egui::Context::default();
    frame(&ctx, &mut t, vec![]);
    let at = frame(&ctx, &mut t, vec![]).iter().find(|(s, _)| s == "2024년").unwrap().1.center();
    press(&ctx, &mut t, at);
    assert_eq!(t.receive_year(), Some(2024));
    assert!(has(&texts(&mut t), "위하고에서 2024년 받기"));

    let run = |t: &mut PayrollTab, shown: i32| {
        t.start_fetch();
        assert!(t.fetch.wait.is_some(), "{}", t.error);
        t.wehago().link.push_for_test(Event::Site {
            company: "가상새로".into(),
            company_code: "1000003".into(),
            year: shown,
            tab_id: 7,
        });
        t.poll_fetch();
        shown_ask(t)
    };
    let (title, rows, buttons) = run(&mut t, 2025);
    assert_eq!(title, "가상새로 · 2024년 새 장부");
    assert_eq!(rows, ["신고 방식: 반기 신고 · 당월지급", "받을 자료: 전체"]);
    assert_eq!(buttons, ["받기", "취소"]);
    assert_eq!(t.db.as_ref().unwrap().offices().unwrap().len(), 1, "받기를 누르기 전에는 장부를 만들지 않는다");
    t.answer(ask::Answer::Cancel);
    assert!(t.book.is_none() && t.show_setup && t.error.contains("장부를 만들지 않았습니다"), "{}", t.error);

    run(&mut t, 2025);
    t.answer(ask::Answer::Go);
    assert_eq!(t.selected().unwrap().ledger().year, 2024);
    let last = |sent: &mut tokio::sync::mpsc::UnboundedReceiver<String>| {
        let mut found = serde_json::Value::Null;
        while let Ok(line) = sent.try_recv() {
            let v: serde_json::Value = serde_json::from_str(&line).unwrap();
            if v["type"] == "runScoped" {
                found = v;
            }
        }
        found
    };
    let asked = last(&mut sent);
    assert_eq!((&asked["year"], &asked["target"]), (&2025.into(), &2024.into()));
    t.stop_fetch();

    // 장부를 연 뒤에는 위하고 화면이 몇 년이든 그 장부의 연도다.
    open["year"] = 2026.into();
    link.show_for_test(open.clone());
    let seen = texts(&mut t);
    assert!(has(&seen, "위하고에서 2024년 받기") && has(&seen, "전체 · 2024년 귀속 1~12월"), "{seen:?}");
    assert!(!has(&seen, "받을 연도"));

    // 고른 연도는 위하고에 열린 업체나 연도가 바뀌면 지운다.
    t.book = None;
    assert_eq!(t.receive_year(), Some(2026));
    t.pick_year = Some(2019);
    assert!(has(&texts(&mut t), "2019년"));
    open["company"] = "가상다른".into();
    link.show_for_test(open);
    texts(&mut t);
    assert_eq!(t.receive_year(), Some(2026));
    TODAY.with(|d| d.set(None));
}
fn shown_ask(t: &PayrollTab) -> (String, Vec<String>, Vec<String>) {
    let (title, rows, _, buttons) = shown(t);
    (title, rows, buttons)
}

#[test]
fn the_month_table_follows_the_receiving_steps() {
    let mut t = tab();
    let b = t.selected().unwrap();
    t.fetch = Fetch {
        wait: Some(Wait::page()),
        kinds: vec!["monthly", "exits", "daily"],
        target: Some((b.version(), t.period)),
        months: (1..=12).collect(),
        ..Fetch::default()
    };
    let step = |kind: &str, month, state: &str| Event::Progress { kind: kind.into(), month, state: state.into() };
    poll(
        &mut t,
        vec![
            Event::Started,
            step("monthly", 1, "now"),
            step("monthly", 1, "got"),
            step("monthly", 2, "now"),
            step("monthly", 2, "none"),
            step("monthly", 3, "now"),
            step("daily", 0, "now"),
            step("daily", 0, "got"),
            step("daily", 4, "check"),
            step("모름", 1, "got"),
            step("monthly", 4, "now"),
            Event::Status("월별 급여대장 4월".into()),
        ],
    );
    use receive::Mark;
    let at = |i, m| t.fetch.mark_at(i, m);
    assert_eq!([at(0, 1), at(0, 2), at(0, 4)], [Some(Mark::Got), Some(Mark::Empty), Some(Mark::Now)]);
    assert_eq!(at(0, 3), Some(Mark::Check), "끝났다는 말 없이 넘어간 달");
    assert_eq!(t.fetch.marks.len(), 5, "연간 자료는 한 칸, 모르는 자료는 적지 않는다");
    assert!((t.fetch.fraction() - 4. / 14.).abs() < 1e-6);
    let seen = texts(&mut t);
    for s in ["월별 급여대장 4월 받는 중", "멈추기", "확인"] {
        assert!(seen.iter().any(|x| x == s), "{s} {seen:?}");
    }
    let daily = KEYS.iter().position(|k| *k == "daily").unwrap();
    assert!((1..=12).all(|m| t.fetch.mark_at(daily, m) == Some(Mark::Got)));
    assert!(!seen.iter().any(|x| x == "위하고에서 받기"), "받는 중에는 진행만 보인다");
}

#[test]
fn after_everything_arrived_the_result_comes_first_until_the_book_changes() {
    let mut t = tab();
    assert!(!t.ready());
    let all = ["monthly", "exits", "daily", "business", "other", "retirement", "interest"];
    receive(&mut t, &all, (1..=11).map(sal).collect(), &[], &[], &all[1..]);
    assert!(!t.ready() && t.received.is_none(), "12월을 못 받았으면 끝난 것이 아니다");
    assert!(texts(&mut t).iter().any(|s| s == "받을 자료"));
    receive(&mut t, &all, (1..=12).map(sal).collect(), &[], &[], &all[1..]);
    assert!(t.ready(), "{} {:?}", t.error, t.fetch.log);
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s.contains("7가지를 모두 받아") && s.contains("빠진 달 없음")), "{seen:?}");
    let at = |s: &str| seen.iter().position(|x| x == s).unwrap_or_else(|| panic!("{s} {seen:?}"));
    assert!(at("월별 집계 보기") < at("원천") && at("원천") < at("다시 받기"));
    t.view = View::Summary;
    t.render().unwrap();
    let seen = texts_at(&mut t, 860.);
    assert!(seen.iter().any(|s| s == "신고 마감") && seen.iter().any(|s| s.contains("먼저 표시하면")), "{seen:?}");
    assert!(!seen.iter().any(|s| s.contains("정정값")), "정정이 없으면 빨간 설명을 보이지 않는다");
    t.change(Change::Import(Period::All, Batch { empty_pay: &[12], ..Default::default() })).unwrap();
    assert!(t.received_text().is_none(), "그 뒤 장부가 바뀌면 받은 결과 줄을 지운다");
}

// [PAY-D19]
#[test]
fn receiving_daily_pay_that_follows_the_salary_brings_last_december_separately() {
    let dir = std::env::temp_dir().join(format!("taxass-prior-daily-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let copy = |name: &str| {
        let p = dir.join(name);
        std::fs::copy(fixture("일용직급여.xlsx"), &p).unwrap();
        p
    };
    let (year, last) = (copy("가상상사-일용직-2024.xlsx"), copy("가상상사-일용직-2023.xlsx"));
    let run = |files: Vec<PathBuf>, results: &[(&str, &str)]| {
        let mut t = tab();
        (t.semiannual, t.deferred) = (true, true);
        t.open_book(employee("002"), 2024).unwrap();
        let b = t.selected().unwrap();
        assert!(b.fetch_prior_daily(t.period));
        t.fetch = Fetch {
            wait: Some(Wait::page()),
            kinds: vec!["daily"],
            target: Some((b.version(), t.period)),
            prior_daily: true,
            ..Fetch::default()
        };
        poll(&mut t, vec![Event::Started, done(files, &[], results)]);
        t
    };
    let state = |t: &PayrollTab| {
        let s = t.selected().unwrap().status()[1];
        (s[0], s[12])
    };

    let t = run(vec![year.clone(), last.clone()], &[("daily", "got"), ("dailyPrior", "got")]);
    assert!(t.error.is_empty(), "{}", t.error);
    assert_eq!(state(&t), (Status::Data, Status::Data));
    let v = t.selected().unwrap().ledger().v;
    assert_eq!(v[0][13..=16], v[12][13..=16]);
    assert!(t.retry.is_none() && !unmet(&t, true).contains("일용직"));

    let mut t = run(vec![year.clone()], &[("daily", "got"), ("dailyPrior", "none")]);
    assert_eq!(state(&t), (Status::Empty, Status::Data));
    assert!(t.retry.is_none() && !unmet(&t, true).contains("일용직"));
    assert!(t.fetch.log.iter().any(|(l, bad)| !*bad && l.contains("전년도 12월 일용직") && l.contains("없음으로")));
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "전년도 12월 일용직 없음"), "{seen:?}");
    assert!(!seen.iter().any(|s| s == "전년도 12월 일용직 없음으로 확인"), "{seen:?}");

    // 올해 일용직도 없는 업체, 올해 일용직만 못 받은 때도 전년도 12월은 없음으로 넣는다.
    let t = run(vec![], &[("daily", "none"), ("dailyPrior", "none")]);
    assert_eq!(state(&t), (Status::Empty, Status::Empty));
    assert!(t.error.is_empty() && t.retry.is_none(), "{}", t.error);
    let t = run(vec![], &[("daily", "check"), ("dailyPrior", "none")]);
    assert_eq!(state(&t), (Status::Empty, Status::Missing));
    assert_eq!(t.retry.as_ref().unwrap().kinds, ["daily"]);

    // 장부에 이미 있는 전년도 12월 일용직은 위하고에 없다고 해도 지우지 않는다.
    let mut t = run(vec![year.clone(), last.clone()], &[("daily", "got"), ("dailyPrior", "got")]);
    let v = t.selected().unwrap().ledger().v[0][13..=16].to_vec();
    t.fetch = Fetch {
        wait: Some(Wait::page()),
        kinds: vec!["daily"],
        target: Some((t.selected().unwrap().version(), t.period)),
        prior_daily: true,
        ..Fetch::default()
    };
    let results = [("daily", "got"), ("dailyPrior", "none")];
    poll(&mut t, vec![Event::Started, done(vec![year.clone()], &[], &results)]);
    assert_eq!(state(&t), (Status::Data, Status::Data));
    assert_eq!(t.selected().unwrap().ledger().v[0][13..=16], v[..]);
    assert!(t.fetch.log.iter().any(|(l, _)| l.contains("그대로 두었습니다")));

    for results in [&[("daily", "got"), ("dailyPrior", "check")][..], &[("daily", "got")]] {
        let t = run(vec![year.clone()], results);
        assert_eq!(state(&t), (Status::Missing, Status::Data));
        assert_eq!(t.retry.as_ref().unwrap().kinds, ["daily"]);
        assert!(t.retry.as_ref().unwrap().left(t.selected().unwrap()).is_some());
    }
    let t = run(vec![last], &[("daily", "check"), ("dailyPrior", "got")]);
    assert_eq!(state(&t), (Status::Data, Status::Missing));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_deferred_book_never_asks_how_daily_pay_is_grouped_and_asks_for_last_december() {
    let mut t = tab();
    (t.semiannual, t.deferred) = (true, true);
    t.open_book(employee("002"), 2024).unwrap();
    for view in [View::Sources, View::Summary] {
        t.view = view;
        let seen = texts(&mut t);
        assert!(!seen.iter().any(|s| s == "지급월대로" || s == "급여 귀속월에 맞춤"), "{seen:?}");
    }
    t.view = View::Sources;
    assert!(texts(&mut t).iter().any(|s| s == "전년도 12월 일용직 확인 필요"));
}

/// 받은 결과 줄과 함께 보이는 빨간 줄(true) 또는 회색 줄(false)
fn unmet(t: &PayrollTab, bad: bool) -> String {
    assert!(t.received_text().is_some());
    t.unmet.iter().filter(|(b, _)| *b == bad).map(|(_, s)| s.as_str()).collect::<Vec<_>>().join("\n")
}

// [PAY-D21]
#[test]
fn last_years_settlement_comes_with_the_leavers_and_never_blocks_them() {
    let dir = std::env::temp_dir().join(format!("taxass-settlement-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let last = dir.join("가상상사-연말정산-2023.xlsx");
    // 위하고의 두 현황은 표 모양이 같아 중도퇴사자 고정 자료를 이름과 정산년월만 바꿔 쓴다.
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../payroll/tests/direct/가상상사-중도퇴사자-2024.xlsx");
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    for (row, cells) in &Sheet::read(&source).unwrap().rows {
        for (col, v) in cells {
            sheet.write(row - 1, (col - 1) as u16, v.replace("2024-", "2023-")).unwrap();
        }
    }
    book.save(&last).unwrap();
    let run = |files: Vec<PathBuf>, results: &[(&str, &str)]| {
        let mut t = tab();
        let b = t.selected().unwrap();
        assert!(b.fetch_settlement(t.period));
        t.fetch = Fetch {
            wait: Some(Wait::page()),
            kinds: vec!["exits"],
            target: Some((b.version(), t.period)),
            settlement: true,
            ..Fetch::default()
        };
        poll(&mut t, vec![Event::Started, done(files, &[], results)]);
        assert!(t.error.is_empty(), "{}", t.error);
        t
    };
    let t = run(vec![last.clone()], &[("exits", "none"), ("settlement", "got")]);
    let s = t.selected().unwrap().ledger().settlement.clone().unwrap();
    assert_eq!((s.people, s.tax), (5, -50_000));
    assert!(!unmet(&t, true).contains("연말정산현황"));
    // 옛 도우미는 답하지 않는다.
    for results in [&[("exits", "none"), ("settlement", "check")][..], &[("exits", "none")]] {
        let t = run(vec![], results);
        assert!(t.selected().unwrap().ledger().settlement.is_none() && t.retry.is_none());
        assert!(unmet(&t, true).contains("전년도 연말정산현황을 받지 못했습니다."));
        assert!(unmet(&t, true).contains("‘가상상사-연말정산-2023.xlsx’"));
        assert!(!t.received_text().unwrap().contains("빠진 달 없음"));
    }
    let t = run(vec![], &[("exits", "none"), ("settlement", "none")]);
    assert!(!unmet(&t, true).contains("연말정산현황"));
    // 받지 못했을 때 안내한 이름의 엑셀을 직접 넣는 길.
    let mut t = tab();
    t.import(vec![last], None);
    assert!(t.error.is_empty(), "{}", t.error);
    let s = t.selected().unwrap().ledger().settlement.clone().unwrap();
    assert_eq!((s.people, s.tax), (5, -50_000));
    std::fs::remove_dir_all(dir).unwrap();
}

// 위하고가 붙인 이름 그대로 넣는 연말정산현황. [PAY-D37]
#[test]
fn a_settlement_file_with_the_sites_own_name_goes_in_as_last_years() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("연말정산현황_20260101120000.xlsx");
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    let rows: [[&str; 7]; 9] = [
        ["No", "사원코드", "급여총액(현)", "총급여", "제출비과세(현)", "주현소득세", "차감소득세"],
        ["", "사원명", "", "", "", "", "차감지방소득세"],
        ["", "정산년월", "", "", "제출비과세(종전+납세)", "", ""],
        ["1", "101", "9000", "9000", "0", "500", "-100"],
        ["", "가상일", "", "", "", "", "-10"],
        ["", "2024-02", "", "", "0", "", ""],
        ["", "총  계", "9000", "9000", "0", "500", "-100"],
        ["", "", "", "", "", "", "-10"],
        ["", "1명", "", "", "0", "", ""],
    ];
    for (r, row) in rows.iter().enumerate() {
        sheet.write_row(r as u32, 0, *row).unwrap();
    }
    book.save(&path).unwrap();
    let mut t = tab();
    let before = t.selected().unwrap().version();
    t.import(vec![path.clone()], None);
    assert!(t.error.contains("가상상사-연말정산-2023.xlsx"), "{}", t.error);
    assert_eq!((t.selected().unwrap().version(), t.queued.sheets.len()), (before, 1));
    t.import((1..=12).map(sal).collect(), None);
    assert!(t.error.is_empty(), "{}", t.error);
    t.import(vec![path], None);
    assert!(t.error.is_empty(), "{}", t.error);
    let l = t.selected().unwrap().ledger();
    let s = l.settlement.as_ref().unwrap();
    assert_eq!((s.people, s.pay, s.tax, s.local), (1, 9000, -100, -10));
    assert!(!l.exits_given);
}

// [PAY-D20]
#[test]
fn the_return_window_compares_without_touching_the_book_or_the_checkbox() {
    use vat::review::withholding::{Row, Withholding};
    let row = |code: &str, pay: i64, tax: i64| Row { code: code.into(), people: Ok(77), pay: Ok(pay), tax: Ok(tax) };
    let mut r = Withholding {
        name: "가상상사".into(),
        representative: None,
        semiannual: true,
        amended: false,
        earned: (2024, 7),
        paid: (2024, 12),
        rows: vec![],
    };
    let mut t = tab();
    t.import((1..=12).map(sal).collect(), None);
    assert!(t.error.is_empty(), "{}", t.error);
    nothing_else(&mut t);
    t.view = View::Summary;
    assert!(texts_at(&mut t, 860.).iter().any(|s| s == "신고서 대조"));
    let v = t.selected().unwrap().ledger().v;
    let sum = |c: usize| (7..=12).map(|m| v[m][c].unwrap_or(0)).sum::<i64>();
    let pay = [sum(3) - sum(12), sum(8)];
    let tax = [sum(5), sum(9)];
    let all = (pay[0] + pay[1], tax[0] + tax[1]);
    r.rows = vec![
        row("A01", pay[0], tax[0]),
        row("A02", pay[1], tax[1]),
        row("A10", all.0, all.1),
        row("A99", all.0, all.1),
    ];
    let version = t.selected().unwrap().version();
    let shown = |t: &mut PayrollTab, r: &Withholding| {
        t.return_check = return_check::Dialog::with(r.clone());
        texts(t)
    };
    let seen = shown(&mut t, &r);
    assert!(seen.iter().any(|s| s.contains("장부와 모두 같습니다")), "{seen:?}");
    r.rows[0].tax = Ok(tax[0] + 7);
    let seen = shown(&mut t, &r);
    assert!(seen.iter().any(|s| s == "-7") && !seen.iter().any(|s| s.contains("모두 같습니다")), "{seen:?}");
    assert_eq!(t.selected().unwrap().version(), version);
    assert!(!t.preview.as_ref().unwrap().checked);

    t.period = Period::First;
    assert!(shown(&mut t, &r).iter().any(|s| s.contains("지금 고른 기간은 상반기")));
    t.period = Period::All;
    r.name = "다른상사".into();
    assert!(shown(&mut t, &r).iter().any(|s| s.contains("신고서의 업체는 ‘다른상사’")));
}

// [PAY-D25]
#[test]
fn saved_returns_come_from_wehago_and_the_latest_is_shown_first() {
    use payroll_link::{PayReturn, Returns};
    let mut t = tab();
    t.import((1..=12).map(sal).collect(), None);
    nothing_else(&mut t);
    let v = t.selected().unwrap().ledger().v;
    let sum = |c: usize| (7..=12).map(|m| v[m][c].unwrap_or(0)).sum::<i64>();
    let (pay, tax) = ([sum(3) - sum(12), sum(8)], [sum(5), sum(9)]);
    let filed = |paid: u32, report: u8, extra: i64| PayReturn {
        earned: (2024, paid - 5),
        paid: (2024, paid),
        semiannual: true,
        report,
        count: 1,
        rows: vec![
            ("A01".into(), [1, pay[0], tax[0] + extra]),
            ("A02".into(), [1, pay[1], tax[1]]),
            ("A10".into(), [2, pay[0] + pay[1], tax[0] + tax[1] + extra]),
            ("A99".into(), [2, pay[0] + pay[1], tax[0] + tax[1] + extra]),
        ],
    };
    let version = t.selected().unwrap().version();
    let (link, mut sent) = Link::connected();
    let link = Arc::new(link);
    t.wehago = Some(Wehago { link: link.clone(), extension: Ok(PathBuf::new()), register_error: None });
    let fetch = |t: &mut PayrollTab, company: &str, list: Vec<PayReturn>| {
        t.return_check.start();
        texts(t);
        assert!(t.is_busy());
        let company_code = if company == "가상상사" { "1000001" } else { "1000009" }.into();
        link.push_for_test(Event::Site { company: company.into(), company_code, year: 2025, tab_id: 7 });
        texts(t);
        if t.is_busy() {
            link.push_for_test(Event::Returns(Returns::Pay(list)));
            link.push_for_test(done(vec![], &[], &[]));
        }
        texts(t);
        texts(t)
    };
    let list = || vec![filed(12, 1, 7), filed(12, 0, 0), filed(6, 0, 0)];
    let seen = fetch(&mut t, "가상상사", list());
    assert!(sent.try_recv().unwrap().contains("probe"));
    let run = sent.try_recv().unwrap();
    assert!(run.contains("runPayReturns") && run.contains("\"calendar\":2024"), "{run}");
    let at = |s: &str| seen.iter().position(|x| x == s).unwrap_or_else(|| panic!("{s} {seen:?}"));
    assert!(at("하반기 정기") < at("하반기 수정 1차") && !seen.iter().any(|s| s == "상반기 정기"));
    assert!(seen.iter().any(|s| s == "정기 같음"), "수정신고가 있어도 처음 낸 신고서로 가린다: {seen:?}");
    assert!(seen.iter().any(|s| s == "-7"), "가장 나중 신고서를 먼저 보인다: {seen:?}");
    assert!(seen.iter().any(|s| s == "PDF로 대조") && seen.iter().any(|s| s == "다시 가져오기"));
    assert_eq!(t.selected().unwrap().version(), version);

    t.period = Period::First;
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "상반기 정기") && !seen.iter().any(|s| s == "하반기 정기"));
    let seen = fetch(&mut t, "가상상사", vec![]);
    assert!(seen.iter().any(|s| s.contains("위하고에 저장된 2024년 상반기 신고서가 없습니다")), "{seen:?}");
    let seen = fetch(&mut t, "다른상사", list());
    assert!(seen.iter().any(|s| s.contains("위하고에 열린 업체는 ‘다른상사’")), "{seen:?}");

    t.return_check.start();
    texts(&mut t);
    t.open_book(employee("002"), 2024).unwrap();
    texts(&mut t);
    assert!(!t.return_check.open && !t.is_busy(), "장부를 바꾸면 닫고 멈춘다");
}

fn tax_line(date: &str, memo: &str, debit: i64, credit: i64) -> payroll::tax::Line {
    let account = if debit > 0 { "13700" } else { "25400" };
    payroll::tax::Line { account: account.into(), date: date.parse().unwrap(), memo: memo.into(), debit, credit }
}
fn tax_book(lines: Vec<payroll::tax::Line>) -> Event {
    Event::TaxBook(payroll_link::TaxBook {
        from: "2022-10-01".parse().unwrap(),
        to: "2024-12-31".parse().unwrap(),
        verified: true,
        gisu: 14,
        start: "2024-10-01".parse().unwrap(),
        opening: 0,
        lines,
    })
}
fn daily_file() -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("taxass-tax-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("가상상사-일용직-2024.xlsx");
    std::fs::copy(fixture("일용직급여.xlsx"), &path).unwrap();
    path
}
fn drop_file(path: &Path) {
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
/// 일용직만 든 장부와, 그 값과 같은 원장 줄
fn daily_book() -> (PayrollTab, Vec<payroll::tax::Line>) {
    let mut t = tab();
    let file = daily_file();
    receive(&mut t, &["daily"], vec![file.clone()], &[], &[], &[]);
    drop_file(&file);
    let v = &t.selected().unwrap().ledger().v;
    let mut lines = vec![];
    for (m, row) in v.iter().enumerate().skip(1) {
        for (tax, memo) in ["일용직 소득세예수", "일용직 지방소득세예수"].into_iter().enumerate() {
            let won = row[15 + tax].unwrap_or(0);
            if won != 0 {
                lines.push(tax_line(&format!("2024-{m:02}-28"), memo, 0, won));
            }
        }
    }
    assert!(lines.len() > 1, "시험 자료에 일용직 세금이 있어야 한다");
    lines.push(tax_line("2024-12-31", "12월분 고용보험예수", 0, 900));
    (t, lines)
}

#[test]
fn ledger_only_without_a_book_says_why_receive_is_off() {
    let mut t = tab();
    t.book = None;
    t.chosen = [false; 6];
    t.tax_on = true;
    t.offices.clear();
    assert!(t.tax_needs_book().unwrap().contains("급여 자료를 먼저"));
    t.offices = vec![employee("001")];
    let why = "원장만 받으려면 위의 ‘저장한 업체 열기’에서 장부를 먼저 여세요.";
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == why), "{seen:?}");
    t.pick_office(employee("001"));
    t.show_setup = true;
    let seen = texts(&mut t);
    let next = "원장만 받으려면 연도를 확인하고 위의 ‘장부 열기’를 누르세요.";
    assert!(seen.iter().any(|s| s == next) && seen.iter().any(|s| s == "장부 열기"), "{seen:?}");
    assert!(!seen.iter().any(|s| s == why), "{seen:?}");
    t.chosen[0] = true;
    assert!(t.tax_needs_book().is_none());
}

#[test]
fn the_ledger_follows_the_payroll_receive_and_never_touches_the_book() {
    let (mut t, mut lines) = daily_book();
    let version = t.selected().unwrap().version();
    let (link, mut sent) = Link::connected();
    let link = Arc::new(link);
    t.wehago = Some(Wehago { link: link.clone(), extension: Ok(PathBuf::new()), register_error: None });
    t.chosen = [false; 6];
    t.start_fetch();
    assert!(sent.try_recv().unwrap().contains("probeTax"));
    link.push_for_test(Event::Site {
        company: "가상상사".into(),
        company_code: "1000001".into(),
        year: 2024,
        tab_id: 7,
    });
    t.poll_fetch();
    assert_eq!(t.error, "");

    let event = |t: &mut PayrollTab, events: Vec<Event>| {
        t.fetch = Fetch { wait: Some(Wait::ledger()), ..Fetch::default() };
        t.fetch.tax.running = true;
        poll(t, events);
    };
    event(&mut t, vec![Event::Started, tax_book(lines.clone()), done(vec![], &[], &[])]);
    assert!(!t.is_busy() && t.error.is_empty(), "{}", t.error);
    assert_eq!(t.received_text(), Some("원장을 받았습니다 · 2024년"));
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "원장: 13기 1~9월 · 14기 10~12월"), "{seen:?}");
    assert!(seen.iter().any(|s| s == "원장을 받았습니다 · 2024년"), "{seen:?}");
    let all = Some((version.clone(), "✓ 7가지".to_string()));
    t.received = all.clone();
    t.fetch = Fetch { wait: Some(Wait::ledger()), target: Some((version.clone(), t.period)), ..Fetch::default() };
    t.fetch.tax.running = true;
    poll(&mut t, vec![tax_book(lines.clone()), done(vec![], &[], &[])]);
    assert_eq!(t.received, all, "함께 받은 급여 결과 줄은 그대로 둔다");
    t.view = View::Summary;
    t.render().unwrap();
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "원장과 모두 같음"), "{seen:?}");
    assert!(!seen.iter().any(|s| s == ledger_check::NOT_RECEIVED));
    for s in ["전년도에서 넘어옴", "지방세", "원장에서 자동으로 채움"] {
        assert!(seen.iter().any(|x| x == s), "{s} {seen:?}");
    }

    let mut short = lines.clone();
    short.push(payroll::tax::Line { account: "12000".into(), ..tax_line("2024-01-10", "갑근세 대체", 0, 500) });
    event(&mut t, vec![tax_book(short), done(vec![], &[], &[])]);
    t.render().unwrap();
    let seen = texts_at(&mut t, 1400.);
    for s in [
        "세금 칸은 원장과 같음 · 확인할 것 1건",
        "넘어온 환급 중 500원은 원장에서 근거를 찾지 못해 쓴 금액으로 셈했습니다",
    ] {
        assert!(seen.iter().any(|x| x == s), "{s} {seen:?}");
    }

    lines[0].credit += 10;
    lines.push(tax_line("2024-03-10", "가상을", 0, 77));
    event(&mut t, vec![tax_book(lines), done(vec![], &[], &[])]);
    t.render().unwrap();
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "원장과 세금 1칸 다름 · 확인할 것 1건"), "{seen:?}");
    let tax = t.preview.as_mut().unwrap().tax.as_mut().unwrap();
    assert_eq!(tax.marks.iter().map(|m| m.len()).sum::<usize>(), 1);
    tax.list = true;
    tax.shown = Some((0, egui::pos2(300., 300.)));
    let seen = texts(&mut t);
    for s in ["확인할 것", "차이", "-10"] {
        assert!(seen.iter().any(|x| x == s), "{s} {seen:?}");
    }
    // 표를 자르지 않고 마지막 줄까지 편 뒤 환급과 신고 마감이 이어진다.
    let preview = t.preview.as_mut().unwrap();
    (preview.tax.as_mut().unwrap().shown, preview.sheet) = (None, 0);
    let last = preview.cells[0].1.iter().rev().flatten().find(|c| c.0.len() > 1).unwrap().0.clone();
    let seen = texts_at(&mut t, 1400.);
    let at = |s: &str| seen.iter().rposition(|x| x == s).unwrap_or_else(|| panic!("{s} {seen:?}"));
    assert!(at(&last) < at("전년도에서 넘어옴") && at("전년도에서 넘어옴") < at("확정마감"));
    assert!(t.selected().unwrap().version() == version, "원장은 장부를 바꾸지 않는다");

    let office = t.selected().unwrap().office().clone();
    t.tax = None;
    t.open_book(office, 2024).unwrap();
    assert!(t.tax.is_some(), "다시 열어도 받은 원장이 남아 있다");
}

#[test]
fn a_ledger_that_fails_or_belongs_to_another_company_keeps_payroll_and_the_old_ledger() {
    let (mut t, lines) = daily_book();
    for (events, why) in [
        (vec![Event::Refused("회계 메인화면을 열어 주세요.".into())], "회계 메인화면"),
        (
            vec![Event::Site { company: "가상다른".into(), company_code: "1000009".into(), year: 2024, tab_id: 7 }],
            "가상다른",
        ),
        (vec![tax_book(lines), Event::Failed("끊김".into())], "끊김"),
        (vec![done(vec![], &[], &[])], "오지 않았습니다"),
    ] {
        t.error.clear();
        t.fetch = Fetch { wait: Some(Wait::ledger()), ..Fetch::default() };
        t.fetch.tax.running = true;
        poll(&mut t, events);
        assert!(t.error.contains(why) && t.error.contains("급여 장부는 그대로"), "{}", t.error);
        assert!(!t.is_busy() && t.tax.is_none());
    }
    assert!(t.selected().unwrap().ledger().has_daily);
}

#[test]
fn after_payroll_arrives_the_ledger_is_asked_for_only_when_chosen() {
    for wanted in [true, false] {
        let mut t = tab();
        let version = t.selected().unwrap().version();
        t.fetch = Fetch {
            wait: Some(Wait::page()),
            kinds: vec!["daily"],
            target: Some((version, t.period)),
            ..Fetch::default()
        };
        t.fetch.tax.wanted = wanted;
        let (link, mut sent) = Link::connected();
        let link = Arc::new(link);
        let file = daily_file();
        link.push_for_test(done(vec![file.clone()], &[], &[("daily", "got")]));
        t.wehago = Some(Wehago { link, extension: Ok(PathBuf::new()), register_error: None });
        t.poll_fetch();
        drop_file(&file);
        assert!(t.selected().unwrap().ledger().has_daily, "{}", t.error);
        assert_eq!(sent.try_recv().is_ok_and(|s| s.contains("probeTax")), wanted);
        assert_eq!(t.is_busy(), wanted);
    }
}

// [PAY-D23]
#[test]
fn pay_in_another_half_is_shown_below_the_table_only_when_there_is_any() {
    use payroll::filing::{Batch, Change};
    let line = |paid: &str, pay: &str| {
        ["가상갑", "800101-*******", "", "2024-06", paid, pay, "15000", "1500"].map(String::from)
    };
    let head = ["소득자명", "주민(외국인)등록번호", "", "귀속년월", "지급년월일", "지급액", "소득세", "지방소득세"];
    let seen = |second: &str| {
        let rows = [
            head.map(String::from),
            line("2024-06-30", "700000"),
            line("2024-06-30", "300000"),
            line(second, "500000"),
        ];
        let sheet = payroll::Sheet {
            path: "가상상사-사업소득-2024.xlsx".into(),
            kind: payroll::BUSINESS,
            month: 0,
            payroll_year: 2024,
            employer: "가상상사".into(),
            date1904: false,
            rows: (1..).zip(rows).map(|(i, r)| (i, (1..).zip(r).filter(|v| !v.1.is_empty()).collect())).collect(),
        };
        let mut t = tab();
        let batch = Batch { files: &[sheet], mapped: true, ..Default::default() };
        t.db.as_mut().unwrap().change(t.book.as_mut().unwrap(), Change::Import(Period::All, batch)).unwrap();
        t.view = View::Summary;
        texts(&mut t);
        let sheets = &t.preview.as_ref().unwrap().cells;
        let other = sheets.iter().position(|(n, _)| n == payroll::output::OTHER_SHEET).unwrap();
        t.preview.as_mut().unwrap().sheet = other;
        texts_at(&mut t, 1400.)
    };
    let split = seen("2024-07-10");
    for text in
        ["* 귀속과 다른 반기에 지급한 건", "6 *", "6월 귀속 · 7/10 지급 → 하반기 신고서", "상반기 신고서", "1,000,000"]
    {
        assert!(split.iter().any(|s| s == text), "{text} {split:?}");
    }
    assert!(!seen("2024-06-30").iter().any(|s| s.contains('*')));
}

fn shown(t: &PayrollTab) -> (String, Vec<String>, String, Vec<String>) {
    let a = t.ask.as_ref().expect("묻는 창");
    (
        a.title.clone(),
        a.rows.iter().map(|(n, v)| format!("{n}: {v}")).collect(),
        a.tail.clone(),
        a.buttons.iter().map(|(n, _)| n.clone()).collect(),
    )
}
/// 답하지 않고 묻는 창이 뜬 데까지만 간다.
fn ask_site(t: &mut PayrollTab, chosen: [bool; 6]) {
    ask_for(t, fetch_kinds(&chosen), None);
}
fn ask_for(t: &mut PayrollTab, kinds: Vec<&'static str>, only: Option<Vec<u32>>) {
    let (link, sent) = Link::connected();
    // 요청을 받을 쪽이 사라지면 연결이 끊긴 것이 된다.
    std::mem::forget(sent);
    t.wehago = Some(Wehago { link: Arc::new(link), extension: Ok(PathBuf::new()), register_error: None });
    t.fetch = Fetch { wait: Some(Wait::page()), kinds, only, ..Default::default() };
    t.error.clear();
    t.wehago().link.push_for_test(Event::Site {
        company: "가상상사".into(),
        company_code: "1000001".into(),
        year: 2024,
        tab_id: 7,
    });
    t.poll_fetch();
}
/// 1월 급여가 든 익월지급 장부를 닫고 당월지급을 고른 화면
fn deferred_book_with_same_month_chosen() -> PayrollTab {
    let mut t = tab();
    t.book = None;
    t.db = Some(Store::open(Path::new(":memory:")).unwrap());
    t.deferred = true;
    t.open_book(employee("001"), 2024).unwrap();
    t.link(&employee("001"), "1000001").unwrap();
    let s = Sheet::read(&sal(1)).unwrap();
    t.change(Change::Import(Period::All, Batch { files: &[s], ..Default::default() })).unwrap();
    t.book = None;
    t.deferred = false;
    t
}
fn stored(t: &PayrollTab) -> Ledger {
    t.db.as_ref().unwrap().peek("001", 2024).unwrap().unwrap()
}
const REST: [&str; 6] = ["daily", "business", "other", "exits", "retirement", "interest"];
fn all_done(files: Vec<PathBuf>, empty: &[u32], failed: &str) -> Event {
    let mut results = vec![("monthly", "got"), ("settlement", "none")];
    results.extend(REST.map(|k| (k, if k == failed { "check" } else { "none" })));
    done(files, empty, &results)
}

#[test]
fn the_question_before_receiving_shows_the_basis_and_only_what_is_really_received() {
    let mut t = tab();
    ask_site(&mut t, [true; 6]);
    let (title, rows, tail, buttons) = shown(&t);
    assert_eq!(title, "[001] 가상상사 · 2024년 전체");
    assert_eq!(rows, ["신고 방식: 반기 신고 · 당월지급", "받을 자료: 전체 (연말정산 포함)"]);
    assert_eq!(tail, "위하고에 열린 회사가 이 업체가 맞습니까?");
    assert_eq!(buttons, ["받기", "취소"]);
    assert!(t.is_busy() && t.fetch.target.is_none(), "답하기 전에는 받지 않는다");
    egui::__run_test_ui(|ui| t.ui(ui));
    t.answer(ask::Answer::Cancel);
    assert!(t.fetch.target.is_none() && !t.is_busy() && t.error.contains("받지 않았습니다"));

    ask_site(&mut t, [false, false, true, false, false, true]);
    assert_eq!(shown(&t).1[1], "받을 자료: 사업소득, 이자배당소득");
    t.answer(ask::Answer::Cancel);
    ask_site(&mut t, [true, false, false, false, false, false]);
    assert_eq!(shown(&t).1[1], "받을 자료: 급여대장, 중도퇴사자 (연말정산 포함)");
    t.answer(ask::Answer::Cancel);
    ask_for(&mut t, vec!["monthly", "business"], Some(vec![3, 4]));
    assert_eq!(shown(&t).1[1], "받을 자료: 급여대장 3월·4월, 사업소득");
    t.answer(ask::Answer::Go);
    assert!(t.fetch.target.is_some() && t.fetch.months == [3, 4]);

    let mut t = deferred_book_with_same_month_chosen();
    t.open_book(employee("001"), 2024).unwrap();
    ask_site(&mut t, [true; 6]);
    assert_eq!(shown(&t).1, ["신고 방식: 반기 신고 · 익월지급", "받을 자료: 전체 (전년도 12월분·연말정산 포함)"]);
}

#[test]
fn a_saved_book_with_another_basis_is_replaced_only_after_everything_arrived() {
    let mut t = deferred_book_with_same_month_chosen();
    let before = stored(&t);
    ask_site(&mut t, [false, true, false, false, false, false]);
    let (title, rows, _, buttons) = shown(&t);
    assert_eq!(title, "[001] 가상상사 · 2024년");
    let today = chrono::Local::now().format("%-m/%-d").to_string();
    assert_eq!(rows[0], format!("저장된 장부: 반기 신고 · 익월지급 ({today} 저장)"));
    assert_eq!(rows[1], "지금 고른 것: 반기 신고 · 당월지급");
    assert_eq!(buttons, ["당월지급으로 덮어쓰기", "저장된 익월지급으로 받기", "취소"]);
    egui::__run_test_ui(|ui| t.ui(ui));

    let months: Vec<u32> = (2..=12).collect();
    // 하나를 못 받거나, 멈추거나, 받는 중 다른 단추를 눌러도 저장된 장부는 그대로다.
    t.answer(ask::Answer::Overwrite);
    assert_eq!(t.fetch.kinds.len(), KEYS.len(), "덮어쓰면 모든 자료를 새로 받는다");
    assert_eq!(t.fetch.months, (1..=12).collect::<Vec<_>>());
    assert!(t.change(Change::Import(Period::All, Batch { empty_pay: &[1], ..Default::default() })).is_err());
    assert_eq!(stored(&t), before);
    poll(&mut t, vec![all_done(vec![sal(1)], &months, "business")]);
    assert!(t.error.contains("사업소득") && t.error.contains("저장된 장부는 그대로입니다"), "{}", t.error);
    assert!(t.book.is_none() && t.retry.is_none() && !t.deferred);
    assert_eq!(stored(&t), before);

    ask_site(&mut t, [true; 6]);
    t.answer(ask::Answer::Overwrite);
    t.stop_fetch();
    assert!(t.book.is_none() && t.fetch.log.last().unwrap().0.contains("저장된 장부는 그대로"));
    assert_eq!(stored(&t), before);

    ask_site(&mut t, [true; 6]);
    t.answer(ask::Answer::Overwrite);
    poll(&mut t, vec![all_done(vec![sal(1)], &months, "")]);
    assert!(t.error.is_empty(), "{}", t.error);
    let b = t.selected().unwrap();
    assert_eq!(b.office(), &employee("001"), "업체 코드는 그대로다");
    assert!(b.ledger().semiannual && !b.ledger().deferred);
    assert_eq!(&stored(&t), b.ledger());
    // 바꾼 뒤에는 보통 장부처럼 고친다.
    t.change(Change::Import(Period::All, Batch { empty_types: &[1], ..Default::default() })).unwrap();
}

#[test]
fn keeping_or_opening_a_saved_book_says_its_basis_and_a_closed_one_is_never_overwritten() {
    let mut t = deferred_book_with_same_month_chosen();
    ask_site(&mut t, [false, true, false, false, false, false]);
    t.answer(ask::Answer::Go);
    assert!(t.selected().unwrap().ledger().deferred && t.fetch.target.is_some() && t.fetch.replace.is_none());

    let mut t = deferred_book_with_same_month_chosen();
    t.code = "001".into();
    t.company = "가상상사".into();
    t.year = 2024;
    t.open_typed().unwrap();
    let (_, _, tail, buttons) = shown(&t);
    assert_eq!(buttons, ["저장된 익월지급으로 열기", "취소"]);
    assert!(tail.contains("당월지급으로 바꾸려면"), "{tail}");
    t.answer(ask::Answer::Cancel);
    assert!(t.book.is_none() && !t.deferred && t.error.is_empty());
    t.semiannual = false;
    t.open_typed().unwrap();
    assert_eq!(shown(&t).3, ["저장된 반기 신고로 열기", "취소"]);
    t.answer(ask::Answer::Go);
    assert!(t.selected().unwrap().ledger().deferred && t.semiannual);

    let empty: Vec<u32> = (0..=12).collect();
    t.change(Change::Import(
        Period::All,
        Batch { empty_pay: &empty, empty_types: &[1, 2, 3, 4, 5, 6], empty_prior_daily: true, ..Default::default() },
    ))
    .unwrap();
    let review = t.selected().unwrap().review("").unwrap().0;
    t.change(Change::Close(Period::First, &review)).unwrap();
    t.book = None;
    t.deferred = false;
    ask_site(&mut t, [true; 6]);
    let (_, _, tail, buttons) = shown(&t);
    assert_eq!(tail, "마감한 장부라 덮어쓸 수 없습니다. (당초 신고값 보호)");
    assert_eq!(buttons, ["저장된 익월지급으로 받기", "취소"]);
    assert!(t.db.as_mut().unwrap().blank_over("001", 2024, true, false).is_err());
}

#[test]
fn a_failed_ledger_after_a_full_receive_says_payroll_is_complete() {
    let mut t = tab();
    let v = t.selected().unwrap().version();
    t.received = Some((v.clone(), String::new()));
    t.fetch.target = Some((v, Period::All));
    t.tax_failed("회계 메인화면 탭을 닫고 새로 연 다음, 다시 받아 주세요.".into());
    assert!(t.error.starts_with("원장을 받지 못했습니다. 급여 자료는 모두 받았습니다.\n"));
    assert!(t.error.ends_with("새로 연 다음, 원장만 다시 받아 주세요."), "{}", t.error);
}

fn frame(ctx: &egui::Context, t: &mut PayrollTab, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
    fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(t) => out.push((t.galley.job.text.clone(), t.galley.rect.translate(t.pos.to_vec2()))),
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100., 900.)));
    let mut full = ctx.run_ui(egui::RawInput { events, screen_rect, ..Default::default() }, |ui| t.ui(ui));
    full.textures_delta.clear();
    let mut out = vec![];
    full.shapes.iter().for_each(|s| collect(&s.shape, &mut out));
    out
}
fn press(ctx: &egui::Context, t: &mut PayrollTab, pos: egui::Pos2) {
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(ctx, t, vec![egui::Event::PointerMoved(pos), click(true)]);
    frame(ctx, t, vec![click(false)]);
}
/// 급여대장 열두 달과 나머지 `없음`이 든 매월신고 장부
fn monthly_book() -> PayrollTab {
    let mut t = tab();
    t.semiannual = false;
    t.open_book(employee("002"), 2024).unwrap();
    receive(&mut t, &["monthly"], (1..=12).map(sal).collect(), &[], &[], &[]);
    nothing_else(&mut t);
    t
}
fn monthly_return(t: &PayrollTab, m: u32, report: u8, extra: i64) -> payroll_link::PayReturn {
    let v = t.selected().unwrap().ledger().v[m as usize];
    let n = |c: usize| v[c].unwrap_or(0);
    let (pay, tax) = ([n(3) - n(12), n(8)], [n(5) + extra, n(9)]);
    let total = [2, pay[0] + pay[1], tax.iter().map(|t| t.max(&0)).sum()];
    let row = |code: &str, i: usize| (code.to_string(), [1, pay[i], tax[i]]);
    payroll_link::PayReturn {
        earned: (2024, m),
        paid: (2024, m),
        semiannual: false,
        report,
        count: 1,
        rows: vec![row("A01", 0), row("A02", 1), ("A10".into(), [2, total[1], tax[0] + tax[1]]), ("A99".into(), total)],
    }
}

// [PAY-D26]
#[test]
fn months_that_match_their_return_close_together() {
    let mut t = monthly_book();
    t.return_check = return_check::Dialog::found(vec![
        monthly_return(&t, 3, 0, 0),
        monthly_return(&t, 4, 0, 0),
        monthly_return(&t, 5, 0, 7),
        monthly_return(&t, 6, 0, 0),
        monthly_return(&t, 6, 1, 7),
        monthly_return(&t, 7, 0, 7),
        monthly_return(&t, 7, 1, 0),
        monthly_return(&t, 8, 1, 0),
    ]);
    let ctx = egui::Context::default();
    crate::style::install(&ctx);
    let at = |shown: &[(String, egui::Rect)], text: &str| {
        shown.iter().rfind(|(s, _)| s == text).unwrap_or_else(|| panic!("{text}: {shown:?}")).1
    };
    let has = |shown: &[(String, egui::Rect)], text: &str| shown.iter().any(|(s, _)| s == text);
    frame(&ctx, &mut t, vec![]);
    let shown = frame(&ctx, &mut t, vec![]);
    let count = |s: &str| shown.iter().filter(|(x, _)| x == s).count();
    assert_eq!((count("같음"), count("정기 같음"), count("정기신고서 없음")), (2 + 4, 1, 1), "{shown:?}");
    assert!(has(&shown, "고른 달 마감"), "저절로 고르지 않는다");
    let version = t.selected().unwrap().version();
    press(&ctx, &mut t, at(&shown, "고른 달 마감").center());
    assert!(t.selected().unwrap().version() == version);

    press(&ctx, &mut t, at(&shown, "같은 달 모두 선택").center());
    let shown = frame(&ctx, &mut t, vec![]);
    assert!(has(&shown, "고른 3개 달 마감") && has(&shown, "3·4·6월"), "{shown:?}");
    ANSWER.with(|a| a.set(false));
    press(&ctx, &mut t, at(&shown, "고른 3개 달 마감").center());
    assert!(t.selected().unwrap().version() == version, "확인 창에서 취소하면 그대로다");
    ANSWER.with(|a| a.set(true));
    press(&ctx, &mut t, at(&shown, "고른 3개 달 마감").center());
    let shown = frame(&ctx, &mut t, vec![]);
    assert!(has(&shown, "3·4·6월 마감했습니다."), "{shown:?}");
    let b = t.selected().unwrap();
    let locked: Vec<_> = b.periods().into_iter().filter(|p| b.locked(*p)).collect();
    assert_eq!(locked, [3, 4, 6].map(Period::Month));

    t.return_check.open = false;
    t.view = View::Sources;
    let seen = texts_at(&mut t, 1400.);
    assert!(seen.iter().any(|s| s == "마감 3~4·6월"), "{seen:?}");
    assert_eq!(seen.iter().filter(|s| *s == "마감 해제").count(), 1);
    t.view = View::Summary;
    let seen = texts_at(&mut t, 2400.);
    assert_eq!(seen.iter().filter(|s| *s == "마감 해제").count(), 3, "{seen:?}");
    assert_eq!(seen.iter().filter(|s| *s == "확정마감").count(), 9);
    assert!(seen.iter().any(|s| s == ledger_check::NOT_RECEIVED), "{seen:?}");
    (t.view, t.db_rows) = (View::Db, None);
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "3~4·6월"), "{seen:?}");
}

// [PAY-D20] 0원인 신고서도 자료가 빠진 장부와는 같다고 하지 않는다.
#[test]
fn equal_amounts_with_missing_sources_are_not_called_equal() {
    let mut t = tab();
    t.semiannual = false;
    t.open_book(employee("002"), 2024).unwrap();
    t.return_check = return_check::Dialog::found(vec![monthly_return(&t, 3, 0, 0)]);
    texts(&mut t);
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "장부 자료 빠짐") && !seen.iter().any(|s| s == "같음"), "{seen:?}");
    assert!(seen.iter().any(|s| s.contains("같다고 볼 수 없습니다")), "{seen:?}");
    assert!(!seen.iter().any(|s| s.contains("모두 같습니다")), "{seen:?}");
}

// [PAY-D28]
#[test]
fn split_returns_of_one_month_are_added_before_comparing() {
    let mut t = monthly_book();
    let whole = monthly_return(&t, 2, 0, 0);
    let mut later = whole.clone();
    later.paid = (2024, 3);
    let mut first = whole.clone();
    for (a, b) in first.rows.iter_mut().zip(&mut later.rows) {
        b.1 = [1, 1, 1];
        a.1.iter_mut().for_each(|n| *n -= 1);
    }
    t.return_check = return_check::Dialog::found(vec![later, first.clone()]);
    texts(&mut t);
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "2월 정기 · 2건 합계"), "{seen:?}");
    assert!(seen.iter().any(|s| s == "같음") && !seen.iter().any(|s| s.contains("상반기 정기")), "{seen:?}");

    t.return_check = return_check::Dialog::found(vec![first]);
    texts(&mut t);
    let seen = texts(&mut t);
    assert!(seen.iter().any(|s| s == "2월 정기") && !seen.iter().any(|s| s == "같음"), "{seen:?}");
}

// [PAY-D27]
#[test]
fn monthly_filing_can_choose_next_month_pay() {
    let mut t = tab();
    (t.semiannual, t.deferred) = (false, true);
    t.open_book(employee("009"), 2024).unwrap();
    assert!(t.selected().unwrap().ledger().monthly_deferred && t.deferred);
    assert!(texts(&mut t).iter().any(|s| s == "월별 · 익월지급 · 귀속월 기준"));
    t.book = None;
    t.deferred = false;
    t.code = "009".into();
    t.company = employee("009").name;
    t.year = 2024;
    t.open_typed().unwrap();
    assert_eq!(shown(&t).3, ["저장된 익월지급으로 열기", "취소"]);
}

#[test]
fn a_month_that_cannot_close_keeps_every_chosen_month_open() {
    let mut t = tab();
    t.semiannual = false;
    t.open_book(employee("002"), 2024).unwrap();
    receive(&mut t, &["monthly"], (1..=12).map(sal).collect(), &[], &[], &[]);
    let version = t.selected().unwrap().version();
    let months = [Period::Month(3), Period::Month(4)];
    let r = t.close_matching(&months);
    assert!(r.as_ref().is_err_and(|e| e.contains("3월:") && e.contains("4월:")), "{r:?}");
    assert!(t.selected().unwrap().version() == version);
    t.return_check = return_check::Dialog::found(vec![monthly_return(&t, 3, 0, 0)]);
    t.return_check.closed(&months, r);
    assert!(texts(&mut t).iter().any(|s| s.starts_with("마감하지 않았습니다.") && s.contains("3월:")));
}

#[test]
fn closed_months_are_named_in_runs() {
    let months = |list: &[u8]| list.iter().map(|m| Period::Month(*m)).collect::<Vec<_>>();
    assert_eq!(spans(&months(&[1, 2, 3, 4, 6, 7, 11])), "1~4·6~7·11월");
    assert_eq!(names(&months(&[2, 3, 5])), "2·3·5월");
    assert_eq!(spans(&[Period::First, Period::Second]), "상반기·하반기");
}
