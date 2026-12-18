//! 원본과 대조한 가상 업체 파일로, 화면과 저장 xlsx 및 수식의 일치를 함께 검사한다.
use super::*;

fn sample() -> Ledger {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/full");
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|s| s == "xlsx") && p.file_name().unwrap() != "expected.xlsx")
        .collect();
    paths.sort();
    Ledger::build(&paths.iter().map(|p| Sheet::read(p).unwrap()).collect::<Vec<_>>()).unwrap()
}

fn sheet(bytes: &[u8]) -> Element {
    preview::part(bytes, "xl/worksheets/sheet1.xml").unwrap()
}

fn read<'a>(sheet: &'a Element, address: &str) -> &'a Element {
    sheet.descendants("c").into_iter().find(|c| c.attr("r") == Some(address)).unwrap()
}

// 결과 표는 0을 "-", 음수를 괄호로 보인다.
fn shown(v: i64) -> String {
    match v {
        0 => "-".into(),
        v if v < 0 => format!("({})", num(-v)),
        v => num(v),
    }
}

fn formula(sheet: &Element, address: &str) -> String {
    read(sheet, address).child("f").unwrap().text()
}

#[test]
fn same_layout_and_cross_company_guard() {
    let old = sample();
    let review = review_bytes(&old, &old).unwrap();
    assert_eq!(sheet(&review), sheet(&workbook_bytes(&old).unwrap()));
    let p = preview(&review).unwrap();
    assert_eq!(p[0][0].0, old.employer);
    assert_eq!(p[4][1].0, "급여대장");
    assert_eq!(p[9][2].0, "17,150,000");
    assert!(!p.iter().flatten().any(|(_, red)| *red));
    let mut other = old.clone();
    other.employer = "다른 업체".into();
    assert!(review_bytes(&other, &old).is_err());
    other = old.clone();
    other.year += 1;
    assert!(review_bytes(&other, &old).is_err());
    assert!(preview(b"not xlsx").is_err());
}

#[test]
fn changed_salary_and_all_income_types_share_one_block_and_formulas_skip_red_rows() {
    let old = sample();
    let mut cur = old.clone();
    cur.employees.iter_mut().find(|e| e.code == "104").unwrap().name = "H22".into();
    for c in [3, 5, 6, 8, 14, 18, 22] {
        let diff = match c {
            3 => 1_000_000,
            5 => 150_000,
            6 => 15_000,
            _ => 500,
        };
        cur.v[4][c] = Some(old.v[4][c].unwrap() + diff);
        if c == 5 || c == 6 {
            cur.net[4][c - 5] = Some(old.net[4][c - 5].unwrap() + diff);
        }
    }
    let bytes = review_bytes(&cur, &old).unwrap();
    let p = preview(&bytes).unwrap();
    let ws = sheet(&bytes);
    assert!(ws.descendants("mergeCell").iter().any(|m| m.attr("ref") == Some("A10:A11")));
    let guide = preview::part(&bytes, "xl/worksheets/guide.xml").unwrap().text();
    assert!(guide.contains("104 H22 · 12월 환급"));
    assert!(guide.contains("H25·H26 확인"));
    assert_eq!(p[9][0], ("4".into(), false));
    assert_eq!(p[10][0].0, "");
    assert!(p[9][1].0.is_empty(), "unchanged headcount must not be repeated");
    for c in [3, 5, 6, 8, 14, 18, 22] {
        assert_eq!(p[9][c - 1], (num(cur.v[4][c].unwrap()), true));
        assert_eq!(p[10][c - 1], (shown(old.v[4][c].unwrap()), false));
        let red = read(&ws, &format!("{}10", col(c)));
        assert!(red.attr("t").is_none(), "빨간 정정값도 숫자");
        assert_eq!(red.child("v").unwrap().text(), cur.v[4][c].unwrap().to_string());
    }
    assert_eq!(formula(&ws, "E11"), "IF(ISNUMBER(I11),350000-I11,\"\")");
    assert_eq!(formula(&ws, "C15"), "SUM(C7:C9,C11:C13)");
    assert_eq!(formula(&ws, "D15"), "C15-L15");
    assert_eq!(formula(&ws, "C24"), "IF(COUNT(C15,C22)=2,SUM(C15,C22),\"\")");
    assert_eq!(p[13][2], ("93,650,000".into(), true));
    assert_eq!(p[14][2], ("92,650,000".into(), false));
    let filed = read(&ws, "C24").child("v").unwrap().text();
    assert_eq!(filed, old.annual(3).to_string());
    assert_eq!(p[22][2], (num(cur.annual(3)), true));
    assert_eq!(p[23][2], (num(old.annual(3)), false));
    assert!(ws.descendants("mergeCell").iter().any(|m| m.attr("ref") == Some("A23:A24")));
}

#[test]
fn partial_preview_never_counts_missing_as_zero_and_keeps_prior_separate() {
    let mut l = sample();
    l.deferred = true;
    l.has_daily = false;
    l.has_business = false;
    l.has_other = false;
    l.v[3] = [None; 25];
    l.net[3] = [None; 2];
    l.v[2][3] = Some(0);
    let b = review_bytes(&l, &l).unwrap();
    let p = preview(&b).unwrap();
    let guide = preview::part(&b, "xl/worksheets/guide.xml").unwrap().text();
    assert!(guide.contains("월별 급여대장 11개") && guide.contains("미입력 3월"));
    assert_eq!(p[0].len(), 12);
    assert_eq!(p[7][2].0, "-");
    for (row, col) in [(9, 3), (12, 3), (12, 4), (21, 3), (27, 3)] {
        assert_eq!(p[row - 1][col - 1].0, "");
    }
    assert!(workbook_bytes(&l).is_err());
    assert!(save_review(Path::new("not-saved.xlsx"), &l, &l, &[], false).is_err());
    l.v[0] = l.v[1];
    l.net[0] = l.net[1];
    l.has_daily = true;
    let mut current = l.clone();
    current.v[0][3] = Some(80_000_000);
    current.v[5][14] = Some(99_999_999);
    let bytes = review_bytes(&current, &l).unwrap();
    let p = preview(&bytes).unwrap();
    let ws = sheet(&bytes);
    assert_eq!(p[3][2], ("80,000,000".into(), true));
    assert_eq!(p[4][2].0, shown(l.v[0][3].unwrap()));
    assert_eq!(p[11][12].0, "5");
    assert_eq!(p[11][14], ("99,999,999".into(), true));
    assert_eq!(p[12][14].0, shown(l.v[5][14].unwrap()));
    assert!(ws.descendants("mergeCell").iter().any(|m| m.attr("ref") == Some("M12:M13")));
    assert_eq!(formula(&ws, "C14"), "IF(COUNT(C8:C11,C13:C13)=5,SUM(C8:C11,C13:C13),\"\")");
}

#[test]
fn retirement_rows_match_people_not_positions_and_show_added_people_in_red() {
    let mut old = sample();
    for (code, name, month, amount) in [("102", "가상이", 5, 1_000_000), ("104", "가상사", 12, 2_000_000)] {
        old.exits.push(Exit {
            code: code.into(),
            employee: Some(code.into()),
            name: name.into(),
            month: Some(month),
            reported_month: None,
            retirement: Some([amount, amount / 100, amount / 1000]),
        });
    }
    let mut cur = old.clone();
    let person = cur.exits.iter_mut().find(|x| x.month == Some(5)).unwrap();
    person.retirement = Some([1_200_000, 12_000, 1_200]);
    let mut extra = person.clone();
    extra.code = "999".into();
    extra.name = "추가가상".into();
    extra.retirement = Some([10_000, 1_000, 100]);
    cur.exits.insert(0, extra);
    cur.exits.retain(|x| x.month != Some(12));
    let bytes = review_bytes(&cur, &old).unwrap();
    let p = preview(&bytes).unwrap();
    let ws = sheet(&bytes);
    let matched = p.iter().position(|r| r[2].0 == "가상이").unwrap();
    assert_eq!(p[matched][4], ("1,200,000".into(), true));
    assert_eq!(p[matched + 1][4], ("1,000,000".into(), false));
    assert_eq!(p[matched + 1][6].0, "1,000");
    assert_eq!(p[matched][5], ("12,000".into(), true));
    assert_eq!(p[matched][6], ("1,200".into(), true));
    assert_eq!(p[matched + 2][3], ("2".into(), true));
    assert_eq!(p[matched + 3][3].0, "1");
    assert_eq!(p[matched + 2][4], ("1,210,000".into(), true));
    assert_eq!(p[matched + 3][4].0, "1,000,000");
    assert_eq!(formula(&ws, &format!("E{}", matched + 4)), format!("SUM(E{})", matched + 2));
    let removed = p.iter().position(|r| r[2].0 == "가상사").unwrap();
    assert_eq!(p[removed][4], ("-".into(), true));
    assert_eq!(p[removed + 1][4], ("2,000,000".into(), false));
    let added = p.iter().position(|r| r[2] == ("추가가상".into(), true)).unwrap();
    assert_eq!(p[added][4], ("10,000".into(), true));
    assert_eq!(p[added + 1][2].0, "");
    assert_eq!(p[added + 1][4].0, "");
}

#[test]
fn monthly_and_save_round_trip() {
    let mut old = sample();
    old.semiannual = false;
    let mut cur = old.clone();
    cur.v[12][3] = Some(24_000_000);
    let path = std::env::temp_dir().join(format!("taxass-review-{}.xlsx", std::process::id()));
    save_review(&path, &cur, &old, &[], false).unwrap();
    assert!(save_review(&path, &cur, &old, &[], false).is_err());
    let saved = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let p = preview(&saved).unwrap();
    assert_eq!(p, preview(&review_bytes(&cur, &old).unwrap()).unwrap());
    assert_eq!(p[17][0].0, "12");
    assert_eq!(p[17][2], ("24,000,000".into(), true));
    assert_eq!(p[18][2].0, shown(old.v[12][3].unwrap()));
    assert_eq!(formula(&sheet(&saved), "D19"), "C19-L19");
    assert_eq!(formula(&sheet(&saved), "C21"), "SUM(C7:C17,C19:C19)");
}

#[test]
fn a_review_without_any_payroll_saves_even_for_deferred_pay() {
    let mut l = sample();
    l.deferred = true;
    for m in 0..=12 {
        l.v[m][3] = None;
    }
    assert!(!l.needs_prior_december());
    let path = std::env::temp_dir().join(format!("taxass-review-nopay-{}.xlsx", std::process::id()));
    save_review(&path, &l, &l, &[], false).unwrap();
    let saved = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let guide = preview::part(&saved, "xl/worksheets/guide.xml").unwrap().text();
    assert!(guide.contains("급여대장 받지 않음"), "{guide}");
    l.v[1][3] = Some(0);
    assert!(l.needs_prior_december());
    assert!(save_review(&path, &l, &l, &[], false).is_err());
}

#[test]
fn without_payroll_only_the_received_income_shows() {
    let full = sample();
    assert!(full.has_daily && full.has_salary());
    let mut l = full.clone();
    for m in 0..=12 {
        for c in 2..=SALARY_LAST_COL {
            l.v[m][c] = None;
        }
        l.net[m] = [None; 2];
    }
    l.exits.clear();
    assert!(!l.has_salary());
    let all = preview(&review_bytes(&full, &full).unwrap()).unwrap();
    let p = preview(&review_bytes(&l, &l).unwrap()).unwrap();
    assert_eq!(p[0].len(), all[0].len() - (SALARY_LAST_COL - 1));
    assert_eq!(p.len(), all.len() - 6);
    let text: Vec<&str> = p.iter().flatten().map(|(t, _)| t.as_str()).collect();
    assert!(!text.contains(&"급여대장") && !text.contains(&"연말") && text.contains(&"일용직"));
    assert_eq!(p[20][0].0, "총계");
    let daily = all[4].iter().position(|(t, _)| t == "일용직").unwrap();
    let here = p[4].iter().position(|(t, _)| t == "일용직").unwrap();
    for r in 6..21 {
        assert_eq!(p[r][here..], all[r][daily..], "row {}", r + 1);
    }
    let guide = preview::part(&review_bytes(&l, &l).unwrap(), "xl/worksheets/guide.xml").unwrap().text();
    assert!(guide.contains("급여대장 받지 않음") && !guide.contains("연말 대조"), "{guide}");
    l.deferred = true;
    assert_eq!(preview(&review_bytes(&l, &l).unwrap()).unwrap(), p);
}
#[test]
fn income_confirmed_empty_stays_out_of_the_result() {
    let full = sample();
    assert!(full.has_daily && full.has_other);
    let mut l = full.clone();
    for m in 0..=12 {
        for c in 13..17 {
            l.v[m][c] = Some(0);
        }
    }
    l.day_records = 0;
    let all = preview(&review_bytes(&full, &full).unwrap()).unwrap();
    let p = preview(&review_bytes(&l, &l).unwrap()).unwrap();
    assert_eq!(p[0].len(), all[0].len() - 4);
    let text: Vec<&str> = p.iter().flatten().map(|(t, _)| t.as_str()).collect();
    assert!(!text.contains(&"일용직") && text.contains(&"기타소득"));
    let centered = |l: &Ledger| {
        let ws = preview::part(&review_bytes(l, l).unwrap(), "xl/worksheets/sheet1.xml").unwrap();
        assert!(ws.child("colBreaks").is_some());
        ws.child("printOptions").and_then(|p| p.attr("horizontalCentered")) == Some("1")
    };
    assert!(centered(&full));
    for m in 0..=12 {
        for c in 21..25 {
            l.v[m][c] = Some(0);
        }
    }
    l.other_records = 0;
    assert!(!centered(&l), "사업소득만 남은 두 번째 쪽은 왼쪽에 붙인다");
}
#[cfg(windows)]
#[test]
fn saving_over_a_file_open_in_excel_says_to_close_it() {
    use std::os::windows::fs::OpenOptionsExt;
    let l = sample();
    let path = std::env::temp_dir().join(format!("taxass-review-open-{}.xlsx", std::process::id()));
    save_review(&path, &l, &l, &[], true).unwrap();
    // 방금 쓴 파일은 백신 검사 등으로 잠깐 잡혀 있을 수 있어 독점 열기를 몇 번 다시 해 본다.
    let held = (0..50)
        .find_map(|_| {
            let f = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).ok();
            if f.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            f
        })
        .expect("저장한 파일을 독점으로 열지 못함");
    let e = save_review(&path, &l, &l, &[], true).unwrap_err();
    drop(held);
    assert!(e.contains("열려 있어") && e.contains("닫고"), "{e}");
    save_review(&path, &l, &l, &[], true).unwrap();
    std::fs::remove_file(&path).unwrap();
}
#[test]
fn print_salary_on_page_one_other_income_next_and_exits_last() {
    let mut l = sample();
    let bytes = review_bytes(&l, &l).unwrap();
    let ws = sheet(&bytes);
    let heights: Vec<(u32, Option<&str>)> =
        ws.child("sheetData").unwrap().children_named("row").map(|r| (row_no(r), r.attr("ht"))).collect();
    let ht = |n: u32| heights.iter().find(|(r, _)| *r == n).and_then(|(_, h)| *h);
    for n in 6..=21 {
        assert_eq!(ht(n), Some("33"), "{n}행");
    }
    assert_eq!(ht(5), None);
    assert_eq!(ht(22), None, "총계 아래는 기본 높이");
    let setup = ws.child("pageSetup").unwrap();
    assert_eq!(setup.attr("scale"), Some("69"), "줄을 넓혀도 배율은 그대로");
    assert!(ws.child("rowBreaks").is_none());

    l.exits.push(Exit {
        code: "9".into(),
        name: "퇴사자".into(),
        month: Some(3),
        reported_month: None,
        employee: None,
        retirement: Some([1_000_000, 0, 0]),
    });
    let ws = sheet(&review_bytes(&l, &l).unwrap());
    let setup = ws.child("pageSetup").unwrap();
    assert_eq!(setup.attr("pageOrder"), Some("overThenDown"));
    assert_eq!(setup.attr("scale"), Some("69"));
    let brk = ws.child("rowBreaks").unwrap().child("brk").unwrap();
    assert_eq!(brk.attr("id"), Some("27"));
    let names: Vec<&str> = ws
        .children
        .iter()
        .filter_map(|n| match n {
            Node::Element(e) => Some(e.local()),
            _ => None,
        })
        .collect();
    let at = |n: &str| names.iter().position(|x| *x == n).unwrap();
    assert!(at("pageSetup") < at("rowBreaks") && at("rowBreaks") < at("colBreaks"));
}
#[test]
fn result_carries_the_office_printer_tray_setting() {
    let l = sample();
    let bytes = review_bytes(&l, &l).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
    let mut bin = Vec::new();
    zip.by_name("xl/printerSettings/printerSettings1.bin").unwrap().read_to_end(&mut bin).unwrap();
    assert_eq!(bin, PRINTER_SETTINGS);
    let rels = preview::part(&bytes, "xl/worksheets/_rels/sheet1.xml.rels").unwrap();
    let rel = rels.child("Relationship").unwrap();
    assert_eq!(rel.attr("Target"), Some("../printerSettings/printerSettings1.bin"));
    assert_eq!(sheet(&bytes).child("pageSetup").unwrap().attr("r:id"), Some("rPrinter"));
    let ct = preview::part(&bytes, "[Content_Types].xml").unwrap();
    assert!(ct.children_named("Default").any(|d| d.attr("Extension") == Some("bin")));
    let tray = i16::from_le_bytes([PRINTER_SETTINGS[88], PRINTER_SETTINGS[89]]);
    assert_eq!(tray, 257, "DEVMODE dmDefaultSource");
}
#[test]
fn a_corrected_month_splits_its_tall_row_so_the_page_keeps_its_shape() {
    let old = sample();
    let mut cur = old.clone();
    cur.v[4][3] = Some(old.v[4][3].unwrap() + 1_000_000);
    let ws = sheet(&review_bytes(&cur, &old).unwrap());
    let ht = |n: usize| {
        ws.descendants("row")
            .into_iter()
            .find(|r| r.attr("r") == Some(&n.to_string()))
            .unwrap()
            .attr("ht")
            .map(String::from)
    };
    assert_eq!(ht(9).as_deref(), Some("33"));
    assert_eq!((ht(10).as_deref(), ht(11).as_deref()), (Some("16.5"), Some("16.5")));
    assert_eq!(ht(12).as_deref(), Some("33"));
    let page = |ws: &Element| ws.child("pageSetup").unwrap().attr("scale").map(String::from);
    assert_eq!(page(&ws), page(&sheet(&review_bytes(&old, &old).unwrap())));
}
#[test]
fn changed_headcounts_and_taxes_are_marked_red_like_amounts() {
    let old = sample();
    let mut cur = old.clone();
    let cols = [2, 5, 6, 7, 9, 10, 13, 15, 16, 17, 19, 20, 21, 23, 24];
    for c in cols {
        cur.v[4][c] = Some(old.v[4][c].unwrap_or(0) + 1);
    }
    let bytes = review_bytes(&cur, &old).unwrap();
    let p = preview(&bytes).unwrap();
    for c in cols {
        assert_eq!(p[9][c - 1], (num(cur.v[4][c].unwrap()), true), "{}열 4월", col(c));
        assert_eq!(p[10][c - 1].0, shown(old.v[4][c].unwrap_or(0)), "{}열 4월", col(c));
        assert!(p[13][c - 1].1, "{}열 상반기 계", col(c));
    }
}

/// 모든 항목을 한 번에 바꾼 정정 견본(가상 업체). 바뀐 칸마다 빨간 윗줄이 붙는지 본다.
/// TAXASS_CORRECTION_SAMPLE에 경로를 주면 그 견본을 엑셀 파일로 남긴다(사용자가 눈으로 보고 인쇄해 보는 용도).
#[test]
fn every_kind_of_correction_gets_a_red_line() {
    let mut old = sample();
    for (code, name, month, amount) in [("102", "가상이", 5, 1_000_000), ("104", "가상사", 12, 2_000_000)] {
        old.exits.push(Exit {
            code: code.into(),
            employee: Some(code.into()),
            name: name.into(),
            month: Some(month),
            reported_month: None,
            retirement: Some([amount, amount / 100, amount / 1000]),
        });
    }
    let mut cur = old.clone();
    let counts = [2, 7, 13, 17, 21];
    let changed: Vec<usize> = (2..=24).filter(|&c| c != 4 && old.v[4][c].is_some()).collect();
    for &c in &changed {
        let step = if counts.contains(&c) { 1 } else { 1_000 };
        cur.v[4][c] = Some(old.v[4][c].unwrap() + step);
    }
    cur.v[5][3] = Some(0);
    cur.v[8][5] = Some(-50_000);
    let person = cur.exits.iter_mut().find(|x| x.month == Some(5)).unwrap();
    person.retirement = Some([1_200_000, 12_000, 1_200]);
    let mut extra = person.clone();
    extra.code = "999".into();
    extra.name = "추가가상".into();
    extra.retirement = Some([10_000, 1_000, 100]);
    cur.exits.push(extra);
    cur.exits.retain(|x| x.month != Some(12));

    let bytes = review_bytes(&cur, &old).unwrap();
    if let Ok(path) = std::env::var("TAXASS_CORRECTION_SAMPLE") {
        std::fs::write(path, &bytes).unwrap();
    }
    let p = preview(&bytes).unwrap();
    let row = |label: &str| p.iter().position(|r| r[0].0 == label).unwrap();
    let april = row("4");
    for &c in &changed {
        assert_eq!(p[april][c - 1], (shown(cur.v[4][c].unwrap()), true), "4월 {}열 빨간 정정값", col(c));
        assert_eq!(p[april + 1][c - 1], (shown(old.v[4][c].unwrap()), false), "4월 {}열 당초값", col(c));
    }
    let may = row("5");
    assert_eq!(p[may][2], ("-".into(), true), "0으로 정정");
    assert_eq!(p[may + 1][2], (shown(old.v[5][3].unwrap()), false));
    let august = row("8");
    assert_eq!(p[august][4], ("(50,000)".into(), true), "음수는 괄호");
    let half = p.iter().position(|r| r[0].0 == "계").unwrap();
    for &c in &changed {
        assert!(p[half][c - 1].1, "상반기 계 {}열", col(c));
    }
    let total = row("총계");
    assert!(p[total][2].1 && !p[total + 1][2].1, "총계 급여");
    let kept = p.iter().position(|r| r[2].0 == "가상이").unwrap();
    assert_eq!(p[kept][4], ("1,200,000".into(), true));
    assert_eq!(p[kept + 1][4], ("1,000,000".into(), false));
    let removed = p.iter().position(|r| r[2].0 == "가상사").unwrap();
    assert_eq!(p[removed][4], ("-".into(), true), "빠진 사람");
    let added = p.iter().position(|r| r[2] == ("추가가상".into(), true)).unwrap();
    assert_eq!(p[added][4], ("10,000".into(), true), "새로 생긴 사람");
    assert!(!p.iter().flatten().any(|(t, _)| t == "없음" || t == "추가"), "글자를 넣지 않는다");
    let scale = |b: &[u8]| sheet(b).child("pageSetup").unwrap().attr("scale").map(String::from);
    assert_eq!(scale(&bytes).as_deref(), Some("69"), "정정이 많아도 배율은 같다");
    assert_eq!(scale(&review_bytes(&old, &old).unwrap()).as_deref(), Some("69"));
}
