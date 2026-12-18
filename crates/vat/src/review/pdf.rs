use super::glyph::{Glyph, Page};
use chrono::NaiveDate;
use pdf_extract::{Document, Object};
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;
pub(super) struct Return {
    pub name: String,
    pub number: String,
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub half: u8,
    pub kind: String,
    pub values: BTreeMap<u8, [Result<i64, String>; 2]>,
    pub pages: usize,
}
struct Line<'a> {
    y: f64,
    g: Vec<&'a Glyph>,
    text: String,
}
fn lines(p: &Page) -> Vec<Line<'_>> {
    let mut all: Vec<_> = p.chars.iter().collect();
    all.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut all = all.as_slice();
    let mut out = Vec::new();
    while let Some(first) = all.first() {
        let y = first.y;
        let n = all.partition_point(|g| g.y < y + 1.85);
        let (line, rest) = all.split_at(n);
        all = rest;
        let mut g = line.to_vec();
        g.sort_by(|a, b| a.x.total_cmp(&b.x));
        let text = g.iter().map(|c| c.text.as_str()).collect();
        out.push(Line { y, g, text });
    }
    out
}
impl Line<'_> {
    fn span(&self, needle: &str) -> Option<(f64, f64)> {
        let idx = self.text.find(needle)?;
        let mut pos = 0;
        let mut l = None;
        let mut r = 0.;
        for g in &self.g {
            let end = pos + g.text.len();
            if end > idx && pos < idx + needle.len() {
                l.get_or_insert(g.x);
                r = g.end
            }
            pos = end
        }
        Some((l?, r))
    }
}
fn region(p: &Page, min: f64, max: f64, y: f64, dy: f64) -> Vec<&Glyph> {
    let mut g: Vec<_> = p.chars.iter().filter(|g| g.x >= min && g.x < max && (g.y - y).abs() < dy).collect();
    g.sort_by(|a, b| a.x.total_cmp(&b.x));
    g
}
fn joined(g: &[&Glyph]) -> String {
    g.iter().map(|c| c.text.as_str()).collect()
}
static WON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-?(?:[0-9]{1,3}(?:,[0-9]{3})+|[0-9]+)$").unwrap());
fn money(g: Vec<&Glyph>) -> Result<i64, String> {
    if g.is_empty() {
        return Err("신고서 빈칸".into());
    }
    if g.windows(2).any(|p| p[1].x - p[0].end > 3.5 || p[1].x <= p[0].x + 0.05 || (p[1].y - p[0].y).abs() > 1.9) {
        return Err("금액 위치가 겹치거나 둘 이상입니다.".into());
    }
    let raw = joined(&g).replace(['−', '△'], "-");
    let s = if let Some(n) = raw.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        if n.starts_with('-') {
            return Err("이중 음수 부호".into());
        }
        format!("-{n}")
    } else {
        raw
    };
    if !WON.is_match(&s) {
        return Err("금액 표기 판독 불가".into());
    }
    s.replace(',', "").parse::<i64>().map_err(|_| "금액 범위 초과".into())
}
fn cell_amount(p: &Page, left: f64, right: f64, y: f64) -> Result<i64, String> {
    for g in &p.chars {
        let dy = (g.y - y).abs();
        if dy < 6.1
            && g.x < right
            && g.end > left
            && g.text.bytes().any(|c| c.is_ascii_digit())
            && (dy >= 4.3 || g.x < left || g.end > right)
        {
            return Err("금액이 칸 경계에 걸려 있습니다.".into());
        }
    }
    money(region(p, left, right, y, 4.3))
}
fn compact(s: &str) -> String {
    s.replace(['ㆍ', '·', '･', '.', ' ', '’'], "")
}
fn metadata(p: &Page, ls: &[Line<'_>]) -> Result<(String, String, NaiveDate, NaiveDate, u8, String), String> {
    let at = ls.iter().find(|l| l.text.contains("신고기간")).ok_or("PDF 신고기간 누락")?;
    let band = joined(&region(p, f64::NEG_INFINITY, f64::INFINITY, at.y, 3.5));
    let re = Regex::new(r"신고기간(\d{4})년제([12])기\((\d{1,2})월(\d{1,2})일[~∼～](\d{1,2})월(\d{1,2})일\)").unwrap();
    let c = re.captures(&band).ok_or("PDF의 신고기간(시작일·종료일)을 읽지 못했습니다.")?;
    let y = c[1].parse().map_err(|_| "연도 오류")?;
    let date = |m: usize, d: usize| NaiveDate::from_ymd_opt(y, c[m].parse().ok()?, c[d].parse().ok()?);
    let start = date(3, 4).ok_or("PDF 시작일 오류")?;
    let end = date(5, 6).ok_or("PDF 종료일 오류")?;
    let h = ls
        .iter()
        .filter(|l| l.y >= at.y && l.y < at.y + 38.)
        .find(|l| l.text.contains("상호"))
        .ok_or("PDF 상호 칸 누락")?;
    let h_left = h.span("상호").unwrap();
    let h_right =
        ls.iter().filter(|l| (l.y - h.y).abs() < 8.).find_map(|l| l.span("성명")).ok_or("PDF 성명 머리글 누락")?.0;
    // Bound the company value by the right edge of the two-line label and next header.
    let h_right = ls
        .iter()
        .filter(|l| (l.y - h.y).abs() < 11.)
        .filter_map(|l| l.span("(대표자명)"))
        .map(|v| v.0)
        .fold(h_right, f64::min);
    let end_label = ls
        .iter()
        .filter(|l| (l.y - h.y).abs() < 11.)
        .filter_map(|l| l.span("(법인명)"))
        .map(|v| v.1)
        .fold(h_left.1, f64::max);
    let ng = region(p, end_label + 0.8, h_right - 3., h.y + 2.5, 6.5);
    let name = joined(&ng);
    if name.is_empty() || name.len() > 220 {
        return Err("PDF 상호(법인명) 값이 없거나 모호합니다.".into());
    }
    let reg = ls
        .iter()
        .filter(|l| (l.y - h.y).abs() < 15.)
        .find(|l| l.text.contains("사업자등록번호"))
        .ok_or("PDF 사업자등록번호 칸 누락")?;
    let r = reg.span("사업자등록번호").unwrap();
    let raw = joined(&region(p, r.1 + 0.5, f64::INFINITY, reg.y, 4.8));
    let digits = raw.replace('-', "");
    if digits.len() != 10 || !digits.bytes().all(|x| x.is_ascii_digit()) {
        return Err("PDF 사업자등록번호 10자리를 읽지 못했습니다.".into());
    }
    let number = format!("{}-{}-{}", &digits[..3], &digits[3..5], &digits[5..]);
    // A date range does NOT prove which box was checked.
    let options = ls
        .iter()
        .find(|l| l.text.contains("예정") && l.text.contains("확정") && l.y < at.y)
        .ok_or("예정·확정 선택칸 누락")?;
    let check = joined(&region(p, f64::NEG_INFINITY, f64::INFINITY, options.y, 5.));
    let marked = |k: &str| {
        ["[V]", "[v]", "[√]", "[✓]", "[✔]", "[∨]", "☑", "■"].iter().any(|m| check.contains(&format!("{m}{k}")))
    };
    let kind = match (marked("예정"), marked("확정")) {
        (true, false) => "예정",
        (false, true) => "확정",
        _ => return Err("예정·확정 체크 표시를 구분하지 못했습니다.".into()),
    };
    if ls.iter().filter(|l| l.y < at.y).any(|l| {
        l.text.contains("수정")
            || ["기한후과세표준", "영세율등조기환급"]
                .iter()
                .any(|k| ["[V]", "[√]", "[✓]", "☑"].iter().any(|m| l.text.contains(&format!("{m}{k}"))))
    }) {
        return Err("수정·기한후·조기환급 서식은 이 버전의 대조 대상이 아닙니다.".into());
    }
    Ok((name, number, start, end, c[2].parse().unwrap(), kind.into()))
}
const LABELS: [&str; 30] = [
    "세금계산서발급분",
    "매입자발행세금계산서",
    "신용카드",
    "기타",
    "세금계산서발급분",
    "기타",
    "예정신고누락분",
    "대손세액",
    "합계",
    "일반매입",
    "수입분납부유예",
    "고정자산매입",
    "예정신고누락분",
    "매입자발행세금계산서",
    "그밖의공제매입세액",
    "합계",
    "공제받지못할매입세액",
    "차감계",
    "경감",
    "신용카드매출전표",
    "합계",
    "소규모",
    "미환급세액",
    "예정고지세액",
    "수시부과세액",
    "사업양수자",
    "매입자납부특례",
    "신용카드업자",
    "가산세액",
    "납부할세액",
];
fn parse_body(p: &Page, pages: usize) -> Result<Return, String> {
    let ls = lines(p);
    let top: String = ls.iter().take(12).map(|l| l.text.as_str()).collect();
    if !top.contains("별지제21호서식") || !top.contains("일반과세자부가가치세") || !top.contains("개정2026.3.20.")
    {
        return Err("지원 서식: 2026. 3. 20. 개정 일반과세자 별지 제21호 본지 1쪽.".into());
    }
    let (name, number, start, end, half, kind) = metadata(p, &ls)?;
    let h = ls
        .iter()
        .find(|l| ["구분", "금액", "세율", "세액"].iter().all(|s| l.text.contains(s)))
        .ok_or("신고내용 표 머리글 누락")?;
    let (rx, re) = h.span("세율").unwrap();
    let sx = h.span("금액").unwrap().0;
    let tx = h.span("세액").unwrap().0;
    if !(sx < rx && re < tx) {
        return Err("공급가액·세율·세액 열 구분 불가".into());
    }
    let first = ls
        .iter()
        .find(|l| l.y > h.y && l.text.contains("세금계산서발급분(1)"))
        .ok_or("1번 란 위치를 읽지 못했습니다.")?;
    let (rate_lo, rate_hi) = first.span("10/100").ok_or("표준 세율 표지를 읽지 못했습니다.")?;
    if !(sx < rate_lo && rate_lo <= rx && re <= rate_hi && rate_hi < tx) {
        return Err("세율 표지 위치 불일치".into());
    }
    let (edge, edge_end) = first.span("(1)").unwrap();
    let mut values = BTreeMap::new();
    let mut prev = h.y;
    for (i, label) in LABELS.iter().enumerate() {
        let n = i as u8 + 1;
        let mark = format!("({n})");
        let (xmin, xmax) = if n == 30 { (rx - 6., re + 6.) } else { (edge - 4., edge_end + 4.) };
        let cand: Vec<_> = p
            .chars
            .iter()
            .filter(|g| g.text == "(" && g.x >= xmin && g.x < xmax && g.y > h.y)
            .filter(|g| joined(&region(p, xmin, xmax, g.y, 0.95)) == mark)
            .collect();
        let [marker] = cand.as_slice() else { return Err(format!("({n}) 란이 없거나 중복됩니다.")) };
        let y = marker.y;
        if y <= prev {
            return Err(format!("({n}) 란 순서 오류"));
        }
        let label_text = joined(&region(p, f64::NEG_INFINITY, xmin, y, 2.3));
        if !compact(&label_text).contains(label) {
            return Err(format!("({n}) 항목명이 지원 서식과 다릅니다."));
        }
        prev = y;
        // Never include the rate ('10/100', '0/100', ㉮, …) as a monetary value.
        let supply = if n == 30 { Err("해당 없음".into()) } else { cell_amount(p, xmax, rate_lo - 0.2, y) };
        let tax = cell_amount(p, rate_hi + 0.2, f64::INFINITY, y);
        values.insert(n, [supply, tax]);
    }
    let payable: Vec<_> =
        ls.iter().filter(|l| l.y > h.y && l.text.contains("납부(환급)세액") && l.text.contains("매출세액")).collect();
    let [pay] = payable.as_slice() else {
        return Err("납부(환급)세액 행을 구분할 수 없습니다.".into());
    };
    values.insert(0, [Err("해당 없음".into()), cell_amount(p, rate_hi + 0.2, f64::INFINITY, pay.y)]);
    Ok(Return { name, number, start, end, half, kind, values, pages })
}
pub(super) fn read(bytes: &[u8]) -> Result<Return, String> {
    let d = Document::load_mem(bytes).map_err(|_| "PDF를 열 수 없습니다(손상·암호 여부 확인).")?;
    if d.is_encrypted() {
        return Err("암호화된 PDF는 지원하지 않습니다.".into());
    }
    let pages = d.get_pages();
    if pages.is_empty() || pages.len() > 60 {
        return Err("PDF 쪽 수를 확인하세요(최대 60쪽).".into());
    }
    let mut first = None;
    for (&i, &id) in &pages {
        let mut oid = id;
        for _ in 0..32 {
            let dict = d.get_dictionary(oid).map_err(|_| "PDF 페이지 구조 오류")?;
            if let Ok(rot) = dict.get(b"Rotate")
                && rot.as_i64().ok().is_none_or(|n| n % 360 != 0)
            {
                return Err("회전된 PDF는 지원하지 않습니다.".into());
            }
            if i == 1
                && dict.get(b"Annots").is_ok()
                && !d.get_page_annotations(id).map_err(|_| "주석 판독 오류")?.is_empty()
            {
                return Err("첫 장의 주석·입력필드를 평면화한 인쇄 PDF를 선택하세요.".into());
            }
            match dict.get(b"Parent").and_then(Object::as_reference) {
                Ok(parent) => oid = parent,
                Err(_) => break,
            }
        }
        let mut p = Page::default();
        pdf_extract::output_doc_page(&d, &mut p, i).map_err(|_| "PDF 글자 위치 판독 실패")?;
        if p.chars.is_empty() {
            return Err(format!("{i}쪽에 읽을 수 있는 텍스트가 없습니다. 스캔본은 지원하지 않습니다."));
        }
        if i == 1 {
            first = Some(parse_body(&p, pages.len())?)
        } else {
            let ls = lines(&p);
            let top: String = ls.iter().take(12).map(|l| l.text.as_str()).collect();
            if top.contains("일반과세자부가가치세") && ls.iter().any(|l| l.text.contains("신고기간")) {
                return Err("본지 1쪽이 두 번 들어 있습니다. 한 신고서만 선택하세요.".into());
            }
        }
    }
    first.ok_or_else(|| "본지 없음".into())
}
