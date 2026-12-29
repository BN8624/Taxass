//! Final review of saved Taxass XLSX against a text-native general VAT return.
//! All comparisons are read-only. No OCR, AI, network or credential access.
mod eval;
pub mod filed;
mod font_ink;
mod glyph;
mod package;
mod paint;
mod pdf;
pub mod withholding;
mod workbook;

use pdf::Return;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use workbook::Summary;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Identity {
    pub workbook_name: String,
    pub workbook_validation: String,
    /// 결과 엑셀 `검산` 시트의 `확인 필요` 줄(항목, 설명)
    #[serde(default)]
    pub workbook_alerts: Vec<(String, String)>,
    pub return_name: String,
    pub period: String,
    pub dates: String,
    pub kind: String,
    pub pages: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Row {
    pub item: String,
    pub workbook: Result<i64, String>,
    pub pdf: Result<i64, String>,
}
impl Row {
    /// Excel minus PDF, including a one-won difference. None means unknown, never zero.
    pub fn difference(&self) -> Option<i128> {
        Some(i128::from(*self.workbook.as_ref().ok()?) - i128::from(*self.pdf.as_ref().ok()?))
    }
}
/// The public API deliberately does not expose rows until the caller explicitly confirms
/// identity. The exact parsed values travel with the preview (no second read or stale file pair).
#[derive(Debug, Serialize, Deserialize)]
pub struct Preview {
    pub identity: Identity,
    rows: Vec<Row>,
    outside: Vec<String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Report {
    pub identity: Identity,
    pub rows: Vec<Row>,
    pub outside: Vec<String>,
}
impl Preview {
    pub fn confirm(self) -> Report {
        Report { identity: self.identity, rows: self.rows, outside: self.outside }
    }
}
fn won(d: Decimal) -> Result<i64, String> {
    if d.fract().is_zero() {
        d.to_i64().ok_or_else(|| "원 단위 범위 초과".into())
    } else {
        Err("정수 원 금액이 아닙니다.".into())
    }
}
fn input(s: &Summary, labels: &[&str], col: usize) -> Result<i64, String> {
    let mut sum = Decimal::ZERO;
    for label in labels {
        let key =
            if *label == "카드공제" && !s.amounts.contains_key(*label) { "카드공제(비대상)" } else { label };
        let Some(row) = s.amounts.get(key) else {
            if matches!(*label, "의제" | "택시 경감세액" | "공통매입 면세사업분") {
                continue;
            }
            return Err(format!("요약 항목 누락: {label}"));
        };
        sum = sum.checked_add(row[col].clone().map_err(|e| format!("{label}: {e}"))?).ok_or("금액 범위 초과")?;
    }
    won(sum)
}
fn filed(r: &Return, boxes: &[u8], col: usize) -> Result<i64, String> {
    let mut total = 0i64;
    for b in boxes {
        let v =
            r.values.get(b).ok_or_else(|| format!("({b}) 란 누락"))?[col].clone().map_err(|e| format!("({b}): {e}"))?;
        total = total.checked_add(v).ok_or("금액 범위 초과")?;
    }
    Ok(total)
}
fn name(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}
/// WEHAGO may print the business name followed by the representative in parentheses.
/// Accept that suffix only when it is exactly the representative printed on the same return.
fn same_business(workbook: &str, printed: &str, representative: Option<&str>) -> bool {
    let (workbook, printed) = (name(workbook), name(printed));
    workbook == printed
        || representative
            .map(name)
            .is_some_and(|r| !workbook.is_empty() && !r.is_empty() && printed == format!("{workbook}({r})"))
}
pub fn prepare_bytes(xlsx: &[u8], pdf: &[u8]) -> Result<Preview, String> {
    if xlsx.len() > 64 * 1024 * 1024 || pdf.len() > 32 * 1024 * 1024 {
        return Err("파일 크기 제한: 엑셀 64 MiB / PDF 32 MiB.".into());
    }
    let s = workbook::read(xlsx)?;
    let r = pdf::read(pdf)?;
    if !same_business(&s.name, &r.name, r.representative.as_deref()) {
        return Err(format!("사업장명 불일치: 집계표 [{}] / PDF [{}]. 대조하지 않았습니다.", s.name, r.name));
    }
    if s.start != r.start
        || s.end != r.end
        || s.period.half != r.half
        || (if s.period.kind == "확정6" { "확정" } else { s.period.kind }) != r.kind
    {
        return Err(format!(
            "신고기간·예정/확정 불일치: 집계표 {} ({}~{}) / PDF {} ({}~{}).",
            s.period.label(),
            s.start,
            s.end,
            r.kind,
            r.start,
            r.end
        ));
    }
    Ok(reconcile(&s, r))
}
/// 업체와 기간이 맞는 것으로 확인한 뒤에만 부른다.
fn reconcile(s: &Summary, r: Return) -> Preview {
    let mut rows = Vec::new();
    let mut add = |label: &str, keys: &[&str], boxes: &[u8], cols: &[usize]| {
        for &c in cols {
            rows.push(Row {
                item: format!("{} {}", label, ["공급가액", "세액"][c]),
                workbook: input(s, keys, c),
                pdf: filed(&r, boxes, c),
            })
        }
    };
    let both = &[0, 1];
    let tax = &[1];
    add("(1) 세금계산서 발급", &["세금계산서"], &[1], both);
    add("(3) 카드·현금영수증", &["카드외"], &[3], both);
    add("(4) 기타 매출", &["기타(건별)"], &[4], both);
    add("(5) 영세율 세금계산서", &["영세"], &[5], &[0]);
    add("(6) 기타 영세율", &["기타 영세"], &[6], &[0]);
    add("(9) 매출 합계", &["과세계"], &[9], both);
    add("(10) 일반매입", &["일반"], &[10], both);
    add("(12) 고정자산매입", &["고정"], &[12], both);
    add("(15) 그 밖의 공제매입", &["카드", "의제"], &[15], both);
    add("(16) 매입 합계", &["세금계산서 계", "카드", "의제"], &[16], both);
    add("(17) 공제받지 못할 매입", &["불공", "추가 불공", "공통매입 면세사업분"], &[17], both);
    add("(18) 차감계", &["매입계"], &[18], both);
    add("㉰ 납부(환급)", &["납부(환급)세액"], &[0], tax);
    add("(19) 그 밖의 경감·공제", &["택시 경감세액", "경감·공제세액"], &[19], tax);
    add("(20) 발행공제", &["카드공제"], &[20], tax);
    add("(21) 경감·공제 합계", &["택시 경감세액", "경감·공제세액", "카드공제"], &[21], tax);
    add("(23) 예정신고 미환급", &["예정 미환급세액"], &[23], tax);
    add("(24) 예정고지", &["예정 고지세액"], &[24], tax);
    add("(27) 매입자 납부특례", &["매입자 납부특례 기납부세액"], &[27], tax);
    add("(29) 가산세", &["가산세"], &[29], tax);
    add("(30) 최종 납부·환급", &["차감 납부할 세액"], &[30], tax);
    let mut outside = Vec::new();
    for (b, cols) in [
        (2, &both[..]),
        (5, tax),
        (6, tax),
        (7, both),
        (8, tax),
        (11, tax),
        (13, both),
        (14, both),
        (22, tax),
        (25, tax),
        (26, tax),
        (28, tax),
    ] {
        for &c in cols {
            let msg = match filed(&r, &[b], c) {
                Ok(0) => continue,
                Ok(v) => format!("{v}원: 집계표에 별도 대응 항목 없음"),
                Err(e) => e,
            };
            outside.push(format!("({b}) {}: {msg}", ["공급가액", "세액"][c]));
        }
    }
    Preview {
        identity: Identity {
            workbook_name: s.name.clone(),
            workbook_validation: s.validation.clone(),
            workbook_alerts: s.alerts.clone(),
            return_name: r.name,
            period: s.period.label(),
            dates: format!("{} ~ {}", r.start, r.end),
            kind: r.kind,
            pages: r.pages,
        },
        rows,
        outside,
    }
}
fn read_limited(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let mut b = Vec::new();
    File::open(path)
        .map_err(|_| "선택한 파일을 열 수 없습니다.")?
        .take(max as u64 + 1)
        .read_to_end(&mut b)
        .map_err(|_| "파일 읽기 실패")?;
    if b.len() > max {
        return Err("선택한 파일이 크기 제한을 넘습니다.".into());
    }
    Ok(b)
}
pub fn prepare(workbook: &Path, pdf: &Path) -> Result<Preview, String> {
    prepare_bytes(&read_limited(workbook, 64 * 1024 * 1024)?, &read_limited(pdf, 32 * 1024 * 1024)?)
}

#[cfg(test)]
mod name_tests {
    use super::same_business;
    #[test]
    fn only_the_printed_representative_may_follow_the_business_name() {
        for (printed, representative, expected) in [
            ("가상상사", None, true),
            ("가상상사 (가상일)", Some("가상 일"), true),
            ("가상상사(가상일)", Some("가상이"), false),
            ("가상상사(가상일)", None, false),
            ("가상상사()", Some(""), false),
            ("가상상사가상일", Some("가상일"), false),
            ("다른상사(가상일)", Some("가상일"), false),
        ] {
            assert_eq!(same_business("가상상사", printed, representative), expected, "{printed} {representative:?}");
        }
        assert!(!same_business("가상상사(가상일)", "가상상사", Some("가상일")));
    }
}
