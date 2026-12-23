use super::glyph::{Glyph, Page};
use super::paint::{FLATTEN, Paint, Rect};
use chrono::NaiveDate;
use pdf_extract::{Document, Object};
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;
pub(super) struct Return {
    pub name: String,
    /// Printed representative. None when the cell is blank or cannot be read with certainty.
    pub representative: Option<String>,
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub half: u8,
    pub kind: String,
    pub values: BTreeMap<u8, [Result<i64, String>; 2]>,
    pub pages: usize,
}
pub(super) struct Line<'a> {
    pub y: f64,
    pub g: Vec<&'a Glyph>,
    pub text: String,
}
pub(super) fn lines(p: &Page) -> Vec<Line<'_>> {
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
    pub(super) fn span(&self, needle: &str) -> Option<(f64, f64)> {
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
pub(super) fn printed_period_origin(p: &Page) -> Option<(f64, f64)> {
    let line = lines(p).into_iter().find(|l| l.text.contains("신고기간"))?;
    let x = line.span("신고기간")?.0;
    Some((x, line.g.iter().find(|g| g.x == x && g.text.starts_with('신'))?.y))
}
pub(super) fn region(p: &Page, min: f64, max: f64, y: f64, dy: f64) -> Vec<&Glyph> {
    let mut g: Vec<_> = p.chars.iter().filter(|g| g.x >= min && g.x < max && (g.y - y).abs() < dy).collect();
    g.sort_by(|a, b| a.x.total_cmp(&b.x));
    g
}
pub(super) fn joined(g: &[&Glyph]) -> String {
    g.iter().map(|c| c.text.as_str()).collect()
}
static WON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-?(?:[0-9]{1,3}(?:,[0-9]{3})+|[0-9]+)$").unwrap());
pub(super) fn money(g: Vec<&Glyph>, one_glyph_per_object: bool) -> Result<i64, String> {
    if g.is_empty() {
        return Ok(0);
    }
    if g.iter().any(|c| !c.readable) {
        return Err("보이는 금액인지 확인할 수 없습니다.".into());
    }
    if g.windows(2).any(|p| {
        (p[0].group != p[1].group && !one_glyph_per_object)
            || p[1].x - p[0].end > 0.12 * p[0].em
            || p[1].x <= p[0].x + 0.05
            || (p[1].y - p[0].y).abs() > 1.9
    }) {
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
pub(super) fn interior(r: Rect) -> Rect {
    Rect::new(r.x + 0.32, r.y + 0.32, r.r - 0.32, r.b - 0.32)
}
pub(super) fn within(g: &Glyph, r: Rect) -> bool {
    let center = g.y - g.em * 0.35;
    g.x < r.r && g.end > r.x && center >= r.y && center <= r.b
}
pub(super) fn clear_layer(p: &Page, rect: Rect) -> Result<(), String> {
    if p.layer_at(rect) { Err(FLATTEN.into()) } else { Ok(()) }
}
pub(super) fn text_bounds(g: &[&Glyph]) -> Option<Rect> {
    let (first, rest) = g.split_first()?;
    let mut r = Rect::new(first.x, first.y - first.em, first.end, first.y + first.em * 0.25);
    for c in rest {
        r.x = r.x.min(c.x);
        r.r = r.r.max(c.end);
        r.y = r.y.min(c.y - c.em);
        r.b = r.b.max(c.y + c.em * 0.25);
    }
    Some(r)
}
pub(super) fn cell_amount(p: &Page, x: f64, y: f64) -> Result<i64, String> {
    let r = p.bounds(x, y).ok_or("금액 칸 테두리 확인 불가")?;
    clear_layer(p, r)?;
    if p.marked(interior(r)) {
        return Err("금액 칸의 도형·부호를 확인하세요.".into());
    }
    let mut g: Vec<_> = p.chars.iter().filter(|g| within(g, r)).collect();
    if g.iter().any(|g| g.x < r.x || g.end > r.r || (g.y - y).abs() > 4.3) {
        return Err("금액 위치가 칸 경계에 걸려 있습니다.".into());
    }
    g.sort_by(|a, b| a.x.total_cmp(&b.x));
    if g.is_empty() {
        // A number straddling a rule can have its center just outside this
        // cell. A numeric orphan just past the table edge on this baseline
        // also cannot be treated as a confirmed blank.
        let at_right_edge = p.bounds(r.r + 0.5, y).is_none() && !p.column_after(r.r, y);
        if at_right_edge && p.layer_at(Rect::new(r.r, r.y, r.r + (r.b - r.y) * 2., r.b)) {
            return Err(FLATTEN.into());
        }
        if p.chars.iter().any(|g| {
            let crosses_row_edge = g.x < r.r && g.end > r.x && g.y - 0.7 * g.em < r.b && g.y + 0.15 * g.em > r.y;
            let beyond_table = at_right_edge
                && g.x >= r.r
                && g.x < r.r + 2. * g.em
                && (g.y - y).abs() < 4.3
                && (!g.readable || g.text.chars().any(|c| c.is_ascii_digit()));
            crosses_row_edge || beyond_table
        }) {
            return Err("금액 위치가 칸 경계에 걸려 있습니다.".into());
        }
    }
    money(g, p.one_glyph_per_object())
}
fn checked(p: &Page, ls: &[Line<'_>], at: f64, k: &str) -> Result<bool, String> {
    let mut matches = ls.iter().filter(|l| l.y < at && l.text.contains(k));
    let l = matches.next().ok_or("신고종류 체크 칸 누락")?;
    if matches.next().is_some() {
        return Err("신고종류 체크 칸 중복".into());
    }
    let start = l.span(k).unwrap().0;
    let right = l.g.iter().rev().find(|g| g.text == "]" && g.x < start).ok_or("체크 칸 오른쪽 경계 누락")?;
    let left = l.g.iter().rev().find(|g| g.text == "[" && g.x < right.x).ok_or("체크 칸 왼쪽 경계 누락")?;
    let size = left.em;
    let boxr = Rect::new(left.end + 0.05, l.y - size * 0.89, right.x - 0.05, l.y + size * 0.17);
    // The mark and the bold choices around it are readable text, judged by position below.
    if p.hidden_at(boxr) {
        return Err(FLATTEN.into());
    }
    if boxr.r - boxr.x <= 1. || p.marked(boxr) {
        return Err("선·도형으로 표시된 체크 칸을 판독하지 못했습니다.".into());
    }
    let g: Vec<_> = p.chars.iter().filter(|g| within(g, boxr) && g.text != "[" && g.text != "]").collect();
    match g.as_slice() {
        [] => Ok(false),
        [v] if v.readable && matches!(v.text.as_str(), "V" | "v" | "√" | "✓" | "✔" | "∨" | "☑" | "■") => {
            Ok(true)
        }
        _ => Err("모호한 신고종류 체크 표시입니다.".into()),
    }
}
pub(super) fn compact(s: &str) -> String {
    s.replace(['ㆍ', '·', '･', '.', ' ', '’'], "")
}
fn representative(p: &Page, ls: &[Line<'_>], header_y: f64) -> Option<String> {
    let near = |label: &str| ls.iter().filter(|l| (l.y - header_y).abs() < 11.).find_map(|l| l.span(label));
    let left = near("성명")?.1.max(near("(대표자명)")?.1);
    let right = near("사업자등록번호")?.0;
    let cell = p.bounds((left + right) / 2., header_y + 1.)?;
    if cell.x < left || cell.r > right || p.marked(interior(cell)) || p.layer_at(cell) {
        return None;
    }
    let g: Vec<_> = ls.iter().flat_map(|l| l.g.iter().copied()).filter(|g| within(g, cell)).collect();
    (!g.is_empty() && g.iter().all(|g| g.readable && g.x >= cell.x && g.end <= cell.r)).then(|| joined(&g))
}
type Metadata = (String, Option<String>, NaiveDate, NaiveDate, u8, String);
// The official form, and the same revision as WEHAGO prints it (the day is left as 00).
// Both must still match every numbered row label below.
const REVISIONS: [&str; 2] = ["개정2026.3.20.", "(2026.03.00개정)"];
fn metadata(p: &Page, ls: &[Line<'_>]) -> Result<Metadata, String> {
    let at = ls.iter().find(|l| l.text.contains("신고기간")).ok_or("PDF 신고기간 누락")?;
    let date_glyphs = region(p, f64::NEG_INFINITY, f64::INFINITY, at.y, 3.5);
    // Trust only the identity lines, including the space between their printed
    // choices. A bounded decoration in the page margin is not a filing field.
    let mut header: Option<Rect> = None;
    for line in ls.iter().filter(|l| {
        l.y <= at.y
            && [
                "별지제21호서식",
                REVISIONS[0],
                REVISIONS[1],
                "부가가치세",
                "예정",
                "확정",
                "기한후과세표준",
                "영세율등조기환급",
                "신고기간",
            ]
            .iter()
            .any(|key| l.text.contains(key))
    }) {
        if let Some(bounds) = text_bounds(&line.g) {
            // Checked once as a whole: neighboring bold lines overlap each other's bounds.
            header = Some(header.map_or(bounds, |a| {
                Rect::new(a.x.min(bounds.x), a.y.min(bounds.y), a.r.max(bounds.r), a.b.max(bounds.b))
            }));
        }
    }
    if let Some(r) = header {
        clear_layer(p, r)?;
    }
    if date_glyphs.iter().any(|g| !g.readable && g.text.chars().any(|v| v.is_ascii_digit())) {
        return Err("신고기간의 보이는 숫자를 확인할 수 없습니다.".into());
    }
    let band = joined(&date_glyphs);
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
    let bounds = p.bounds((end_label + h_right) / 2., h.y + 1.).ok_or("PDF 상호 칸 테두리 누락")?;
    for line in ls.iter().filter(|line| (line.y - h.y).abs() < 11.) {
        for label in ["상호", "성명", "(법인명)", "(대표자명)"] {
            if let Some((x, r)) = line.span(label)
                && let Some(band) = text_bounds(&line.g)
            {
                clear_layer(p, Rect::new(x, band.y, r, band.b))?;
            }
        }
    }
    clear_layer(p, bounds)?;
    if bounds.x < end_label || bounds.r > h_right || p.marked(interior(bounds)) {
        return Err("PDF 상호 칸 전체를 확인할 수 없습니다.".into());
    }
    let mut name = String::new();
    for line in ls {
        let g: Vec<_> = line.g.iter().copied().filter(|g| within(g, bounds)).collect();
        if g.iter().any(|g| !g.readable || g.x < bounds.x || g.end > bounds.r) {
            return Err("상호 칸 글자를 판독할 수 없습니다.".into());
        }
        name.push_str(&joined(&g));
    }
    if name.is_empty() || name.len() > 220 {
        return Err("PDF 상호가 비었거나 모호합니다.".into());
    }
    if ls.iter().any(|l| l.y < at.y && l.text.contains("수정"))
        || checked(p, ls, at.y, "기한후과세표준")?
        || checked(p, ls, at.y, "영세율등조기환급")?
    {
        return Err("수정·기한후·조기환급은 대조 대상이 아닙니다.".into());
    }
    let kind = match (checked(p, ls, at.y, "예정")?, checked(p, ls, at.y, "확정")?) {
        (true, false) => "예정",
        (false, true) => "확정",
        _ => return Err("예정·확정 체크 표시를 구분하지 못했습니다.".into()),
    };
    Ok((name, representative(p, ls, h.y), start, end, c[2].parse().unwrap(), kind.into()))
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
    if !top.contains("별지제21호서식")
        || !top.contains("일반과세자부가가치세")
        || !REVISIONS.iter().any(|r| top.contains(r))
    {
        return Err("지원 서식: 2026. 3. 20. 개정 일반과세자 별지 제21호 본지 1쪽.".into());
    }
    let (name, representative, start, end, half, kind) = metadata(p, &ls)?;
    let h = ls
        .iter()
        .find(|l| ["구분", "금액", "세율", "세액"].iter().all(|s| l.text.contains(s)))
        .ok_or("신고내용 표 머리글 누락")?;
    if let Some(rect) = text_bounds(&h.g) {
        clear_layer(p, rect)?;
    }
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
    if let Some(band) = text_bounds(&first.g) {
        clear_layer(p, Rect::new(rate_lo, band.y, rate_hi, band.b))?;
    }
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
        let label_glyphs = region(p, f64::NEG_INFINITY, xmin, y, 2.3);
        if let Some(band) = text_bounds(&label_glyphs) {
            clear_layer(p, Rect::new(band.x, band.y, marker.end.max(xmax), band.b))?;
        }
        let label_text = joined(&label_glyphs);
        if !compact(&label_text).contains(label) {
            return Err(format!("({n}) 항목명이 지원 서식과 다릅니다."));
        }
        prev = y;
        // Never include the rate ('10/100', '0/100', ㉮, …) as a monetary value.
        let supply = if n == 30 { Err("해당 없음".into()) } else { cell_amount(p, sx, y) };
        let tax = cell_amount(p, tx, y);
        values.insert(n, [supply, tax]);
    }
    let payable: Vec<_> =
        ls.iter().filter(|l| l.y > h.y && l.text.contains("납부(환급)세액") && l.text.contains("매출세액")).collect();
    let [pay] = payable.as_slice() else {
        return Err("납부(환급)세액 행을 구분할 수 없습니다.".into());
    };
    for anchor in ["납부(환급)세액", "매출세액"] {
        if let Some((x, right)) = pay.span(anchor)
            && let Some(band) = text_bounds(&pay.g)
        {
            clear_layer(p, Rect::new(x, band.y, right, band.b))?;
        }
    }
    values.insert(0, [Err("해당 없음".into()), cell_amount(p, tx, pay.y)]);
    Ok(Return { name, representative, start, end, half, kind, values, pages })
}
fn check_annotations(d: &Document, dict: &pdf_extract::Dictionary) -> Result<(), String> {
    if dict.has(b"Annots") && !dict.get_deref(b"Annots", d).and_then(Object::as_array).is_ok_and(Vec::is_empty) {
        return Err("첫 장의 주석·입력필드를 평면화한 인쇄 PDF를 선택하세요.".into());
    }
    Ok(())
}
/// Load the document and extract only its first page; later pages are never positioned.
pub(super) fn first_page(bytes: &[u8]) -> Result<(Document, Page), String> {
    let mut d = Document::load_mem(bytes).map_err(|_| "PDF를 열 수 없습니다(손상·암호 여부 확인).")?;
    if d.is_encrypted() {
        return Err("암호화된 PDF는 지원하지 않습니다.".into());
    }
    let pages = d.get_pages();
    if pages.is_empty() || pages.len() > 60 {
        return Err("PDF 쪽 수를 확인하세요(최대 60쪽).".into());
    }
    let &id = pages.get(&1).ok_or("본지 없음")?;

    // Cropping can hide otherwise valid extracted text. Check inherited boxes, not just the page dictionary.
    let mut page = id;
    let mut media = None;
    let mut crop = None;
    for _ in 0..32 {
        let dict = d.get_dictionary(page).map_err(|_| "PDF 페이지 구조 오류")?;
        if let Ok(rot) = dict.get(b"Rotate")
            && rot.as_i64().ok().is_none_or(|n| n % 360 != 0)
        {
            return Err("회전된 PDF는 지원하지 않습니다.".into());
        }
        check_annotations(&d, dict)?;
        if dict.get(b"UserUnit").is_ok_and(|v| v.as_float().ok() != Some(1.)) {
            return Err("PDF 페이지 단위가 지원되지 않습니다.".into());
        }
        if media.is_none() {
            media = dict.get(b"MediaBox").ok();
        }
        if crop.is_none() {
            crop = dict.get(b"CropBox").ok();
        }
        let Ok(parent) = dict.get(b"Parent").and_then(Object::as_reference) else {
            break;
        };
        page = parent;
    }
    if let Some(crop) = crop
        && media != Some(crop)
    {
        return Err("잘린 PDF 표시 영역의 원본을 확인하세요.".into());
    }

    let mut p = Page { paint: Some(Paint::scan_for_extraction(&mut d, id)?), ..Page::default() };
    pdf_extract::output_doc_page(&d, &mut p, 1)
        .map_err(|_| "PDF 글자 위치를 확인할 수 없습니다. 글꼴을 포함한 텍스트 PDF로 다시 내보내세요. 레이어가 있다면 보이는 상태로 평면화하세요.")?;
    if p.chars.is_empty() && p.paint.as_ref().is_some_and(|paint| !paint.layers.is_empty()) {
        return Err(FLATTEN.into());
    }
    if p.chars.is_empty() {
        return Err("1쪽에 읽을 수 있는 텍스트가 없습니다. 스캔본은 지원하지 않습니다.".into());
    }
    Ok((d, p))
}
pub(super) fn read(bytes: &[u8]) -> Result<Return, String> {
    let (d, p) = first_page(bytes)?;
    let pages = d.get_pages();
    let id = pages[&1];
    let first = parse_body(&p, pages.len()).map_err(|e| {
        if p.paint.as_ref().is_some_and(|paint| !paint.layers.is_empty()) && !e.contains("평면화") {
            format!("{e} {FLATTEN}")
        } else {
            e
        }
    })?;
    for (&number, &later_id) in pages.iter().skip(1) {
        // Attachments may be scans or use an unavailable font. Only look for
        // another form header; no positional extraction, paint, or amounts.
        let mut text = String::new();
        for chunk in d.extract_text_chunks(&[number]).into_iter().flatten() {
            text.extend(chunk.chars().filter(|c| !c.is_whitespace()));
        }
        // The title may be drawn in a Type 3 font and absent from text-only
        // extraction. Fall back to the combination of main-form row labels.
        let is_main_form = text.contains("신고기간")
            && (text.contains("일반과세자부가가치세")
                || ["별지제21호서식", "세금계산서발급분(1)", "납부할세액(환급받을세액)", "(30)"]
                    .iter()
                    .all(|label| text.contains(label)));
        if later_id == id || is_main_form {
            return Err("본지 1쪽이 두 번 들어 있습니다. 한 신고서만 선택하세요.".into());
        }
    }
    Ok(first)
}

#[cfg(test)]
mod layer_tests {
    use super::*;

    #[test]
    fn uncertain_region_is_not_zero_and_does_not_block_neighbor() {
        // Geometry-only regression: two columns, a blank and a known number.
        let mut p = Page {
            paint: Some(Paint {
                rules: vec![Rect::new(0., 0., 120., 0.), Rect::new(0., 20., 120., 20.), Rect::new(60., 0., 60., 20.)],
                ..Default::default()
            }),
            chars: vec![Glyph { x: 80., y: 13., em: 10., end: 90., text: "42".into(), group: 1, readable: true }],
            ..Default::default()
        };
        assert_eq!(cell_amount(&p, 30., 13.), Ok(0));
        assert_eq!(cell_amount(&p, 90., 13.), Ok(42));
        p.paint.as_mut().unwrap().layers.push(Rect::new(20., 5., 25., 12.));
        assert!(cell_amount(&p, 30., 13.).unwrap_err().contains("평면화"));
        assert_eq!(cell_amount(&p, 90., 13.), Ok(42));
        p.paint.as_mut().unwrap().layers[0] = Rect::new(82., 5., 88., 12.);
        assert_eq!(cell_amount(&p, 30., 13.), Ok(0));
        assert!(cell_amount(&p, 90., 13.).is_err());
    }

    #[test]
    fn uncertain_identity_geometry_stops_comparison() {
        // No PDF mutation: operate on the geometry from a normal synthetic form.
        let mut d = Document::load_mem(include_bytes!("../../tests/review-fixtures/return.pdf")).unwrap();
        let id = d.get_pages()[&1];
        let mut p = Page { paint: Some(Paint::scan_for_extraction(&mut d, id).unwrap()), ..Default::default() };
        pdf_extract::output_doc_page(&d, &mut p, 1).unwrap();
        let original = parse_body(&p, 1).unwrap();
        for key in ["신고기간", original.name.as_str()] {
            let rect = lines(&p)
                .into_iter()
                .find_map(|line| {
                    let (x, r) = line.span(key)?;
                    Some(Rect::new(x + 0.2, line.y - 1., r - 0.2, line.y))
                })
                .expect("ordinary identity text");
            p.paint.as_mut().unwrap().layers.push(rect);
            let err = parse_body(&p, 1).err().expect("identity visibility is required");
            assert!(err.contains("평면화"), "{key}: {err}");
            p.paint.as_mut().unwrap().layers.clear();
        }
    }
}

#[cfg(test)]
mod wehago_print {
    use super::*;

    // WEHAGO paints one character per text object, bold choices with thin outlines, borders
    // cell by cell and the revision day as 00. Reproduce those on the synthetic form's geometry.
    #[test]
    fn wehago_style_print_reads_the_same_return() {
        let mut d = Document::load_mem(include_bytes!("../../tests/review-fixtures/return.pdf")).unwrap();
        let id = d.get_pages()[&1];
        let mut p = Page { paint: Some(Paint::scan_for_extraction(&mut d, id).unwrap()), ..Default::default() };
        pdf_extract::output_doc_page(&d, &mut p, 1).unwrap();
        let original = parse_body(&p, 1).unwrap();
        let (y, x, r) = lines(&p)
            .iter()
            .find_map(|l| l.span(REVISIONS[0]).map(|(x, r)| (l.y, x, r)))
            .expect("official revision text");
        let on = |g: &Glyph| g.x >= x && g.end <= r && (g.y - y).abs() < 1.85;
        let mut mark = p.chars.iter().find(|g| on(g)).unwrap().clone();
        p.chars.retain(|g| !on(g));
        (mark.x, mark.end) = (x, r);
        let choices: Vec<_> = lines(&p)
            .iter()
            .filter(|l| ["예정", "기한후과세표준", "영세율등조기환급"].iter().any(|k| l.text.contains(k)))
            .filter_map(|l| Some((l.y, l.span("[")?.0)))
            .take(3)
            .collect();
        for (i, g) in p.chars.iter_mut().enumerate() {
            g.group = i + 1;
            if choices.iter().any(|&(y, x)| (g.y - y).abs() < 1.85 && g.x >= x) {
                g.readable = true;
                p.strokes.push((i, Rect::new(g.x, g.y - 0.8 * g.em, g.end, g.y).padded(2.)));
            }
        }
        mark.group = p.chars.len() + 1;
        p.chars.push(mark);
        for (text, supported) in [(REVISIONS[1], true), ("(2025.03.00개정)", false)] {
            p.chars.last_mut().unwrap().text = text.into();
            let read = parse_body(&p, 1);
            assert_eq!(read.is_ok(), supported, "{text}: {:?}", read.as_ref().err());
            if let Ok(read) = read {
                assert_eq!((read.name, read.kind), (original.name.clone(), original.kind.clone()));
                assert_eq!(read.values, original.values);
            }
        }
    }

    fn cell(glyphs: &[(&str, f64, usize)], rules: Vec<Rect>) -> Page {
        let glyph = |&(text, x, group): &(&str, f64, usize)| Glyph {
            x,
            y: 13.,
            em: 10.,
            end: x + 5.,
            text: text.into(),
            group,
            readable: true,
        };
        Page {
            chars: glyphs.iter().map(glyph).collect(),
            paint: Some(Paint { rules, ..Default::default() }),
            ..Default::default()
        }
    }

    #[test]
    fn separate_text_objects_join_only_when_the_whole_page_is_painted_that_way() {
        let rules = || vec![Rect::new(0., 0., 60., 0.), Rect::new(0., 20., 60., 20.)];
        assert_eq!(cell_amount(&cell(&[("4", 10., 1), ("2", 15., 2)], rules()), 30., 13.), Ok(42));
        assert!(cell_amount(&cell(&[("4", 10., 1), ("2", 25., 2)], rules()), 30., 13.).is_err(), "a gap");
        let ordinary = [("4", 10., 1), ("2", 15., 2), ("a", 80., 3), ("b", 85., 3)];
        assert!(cell_amount(&cell(&ordinary, rules()), 30., 13.).is_err());
    }

    #[test]
    fn a_narrow_next_column_is_not_the_table_edge() {
        let mut rules = vec![Rect::new(0., 0., 60., 0.), Rect::new(0., 20., 60., 20.), Rect::new(60., 0., 60., 20.)];
        rules.extend([Rect::new(60., 0., 95., 0.), Rect::new(60., 20., 95., 20.)]);
        let rate = [("10", 62., 1)];
        assert!(cell_amount(&cell(&rate, rules.clone()), 30., 13.).is_err(), "an orphan past the table");
        rules.push(Rect::new(95., 0., 95., 20.));
        assert_eq!(cell_amount(&cell(&rate, rules), 30., 13.), Ok(0));
    }
}

#[cfg(test)]
mod first_page_policy {
    use super::*;
    #[test]
    fn only_absent_or_readable_empty_annotations_are_admissible() {
        let mut d = Document::new();
        let empty = d.add_object(Object::Array(vec![]));
        let mut attrs = pdf_extract::Dictionary::new();
        assert!(check_annotations(&d, &attrs).is_ok());
        for ok in [Object::Array(vec![]), Object::Reference(empty)] {
            attrs.set("Annots", ok);
            assert!(check_annotations(&d, &attrs).is_ok());
        }
        for untrusted in [Object::Array(vec![Object::Null]), Object::Null, Object::Reference((999, 0))] {
            attrs.set("Annots", untrusted);
            assert!(check_annotations(&d, &attrs).is_err());
        }
    }
    #[test]
    fn verified_top_margin_does_not_identify_the_return() {
        let mut d = Document::load_mem(include_bytes!("../../tests/review-fixtures/return.pdf")).unwrap();
        let id = d.get_pages()[&1];
        let mut p = Page { paint: Some(Paint::scan_for_extraction(&mut d, id).unwrap()), ..Default::default() };
        pdf_extract::output_doc_page(&d, &mut p, 1).unwrap();
        let original = parse_body(&p, 1).unwrap();
        p.paint.as_mut().unwrap().layers.push(Rect::new(3., 3., 6., 6.));
        let with_decoration = parse_body(&p, 1).expect("blank margin isn't an identity field");
        assert_eq!(with_decoration.values, original.values);
    }
}

#[cfg(test)]
mod amount_evidence_tests {
    use super::*;
    use crate::review::font_ink::{GlyphPaint, Ink};
    use crate::review::paint::Word;
    use pdf_extract::{OutputDev, Transform};

    // Exercise the extractor callback and comparison result directly; these are
    // abstract glyph observations, not saved or modified PDF documents.
    fn observed(ink: Ink, text: &str, clip_known: bool) -> Result<Page, pdf_extract::OutputError> {
        observed_glyph(GlyphPaint { ink, ..Default::default() }, text, clip_known)
    }

    fn observed_glyph(glyph: GlyphPaint, text: &str, clip_known: bool) -> Result<Page, pdf_extract::OutputError> {
        let paint = Paint {
            rules: vec![Rect::new(0., 40., 80., 40.), Rect::new(0., 60., 80., 60.), Rect::new(40., 40., 40., 60.)],
            ..Default::default()
        };
        let mut p = Page {
            height: 100.,
            paint: Some(paint),
            active: Some(Word {
                dark: true,
                conditional: false,
                stroke_width: 0.,
                stroke_pad: 0.,
                type3: false,
                group: 1,
                plain_fill: true,
                clip_known,
                clip: Rect::new(1., 41., 39., 59.),
                glyphs: Some([glyph].into()),
            }),
            ..Page::default()
        };
        p.output_character(&Transform::row_major(1., 0., 0., 1., 10., 50.), 0.6, 0., 8., text)?;
        Ok(p)
    }

    #[test]
    fn blank_ink_is_zero_only_for_actual_whitespace() {
        for (ink, text, expected) in [
            (Ink::Blank, " ", Some(0)),
            (Ink::Bounds(Rect::new(0., 0., 0.5, 0.8)), "7", Some(7)),
            (Ink::Blank, "7", None),
        ] {
            let p = observed(ink, text, false).unwrap();
            assert_eq!(cell_amount(&p, 20., 50.).ok(), expected);
            assert_eq!(cell_amount(&p, 60., 50.).unwrap(), 0);
        }
    }

    #[test]
    fn standard_font_amount_requires_matching_printed_character() {
        use crate::review::font_ink::Font;
        for ink in [Ink::Bounds(Rect::new(0., 0., 0.5, 0.8)), Ink::Unknown] {
            let mut font = Font::Simple { space: Ink::Blank, other: ink };
            for (printed, extracted, expected) in [(b'7', "7", Some(7)), (b'3', "7", None), (b'X', "7", None)] {
                let evidence = font.glyphs(&[printed]).unwrap().pop_front().unwrap();
                let page = observed_glyph(evidence, extracted, true).unwrap();
                assert_eq!(cell_amount(&page, 20., 50.).ok(), expected);
                assert_eq!(cell_amount(&page, 60., 50.).unwrap(), 0);
            }
        }
    }

    #[test]
    fn unknown_numeric_ink_needs_a_proven_affected_area() {
        let p = observed(Ink::Unknown, "7", true).unwrap();
        assert!(cell_amount(&p, 20., 50.).is_err());
        assert_eq!(cell_amount(&p, 60., 50.).unwrap(), 0);
        assert!(observed(Ink::Unknown, "7", false).is_err());
    }
}
