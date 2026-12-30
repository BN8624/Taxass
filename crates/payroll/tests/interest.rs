//! 이자배당소득: 받은 엑셀에서 이자·배당·법인원천 표까지. 자료는 모두 가상이다. [PAY-D18]

use payroll::filing::{Batch, Book, Change, Office, Period, Period::*, Status, Store};
use payroll::{CHECK_KEY, INTEREST, Ledger, PayoutKind, Sheet};
use std::path::{Path, PathBuf};

const TAB: &str = "퇴직·이자배당";
const HEADERS: [&str; 16] = [
    "소득자명",
    "주민(사업자)등록번호",
    "",
    "소득구분",
    "귀속년월",
    "지급년월일",
    "지급기간",
    "지급총액",
    "세율(%)",
    "소득/법인세",
    "지방소득세",
    "농특세",
    "차인지급액",
    "거주구분",
    "사업자등록번호",
    "법인세",
];

fn fixture() -> Sheet {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/direct/가상상사-이자배당소득-2024.xlsx");
    Sheet::read(&path).unwrap()
}

/// 화면에서 받은 것처럼 거주구분 이후 열이 없는 파일(`width` 13) 또는 도우미 파일(16)
fn file(name: &str, width: usize, rows: &[Vec<&str>]) -> Sheet {
    let mut all = vec![HEADERS.to_vec()];
    all.extend(rows.iter().cloned());
    Sheet {
        path: PathBuf::from(name),
        kind: INTEREST,
        month: 0,
        payroll_year: 2024,
        employer: "가상상사".into(),
        date1904: false,
        rows: all
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let cells = r.into_iter().take(width).enumerate().filter(|(_, v)| !v.is_empty());
                (i as u32 + 1, cells.map(|(c, v)| (c as u32 + 1, v.to_string())).collect())
            })
            .collect(),
    }
}

/// 이름, 번호, 소득구분, 귀속, 지급일, [지급액, 소득세, 지방세, 농특세], 거주구분, 사업자번호
fn pay<'a>(who: [&'a str; 5], v: [&'a str; 4], residence: &'a str, business: &'a str) -> Vec<&'a str> {
    let [name, id, income, month, date] = who;
    vec![name, "내", id, income, month, date, "", v[0], "", v[1], v[2], v[3], "", residence, business, ""]
}

fn total<'a>(v: [&'a str; 4], corporate: &'a str) -> Vec<&'a str> {
    vec!["", "", "연간소득계", "", "", "", "", v[0], "", v[1], v[2], v[3], "", "", "", corporate]
}

fn build(sheets: &[Sheet]) -> Result<Ledger, String> {
    Ledger::build_with_no_pay(sheets, &(1..=12).collect::<Vec<_>>())
}

fn guide(l: &Ledger, key: &str) -> Vec<String> {
    payroll::guide_lines(l).into_iter().filter(|(k, _)| k == key).map(|(_, v)| v).collect()
}

fn book(semiannual: bool) -> (Store, Book) {
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    let b = db.load(Office { code: "A".into(), name: "가상상사".into() }, 2024, semiannual, false).unwrap();
    (db, b)
}

fn import(db: &mut Store, b: &mut Book, p: Period, files: &[Sheet], pay: &[u32], types: &[usize]) {
    db.change(
        b,
        Change::Import(p, Batch { files, empty_pay: pay, empty_types: types, mapped: true, ..Default::default() }),
    )
    .unwrap();
}

fn close(db: &mut Store, b: &mut Book, p: Period) {
    let v = b.review("").unwrap().0;
    db.change(b, Change::Close(p, &v)).unwrap();
}

/// 결과 시트의 줄을 `|`로 이은 글자. 빨간 칸은 앞에 `*`를 붙인다.
fn lines(b: &Book) -> Vec<String> {
    let sheets = b.review("").unwrap().1;
    let (_, rows) = sheets.iter().find(|(n, _)| n == TAB).unwrap_or_else(|| panic!("{TAB} 시트 없음"));
    rows.iter()
        .map(|r| {
            let cells: Vec<String> =
                r.iter().map(|(t, red)| if *red && !t.is_empty() { format!("*{t}") } else { t.clone() }).collect();
            cells.join("|").trim_end_matches('|').to_string()
        })
        .collect()
}

#[test]
fn the_received_file_is_split_into_interest_dividend_and_corporate() {
    let s = fixture();
    assert_eq!((s.kind, s.employer.as_str(), s.payroll_year), (INTEREST, "가상상사", 2024));
    let l = build(&[s]).unwrap();
    let got: Vec<_> = l.payouts.iter().map(|p| (p.kind, p.label(), p.year, p.month, p.amounts, p.uncertain)).collect();
    use PayoutKind::*;
    assert_eq!(
        got,
        [
            (Interest, "이자을".into(), 2023, 12, [100_000, 25_000, 2_500, 0], false),
            (Dividend, "배당갑".into(), 2024, 3, [1_500_000, 210_000, 21_000, 0], false),
            (Dividend, "배당을".into(), 2024, 3, [2_000_000, 280_000, 28_000, 0], false),
            (Corporate, "가상투자(주)".into(), 2024, 8, [3_000_000, 420_000, 42_000, 0], false),
            (Dividend, "VIRTUAL PERSON(비거주)".into(), 2024, 8, [800_000, 160_000, 16_000, 0], false),
            (Interest, "이자갑".into(), 2024, 12, [400_000, 100_000, 10_000, 3_600], false),
        ]
    );
    assert!(!l.notes.iter().any(|n| n.contains("대조") || n.contains("뺐") || n.contains("비거주")), "{:?}", l.notes);
    let saved = serde_json::to_string(&l).unwrap();
    assert!(!saved.contains("800101") && !saved.contains("1238100001"), "식별번호는 남기지 않는다");
}

#[test]
fn half_yearly_tables_match_the_approved_layout() {
    let (mut db, mut b) = book(true);
    import(&mut db, &mut b, All, &[fixture()], &[], &[]);
    assert_eq!(
        lines(&b)[3..],
        [
            "이자소득",
            "월|성명|인원수|지급액|소득세|지방세|농특세",
            "2023-12|이자을||100,000|25,000|2,500|-",
            "|계|1|100,000|25,000|2,500|-",
            "12|이자갑||400,000|100,000|10,000|3,600",
            "|계|1|400,000|100,000|10,000|3,600",
            "",
            "",
            "배당소득",
            "월|성명|인원수|지급액|소득세|지방세",
            "3|배당갑||1,500,000|210,000|21,000",
            "3|배당을||2,000,000|280,000|28,000",
            "|월계|2|3,500,000|490,000|49,000",
            "|계|2|3,500,000|490,000|49,000",
            "8|VIRTUAL PERSON(비거주)||800,000|160,000|16,000",
            "|계|1|800,000|160,000|16,000",
            "",
            "",
            "법인원천",
            "월|성명|인원수|지급액|법인세|지방세",
            "8|가상투자(주)||3,000,000|420,000|42,000",
            "|계|1|3,000,000|420,000|42,000",
        ]
    );
    assert_eq!(guide(b.ledger(), INTEREST).len(), 1);
    assert!(guide(b.ledger(), "입력 내역")[0].contains("이자배당소득 6줄"));
}

#[test]
fn monthly_filers_get_month_totals_only() {
    let (mut db, mut b) = book(false);
    import(&mut db, &mut b, All, &[fixture()], &[], &[]);
    let got = lines(&b);
    assert!(got.contains(&"|월계|2|3,500,000|490,000|49,000".to_string()), "{got:?}");
    assert!(!got.iter().any(|l| l.starts_with("|계|")), "{got:?}");
    // 전년도 귀속분은 지급월(1월), 나머지는 귀속월에 신고한다.
    let data: Vec<usize> = (1..=12).filter(|&m| b.status()[6][m] == Status::Data).collect();
    assert_eq!(data, [1, 3, 8, 12]);
}

#[test]
fn half_totals_follow_the_payment_date_and_next_january_stands_apart() {
    let who = |m, d| ["배당갑", "800101-*******", "[151] 가", m, d];
    let rows = [
        pay(who("2024-06", "2024-07-05"), ["100", "14", "1", "0"], "거주", ""),
        pay(who("2024-06", "2024-06-30"), ["200", "28", "2", "0"], "거주", ""),
        pay(who("2024-12", "2025-01-10"), ["400", "56", "5", "0"], "거주", ""),
        pay(who("2025-01", "2025-01-10"), ["800", "112", "11", "0"], "거주", ""),
        total(["1500", "210", "19", "0"], "0"),
    ];
    let (mut db, mut b) = book(true);
    import(&mut db, &mut b, All, &[file("가상상사-이자배당소득-2024.xlsx", 16, &rows)], &[], &[]);
    assert_eq!(
        lines(&b)[5..],
        ["6|배당갑||200|28|2", "|계|1|200|28|2", "6|배당갑||100|14|1", "|계|1|100|14|1", "12|배당갑||400|56|5"]
    );
    assert!(b.ledger().notes.iter().any(|n| n.contains("2025년") && n.contains("1건")), "{:?}", b.ledger().notes);
}

#[test]
fn a_file_whose_total_disagrees_is_refused() {
    let who = ["배당갑", "800101-*******", "[151] 가", "2024-03", "2024-03-31"];
    let good = pay(who, ["100", "14", "1", "5"], "거주", "");
    let read = |rows: &[Vec<&str>]| build(&[file("가상상사-이자배당소득-2024.xlsx", 16, rows)]);
    assert!(read(&[good.clone(), total(["100", "14", "1", "5"], "0")]).is_ok());
    for wrong in [["101", "14", "1", "5"], ["100", "15", "1", "5"], ["100", "14", "2", "5"], ["100", "14", "1", "0"]] {
        assert!(read(&[good.clone(), total(wrong, "0")]).unwrap_err().contains("연간소득계"), "{wrong:?}");
    }
    let l = read(std::slice::from_ref(&good)).unwrap();
    assert!(l.notes.iter().any(|n| n.contains("‘연간소득계’ 줄이 없어") && n.contains("1건")), "{:?}", l.notes);
    let mut late = good.clone();
    late[4] = "2024-04";
    assert!(read(&[late]).unwrap_err().contains("귀속년월이 지급일보다"));
    let mut residence = good.clone();
    residence[13] = "";
    assert!(read(&[residence]).unwrap_err().contains("거주 구분"));
}

#[test]
fn an_unknown_income_code_is_reported_instead_of_guessed() {
    let who = ["모름갑", "800101-*******", "[199] 새 소득", "2024-03", "2024-03-31"];
    let rows = [pay(who, ["700", "98", "9", "0"], "거주", ""), total(["700", "98", "9", "0"], "0")];
    let (mut db, mut b) = book(true);
    import(&mut db, &mut b, All, &[file("가상상사-이자배당소득-2024.xlsx", 16, &rows)], &[], &[]);
    let check = guide(b.ledger(), CHECK_KEY).join("\n");
    assert!(check.contains("모름갑(700원)") && check.contains("[199] 새 소득"), "{check}");
    assert!(b.review("").unwrap().1.iter().all(|(n, _)| n != TAB), "표에 넣을 줄이 없으면 시트도 없다");
}

#[test]
fn the_corporate_tax_total_settles_unclear_recipients() {
    let person = ["배당갑", "800101-*******", "[151] 가", "2024-03", "2024-03-31"];
    let union = ["가상조합", "110111-*******", "[151] 가", "2024-03", "2024-03-31"];
    let read = |corporate: &str| {
        let rows = [
            pay(person, ["100", "14", "1", "0"], "거주", ""),
            pay(union, ["1000", "140", "14", "0"], "거주", ""),
            total(["1100", "154", "15", "0"], corporate),
        ];
        let l = build(&[file("가상상사-이자배당소득-2024.xlsx", 16, &rows)]).unwrap();
        let p = l.payouts.iter().find(|p| p.name == "가상조합").unwrap().clone();
        (p.kind, p.uncertain, l)
    };
    let (kind, uncertain, _) = read("140");
    assert_eq!((kind, uncertain), (PayoutKind::Corporate, false));
    let (kind, uncertain, _) = read("0");
    assert_eq!((kind, uncertain), (PayoutKind::Dividend, false));
    let (kind, uncertain, l) = read("");
    assert_eq!((kind, uncertain), (PayoutKind::Dividend, true));
    assert!(guide(&l, CHECK_KEY).join("\n").contains("가상조합(1,000원): 법인인지 확실하지 않아"));
    let (_, uncertain, l) = read("77");
    assert!(uncertain && l.notes.iter().any(|n| n.contains("법인세 합계는 77원")), "{:?}", l.notes);
}

#[test]
fn files_received_from_the_screen_keep_residents_and_nonresidents_apart() {
    let row = |name| {
        let who = [name, "800101-*******", "[151] 가", "2024-03", "2024-03-31"];
        [pay(who, ["100", "14", "1", "0"], "", ""), total(["100", "14", "1", "0"], "")]
    };
    let home = file("가상상사-이자배당소득-2024.xlsx", 13, &row("배당갑"));
    let abroad = file("가상상사-이자배당소득(비거주)-2024.xlsx", 13, &row("VIRTUAL PERSON"));
    let labels = |l: &Ledger| l.payouts.iter().map(|p| p.label()).collect::<Vec<_>>();
    let l = build(&[home.clone(), abroad.clone()]).unwrap();
    assert_eq!(labels(&l), ["배당갑", "VIRTUAL PERSON(비거주)"]);
    assert!(!l.notes.iter().any(|n| n.contains("비거주")), "{:?}", l.notes);
    let l = build(std::slice::from_ref(&home)).unwrap();
    assert!(l.notes.iter().any(|n| n.contains("비거주자 구분이 없어")), "{:?}", l.notes);
    assert!(build(&[home.clone(), home.clone()]).is_err());
    assert!(build(&[fixture(), abroad.clone()]).is_err(), "거주·비거주가 함께 든 파일에 또 더하지 않는다");

    // 위하고 받기는 두 쪽을 모두 조회하므로 파일이 하나면 나머지 쪽은 비어 있다.
    let (mut db, mut b) = book(true);
    import(&mut db, &mut b, All, std::slice::from_ref(&abroad), &[], &[]);
    let files = std::slice::from_ref(&home);
    let batch = Batch { files, mapped: true, both_residences: true, ..Default::default() };
    db.change(&mut b, Change::Import(All, batch)).unwrap();
    assert_eq!(labels(b.ledger()), ["배당갑"]);
    assert!(!b.ledger().notes.iter().any(|n| n.contains("비거주")), "{:?}", b.ledger().notes);

    // 따로 넣어도 서로 지우지 않는다. 도우미 파일은 둘을 한 번에 바꾼다.
    let (mut db, mut b) = book(true);
    import(&mut db, &mut b, All, &[home], &[], &[]);
    import(&mut db, &mut b, All, &[abroad], &[], &[]);
    assert_eq!(labels(b.ledger()), ["배당갑", "VIRTUAL PERSON(비거주)"]);
    assert!(b.ledger().notes.iter().any(|n| n.contains("전에 넣은 거주자 자료 1줄")), "{:?}", b.ledger().notes);
    import(&mut db, &mut b, All, &[fixture()], &[], &[]);
    assert_eq!(b.ledger().payouts.len(), 6);
    assert!(!b.ledger().notes.iter().any(|n| n.contains("전에 넣은")), "{:?}", b.ledger().notes);
    import(&mut db, &mut b, All, &[], &[], &[6]);
    assert!(b.ledger().payouts.is_empty());
    assert!((1..=12).all(|m| b.status()[6][m] == Status::Empty));
}

#[test]
fn a_closed_half_is_frozen_and_corrections_show_in_red_inside_their_table() {
    let (mut db, mut b) = book(true);
    import(&mut db, &mut b, All, &[fixture()], &[1, 2, 3, 4, 5, 6], &[1, 2, 3, 4, 5]);
    close(&mut db, &mut b, First);
    let before = lines(&b);
    let row = |name, income, v| pay([name, "800101-*******", income, "2024-03", "2024-03-31"], v, "거주", "");
    let changed = [
        row("배당갑", "[151] 가", ["1600000", "224000", "22400", "0"]),
        row("배당병", "[151] 가", ["50000", "7000", "700", "90"]),
        row("이자병", "[122] 가", ["10000", "2500", "250", "0"]),
        total(["1660000", "233500", "23350", "90"], "0"),
    ];
    let new = file("가상상사-이자배당소득-2024.xlsx", 16, &changed);
    import(&mut db, &mut b, All, std::slice::from_ref(&new), &[], &[]);
    let kept: Vec<_> = b.ledger().payouts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(kept, ["이자을", "배당갑", "배당을"], "마감한 상반기는 그대로, 열린 하반기는 새 자료(없음)로");
    assert_eq!(before[5], format!("{}|-", lines(&b)[5]), "하반기에만 있던 농특세 열은 함께 빠진다");

    db.change(&mut b, Change::Correct(First)).unwrap();
    import(&mut db, &mut b, First, &[new], &[], &[]);
    assert_eq!(
        lines(&b)[3..],
        [
            "이자소득",
            "월|성명|인원수|지급액|소득세|지방세",
            "2023-12|이자을||*-|*-|*-",
            "|||100,000|25,000|2,500",
            "|계||*10,000|*2,500|*250",
            "||1|100,000|25,000|2,500",
            "*3|*이자병||*10,000|*2,500|*250",
            "",
            "",
            "",
            "배당소득",
            "월|성명|인원수|지급액|소득세|지방세|농특세",
            "3|배당갑||*1,600,000|*224,000|*22,400",
            "|||1,500,000|210,000|21,000|-",
            "3|배당을||*-|*-|*-|*-",
            "|||2,000,000|280,000|28,000|-",
            "|월계||*1,650,000|*231,000|*23,100|*90",
            "||2|3,500,000|490,000|49,000|-",
            "|계||*1,650,000|*231,000|*23,100|*90",
            "||2|3,500,000|490,000|49,000|-",
            "*3|*배당병||*50,000|*7,000|*700|*90",
            "",
        ]
    );
}

/// 이자배당소득이 없던 때의 장부(유형 6줄)도 열리고, 이자배당만 미입력으로 보인다.
#[test]
fn books_saved_before_interest_was_added_still_open() {
    let path = std::env::temp_dir().join(format!("taxass-interest-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let mut db = Store::open(&path).unwrap();
        let mut b = db.load(Office { code: "A".into(), name: "가상상사".into() }, 2024, true, false).unwrap();
        import(&mut db, &mut b, All, &[], &(1..=12).collect::<Vec<_>>(), &[1, 2, 3, 4, 5, 6]);
    }
    let sql = rusqlite::Connection::open(&path).unwrap();
    let state: String = sql.query_row("SELECT state FROM book", [], |r| r.get(0)).unwrap();
    let mut old: serde_json::Value = serde_json::from_str(&state).unwrap();
    old["current"]["status"].as_array_mut().unwrap().truncate(6);
    old["current"]["ledger"].as_object_mut().unwrap().remove("payouts").unwrap();
    sql.execute("UPDATE book SET state=?", [old.to_string()]).unwrap();
    drop(sql);
    {
        let mut db = Store::open(&path).unwrap();
        let mut b = db.load(Office { code: "A".into(), name: "가상상사".into() }, 2024, true, false).unwrap();
        assert!((1..=12).all(|m| b.status()[5][m] == Status::Empty && b.status()[6][m] == Status::Missing));
        assert!(b.ledger().payouts.is_empty() && b.unfilled(All, 6));
        let v = b.review("").unwrap().0;
        let refused = db.change(&mut b, Change::Close(First, &v)).unwrap_err();
        assert!(refused.contains("이자배당소득 미입력"), "{refused}");
        import(&mut db, &mut b, All, &[fixture()], &[], &[]);
        close(&mut db, &mut b, First);
    }
    std::fs::remove_file(path).unwrap();
}

/// 퇴직자와 함께 있으면 퇴직소득 표 두 줄 아래에 이어진다. 급여가 있으면 시트 순서도 그대로다.
/// TAXASS_INTEREST_SAMPLE에 경로를 주면 결과 엑셀을 남긴다(눈으로 보는 용도).
#[test]
fn interest_follows_the_retirement_table() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/full");
    let mut files: Vec<Sheet> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|s| s == "xlsx") && p.file_name().unwrap() != "expected.xlsx")
        .map(|p| Sheet::read(&p).unwrap())
        .collect();
    files.push(fixture());
    let mut l = Ledger::build(&files).unwrap();
    l.exits = vec![payroll::Exit {
        code: "102".into(),
        employee: Some("102".into()),
        name: "퇴직갑".into(),
        month: Some(3),
        reported_month: None,
        settled_month: None,
        retirement: Some([4_200_000, 63_000, 6_300]),
        payments: vec![],
    }];
    let bytes = payroll::output::review_bytes(&l, &l).unwrap();
    if let Ok(path) = std::env::var("TAXASS_INTEREST_SAMPLE") {
        std::fs::write(path, &bytes).unwrap();
    }
    let (mut db, mut b) = book(true);
    import(&mut db, &mut b, All, &files, &[], &[4, 5]);
    let names: Vec<String> = b.review("").unwrap().1.into_iter().map(|(n, _)| n).collect();
    assert_eq!(names[names.len() - 1], TAB);
    assert_eq!(b.review("").unwrap().1.len(), 3);
    assert!(guide(&l, "중도퇴사자").join("").contains(TAB));
}
