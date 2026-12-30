//! 기타소득의 거주·비거주 합치기와 연간소득계 검산. 자료는 모두 가상이다.

use payroll::filing::{Batch, Book, Change, Office, Period, Period::*, Status, Store};
use payroll::{Ledger, OTHER, Sheet};
use std::path::{Path, PathBuf};

const HEADERS: [&str; 13] = [
    "소득자명",
    "주민(사업자)등록번호",
    "",
    "소득구분",
    "귀속년월",
    "지급년월일",
    "지급금액",
    "필요경비",
    "소득/법인세",
    "지방소득세",
    "농특세",
    "소액",
    "거주구분",
];

/// 도우미 파일(`width` 13) 또는 화면에서 받은 거주구분 없는 파일(12)
fn file(name: &str, width: usize, rows: &[Vec<&str>]) -> Sheet {
    let cells = |r: &[&str]| {
        let filled = r.iter().take(width).enumerate().filter(|(_, v)| !v.is_empty());
        filled.map(|(c, v)| (c as u32 + 1, v.to_string())).collect()
    };
    let all = std::iter::once(HEADERS.as_slice()).chain(rows.iter().map(Vec::as_slice));
    Sheet {
        path: PathBuf::from(name),
        kind: OTHER,
        month: 0,
        payroll_year: 2024,
        employer: "가상상사".into(),
        date1904: false,
        rows: all.enumerate().map(|(i, r)| (i as u32 + 1, cells(r))).collect(),
    }
}

fn pay<'a>(name: &'a str, id: &'a str, income: &'a str, v: [&'a str; 3], residence: &'a str) -> Vec<&'a str> {
    vec![name, "내", id, income, "2024-03", "2024-03-31", v[0], "0", v[1], v[2], "0", "", residence]
}

fn total(v: [&str; 3]) -> Vec<&str> {
    vec!["", "", "연간소득계", "", "", "", v[0], "0", v[1], v[2], "0", "", ""]
}

const NAME: &str = "가상상사-기타소득-2024.xlsx";
const ABROAD: &str = "가상상사-기타소득(비거주)-2024.xlsx";

fn home(residence: &'static str) -> Vec<&'static str> {
    pay("자문갑", "800101-*******", "[76] 강연료 등", ["1000", "80", "8"], residence)
}
fn abroad(residence: &'static str) -> Vec<&'static str> {
    pay("VIRTUAL PERSON", "850505-*******", "[62] 가상 소득", ["500", "100", "10"], residence)
}

fn build(sheets: &[Sheet]) -> Result<Ledger, String> {
    Ledger::build_with_no_pay(sheets, &(1..=12).collect::<Vec<_>>())
}
/// 3월의 [인원, 지급액, 소득세, 지방세]
fn march(l: &Ledger) -> [i64; 4] {
    std::array::from_fn(|i| l.v[3][21 + i].unwrap())
}
fn noted(l: &Ledger, text: &str) -> bool {
    l.notes.iter().any(|n| n.contains(text))
}
fn book() -> (Store, Book) {
    let mut db = Store::open(Path::new(":memory:")).unwrap();
    let b = db.load(Office { code: "A".into(), name: "가상상사".into() }, 2024, true, false).unwrap();
    (db, b)
}
fn import(db: &mut Store, b: &mut Book, p: Period, files: &[Sheet], types: &[usize]) -> Result<(), String> {
    db.change(
        b,
        Change::Import(p, Batch { files, empty_pay: &[], empty_types: types, mapped: true, ..Default::default() }),
    )
    .map(|_| ())
}

#[test]
fn nonresidents_in_the_helper_file_are_added_and_reported() {
    let read = |rows: &[Vec<&str>]| build(&[file(NAME, 13, rows)]).unwrap();
    let l = read(&[home("거주"), total(["1000", "80", "8"])]);
    assert_eq!(march(&l), [1, 1000, 80, 8]);
    assert!(!noted(&l, "비거주"), "{:?}", l.notes);

    let l = read(&[abroad("비거주"), total(["500", "100", "10"])]);
    assert_eq!(march(&l), [1, 500, 100, 10]);

    let l = read(&[home("거주"), abroad("비거주"), total(["1500", "180", "18"])]);
    assert_eq!((march(&l), l.other_records), ([2, 1500, 180, 18], 2));
    assert!(noted(&l, "비거주자 지급 1건, 500원") && noted(&l, "[62] 가상 소득"), "{:?}", l.notes);
    assert!(!noted(&l, "[76]"), "{:?}", l.notes);
}

#[test]
fn a_corporate_recipient_passes_only_when_the_tax_total_covers_it() {
    let company = pay("가상투자(주)", "123-86-00001", "[76] 강연료 등", ["2000", "400", "40"], "거주");
    let read = |tax| build(&[file(NAME, 13, &[home("거주"), company.clone(), total(["3000", tax, "48"])])]);
    assert_eq!(march(&read("480").unwrap()), [2, 3000, 480, 48]);
    assert!(read("80").unwrap_err().contains("연간소득계"), "법인세가 빠진 합계는 막는다");
    let blank = file(NAME, 13, &[home(""), total(["1000", "80", "8"])]);
    assert!(build(&[blank]).unwrap_err().contains("거주 구분"));
}

#[test]
fn files_received_from_the_screen_are_added_together_once() {
    let one = file(NAME, 12, &[home(""), total(["1000", "80", "8"])]);
    let two = file(ABROAD, 12, &[abroad(""), total(["500", "100", "10"])]);
    let both = file(NAME, 13, &[home("거주"), abroad("비거주"), total(["1500", "180", "18"])]);
    for pair in [[one.clone(), two.clone()], [two.clone(), one.clone()]] {
        let l = build(&pair).unwrap();
        assert_eq!((march(&l), l.other_records), ([2, 1500, 180, 18], 2));
        assert!(noted(&l, "비거주자 지급 1건, 500원"), "{:?}", l.notes);
    }
    for wrong in [vec![one.clone(), one.clone()], vec![two.clone(), two.clone()], vec![both.clone(), two.clone()]] {
        assert!(build(&wrong).unwrap_err().contains("하나씩만"));
    }
    let short = file(ABROAD, 12, &[abroad(""), total(["501", "100", "10"])]);
    assert!(build(&[one.clone(), short]).unwrap_err().contains("연간소득계"), "합계는 파일마다 맞춰 본다");

    let (mut db, mut b) = book();
    import(&mut db, &mut b, All, &[one.clone(), two.clone()], &[]).unwrap();
    assert_eq!(march(b.ledger()), [2, 1500, 180, 18]);
    assert!(!noted(b.ledger(), "파일의 금액만"), "{:?}", b.ledger().notes);
    assert_eq!((b.status()[3][3], b.status()[3][4]), (Status::Data, Status::Empty));
    // 월별 합계만 남으므로 한쪽 파일만 넣으면 그 파일로 바뀌고, 다른 쪽이 없다고 알린다.
    import(&mut db, &mut b, All, std::slice::from_ref(&one), &[]).unwrap();
    assert_eq!(march(b.ledger()), [1, 1000, 80, 8]);
    assert!(noted(b.ledger(), "거주자 파일의 금액만") && noted(b.ledger(), "2.비거주"), "{:?}", b.ledger().notes);
    import(&mut db, &mut b, All, &[two], &[]).unwrap();
    assert_eq!(march(b.ledger()), [1, 500, 100, 10]);
    assert!(noted(b.ledger(), "비거주자 파일의 금액만") && noted(b.ledger(), "1.거주"), "{:?}", b.ledger().notes);
    import(&mut db, &mut b, All, &[both], &[]).unwrap();
    assert_eq!(march(b.ledger()), [2, 1500, 180, 18]);
    assert!(!noted(b.ledger(), "파일의 금액만"), "{:?}", b.ledger().notes);
    assert!(import(&mut db, &mut b, All, &[one], &[3]).is_err(), "자료 없음과 파일을 함께 넣지 못한다");
}

#[test]
fn the_nonresident_file_name_gives_the_company_and_year() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/direct").join(NAME);
    let s = Sheet::from_bytes(Path::new(ABROAD), std::fs::read(source).unwrap()).unwrap();
    assert_eq!((s.kind, s.employer.as_str(), s.payroll_year), (OTHER, "가상상사", 2024));
    assert_eq!(s.slot(), "기타소득(비거주)");
}

// 위하고 받기는 두 쪽을 모두 조회하므로 거주자 파일만 와도 비거주 파일을 넣으라고 하지 않는다.
#[test]
fn a_single_file_from_the_site_means_the_other_side_was_empty() {
    let one = file(NAME, 12, &[home(""), total(["1000", "80", "8"])]);
    let (mut db, mut b) = book();
    let files = std::slice::from_ref(&one);
    let batch = Batch { files, mapped: true, both_residences: true, ..Default::default() };
    db.change(&mut b, Change::Import(All, batch)).unwrap();
    assert_eq!(march(b.ledger()), [1, 1000, 80, 8]);
    assert!(!noted(b.ledger(), "파일의 금액만"), "{:?}", b.ledger().notes);
}
