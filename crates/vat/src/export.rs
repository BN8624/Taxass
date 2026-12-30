//! 처리 결과를 집계표·전자·종이·불공후보·거래상세·미분류·(구분요망)·검산 시트로 저장한다(원본 `tally/export.py`).
//!
//! 셀 위치·값·수식·서식·병합·열 너비·인쇄 설정을 원본과 같게 쓴다. 원본·사용자 문자열은 =로 시작해도 문자열로 쓴다.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use chrono::Datelike;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use rust_xlsxwriter::{
    Color, ExcelDateTime, Format, FormatAlign, FormatBorder, Formula, Workbook, Worksheet, XlsxError,
};

use crate::core::{
    CARD, CARD_CREDIT_LIMIT, CARD_EXEMPT, CARD_TAXABLE, CASH_EXEMPT, CASH_TAXABLE, CheckValue, Column, DEDUCTIBLE,
    DEEMED_BLOCKS, EXEMPT, Form, NONDEDUCTIBLE, PAYMENT, PURCHASE, ProcessingResult, Row, SALES, block_title,
};
use crate::profiles::{EXEMPT_PAYMENT, INPUT_CARD_EXEMPT, INPUT_COMMON, INPUT_DEEMED, ZERO_PAYMENT};

const MONEY_FORMAT: &str = "#,##0;-#,##0;\"-\"";
const NAVY: u32 = 0x1F4E78;
const GRAY_LINE: u32 = 0xBFBFBF;
const HEADER_FILL: u32 = 0xEDEDED;
const INPUT_FILL: u32 = 0xC6EFCE;
const SECTION_FILL: u32 = 0xDDEBF7;
const FONT: &str = "맑은 고딕";
const TABLE_MONEY_FORMAT: &str = "#,##0;[Red]-#,##0";
const TABLE_DATE_FORMAT: &str = "yyyy-mm-dd";
const TABLE_WRAP_FIELDS: [&str; 4] = ["item", "candidate_reason", "detail", "split_note"];
const TABLE_MONEY_FIELDS: [&str; 6] =
    ["supply_amount", "tax_amount", "total_amount", "expected", "actual", "difference"];
const TABLE_WIDE_FIELDS: [&str; 5] = ["vendor", "item", "candidate_reason", "detail", "split_note"];
const TABLE_ALERT_FILL: u32 = 0xF4CCCC;

fn fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "tax" => &["count", "supply", "tax"],
        "exempt" => &["count", "supply"],
        _ => &["total"],
    }
}

fn letter(i: usize) -> String {
    let mut n = i;
    let mut s = Vec::new();
    while n > 0 {
        let r = (n - 1) % 26;
        s.push(b'A' + r as u8);
        n = (n - 1) / 26;
    }
    s.reverse();
    String::from_utf8(s).expect("ASCII")
}

/// openpyxl이 쓰는 너비 값이 그대로 저장되도록 rust_xlsxwriter의 여백 보정을 되돌린다(정수 너비).
fn set_width(ws: &mut Worksheet, col: usize, width: f64) -> Result<(), XlsxError> {
    ws.set_column_width((col - 1) as u16, width - 5.0 / 7.0)?;
    Ok(())
}

#[derive(Debug, Clone)]
enum V {
    Blank,
    Num(f64),
    Text(String),
    Formula(String),
    Date(chrono::NaiveDate),
}

fn dec(d: Decimal) -> V {
    V::Num(d.to_f64().unwrap_or(0.0))
}

fn check_value(v: &CheckValue) -> V {
    match v {
        CheckValue::Empty => V::Blank,
        CheckValue::Int(i) => V::Num(*i as f64),
        CheckValue::Dec(d) => dec(*d),
        CheckValue::Text(s) if s.is_empty() => V::Blank,
        CheckValue::Text(s) => V::Text(s.clone()),
    }
}

fn write(ws: &mut Worksheet, row: usize, col: usize, v: &V, f: &Format) -> Result<(), XlsxError> {
    let (r, c) = ((row - 1) as u32, (col - 1) as u16);
    match v {
        V::Blank => ws.write_blank(r, c, f)?,
        V::Num(n) => ws.write_number_with_format(r, c, *n, f)?,
        V::Text(s) if s.is_empty() => ws.write_blank(r, c, f)?,
        V::Text(s) => ws.write_string_with_format(r, c, s, f)?,
        V::Formula(s) => ws.write_formula_with_format(r, c, Formula::new(s), f)?,
        V::Date(d) => {
            let dt = ExcelDateTime::from_ymd(d.year() as u16, d.month() as u8, d.day() as u8)?;
            ws.write_datetime_with_format(r, c, &dt, f)?
        }
    };
    Ok(())
}

/// 집계표·전자·종이 시트의 셀 서식(원본 `_style`)
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
struct Style {
    bold: bool,
    fill: Option<u32>,
    number: bool,
}

fn style_format(s: Style) -> Format {
    let mut f = Format::new()
        .set_font_name(FONT)
        .set_font_size(10)
        .set_border(FormatBorder::Thin)
        .set_border_color(Color::RGB(GRAY_LINE));
    if s.bold {
        f = f.set_bold();
    }
    if let Some(fill) = s.fill {
        f = f.set_background_color(Color::RGB(fill));
    }
    if s.number {
        f.set_num_format(MONEY_FORMAT).set_align(FormatAlign::Right).set_align(FormatAlign::VerticalCenter)
    } else {
        f.set_align(FormatAlign::Center).set_align(FormatAlign::VerticalCenter).set_text_wrap()
    }
}

/// 셀을 쓸 때마다 위치를 기록하는 시트(원본 `_Sheet`)
struct Out<'a> {
    ws: &'a mut Worksheet,
    money_columns: BTreeSet<usize>,
    count_columns: BTreeSet<usize>,
    last_row: usize,
    last_column: usize,
}

impl<'a> Out<'a> {
    fn new(ws: &'a mut Worksheet) -> Self {
        Self { ws, money_columns: BTreeSet::new(), count_columns: BTreeSet::new(), last_row: 1, last_column: 1 }
    }

    fn put(&mut self, row: usize, col: usize, v: V, s: Style, count: bool) -> Result<(), XlsxError> {
        write(self.ws, row, col, &v, &style_format(s))?;
        if s.number {
            if count {
                self.count_columns.insert(col);
            } else {
                self.money_columns.insert(col);
            }
        }
        self.last_row = self.last_row.max(row);
        self.last_column = self.last_column.max(col);
        Ok(())
    }

    fn text(&mut self, row: usize, col: usize, text: &str, bold: bool, fill: Option<u32>) -> Result<(), XlsxError> {
        self.put(row, col, V::Text(text.to_string()), Style { bold, fill, number: false }, false)
    }

    fn merge(&mut self, row: usize, c1: usize, c2: usize, text: &str, s: Style) -> Result<(), XlsxError> {
        self.ws.merge_range(
            (row - 1) as u32,
            (c1 - 1) as u16,
            (row - 1) as u32,
            (c2 - 1) as u16,
            text,
            &style_format(s),
        )?;
        Ok(())
    }

    fn set_widths(&mut self, label_column: Option<usize>) -> Result<(), XlsxError> {
        set_width(self.ws, 1, 7.0)?;
        for c in 2..=self.last_column {
            let w = if Some(c) == label_column {
                24.0
            } else if self.money_columns.contains(&c) {
                13.0
            } else if self.count_columns.contains(&c) {
                6.0
            } else {
                3.0
            };
            set_width(self.ws, c, w)?;
        }
        Ok(())
    }
}

fn month_label(month: &str) -> String {
    format!("{}월", month[5..].parse::<u32>().unwrap_or(0))
}

/// 집계표에 보이는 열 제목. 계산과 거래상세는 열 이름(`Column::label`)을 그대로 쓴다. [VAT-D03]
fn heading<'a>(form: Form, block: &str, label: &'a str) -> &'a str {
    if form == Form::Classic {
        return label;
    }
    match (block, label) {
        (PURCHASE, "계") => "매입 과세 계",
        (CARD_TAXABLE, "계") => "매입 카과 계",
        (CASH_TAXABLE, "계") => "현과 계",
        (EXEMPT, "면세 계") => "매입 면세 계",
        (CARD_EXEMPT, "계") => "매입 카면 계",
        (CASH_EXEMPT, "계") => "현면 계",
        (SALES, "계") => "매출 과세 계",
        (SALES, "면세") => "매출 면세 계",
        _ => label,
    }
}

/// (열, 값 종류) → 계 셀 주소
type Refs = HashMap<(String, String), String>;

/// 블록 하나를 그리고 계 셀 주소와 오른쪽 끝 열을 돌려준다(원본 `_render_block`).
#[allow(clippy::too_many_arguments)]
fn render_block(
    out: &mut Out<'_>,
    top: usize,
    left: usize,
    title: Option<&str>,
    columns: &[Column],
    heading_of: &dyn Fn(&str) -> String,
    value_of: &dyn Fn(&str, &str, &str) -> V,
    months: &[String],
) -> Result<(Refs, usize), XlsxError> {
    let header = Style { bold: true, fill: Some(HEADER_FILL), number: false };
    let mut positions: HashMap<&str, usize> = HashMap::new();
    let mut column = left;
    for spec in columns {
        positions.insert(spec.label.as_str(), column);
        column += fields(spec.kind).len();
    }
    let right = column - 1;
    if let Some(t) = title {
        out.text(top, 1, t, true, Some(HEADER_FILL))?;
    }
    for spec in columns {
        let start = positions[spec.label.as_str()];
        let width = fields(spec.kind).len();
        if width > 1 {
            out.merge(top, start, start + width - 1, &heading_of(&spec.label), header)?;
            // 원본은 머리글 칸을 모두 쓴 뒤 병합한다(인쇄 범위 계산에 들어간다).
            out.last_row = out.last_row.max(top);
            out.last_column = out.last_column.max(start + width - 1);
        } else {
            out.text(top, start, &heading_of(&spec.label), true, Some(HEADER_FILL))?;
        }
    }
    let (first, last) = (top + 1, top + months.len());
    for (index, month) in months.iter().enumerate() {
        let row = first + index;
        if title.is_some() {
            out.text(row, 1, &month_label(month), false, None)?;
        }
        for spec in columns {
            for (offset, field) in fields(spec.kind).iter().enumerate() {
                let target = positions[spec.label.as_str()] + offset;
                let value = if spec.sum_of.is_empty() {
                    value_of(&spec.label, month, field)
                } else {
                    let field_index = fields(spec.kind).iter().position(|f| f == field).expect("값 종류");
                    let parts: Vec<String> = spec
                        .sum_of
                        .iter()
                        .filter_map(|l| positions.get(l.as_str()))
                        .map(|p| format!("{}{row}", letter(p + field_index)))
                        .collect();
                    if parts.is_empty() { V::Num(0.0) } else { V::Formula(format!("={}", parts.join("+"))) }
                };
                out.put(row, target, value, Style { number: true, ..Style::default() }, *field == "count")?;
            }
        }
    }
    let total_row = last + 1;
    if title.is_some() {
        out.text(total_row, 1, "계", true, Some(HEADER_FILL))?;
    }
    let mut refs = Refs::new();
    for spec in columns {
        for (offset, field) in fields(spec.kind).iter().enumerate() {
            let target = positions[spec.label.as_str()] + offset;
            let l = letter(target);
            let formula =
                if months.is_empty() { V::Num(0.0) } else { V::Formula(format!("=SUM({l}{first}:{l}{last})")) };
            out.put(
                total_row,
                target,
                formula,
                Style { bold: true, fill: Some(HEADER_FILL), number: true },
                *field == "count",
            )?;
            refs.insert((spec.label.clone(), field.to_string()), format!("{l}{total_row}"));
        }
    }
    Ok((refs, right))
}

fn cell_lookup<'a>(
    cells: &'a BTreeMap<(String, String, String), crate::core::Agg>,
    block: &'a str,
) -> impl Fn(&str, &str, &str) -> V + 'a {
    move |label, month, field| match cells.get(&(block.to_string(), label.to_string(), month.to_string())) {
        None => V::Num(0.0),
        Some(a) => dec(a.field(field)),
    }
}

const DEDUCTIBLE_HEADING: &str = "그 밖의 공제매입 계(카과+현과)";

pub(crate) const PRIOR_CARD_CREDIT: &str = "올해 이미 받은 카드공제";

/// 요약 블록의 행: (키, 표시, 종류). `limited`가 거짓이면 카드공제 연 한도가 없던 예전 결과의 틀이다.
/// 한도 행은 맨 아래에 붙인다: 위 행 번호가 그대로라 예전 결과 읽기와 원본 셀 비교가 이어진다.
pub(crate) fn summary_rows(result: &ProcessingResult, limited: bool) -> Vec<(&'static str, String, &'static str)> {
    let p = &result.profile;
    let mut rows: Vec<(&'static str, String, &'static str)> = vec![("section", "매입".into(), "")];
    rows.extend([
        ("general", "일반".into(), "formula"),
        ("fixed", "고정".into(), "formula"),
        ("invoice", "세금계산서 계".into(), "formula"),
        ("card", "카드".into(), "formula"),
    ]);
    if p.has_input(INPUT_DEEMED) {
        rows.push(("deemed", "의제".into(), "prefill_supply"));
    }
    rows.extend([("nondeductible", "불공".into(), "formula"), ("extra_nondeductible", "추가 불공".into(), "input2")]);
    if p.has_input(INPUT_COMMON) {
        rows.push(("common", INPUT_COMMON.into(), "input2"));
    }
    rows.extend([("purchase", "매입계".into(), "formula"), ("section", "매출".into(), "")]);
    rows.extend([("sales_invoice", "세금계산서".into(), "formula"), ("zero_rated", "영세".into(), "formula")]);
    // Like a dynamic ledger column, only add this line when the period contains a zero-rated payment.
    // This keeps existing saved forms and all ordinary ledgers cell-for-cell compatible.
    if result
        .layout
        .iter()
        .any(|(b, cols)| *b == PAYMENT && cols.iter().any(|c| ZERO_PAYMENT.contains(&c.label.as_str())))
    {
        rows.push(("zero_other", "기타 영세".into(), "formula"));
    }
    if p.has_input(INPUT_CARD_EXEMPT) {
        rows.push(("card_exempt", format!("{INPUT_CARD_EXEMPT}(합계금액)"), "input1"));
    }
    rows.extend([
        ("card_out", "카드외".into(), "formula"),
        ("other", "기타(건별)".into(), "formula"),
        ("taxable", "과세계".into(), "formula"),
        ("exempt_invoice", "면세 계산서".into(), "formula"),
        ("exempt_payment", "면세 결제".into(), "formula"),
        ("exempt", "면세계".into(), "formula"),
        ("total_sales", "총매출".into(), "formula"),
        ("section", "납부".into(), ""),
        ("payable", "납부(환급)세액".into(), "formula"),
        (
            "card_deduction",
            if result.settings.card_deduction_eligible { "카드공제" } else { "카드공제(비대상)" }.into(),
            "formula",
        ),
    ]);
    if p.taxi_relief {
        rows.push(("taxi_relief", "택시 경감세액".into(), "prefill_tax"));
    }
    rows.extend([
        ("relief", "경감·공제세액".into(), "input_tax"),
        ("prior_refund", "예정 미환급세액".into(), "input_tax"),
        ("prior_notice", "예정 고지세액".into(), "input_tax"),
        ("buyer_paid", "매입자 납부특례 기납부세액".into(), "input_tax"),
        ("penalty", "가산세".into(), "input_tax"),
        ("final", "차감 납부할 세액".into(), "formula"),
    ]);
    if p.taxi_relief {
        rows.extend([
            ("section", "택시 경감 배분".into(), ""),
            ("taxi_drivers", "운수종사자 지급(90%)".into(), "formula"),
            ("taxi_reduction", "감차 보상(5%)".into(), "formula"),
            ("taxi_welfare", "운수종사자 복지(4%)".into(), "formula"),
        ]);
    }
    if limited && result.settings.card_deduction_eligible {
        rows.extend([
            ("section", "카드공제 연 1,000만원 한도".into(), ""),
            ("prior_card_credit", PRIOR_CARD_CREDIT.into(), "input_tax"),
        ]);
    }
    rows
}

pub(crate) fn green_columns(kind: &str) -> [bool; 2] {
    [
        matches!(kind, "input1" | "input2" | "prefill_supply"),
        matches!(kind, "input2" | "input_tax" | "prefill_supply" | "prefill_tax"),
    ]
}

fn zero_purchase_ref<'a>(form: Form, refs: &'a HashMap<&str, Refs>) -> Option<&'a String> {
    if form == Form::Classic {
        return None;
    }
    refs.get(EXEMPT)?.get(&("영세".to_string(), "supply".to_string()))
}

fn render_summary(
    out: &mut Out<'_>,
    top: usize,
    left: usize,
    result: &ProcessingResult,
    refs: &HashMap<&str, Refs>,
    limited: bool,
) -> Result<(), XlsxError> {
    let (label_column, supply_column, tax_column) = (left, left + 1, left + 2);
    let (sl, tl) = (letter(supply_column), letter(tax_column));
    out.text(top, label_column, "요약", true, Some(HEADER_FILL))?;
    out.text(top, supply_column, "공급가액", true, Some(HEADER_FILL))?;
    out.text(top, tax_column, "세액", true, Some(HEADER_FILL))?;
    let specs = summary_rows(result, limited);
    let mut row_of: HashMap<&str, usize> = HashMap::new();
    for (offset, (key, _, _)) in specs.iter().enumerate() {
        if *key != "section" {
            row_of.insert(key, top + offset + 1);
        }
    }
    let r = |block: &str, label: &str, field: &str| -> String {
        refs.get(block)
            .and_then(|m| m.get(&(label.to_string(), field.to_string())))
            .cloned()
            .unwrap_or_else(|| "0".into())
    };
    let s = |key: &str| row_of.get(key).map_or("0".to_string(), |row| format!("{sl}{row}"));
    let t = |key: &str| row_of.get(key).map_or("0".to_string(), |row| format!("{tl}{row}"));
    let payment_taxable = r(PAYMENT, "과세 계", "total");
    let card_base = format!("({payment_taxable}-{})", s("card_exempt"));
    let mut exempt_payment_refs: Vec<String> = EXEMPT_PAYMENT
        .iter()
        .filter(|l| refs.get(PAYMENT).is_some_and(|m| m.contains_key(&(l.to_string(), "total".to_string()))))
        .map(|l| r(PAYMENT, l, "total"))
        .collect();
    exempt_payment_refs.push(s("card_exempt"));
    let f = |text: String| Some(V::Formula(text));
    let formulas = |key: &str| -> (Option<V>, Option<V>) {
        match key {
            "general" => {
                (f(format!("={}-{}", s("invoice"), s("fixed"))), f(format!("={}-{}", t("invoice"), t("fixed"))))
            }
            "fixed" => {
                (f(format!("={}", r(PURCHASE, "고정", "supply"))), f(format!("={}", r(PURCHASE, "고정", "tax"))))
            }
            // 영세율 매입이 없으면 전에 저장한 결과와 같은 수식이어야 신고서 대조가 읽는다. [VAT-D08]
            "invoice" => {
                let taxed = r(PURCHASE, "계", "supply");
                match zero_purchase_ref(result.form, refs) {
                    Some(zero) => (f(format!("={taxed}+{zero}")), f(format!("=ROUNDDOWN({taxed}*0.1,0)"))),
                    None => (f(format!("={taxed}")), f(format!("=ROUNDDOWN({}*0.1,0)", s("invoice")))),
                }
            }
            "card" => {
                let (block, label) = match result.form {
                    Form::Current => (DEDUCTIBLE, DEDUCTIBLE_HEADING),
                    Form::Classic => (CARD, "공제 계"),
                };
                (f(format!("={}", r(block, label, "supply"))), f(format!("={}", r(block, label, "tax"))))
            }
            "deemed" if !result.profile.fills_deemed => (None, None),
            "deemed" => {
                let parts: Vec<String> = DEEMED_BLOCKS
                    .iter()
                    .filter(|b| refs.contains_key(**b))
                    .map(|b| r(b, result.profile.exempt_label, "supply"))
                    .collect();
                (f(format!("={}", parts.join("+"))), None)
            }
            "nondeductible" => (
                f(format!("={}", r(NONDEDUCTIBLE, "불공", "supply"))),
                f(format!("={}", r(NONDEDUCTIBLE, "불공", "tax"))),
            ),
            "purchase" => (
                f(format!(
                    "={}+{}+{}-{}-{}-{}",
                    s("invoice"),
                    s("card"),
                    s("deemed"),
                    s("nondeductible"),
                    s("extra_nondeductible"),
                    s("common")
                )),
                f(format!(
                    "={}+{}+{}-{}-{}-{}",
                    t("invoice"),
                    t("card"),
                    t("deemed"),
                    t("nondeductible"),
                    t("extra_nondeductible"),
                    t("common")
                )),
            ),
            "sales_invoice" => {
                (f(format!("={}", r(SALES, "계", "supply"))), f(format!("=ROUNDDOWN({}*0.1,0)", s("sales_invoice"))))
            }
            "zero_rated" => (f(format!("={}", r(SALES, "영세", "supply"))), Some(V::Num(0.0))),
            "zero_other" => (
                f(format!("={}+{}", r(PAYMENT, ZERO_PAYMENT[0], "total"), r(PAYMENT, ZERO_PAYMENT[1], "total"))),
                Some(V::Num(0.0)),
            ),
            "card_out" => (f(format!("=ROUNDUP({card_base}/1.1,0)")), f(format!("={card_base}-{}", s("card_out")))),
            "other" => {
                let cash = r(PAYMENT, "현금", "total");
                (f(format!("=ROUNDUP({cash}/1.1,0)")), f(format!("={cash}-{}", s("other"))))
            }
            "taxable" => {
                let keys = ["sales_invoice", "zero_rated", "zero_other", "card_out", "other"];
                let present: Vec<_> = keys.into_iter().filter(|k| row_of.contains_key(k)).collect();
                (
                    f(format!("={}", present.iter().map(|k| s(k)).collect::<Vec<_>>().join("+"))),
                    f(format!("={}", present.iter().map(|k| t(k)).collect::<Vec<_>>().join("+"))),
                )
            }
            "exempt_invoice" => (f(format!("={}", r(SALES, "면세", "supply"))), None),
            "exempt_payment" => (f(format!("={}", exempt_payment_refs.join("+"))), None),
            "exempt" => (f(format!("={}+{}", s("exempt_invoice"), s("exempt_payment"))), None),
            "total_sales" => (f(format!("={}+{}", s("taxable"), s("exempt"))), None),
            "payable" => (None, f(format!("={}-{}", t("taxable"), t("purchase")))),
            "card_deduction" => (
                None,
                if row_of.contains_key("prior_card_credit") {
                    f(format!(
                        "=MAX(0,MIN(MIN(ROUNDDOWN({card_base}*13/1000,0),{}),{CARD_CREDIT_LIMIT}-{}))",
                        t("payable"),
                        t("prior_card_credit")
                    ))
                } else if result.settings.card_deduction_eligible {
                    f(format!("=MAX(0,MIN(ROUNDDOWN({card_base}*13/1000,0),{}))", t("payable")))
                } else {
                    Some(V::Num(0.0))
                },
            ),
            "taxi_relief" => (None, f(format!("=MAX(0,ROUNDDOWN({}*0.99,0))", t("payable")))),
            "final" => {
                let mut text = format!("={}", t("payable"));
                for key in ["card_deduction", "taxi_relief", "relief", "prior_refund", "prior_notice", "buyer_paid"] {
                    if row_of.contains_key(key) {
                        text.push_str(&format!("-{}", t(key)));
                    }
                }
                text.push_str(&format!("+{}", t("penalty")));
                (None, f(text))
            }
            "taxi_drivers" => (None, f(format!("=MAX(0,ROUNDUP({}*0.9,0))", t("payable")))),
            "taxi_reduction" => (None, f(format!("=MAX(0,ROUNDDOWN({}*0.05,0))", t("payable")))),
            "taxi_welfare" => (None, f(format!("=MAX(0,ROUNDDOWN({}*0.04,0))", t("payable")))),
            _ => (None, None),
        }
    };
    for (offset, (key, label, kind)) in specs.iter().enumerate() {
        let row = top + offset + 1;
        if *key == "section" {
            for column in [label_column, supply_column, tax_column] {
                let v = if column == label_column { V::Text(label.clone()) } else { V::Blank };
                out.put(row, column, v, Style { bold: true, fill: Some(SECTION_FILL), number: false }, false)?;
            }
            continue;
        }
        let bold = ["purchase", "taxable", "final", "payable"].contains(key);
        out.text(row, label_column, label, bold, None)?;
        let (supply, tax) =
            if *kind == "formula" || kind.starts_with("prefill") { formulas(key) } else { (None, None) };
        let [supply_fill, tax_fill] = green_columns(kind).map(|green| green.then_some(INPUT_FILL));
        out.put(
            row,
            supply_column,
            supply.unwrap_or(V::Blank),
            Style { bold: false, fill: supply_fill, number: true },
            false,
        )?;
        out.put(row, tax_column, tax.unwrap_or(V::Blank), Style { bold: false, fill: tax_fill, number: true }, false)?;
    }
    Ok(())
}

fn summary_sheet(ws: &mut Worksheet, result: &ProcessingResult, limited: bool) -> Result<(), XlsxError> {
    ws.set_name("집계표")?;
    let months = result.period.map(|p| p.months()).unwrap_or_default();
    let mut out = Out::new(ws);
    out.text(1, 1, "상호", true, Some(HEADER_FILL))?;
    let bold = Style { bold: true, fill: None, number: false };
    let period_label = result.period.map(|p| p.label()).unwrap_or_else(|| "과세기간 없음".into());
    for (c1, text) in [
        (2, result.settings.name.clone()),
        (5, period_label),
        (8, format!("업종 {}", result.profile.name)),
        (11, "부가세 집계표".to_string()),
    ] {
        out.merge(1, c1, c1 + 2, &text, bold)?;
        out.last_column = out.last_column.max(c1);
    }

    let mut refs: HashMap<&str, Refs> = HashMap::new();
    let mut row = 3;
    let mut right_edge = 13;
    let blocks: &[&str] = match result.form {
        Form::Current => &[PURCHASE, CARD_TAXABLE, CASH_TAXABLE, EXEMPT, CARD_EXEMPT, CASH_EXEMPT, SALES, PAYMENT],
        Form::Classic => &[PURCHASE, EXEMPT, CARD, SALES, PAYMENT],
    };
    let mut taxable_right = 0;
    for &block in blocks {
        let Some(columns) = result.layout_of(block) else { continue };
        let lookup = cell_lookup(&result.cells, block);
        let heading_of = |label: &str| heading(result.form, block, label).to_string();
        let (r, mut right) =
            render_block(&mut out, row, 2, Some(block_title(block)), columns, &heading_of, &lookup, &months)?;
        refs.insert(block, r);
        if [PURCHASE, CARD_TAXABLE, CASH_TAXABLE].contains(&block) {
            taxable_right = taxable_right.max(right);
        }
        if block == EXEMPT {
            // 새 모양은 불공과 공제매입 계(여섯 칸)를 과세 매입 표의 오른쪽 끝에 맞춘다.
            let left = match result.form {
                Form::Current => (right + 2).max((taxable_right + 1).saturating_sub(6)),
                Form::Classic => right + 2,
            };
            let nd_lookup = cell_lookup(&result.cells, NONDEDUCTIBLE);
            let nd_cols = result.layout_of(NONDEDUCTIBLE).expect("불공 블록");
            let same = |label: &str| label.to_string();
            let (r, right2) = render_block(&mut out, row, left, None, nd_cols, &same, &nd_lookup, &months)?;
            refs.insert(NONDEDUCTIBLE, r);
            right = right2;
            if result.form == Form::Current {
                // 월 줄은 카과·현과 계의 같은 달 칸을 더한다. 계 칸 주소(refs)에서 달 수만큼 올라간 줄이다.
                let monthly = |_: &str, month: &str, field: &str| -> V {
                    let up = months.len() - months.iter().position(|m| m == month).expect("기간의 달");
                    let parts: Vec<String> = [CARD_TAXABLE, CASH_TAXABLE]
                        .iter()
                        .map(|b| {
                            let total = &refs[b][&("계".to_string(), field.to_string())];
                            let digits = total.find(|c: char| c.is_ascii_digit()).expect("셀 주소");
                            let line: usize = total[digits..].parse().expect("셀 행");
                            format!("{}{}", &total[..digits], line - up)
                        })
                        .collect();
                    V::Formula(format!("={}", parts.join("+")))
                };
                let column = [Column { label: DEDUCTIBLE_HEADING.into(), kind: "tax", sum_of: vec![], extra: false }];
                let (r, right3) = render_block(&mut out, row, right + 1, None, &column, &same, &monthly, &months)?;
                refs.insert(DEDUCTIBLE, r);
                right = right3;
            }
        }
        right_edge = right_edge.max(right);
        row += months.len() + 3;
    }
    let summary_left = right_edge + 2;
    render_summary(&mut out, 3, summary_left, result, &refs, limited)?;
    out.set_widths(Some(summary_left))?;
    let (last_row, last_column) = (out.last_row, out.last_column);
    ws.set_screen_gridlines(false);
    ws.set_freeze_panes(2, 1)?;
    ws.set_landscape();
    ws.set_paper_size(9);
    ws.set_print_fit_to_pages(1, 0);
    ws.set_margins(0.3, 0.3, 0.3, 0.3, 0.5, 0.5);
    ws.set_print_area(0, 0, (last_row - 1) as u32, (last_column - 1) as u16)?;
    Ok(())
}

fn electronic_sheet(ws: &mut Worksheet, result: &ProcessingResult) -> Result<(), XlsxError> {
    ws.set_name("전자·종이")?;
    ws.set_margins(0.75, 0.75, 1.0, 1.0, 0.5, 0.5);
    let mut out = Out::new(ws);
    out.text(1, 1, "전자·종이 구분", true, Some(HEADER_FILL))?;
    if !result.rows.iter().any(|r| !r.t.electronic.is_empty()) {
        out.text(3, 1, "원장에 전자세금 열이 없어 전자·종이를 구분하지 않았습니다.", false, None)?;
        set_width(out.ws, 1, 60.0)?;
        return Ok(());
    }
    let mut cells: BTreeMap<(String, String, String), crate::core::Agg> = BTreeMap::new();
    for r in &result.rows {
        let wanted =
            r.in_period && (r.block == PURCHASE || (r.block == EXEMPT && r.column != "영세") || r.block == SALES);
        if wanted {
            let a = cells
                .entry((r.block.to_string(), format!("{} {}", r.column, r.t.electronic), r.t.month.clone()))
                .or_default();
            a.count += r.count;
            a.supply += r.t.supply_amount;
            a.tax += r.t.tax_amount;
            a.total += r.t.total_amount;
        }
    }
    let months = result.period.map(|p| p.months()).unwrap_or_default();
    let mut row = 3;
    for (block, title) in
        [(PURCHASE, "매입 세금계산서"), (EXEMPT, "면세 계산서 매입"), (SALES, "매출 세금계산서·계산서")]
    {
        let mut columns = Vec::new();
        for spec in result.layout_of(block).map(Vec::as_slice).unwrap_or(&[]) {
            if !spec.sum_of.is_empty() || (spec.label == "영세" && block == EXEMPT) {
                continue;
            }
            for e in ["전자", "종이"] {
                columns.push(Column {
                    label: format!("{} {e}", spec.label),
                    kind: spec.kind,
                    sum_of: vec![],
                    extra: false,
                });
            }
        }
        let lookup = cell_lookup(&cells, block);
        render_block(&mut out, row, 2, Some(title), &columns, &|label| label.to_string(), &lookup, &months)?;
        row += months.len() + 3;
    }
    out.set_widths(None)?;
    let (last_row, last_column) = (out.last_row, out.last_column);
    ws.set_screen_gridlines(false);
    ws.set_landscape();
    ws.set_print_fit_to_pages(1, 0);
    ws.set_print_area(0, 0, (last_row - 1) as u32, (last_column - 1) as u16)?;
    Ok(())
}

fn row_value(r: &Row, field: &str) -> V {
    let t = &r.t;
    let text = |s: &str| V::Text(s.to_string());
    match field {
        "row_id" => text(&t.row_id),
        "sheet" => text(&t.sheet),
        "source_row" => V::Num(t.source_row as f64),
        "date" => V::Date(t.date),
        "division" => text(&t.division),
        "month" => text(&t.month),
        "period_state" => text(if r.in_period { "포함" } else { "제외" }),
        "vendor" => text(&t.vendor),
        "item" => text(&t.item),
        "card_company" => text(&t.card_company),
        "card_number" => text(&t.card_number),
        "supply_amount" => dec(t.supply_amount),
        "tax_amount" => dec(t.tax_amount),
        "total_amount" => dec(t.total_amount),
        "account_code" => text(&t.account_code),
        "account_name" => text(&t.account_name),
        "original_type" => text(&t.original_type),
        "electronic" => text(&t.electronic),
        "block_title" => text(block_title(r.block)),
        "column" => text(&r.column),
        "candidate_reason" => text(&r.candidate_reason),
        "split_note" => text(&t.split_note),
        _ => V::Blank,
    }
}

fn table_sheet(
    ws: &mut Worksheet,
    name: &str,
    title: &str,
    headers: &[(&str, &str)],
    records: &[Vec<(String, V)>],
    alert_column: Option<&str>,
) -> Result<(), XlsxError> {
    ws.set_name(name)?;
    ws.set_margins(0.75, 0.75, 1.0, 1.0, 0.5, 0.5);
    let n = headers.len();
    let title_format = Format::new()
        .set_font_name(FONT)
        .set_font_size(16)
        .set_bold()
        .set_font_color(Color::RGB(0xFFFFFF))
        .set_background_color(Color::RGB(NAVY))
        .set_align(FormatAlign::Center)
        .set_align(FormatAlign::VerticalCenter);
    ws.merge_range(0, 0, 0, (n - 1) as u16, title, &title_format)?;
    ws.set_row_height(0, 30)?;
    let header_format = Format::new()
        .set_font_name(FONT)
        .set_bold()
        .set_font_color(Color::RGB(0xFFFFFF))
        .set_background_color(Color::RGB(NAVY))
        .set_align(FormatAlign::Center)
        .set_align(FormatAlign::VerticalCenter)
        .set_text_wrap();
    for (c, (_, label)) in headers.iter().enumerate() {
        ws.write_string_with_format(2, c as u16, *label, &header_format)?;
    }
    for (i, record) in records.iter().enumerate() {
        let row = i + 4;
        let alert = alert_column.is_some_and(|col| {
            record
                .iter()
                .any(|(k, v)| k == col && matches!(v, V::Text(s) if s == "실패" || s == "확인 필요" || s == "미분류"))
        });
        for (c, (field, _)) in headers.iter().enumerate() {
            let value = record.iter().find(|(k, _)| k == field).map(|(_, v)| v.clone()).unwrap_or(V::Blank);
            let mut f =
                Format::new().set_border_bottom(FormatBorder::Thin).set_border_bottom_color(Color::RGB(GRAY_LINE));
            f = f.set_align(FormatAlign::Top);
            if TABLE_WRAP_FIELDS.contains(field) {
                f = f.set_text_wrap();
            }
            if TABLE_MONEY_FIELDS.contains(field) {
                f = f.set_num_format(TABLE_MONEY_FORMAT);
            } else if *field == "date" && matches!(value, V::Date(_)) {
                f = f.set_num_format(TABLE_DATE_FORMAT);
            }
            if alert {
                f = f.set_background_color(Color::RGB(TABLE_ALERT_FILL));
            }
            write(ws, row, c + 1, &value, &f)?;
        }
    }
    ws.set_freeze_panes(3, 0)?;
    ws.autofilter(2, 0, (3 + records.len()).max(3) as u32 - 1, (n - 1) as u16)?;
    ws.set_screen_gridlines(false);
    for (i, (field, label)) in headers.iter().enumerate() {
        let mut width = (label.chars().count() * 2 + 4).clamp(12, 42) as f64;
        if TABLE_WIDE_FIELDS.contains(field) {
            width = if *field == "vendor" || *field == "item" { 28.0 } else { 36.0 };
        }
        set_width(ws, i + 1, width)?;
    }
    Ok(())
}

/// 마지막 열(복수거래 계정)은 새 모양에만 있다.
const DETAIL_HEADERS: [(&str, &str); 22] = [
    ("row_id", "원본 행 ID"),
    ("sheet", "원본 시트"),
    ("source_row", "원본 행"),
    ("date", "전표일자"),
    ("division", "매입·매출"),
    ("month", "월"),
    ("period_state", "과세기간"),
    ("vendor", "거래처"),
    ("item", "품명"),
    ("card_company", "카드사"),
    ("card_number", "카드번호"),
    ("supply_amount", "공급가액"),
    ("tax_amount", "세액"),
    ("total_amount", "합계금액"),
    ("account_code", "계정코드"),
    ("account_name", "계정과목"),
    ("original_type", "원본 유형"),
    ("electronic", "전자"),
    ("block_title", "집계 블록"),
    ("column", "집계 열"),
    ("candidate_reason", "불공 후보 근거"),
    ("split_note", crate::parse::SPLIT_COLUMN),
];

pub fn detail_headers(form: Form) -> &'static [(&'static str, &'static str)] {
    match form {
        Form::Current => &DETAIL_HEADERS,
        Form::Classic => &DETAIL_HEADERS[..DETAIL_HEADERS.len() - 1],
    }
}

const CANDIDATE_HEADERS: [(&str, &str); 10] = [
    ("row_id", "원본 행 ID"),
    ("date", "전표일자"),
    ("vendor", "거래처"),
    ("item", "품명"),
    ("account_code", "계정코드"),
    ("account_name", "계정과목"),
    ("original_type", "원본 유형"),
    ("supply_amount", "공급가액"),
    ("tax_amount", "세액"),
    ("candidate_reason", "후보 근거"),
];

const VALIDATION_HEADERS: [(&str, &str); 6] = [
    ("check", "검산 항목"),
    ("status", "상태"),
    ("expected", "기대값"),
    ("actual", "결과값"),
    ("difference", "차이"),
    ("detail", "확인 사항"),
];

fn row_records(result: &ProcessingResult, indexes: &[usize], headers: &[(&str, &str)]) -> Vec<Vec<(String, V)>> {
    indexes
        .iter()
        .map(|&i| headers.iter().map(|(f, _)| (f.to_string(), row_value(&result.rows[i], f))).collect())
        .collect()
}

pub fn workbook(result: &ProcessingResult) -> Result<Workbook, XlsxError> {
    build_workbook(result, true)
}

/// 카드공제 연 한도를 넣기 전에 저장한 결과와 같은 파일(예전 파일 읽기 시험용).
#[cfg(test)]
pub(crate) fn workbook_without_limit(result: &ProcessingResult) -> Result<Vec<u8>, XlsxError> {
    build_workbook(result, false)?.save_to_buffer()
}

fn build_workbook(result: &ProcessingResult, limited: bool) -> Result<Workbook, XlsxError> {
    let detail = detail_headers(result.form);
    let mut wb = Workbook::new();
    summary_sheet(wb.add_worksheet(), result, limited)?;
    electronic_sheet(wb.add_worksheet(), result)?;
    table_sheet(
        wb.add_worksheet(),
        "불공후보",
        "불공 후보 · 판정 없이 참고용",
        &CANDIDATE_HEADERS,
        &row_records(result, &result.candidates, &CANDIDATE_HEADERS),
        None,
    )?;
    let all: Vec<usize> = (0..result.rows.len()).collect();
    table_sheet(
        wb.add_worksheet(),
        "거래상세",
        "원본 상세 거래 및 집계 위치",
        detail,
        &row_records(result, &all, detail),
        None,
    )?;
    table_sheet(
        wb.add_worksheet(),
        "미분류",
        "계정 미분류 거래",
        detail,
        &row_records(result, &result.unclassified, detail),
        None,
    )?;
    if result.profile.reviews_accounts() {
        let title = format!(
            "구분요망 · 계정과목 확인 필요 (세금계산서 {}, 면세 {})",
            result.profile.invoice_account, result.profile.exempt_account
        );
        table_sheet(
            wb.add_worksheet(),
            "구분요망",
            &title,
            detail,
            &row_records(result, &result.review, detail),
            None,
        )?;
    }
    let checks: Vec<Vec<(String, V)>> = result
        .validation
        .iter()
        .map(|c| {
            vec![
                ("check".into(), V::Text(c.check.clone())),
                ("status".into(), V::Text(c.status.into())),
                ("expected".into(), check_value(&c.expected)),
                ("actual".into(), check_value(&c.actual)),
                ("difference".into(), check_value(&c.difference)),
                ("detail".into(), V::Text(c.detail.clone())),
            ]
        })
        .collect();
    let title = format!("검산 결과 · {}", if result.validation_passed { "완료" } else { "실패" });
    table_sheet(wb.add_worksheet(), "검산", &title, &VALIDATION_HEADERS, &checks, Some("status"))?;
    Ok(wb)
}

pub fn workbook_bytes(result: &ProcessingResult) -> Result<Vec<u8>, String> {
    let mut wb = workbook(result).map_err(|e| format!("결과 엑셀을 만들 수 없습니다: {e}"))?;
    wb.save_to_buffer().map_err(|e| format!("결과 엑셀을 만들 수 없습니다: {e}"))
}

/// 결과를 저장한다. 같은 이름의 파일이 열려 있으면 알기 쉬운 문구로 알린다.
pub fn export_workbook(result: &ProcessingResult, path: &Path) -> Result<(), String> {
    save_workbook_bytes(&workbook_bytes(result)?, path)
}

/// 생성된 결과를 저장한다. 호출자는 파일을 쓰기 직전에 원본을 재확인할 수 있다.
pub fn save_workbook_bytes(bytes: &[u8], path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("저장할 폴더를 만들 수 없습니다: {e}"))?;
    }
    std::fs::write(path, bytes).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!(
                "결과 파일에 쓸 수 없습니다. 같은 이름의 엑셀이 열려 있으면 닫고 다시 저장하세요.\n{}",
                path.display()
            )
        } else {
            format!("결과 엑셀을 저장할 수 없습니다: {e}")
        }
    })
}

/// Render only the canonical summary schema for checking a saved workbook. No user files are written.
pub(crate) fn review_template(r: &ProcessingResult, limited: bool) -> Result<Vec<u8>, XlsxError> {
    let mut book = Workbook::new();
    summary_sheet(book.add_worksheet(), r, limited)?;
    book.save_to_buffer()
}
