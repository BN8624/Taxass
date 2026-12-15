// 여신금융협회 카드매출 사이트(cardsales.or.kr)의 조회·엑셀 요청 주소를 만들고 응답을 해석하는 모듈
use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use scraper::{Html, Selector};
use serde::Deserialize;

use crate::period::DaySummary;

pub const BASE_URL: &str = "https://www.cardsales.or.kr";
const TERM_PAGE: &str = "/page/purchase/term";
const DETAIL_EXCEL: &str = "/page/api/purchase/termDetailExcel";
const DATE_CODE: &str = "PCA_DATE"; // 매입일 기준
const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// 가맹점그룹.
#[derive(Debug, Clone, Deserialize)]
pub struct MerchantGroup {
    pub code: String,
    #[serde(rename = "codeName")]
    pub name: String,
}

fn with_query(path: &str, pairs: &[(&str, &str)]) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        q.append_pair(k, v);
    }
    format!("{path}?{}", q.finish())
}

/// 기간별 매입내역 [조회] 화면 주소 (사이트 상대 경로).
pub fn term_url(group: &str, start: NaiveDate, end: NaiveDate) -> String {
    let (s, e) = (start.format("%Y-%m-%d").to_string(), end.format("%Y-%m-%d").to_string());
    with_query(
        TERM_PAGE,
        &[
            ("q.searchDateCode", DATE_CODE),
            ("q.merGrpId", group),
            ("q.cardCo", ""),
            ("q.merNo", ""),
            ("q.searchStrDate", &s),
            ("q.searchEndDate", &e),
            ("q.dataPerPage", "20"),
        ],
    )
}

/// 선택한 매입일자들의 [상세조회] → [엑셀] 다운로드 주소 (사이트 상대 경로).
pub fn detail_excel_url(group: &str, days: &[DaySummary]) -> String {
    let total_cnt = comma(days.iter().map(|d| d.count as i64).sum());
    let total_amt = comma(days.iter().map(|d| d.amount).sum());
    let mut pairs = vec![
        ("merGrpId", group),
        ("merNo", ""),
        ("searchDateCode", DATE_CODE),
        ("cardCo", ""),
        ("totalCnt", total_cnt.as_str()),
        ("selectAmt", total_amt.as_str()),
    ];
    pairs.extend(days.iter().map(|d| ("chkArr", d.date.as_str())));
    with_query(DETAIL_EXCEL, &pairs)
}

/// 엑셀 응답이 진짜 .xls(OLE) 파일인지 확인한다.
pub fn check_xls(bytes: &[u8]) -> Result<()> {
    if !bytes.starts_with(&OLE_MAGIC) {
        bail!("엑셀 대신 다른 응답이 왔습니다 (로그인이 풀렸을 수 있습니다)");
    }
    Ok(())
}

/// 1234567 → "1,234,567" (사이트 화면 표기와 같게).
fn comma(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// 조회 결과 HTML에서 매입일자별 체크박스 값과 건수(tcnt)·금액(amt)을 읽는다.
pub fn parse_term_page(html: &str, expected_start: &str) -> Result<Vec<DaySummary>> {
    let page = Html::parse_document(html);
    let selector = |css| Selector::parse(css).expect("static selector");
    if page.select(&selector("form#searchForm")).next().is_none() {
        bail!("조회 화면이 아닙니다 (로그인이 풀렸을 수 있습니다)");
    }
    let start = page
        .select(&selector("#oldSearchStrDate"))
        .next()
        .and_then(|e| e.attr("value"))
        .context("조회 결과에서 조회 기간을 찾지 못했습니다")?;
    if start != expected_start {
        bail!("조회 시작일이 요청({expected_start})과 다릅니다: {start}");
    }
    let body = page.select(&selector("tbody#tbodyMain")).next().context("조회 결과 표를 찾지 못했습니다")?;
    let date_col = selector("input[name=chkArrBase]");
    let amount_col = selector("input[name=amt]");
    let count_col = selector("input[name=tcnt]");
    let mut out = Vec::new();
    for row in body.select(&selector("tr")) {
        let value = |col: &Selector| row.select(col).next().and_then(|e| e.attr("value"));
        let Some(date) = value(&date_col) else {
            let text = row.text().collect::<String>();
            if out.is_empty()
                && matches!(
                    text.trim().trim_end_matches('.'),
                    "조회된 내역이 없습니다" | "조회된 데이터가 없습니다" | "조회 결과가 없습니다"
                )
            {
                continue;
            }
            bail!("조회 결과 행에서 매입일자를 찾지 못했습니다");
        };
        NaiveDate::parse_from_str(date, "%Y%m%d").context("매입일자가 올바르지 않습니다")?;
        let amount = value(&amount_col).context("조회 결과 행에서 금액을 찾지 못했습니다")?.parse()?;
        let count = value(&count_col).context("조회 결과 행에서 건수를 찾지 못했습니다")?.parse()?;
        out.push(DaySummary { date: date.to_owned(), count, amount });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: &str = r#"<tr style="cursor: pointer;" id="mainHistoryTr">
        <td><input type="checkbox" name="chkArrBase" id="chk{i}" value="{d}"></td>
        <td>2026-11-01</td><td>2</td><td>410,000</td>
        <input type="hidden" name="amt" id="amt{i}" value="{a}">
        <input type="hidden" name="tcnt" id="tcnt{i}" value="{c}">
    </tr>"#;

    fn page(rows: &[(&str, i64, u64)], start: &str) -> String {
        let body: String = rows
            .iter()
            .enumerate()
            .map(|(i, (d, a, c))| {
                ROW.replace("{i}", &i.to_string())
                    .replace("{d}", d)
                    .replace("{a}", &a.to_string())
                    .replace("{c}", &c.to_string())
            })
            .collect();
        format!(
            r#"<form id="searchForm"><input type="hidden" name="q.oldSearchStrDate" id="oldSearchStrDate" value="{start}"/>
            <table><tbody id="tbodyMain">{body}</tbody></table></form>"#
        )
    }

    #[test]
    fn parses_day_rows() {
        let html = page(&[("20261101", 410000, 2), ("20261103", -5000, 7)], "2026-11-01");
        let days = parse_term_page(&html, "2026-11-01").unwrap();
        assert_eq!(
            days,
            vec![
                DaySummary { date: "20261101".into(), count: 2, amount: 410000 },
                DaySummary { date: "20261103".into(), count: 7, amount: -5000 },
            ]
        );
    }

    #[test]
    fn handles_html_formatting_without_silently_dropping_days() {
        let start = "2026-11-01";
        let html = page(&[("20261101", 410000, 2), ("20261102", 0, 1)], start);
        let quoted = html.replacen(r#"id="mainHistoryTr""#, "id='mainHistoryTr'", 1);
        assert_eq!(parse_term_page(&quoted, start).unwrap().len(), 2);
        let changed = html.replacen("mainHistoryTr", "unknown", 1).replacen("chkArrBase", "unknown", 1);
        assert!(parse_term_page(&changed, start).is_err());
        assert!(parse_term_page(&page(&[], start).replace("tbodyMain", "unknown"), start).is_err());
    }

    #[test]
    fn empty_result_and_wrong_pages() {
        assert!(parse_term_page(&page(&[], "2026-11-01"), "2026-11-01").unwrap().is_empty());
        assert!(parse_term_page(&page(&[], "2026-10-01"), "2026-11-01").is_err());
        assert!(parse_term_page("<html>login</html>", "2026-11-01").is_err());
    }

    #[test]
    fn builds_request_urls() {
        let d = |s| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        assert_eq!(
            term_url("1000000001", d("2026-11-01"), d("2026-11-30")),
            "/page/purchase/term?q.searchDateCode=PCA_DATE&q.merGrpId=1000000001&q.cardCo=&q.merNo=&q.searchStrDate=2026-11-01&q.searchEndDate=2026-11-30&q.dataPerPage=20"
        );
        let days = [
            DaySummary { date: "20261101".into(), count: 2, amount: 410000 },
            DaySummary { date: "20261103".into(), count: 1000, amount: 14923000 },
        ];
        assert_eq!(
            detail_excel_url("1000000001", &days),
            "/page/api/purchase/termDetailExcel?merGrpId=1000000001&merNo=&searchDateCode=PCA_DATE&cardCo=&totalCnt=1%2C002&selectAmt=15%2C333%2C000&chkArr=20261101&chkArr=20261103"
        );
    }

    #[test]
    fn checks_xls_magic() {
        assert!(check_xls(&OLE_MAGIC).is_ok());
        assert!(check_xls(b"<html>").is_err());
    }

    #[test]
    fn formats_commas() {
        assert_eq!(comma(0), "0");
        assert_eq!(comma(999), "999");
        assert_eq!(comma(15336700), "15,336,700");
        assert_eq!(comma(-1234), "-1,234");
    }
}
