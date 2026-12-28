//! 원천징수이행상황신고서 1쪽(별지 제21호서식)을 읽는다. 부가세 신고서 검토와 같은 글자 추출을 쓴다.
//! 값은 급여 장부와 비교만 하고 장부에 넣지 않는다. [PAY-D20]
use super::glyph::{Glyph, Page};
use super::paint::Rect;
use super::pdf::{cell_amount, clear_layer, compact, first_page, interior, joined, lines, money, region, within};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::LazyLock;

/// 신고서 한 줄. 칸을 확실히 읽지 못하면 0이 아니라 Err다.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Row {
    pub code: String,
    pub people: Result<i64, String>,
    pub pay: Result<i64, String>,
    pub tax: Result<i64, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Withholding {
    pub name: String,
    /// 대표자 칸. 위하고가 상호 뒤에 붙여 찍은 이름을 확인할 때만 쓴다.
    pub representative: Option<String>,
    pub semiannual: bool,
    /// 수정신고서. `rows`는 고친 금액(검은 아랫줄)이다.
    pub amended: bool,
    /// (연, 월). 반기 신고서의 귀속은 반기 첫 달, 지급은 마지막 달로 찍힌다.
    pub earned: (i32, u32),
    pub paid: (i32, u32),
    pub rows: Vec<Row>,
}

impl Withholding {
    pub fn belongs_to(&self, company: &str) -> bool {
        super::same_business(company, &self.name, self.representative.as_deref())
    }
    pub fn row(&self, code: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.code == code)
    }
}

/// 읽지 못하면 본지로 보지 않는 줄. 서식이 바뀌어 하나라도 없으면 멈춘다.
const NEEDED: [&str; 11] = ["A01", "A02", "A03", "A04", "A10", "A20", "A30", "A40", "A50", "A60", "A99"];

static YEAR_MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})년(\d{1,2})월").unwrap());

fn one<'a>(p: &'a Page, mark: &str) -> Result<&'a Glyph, String> {
    let mut found = p.chars.iter().filter(|g| g.text == mark);
    match (found.next(), found.next()) {
        (Some(g), None) => Ok(g),
        _ => Err(format!("신고서의 {mark} 칸 제목을 찾지 못했습니다. 지원하는 서식인지 확인하세요.")),
    }
}

/// 신고구분 글자 둘레에 그린 동그라미
fn circled(p: &Page, label: Rect) -> bool {
    let (cx, cy) = ((label.x + label.r) / 2., (label.y + label.b) / 2.);
    p.paint.as_ref().is_some_and(|paint| {
        paint.shapes.iter().any(|s| {
            let (w, h) = (s.r - s.x, s.b - s.y);
            (14. ..40.).contains(&w)
                && (14. ..40.).contains(&h)
                && s.x < label.x
                && s.r > label.r
                && ((s.x + s.r) / 2. - cx).abs() < 5.
                && ((s.y + s.b) / 2. - cy).abs() < 6.
        })
    })
}

fn cell_text(p: &Page, x: f64, y: f64, what: &str) -> Result<String, String> {
    let r = p.bounds(x, y).ok_or_else(|| format!("신고서의 {what} 칸을 확인할 수 없습니다."))?;
    clear_layer(p, r)?;
    if p.marked(interior(r)) {
        return Err(format!("신고서의 {what} 칸을 확인할 수 없습니다."));
    }
    let mut text = String::new();
    for line in lines(p) {
        let g: Vec<_> = line.g.iter().copied().filter(|g| within(g, r)).collect();
        if g.iter().any(|g| !g.readable) {
            return Err(format!("신고서의 {what} 글자를 확인할 수 없습니다."));
        }
        text.push_str(&joined(&g));
    }
    Ok(text)
}

/// 수정신고서 한 줄의 고친 금액. 위하고는 한 칸에 당초(빨간 윗줄, 어둡지 않아 `readable`이 아니다)와 정정(검은 아랫줄)을
/// 쓰고 아랫줄은 칸 아래 테두리를 조금 넘는다. 기준선으로 줄을 나눠 이웃 줄의 금액과 섞지 않는다.
fn corrected(p: &Page, row: Rect, min: f64, max: f64) -> Result<i64, String> {
    clear_layer(p, Rect::new(min, row.y, max, row.b + 1.5))?;
    if p.marked(interior(Rect::new(min, row.y, max, row.b))) {
        return Err("금액 칸의 도형·부호를 확인하세요.".into());
    }
    let mut g: Vec<_> =
        p.chars.iter().filter(|g| g.x < max && g.end > min && g.y - row.y > 3.5 && g.y - row.b <= 3.5).collect();
    if g.iter().any(|g| g.x < min || g.end > max) {
        return Err("금액 위치가 칸 경계에 걸려 있습니다.".into());
    }
    g.sort_by(|a, b| a.x.total_cmp(&b.x));
    let (before, after): (Vec<_>, Vec<_>) = g.into_iter().partition(|g| g.y - row.y <= 9.5);
    if before.iter().any(|g| g.readable) || (after.is_empty() && !before.is_empty()) {
        return Err("당초 금액과 고친 금액을 구분하지 못했습니다.".into());
    }
    money(after, p.one_glyph_per_object())
}

fn parse(p: &Page) -> Result<Withholding, String> {
    let ls = lines(p);
    let find = |label: &str| ls.iter().find_map(|l| l.span(label).map(|(x, r)| (l.y, x, r)));
    if find("원천징수이행상황신고서").is_none() || !ls.iter().any(|l| l.text.contains("별지제21호서식"))
    {
        return Err("원천징수이행상황신고서 PDF가 아닙니다.".into());
    }
    let date = |label: &str| -> Result<(i32, u32), String> {
        let err = || format!("신고서의 {label}을 읽지 못했습니다.");
        let (y, x, r) = find(label).ok_or_else(err)?;
        let g = region(p, r, f64::INFINITY, y, 4.);
        clear_layer(p, Rect::new(x, y - 8., g.last().ok_or_else(err)?.end, y + 3.))?;
        if g.iter().any(|g| !g.readable) {
            return Err(err());
        }
        let text = joined(&g);
        let c = YEAR_MONTH.captures(&text).ok_or_else(err)?;
        let month = c[2].parse().ok().filter(|m| (1..=12).contains(m)).ok_or_else(err)?;
        Ok((c[1].parse().map_err(|_| err())?, month))
    };
    let (earned, paid) = (date("귀속연월")?, date("지급연월")?);
    let choice = |label: &str| -> Result<bool, String> {
        let (y, x, r) = find(label).ok_or("신고서의 신고구분을 찾지 못했습니다.")?;
        let label = Rect::new(x, y - 8., r, y + 1.);
        clear_layer(p, label)?;
        Ok(circled(p, label))
    };
    let semiannual = match (choice("매월")?, choice("반기")?) {
        (true, false) => false,
        (false, true) => true,
        _ => return Err("신고서의 매월·반기 표시를 구분하지 못했습니다.".into()),
    };
    let amended = choice("수정")?;

    let (y, _, label_end) = find("법인명(상호)").ok_or("신고서의 상호 칸을 찾지 못했습니다.")?;
    let (_, rep_x, rep_end) = find("대표자").ok_or("신고서의 대표자 칸을 찾지 못했습니다.")?;
    let name = cell_text(p, (label_end + rep_x) / 2., y, "상호")?;
    if name.is_empty() || name.len() > 220 {
        return Err("신고서의 상호가 비었거나 확인할 수 없습니다.".into());
    }
    let representative = cell_text(p, rep_end + 25., y, "대표자").ok().filter(|s| !s.is_empty());

    let (head_y, code_x, code_end) = find("코드").ok_or("신고서의 코드 열을 찾지 못했습니다.")?;
    let (pay_mark, tax_mark) = (one(p, "⑤")?, one(p, "⑥")?);
    let (pay_x, tax_x) = (pay_mark.x + 1.5 * pay_mark.em, tax_mark.x + 1.5 * tax_mark.em);
    let mut rows: Vec<Row> = Vec::new();
    for a in p.chars.iter().filter(|g| g.text == "A" && g.y > head_y && g.x > code_x - 8. && g.x < code_end + 8.) {
        let code = joined(&region(p, code_x - 8., code_end + 8., a.y, 1.));
        if code.len() != 3 || !code[1..].bytes().all(|b| b.is_ascii_digit()) {
            return Err("신고서의 코드 열을 읽지 못했습니다.".into());
        }
        if rows.iter().any(|r| r.code == code) {
            return Err(format!("신고서에 {code} 줄이 두 번 있습니다."));
        }
        // 인원 칸은 좁아 테두리로 찾지 못한다. 코드 열과 총지급액 칸 사이를 읽는다.
        let cell = |x: f64| p.bounds(x, a.y).ok_or_else(|| format!("신고서의 {code} 줄 칸을 확인할 수 없습니다."));
        let pay = cell(pay_x)?;
        let [people, pay, tax] = if amended {
            let tax = cell(tax_x)?;
            [corrected(p, pay, code_end + 8., pay.x), corrected(p, pay, pay.x, pay.r), corrected(p, tax, tax.x, tax.r)]
        } else {
            [
                money(region(p, code_end + 8., pay.x, a.y, 2.5), p.one_glyph_per_object()),
                cell_amount(p, pay_x, a.y),
                cell_amount(p, tax_x, a.y),
            ]
        };
        rows.push(Row { people, pay, tax, code });
    }
    if let Some(code) = NEEDED.iter().find(|c| !rows.iter().any(|r| r.code == **c)) {
        return Err(format!("신고서에서 {code} 줄을 찾지 못했습니다. 지원하는 서식인지 확인하세요."));
    }
    rows.sort_by_key(|r| r.code.clone());
    Ok(Withholding { name, representative, semiannual, amended, earned, paid, rows })
}

pub fn read_bytes(bytes: &[u8]) -> Result<Withholding, String> {
    let (d, mut p) = first_page(bytes)?;
    // 위하고는 칸마다 배경을 먼저 칠하고 글자를 쓴다.
    p.drop_grounds();
    let read = parse(&p)?;
    // 부표는 이어서 붙지만 본지가 또 있으면 두 신고서를 한 파일로 뽑은 것이다.
    for &number in d.get_pages().keys().skip(1) {
        let text: String = d.extract_text_chunks(&[number]).into_iter().flatten().collect();
        let text = compact(&text);
        if ["신고구분", "귀속연월", "지급연월", "A01", "A99"].iter().all(|k| text.contains(k)) {
            return Err("신고서가 두 개 이상 든 PDF입니다. 한 신고서만 든 PDF를 선택하세요.".into());
        }
    }
    Ok(read)
}

pub fn read(path: &Path) -> Result<Withholding, String> {
    read_bytes(&super::read_limited(path, 32 * 1024 * 1024)?)
}

#[cfg(test)]
mod tests {
    use super::super::paint::Paint;
    use super::*;

    // 실제 신고서의 배치만 본뜬 가짜 본지. 이름·금액은 모두 지어낸 것이다.
    const CODES: [&str; 14] =
        ["A01", "A02", "A03", "A04", "A05", "A10", "A20", "A30", "A40", "A50", "A60", "A80", "A90", "A99"];
    const EM: f64 = 9.;

    fn put(p: &mut Page, x: f64, y: f64, text: &str) {
        for (i, c) in text.chars().enumerate() {
            let group = p.chars.len() + 1;
            let x = x + 4.5 * i as f64;
            p.chars.push(Glyph { x, y, end: x + 4.5, em: EM, text: c.into(), readable: true, group });
        }
    }
    fn mark(p: &mut Page, x: f64, y: f64) {
        p.paint.as_mut().unwrap().shapes.push(Rect::new(x - 10., y - 13., x + 10., y + 6.));
    }
    fn form(circles: &[f64], values: &[(&str, &str, &str, &str)]) -> Page {
        let mut p = Page { paint: Some(Paint::default()), height: 842., ..Default::default() };
        put(&mut p, 46., 27., "별지제21호서식");
        put(&mut p, 250., 48., "원천징수이행상황신고서");
        put(&mut p, 433., 44., "귀속연월");
        put(&mut p, 491., 45., "2025년01월");
        put(&mut p, 433., 62., "지급연월");
        put(&mut p, 491., 63., "2025년06월");
        for (x, label) in [(47., "매월"), (77., "반기"), (105., "수정"), (132., "연말")] {
            put(&mut p, x, 62., label);
        }
        for x in circles {
            mark(&mut p, x + 4.5, 62.);
        }
        put(&mut p, 98., 86., "법인명(상호)");
        put(&mut p, 158., 86., "가나상사");
        put(&mut p, 250., 83., "대표자");
        put(&mut p, 330., 86., "가상인");
        let r = &mut p.paint.as_mut().unwrap().rules;
        for (x, end) in [(156., 246.), (276., 400.)] {
            r.extend([Rect::new(x, 72., end, 72.), Rect::new(x, 95., end, 95.)]);
            r.extend([Rect::new(x, 72., x, 95.), Rect::new(end, 72., end, 95.)]);
        }
        put(&mut p, 136., 163., "코드");
        for (x, label) in [(161., "④인원"), (199., "⑤총지급액"), (257., "⑥소득세등")] {
            put(&mut p, x, 178., label);
        }
        for (i, code) in CODES.iter().enumerate() {
            let y = 194. + 12. * i as f64;
            put(&mut p, 138., y, code);
            let r = &mut p.paint.as_mut().unwrap().rules;
            for (x, end) in [(192., 250.), (250., 308.)] {
                r.extend([Rect::new(x, y - 9., end, y - 9.), Rect::new(x, y + 3., end, y + 3.)]);
                r.extend([Rect::new(x, y - 9., x, y + 3.), Rect::new(end, y - 9., end, y + 3.)]);
            }
            if let Some((_, people, pay, tax)) = values.iter().find(|v| v.0 == *code) {
                put(&mut p, 178., y, people);
                put(&mut p, 194., y, pay);
                put(&mut p, 252., y, tax);
            }
        }
        p
    }
    const VALUES: [(&str, &str, &str, &str); 2] =
        [("A01", "3", "12,000,000", "340,000"), ("A04", "2", "9,000", "-1,200")];

    #[test]
    fn reads_kind_period_name_and_each_row() {
        let r = parse(&form(&[77., 132.], &VALUES)).unwrap();
        assert_eq!((r.name.as_str(), r.representative.as_deref()), ("가나상사", Some("가상인")));
        assert_eq!((r.semiannual, r.earned, r.paid), (true, (2025, 1), (2025, 6)));
        assert_eq!(r.rows.len(), CODES.len());
        let of = |c: &str| r.row(c).map(|r| (r.people.clone(), r.pay.clone(), r.tax.clone())).unwrap();
        assert_eq!(of("A01"), (Ok(3), Ok(12_000_000), Ok(340_000)));
        assert_eq!(of("A04"), (Ok(2), Ok(9_000), Ok(-1_200)));
        assert_eq!(of("A03"), (Ok(0), Ok(0), Ok(0)), "빈 칸은 0");
        assert!(!parse(&form(&[47.], &VALUES)).unwrap().semiannual);
        assert!(r.belongs_to("가나 상사") && !r.belongs_to("다라상사"));
    }

    #[test]
    fn unclear_returns_are_refused() {
        assert!(parse(&form(&[], &VALUES)).unwrap_err().contains("매월·반기"));
        assert!(parse(&form(&[47., 77.], &VALUES)).unwrap_err().contains("매월·반기"));
        let mut p = form(&[77.], &VALUES);
        p.chars.retain(|g| !(g.y > 193. && g.y < 195. && g.x > 137. && g.x < 152.));
        assert!(parse(&p).unwrap_err().contains("A01"), "줄이 없으면 0으로 보지 않는다");
        let mut p = form(&[77.], &VALUES);
        p.chars.iter_mut().find(|g| g.text == "3" && g.y == 194.).unwrap().readable = false;
        p.chars.iter_mut().find(|g| g.text == "1" && g.y == 194. && g.x > 190.).unwrap().readable = false;
        let r = parse(&p).unwrap();
        assert!(r.row("A01").unwrap().people.is_err() && r.row("A01").unwrap().pay.is_err());
        assert_eq!(r.row("A01").unwrap().tax, Ok(340_000));
    }

    /// 실제 수정신고서처럼 윗줄은 칸 위에서 6.9(빨강), 아랫줄은 아래 테두리보다 0.7 아래에 쓴다.
    fn amended(rows: &[(&str, bool, &str, &str, &str)]) -> Page {
        let mut p = form(&[77., 105.], &[]);
        for (code, corrected, people, pay, tax) in rows {
            let top = 185. + 12. * CODES.iter().position(|c| c == code).unwrap() as f64;
            let from = p.chars.len();
            for (x, v) in [(178., people), (194., pay), (252., tax)] {
                put(&mut p, x, top + if *corrected { 12.7 } else { 6.9 }, v);
            }
            p.chars[from..].iter_mut().for_each(|g| g.readable = *corrected);
        }
        p
    }

    #[test]
    fn an_amended_return_gives_the_corrected_line_and_never_a_neighbour_or_the_first_amount() {
        let rows = [
            ("A01", false, "3", "12,000,000", "340,000"),
            ("A01", true, "4", "13,000,000", "350,000"),
            ("A02", false, "1", "500,000", "-1,000"),
            ("A02", true, "2", "700,000", "-2,000"),
            ("A03", true, "5", "900,000", "6,000"),
            ("A05", false, "7", "800,000", "7,000"),
        ];
        let p = amended(&rows);
        let r = parse(&p).unwrap();
        assert!(r.amended && !parse(&form(&[77.], &VALUES)).unwrap().amended);
        let of = |c: &str| r.row(c).map(|r| (r.people.clone(), r.pay.clone(), r.tax.clone())).unwrap();
        assert_eq!(of("A01"), (Ok(4), Ok(13_000_000), Ok(350_000)));
        assert_eq!(of("A02"), (Ok(2), Ok(700_000), Ok(-2_000)));
        assert_eq!(of("A03"), (Ok(5), Ok(900_000), Ok(6_000)), "당초에 없던 줄");
        assert_eq!(of("A04"), (Ok(0), Ok(0), Ok(0)));
        assert!(r.row("A05").unwrap().pay.is_err(), "당초만 있으면 0으로 보지 않는다");
        let mut p = amended(&rows);
        p.chars.iter_mut().for_each(|g| g.readable = true);
        assert!(parse(&p).unwrap().row("A01").unwrap().pay.is_err(), "색이 없으면 가려 읽지 않는다");
    }

    #[test]
    fn only_a_background_under_the_text_is_ignored() {
        for (before, read) in [(0, true), (usize::MAX, false)] {
            let mut p = form(&[77.], &VALUES);
            let paint = p.paint.as_mut().unwrap();
            paint.grounds.push((paint.shapes.len(), before));
            paint.shapes.push(Rect::new(192., 185., 250., 197.));
            p.drop_grounds();
            assert_eq!(parse(&p).unwrap().row("A01").unwrap().pay.is_ok(), read);
        }
    }

    // 실제 신고서는 저장소에 두지 않는다. WITHHOLDING_PDFS(;로 구분)를 주면 합계가 맞는지 본다.
    #[test]
    fn real_returns_add_up() {
        for f in std::env::var("WITHHOLDING_PDFS").unwrap_or_default().split(';').filter(|f| !f.is_empty()) {
            let r = read(Path::new(f)).unwrap();
            let sum = |of: fn(&Row) -> &Result<i64, String>| -> (i64, i64) {
                let v = |c: &str| r.row(c).map_or(0, |r| of(r).clone().unwrap());
                (["A10", "A20", "A30", "A40", "A47", "A50", "A60", "A80"].iter().map(|c| v(c)).sum(), v("A99"))
            };
            for (parts, total) in [sum(|r| &r.people), sum(|r| &r.pay), sum(|r| &r.tax)] {
                assert_eq!(parts, total);
                assert!(total > 0);
            }
            println!(
                "ok semiannual={} amended={} earned={:?} paid={:?} rows={}",
                r.semiannual,
                r.amended,
                r.earned,
                r.paid,
                r.rows.len()
            );
        }
    }
}
