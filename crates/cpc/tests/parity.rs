//! 원본 건별_v5.0.html과의 전 과정 비교.
//!
//! `fixtures/parity/*.xlsx`(가짜 원장)를 원본 `runProc`로 처리한 결과(`expected.json`, tools/cpc-parity로 생성)와
//! Rust 구현의 결과 행·로그·오류 문구를 그대로 비교한다.

use std::path::PathBuf;

use cpc::run::OutCell;
use cpc::{Failure, Request, TermInput, month_periods, read_first_sheet, run, term_periods, write_output};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    file: String,
    file_name: String,
    #[serde(default = "yes")]
    is_tax: bool,
    #[serde(default = "term")]
    tab: String,
    #[serde(default)]
    g1_p: bool,
    #[serde(default)]
    g1_a: bool,
    #[serde(default)]
    g2_p: bool,
    #[serde(default)]
    g2_a: bool,
    #[serde(default)]
    v1_a: String,
    #[serde(default)]
    v1_b: String,
    #[serde(default)]
    v2_a: String,
    #[serde(default)]
    v2_b: String,
    #[serde(default)]
    m_amts: Vec<String>,
    #[serde(default)]
    u250: bool,
    #[serde(default = "unit")]
    unit: i64,
    #[serde(default)]
    min_a: String,
    #[serde(default)]
    max_a: String,
    #[serde(default = "item")]
    item: String,
    #[serde(default = "tax_code")]
    tax_code: String,
    #[serde(default = "b_acc")]
    b_acc: String,
    #[serde(default = "o_acc")]
    o_acc: String,
}

fn yes() -> bool {
    true
}
fn term() -> String {
    "term".into()
}
fn unit() -> i64 {
    1000
}
fn item() -> String {
    "건축자재".into()
}
fn tax_code() -> String {
    "14".into()
}
fn b_acc() -> String {
    "401".into()
}
fn o_acc() -> String {
    "101".into()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expected {
    name: String,
    logs: Vec<String>,
    alerts: Vec<String>,
    rows: Option<Vec<Vec<Value>>>,
    out_name: Option<String>,
}

/// 원본 getNum: 쉼표를 지우고 parseInt, 실패하면 0
fn get_num(s: &str) -> i64 {
    let s = s.replace(',', "");
    let digits: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(0)
}

fn term_input(split: bool, whole: bool, a: &str, b: &str) -> TermInput {
    if split {
        TermInput::Split { preliminary: get_num(a), final_: get_num(b) }
    } else if whole {
        TermInput::Whole(get_num(a))
    } else {
        TermInput::Off
    }
}

fn request(c: &Case) -> Request {
    let periods = if c.tab == "term" {
        term_periods(term_input(c.g1_p, c.g1_a, &c.v1_a, &c.v1_b), term_input(c.g2_p, c.g2_a, &c.v2_a, &c.v2_b))
    } else {
        let mut m = [0i64; 12];
        for (i, v) in c.m_amts.iter().enumerate() {
            m[i] = get_num(v);
        }
        month_periods(&m)
    };
    Request {
        file_name: c.file_name.clone(),
        taxable: c.is_tax,
        periods,
        covered: None,
        unit_250: c.tab == "month" && !c.is_tax && c.u250,
        unit: c.unit,
        min_amount: get_num(&c.min_a),
        max_amount: get_num(&c.max_a),
        item: c.item.clone(),
        tax_code: c.tax_code.clone(),
        base_account: c.b_acc.clone(),
        other_account: c.o_acc.clone(),
    }
}

fn to_json(cell: &OutCell) -> Value {
    match cell {
        OutCell::Int(v) => Value::from(*v),
        OutCell::Text(s) => Value::from(s.as_str()),
        OutCell::None => Value::Null,
    }
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/parity")
}

#[test]
fn matches_original_end_to_end() {
    let dir = fixtures();
    let cases: Vec<Case> = serde_json::from_slice(&std::fs::read(dir.join("cases.json")).unwrap()).unwrap();
    let mut expected: Vec<Expected> =
        serde_json::from_slice(&std::fs::read(dir.join("expected.json")).unwrap()).unwrap();
    assert_eq!(cases.len(), expected.len());
    // 원본은 한 달도 `12~12월`로 적었다. 고정 자료는 그대로 두고 여기서만 `12월`로 읽는다.
    for text in expected.iter_mut().flat_map(|e| e.logs.iter_mut().chain(&mut e.alerts)) {
        for m in 1..=12 {
            *text = text.replace(&format!(" {m}~{m}월"), &format!(" {m}월"));
        }
    }

    for (c, e) in cases.iter().zip(&expected) {
        assert_eq!(c.name, e.name);
        let table = read_first_sheet(&dir.join(&c.file)).unwrap();
        let result = run(&request(c), &table, &|| false);

        match &result.outcome {
            Ok(out) => {
                // 원본은 저장 뒤 "🎉 작업 성공!"을 남긴다. Rust에서는 저장을 화면 쪽에서 하므로 그 줄을 뺀다.
                let mut logs = e.logs.clone();
                assert_eq!(logs.pop().as_deref(), Some("🎉 작업 성공!"), "{}", c.name);
                assert_eq!(result.logs, logs, "{} 로그", c.name);
                let rows: Vec<Vec<Value>> = out.rows.iter().map(|r| r.iter().map(to_json).collect()).collect();
                let want = e.rows.as_ref().expect("원본도 결과를 내야 한다");
                assert_eq!(rows.len(), want.len(), "{} 행 수", c.name);
                for (i, (got, want)) in rows.iter().zip(want).enumerate() {
                    assert_eq!(got, want, "{} {}번째 행", c.name, i + 1);
                }
                assert_eq!(Some(&out.file_name), e.out_name.as_ref(), "{} 파일 이름", c.name);
                // 저장 전에 보여 주는 기간별 결과는 목표를 정확히 맞추고, 건수·합계가 결과와 같다.
                for p in &out.periods {
                    assert_eq!(p.sum, p.target, "{} {}~{}월", c.name, p.start_month, p.end_month);
                    assert!(p.count > 0 && p.min <= p.max && p.min > 0, "{} {p:?}", c.name);
                }
                assert_eq!(out.periods.iter().map(|p| p.count).sum::<usize>(), out.count, "{}", c.name);
                assert_eq!(out.periods.iter().map(|p| p.sum).sum::<i64>(), out.sum, "{}", c.name);
                assert_eq!(e.alerts, [format!("✅ 완료!\n합계: {}원\n건수: {}건", cpc::js::group(out.sum), out.count)]);
            }
            Err(Failure::Input(msg)) => {
                assert!(e.logs.is_empty() && result.logs.is_empty(), "{}", c.name);
                assert_eq!(e.alerts, [format!("⚠️ {msg}")], "{}", c.name);
            }
            Err(Failure::Error(msg)) => {
                assert_eq!(result.logs, e.logs, "{} 로그", c.name);
                assert_eq!(e.alerts, [format!("⚠️ {msg}")], "{}", c.name);
                assert!(e.rows.is_none());
            }
            Err(Failure::Cancelled) => panic!("{}: 취소되면 안 된다", c.name),
        }
    }
}

#[test]
fn written_workbook_reads_back() {
    let dir = fixtures();
    let cases: Vec<Case> = serde_json::from_slice(&std::fs::read(dir.join("cases.json")).unwrap()).unwrap();
    let c = &cases[0];
    let table = read_first_sheet(&dir.join(&c.file)).unwrap();
    let out = run(&request(c), &table, &|| false).outcome.unwrap();

    let path = std::env::temp_dir().join(format!("taxass-cpc-{}.xlsx", std::process::id()));
    write_output(&path, &out).unwrap();
    let back = read_first_sheet(&path).unwrap();
    std::fs::remove_file(&path).ok();

    assert_eq!(back.headers, cpc::run::OUTPUT_HEADER);
    assert_eq!(back.rows.len(), out.rows.len());
    let supply_col = 11;
    let vat_col = 12;
    let total: f64 = back
        .rows
        .iter()
        .map(|r| match (&r[supply_col], &r[vat_col]) {
            (cpc::parse::Cell::Number(s), cpc::parse::Cell::Number(v)) => s + v,
            other => panic!("공급가액·부가세는 숫자여야 한다: {other:?}"),
        })
        .sum();
    assert_eq!(total as i64, out.sum);
}

#[test]
fn file_with_a_formula_error_in_the_original_amount_has_no_export() {
    use rust_xlsxwriter::{Formula, Workbook};
    let cases: Vec<Case> = serde_json::from_slice(&std::fs::read(fixtures().join("cases.json")).unwrap()).unwrap();
    let path = std::env::temp_dir().join(format!("taxass-cpc-error-{}.xlsx", std::process::id()));
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.write_row(0, 0, ["전표일자", "합계"]).unwrap();
    sheet.write_string(1, 0, "2024-04-07").unwrap();
    sheet.write_formula(1, 1, Formula::new("1/0").set_result("#DIV/0!")).unwrap();
    book.save(&path).unwrap();
    let res = cpc::run_file(&request(&cases[0]), &path, &|| false);
    std::fs::remove_file(path).unwrap();
    assert!(
        matches!(res.outcome, Err(Failure::Error(error)) if error.contains("2024-04-07") && error.contains("#DIV/0!"))
    );
}

#[test]
fn cancel_is_reported() {
    let dir = fixtures();
    let cases: Vec<Case> = serde_json::from_slice(&std::fs::read(dir.join("cases.json")).unwrap()).unwrap();
    let table = read_first_sheet(&dir.join(&cases[0].file)).unwrap();
    let result = run(&request(&cases[0]), &table, &|| true);
    assert_eq!(result.outcome, Err(Failure::Cancelled));
    assert_eq!(result.logs.last().map(String::as_str), Some("🛑 중단됨."));
}

#[test]
fn only_one_data_sheet_is_used_regardless_of_guide_position() {
    use cpc::Period;
    use rust_xlsxwriter::Workbook;
    let path = std::env::temp_dir().join(format!("cpc-sheets-{}.xlsx", std::process::id()));
    let cases: Vec<Case> = serde_json::from_slice(&std::fs::read(fixtures().join("cases.json")).unwrap()).unwrap();
    let mut req = request(&cases[0]);
    req.taxable = false;
    req.periods = vec![Period { start_month: 1, end_month: 1, amount: 10_000 }];
    for tabs in [&["거래1", "거래2"][..], &["안내", "거래1"], &["거래1", "안내"]] {
        let mut book = Workbook::new();
        for tab in tabs {
            let ws = book.add_worksheet();
            ws.set_name(*tab).unwrap();
            if *tab == "안내" {
                ws.write_string(0, 0, "파일 안내").unwrap();
                ws.write_row(1, 0, ["예시 날짜", "예시 금액"]).unwrap();
            } else {
                ws.write_row(0, 0, ["거래일자", "결제금액"]).unwrap();
                ws.write_string(1, 0, if *tab == "거래1" { "2024-01-07" } else { "2024-01-13" }).unwrap();
                ws.write_number(1, 1, 10000).unwrap();
            }
        }
        book.save(&path).unwrap();
        let result = cpc::run_file(&req, &path, &|| false);
        if tabs.contains(&"거래2") {
            assert!(matches!(result.outcome, Err(Failure::Error(ref m)) if m.contains("거래1") && m.contains("거래2")));
        } else {
            let out = result.outcome.unwrap();
            assert_eq!((out.count, out.sum), (1, 10_000));
            assert_eq!((&out.rows[0][2], &out.rows[0][11]), (&OutCell::Int(7), &OutCell::Int(10_000)));
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_target_outside_the_queried_range_is_refused_but_an_idle_month_is_not() {
    use chrono::NaiveDate;
    use cpc::Period;
    use cpc::parse::Cell;
    let cases: Vec<Case> = serde_json::from_slice(&std::fs::read(fixtures().join("cases.json")).unwrap()).unwrap();
    let text = |s: &str| Cell::Text(s.into());
    let mut table = cpc::Table::from_grid(vec![
        vec![text("전표일자"), text("합계")],
        vec![text("2026-07-05"), Cell::Number(10_000.0)],
        vec![text("2026-08-05"), Cell::Number(10_000.0)],
    ]);
    let day = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
    let mut req = request(&cases[0]);
    let mut go = |covered, header, end_month| {
        table.period = header;
        req.covered = covered;
        req.periods = vec![Period { start_month: 7, end_month, amount: 300_000 }];
        run(&req, &table, &|| false).outcome
    };
    let third = Some((day(7, 1), day(9, 30)));
    for (covered, header) in [(third, None), (None, third)] {
        assert!(
            matches!(go(covered, header, 12), Err(Failure::Error(e)) if e.contains("7~12월") && e.contains("조회 범위"))
        );
        assert_eq!(go(covered, header, 9).unwrap().notes, ["거래가 없는 달: 9월"], "거래가 없다고 막지 않는다");
    }
    assert!(go(Some((day(7, 1), day(9, 29))), None, 9).is_err());
    let unsure = go(None, None, 12).unwrap().notes;
    assert!(unsure[0].contains("조회 범위 미확인") && unsure[1] == "거래가 없는 달: 9월, 10월, 11월, 12월");
}

#[test]
fn dates_without_an_original_amount_receive_nothing() {
    use cpc::Period;
    use cpc::parse::Cell;
    let cases: Vec<Case> = serde_json::from_slice(&std::fs::read(fixtures().join("cases.json")).unwrap()).unwrap();
    let mut req = request(&cases[0]);
    req.periods = vec![Period { start_month: 1, end_month: 12, amount: 300_000 }];
    let go = |amounts: &[(&str, Cell)]| {
        let mut grid = vec![vec![Cell::Text("전표일자".into()), Cell::Text("합계".into())]];
        grid.extend(amounts.iter().map(|(d, a)| vec![Cell::Text(d.to_string()), a.clone()]));
        run(&req, &cpc::Table::from_grid(grid), &|| false)
    };
    let zero =
        [("2024-03-04", Cell::Number(0.0)), ("2024-03-05", Cell::Empty), ("2024-03-06", Cell::Text("미정".into()))];
    assert!(matches!(go(&zero).outcome, Err(Failure::Error(e)) if e.starts_with("데이터 없음")));
    let mut mixed = zero.to_vec();
    mixed.extend([
        ("2024-03-07", Cell::Number(10_000.0)),
        ("2024-03-08", Cell::Number(5_000.0)),
        ("2024-03-08", Cell::Number(-5_000.0)),
    ]);
    let res = go(&mixed);
    assert!(res.logs.iter().any(|l| l.contains("없는 날짜 3일 제외")), "{:?}", res.logs);
    let out = res.outcome.unwrap();
    assert_eq!(out.sum, 300_000);
    assert_eq!(out.rows.iter().map(|r| r[2].clone()).collect::<Vec<_>>(), [OutCell::Int(7), OutCell::Int(8)]);
}
