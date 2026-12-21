// 여신금융협회 카드매출 사이트(cardsales.or.kr)의 조회·엑셀 요청 주소를 만들고 응답을 해석하는 모듈
use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use scraper::{Html, Selector};
use serde::Deserialize;

use crate::period::DaySummary;

pub const DAILY_PAGE_SIZE: u64 = 20;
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
            ("q.dataPerPage", &DAILY_PAGE_SIZE.to_string()),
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
pub fn parse_term_page(html: &str, expected_start: &str, expected_end: &str) -> Result<Vec<DaySummary>> {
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
    if let Some(end) = page.select(&selector("#oldSearchEndDate")).next()
        && end.attr("value") != Some(expected_end)
    {
        bail!("조회 종료일이 요청({expected_end})과 다릅니다");
    }
    let (from, to) = (expected_start.parse::<NaiveDate>()?, expected_end.parse::<NaiveDate>()?);
    // 서버가 요청한 한 페이지보다 작은 단위로 잘랐다면 부분자료를 완료로 내보내지 않는다.
    let more = page.select(&selector("a[rel~=next], nav a[href], .paging a[href], .pagination a[href]")).any(|a| {
        if a.attr("aria-disabled") == Some("true")
            || a.value().classes().any(|class| class == "disabled")
            || a.parent().and_then(scraper::ElementRef::wrap).is_some_and(|p| {
                p.attr("aria-disabled") == Some("true") || p.value().classes().any(|s| s == "disabled")
            })
        {
            return false;
        }
        let href = a.attr("href").unwrap_or("");
        let label = a.text().collect::<String>();
        a.attr("rel").is_some_and(|s| s.split_whitespace().any(|r| r == "next"))
            || (href.to_ascii_lowercase().contains("page")
                && (label.trim().starts_with("다음") || label.trim().parse::<usize>().is_ok_and(|n| n > 1)))
    });
    if more {
        bail!("조회 결과가 여러 쪽입니다. 한 쪽만으로는 전체 일자를 확인할 수 없습니다");
    }
    let mut explicit_empty = false;
    let mut seen = std::collections::HashSet::new();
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
                && !explicit_empty
                && matches!(
                    text.trim().trim_end_matches('.'),
                    "조회된 내역이 없습니다"
                        | "조회된 데이터가 없습니다"
                        | "조회 결과가 없습니다"
                        | "조회된 결과가 없습니다"
                )
            {
                explicit_empty = true;
                continue;
            }
            // 실제 빈 조회 문구를 확인할 수 있게 행 문구를 남긴다(R-4). 거래 행이 아니므로 짧게 자른다.
            let shown: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
            bail!("조회 결과 행에서 매입일자를 찾지 못했습니다 (행 문구: \"{shown}\")");
        };
        let parsed = NaiveDate::parse_from_str(date, "%Y%m%d").context("매입일자가 올바르지 않습니다")?;
        if explicit_empty || !(from..=to).contains(&parsed) || !seen.insert(parsed) {
            bail!("매입일자 {parsed}가 조회 범위와 다르거나 조회 결과가 중복·충돌합니다");
        }
        let amount = value(&amount_col).context("조회 결과 행에서 금액을 찾지 못했습니다")?.parse()?;
        let count = value(&count_col).context("조회 결과 행에서 건수를 찾지 못했습니다")?.parse()?;
        out.push(DaySummary { date: date.to_owned(), count, amount });
    }
    if out.is_empty() && !explicit_empty {
        bail!("조회가 완료된 0건 결과인지 확인할 수 없습니다");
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
        let days = parse_term_page(&html, "2026-11-01", "2026-11-30").unwrap();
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
        assert_eq!(parse_term_page(&quoted, start, "2026-11-30").unwrap().len(), 2);
        let changed = html.replacen("mainHistoryTr", "unknown", 1).replacen("chkArrBase", "unknown", 1);
        assert!(parse_term_page(&changed, start, "2026-11-30").is_err());
        assert!(parse_term_page(&page(&[], start).replace("tbodyMain", "unknown"), start, "2026-11-30").is_err());
    }

    #[test]
    fn empty_result_and_wrong_pages() {
        let blank = page(&[], "2026-11-01");
        assert!(parse_term_page(&blank, "2026-11-01", "2026-11-30").is_err());
        let empty = blank.replace("</tbody>", "<tr><td>조회된 내역이 없습니다.</td></tr></tbody>");
        assert!(parse_term_page(&empty, "2026-11-01", "2026-11-30").unwrap().is_empty());
        let observed = blank.replace("</tbody>", "<tr><td colspan=\"5\">조회된 결과가 없습니다.</td></tr></tbody>");
        assert!(parse_term_page(&observed, "2026-11-01", "2026-11-30").unwrap().is_empty());
        assert!(parse_term_page(&page(&[], "2026-10-01"), "2026-11-01", "2026-11-30").is_err());
        assert!(parse_term_page("<html>login</html>", "2026-11-01", "2026-11-30").is_err());
        let other = blank.replace("</tbody>", "<tr><td>검색 결과   없음</td></tr></tbody>");
        let error = parse_term_page(&other, "2026-11-01", "2026-11-30").unwrap_err().to_string();
        assert!(error.contains("\"검색 결과 없음\""), "{error}");
    }

    #[test]
    fn daily_query_rejects_another_month_or_duplicated_day() {
        let start = "2026-11-01";
        for rows in [vec![("20261201", 10000, 1)], vec![("20261101", 10000, 1), ("20261101", 10000, 1)]] {
            assert!(parse_term_page(&page(&rows, start), start, "2026-11-30").is_err());
        }
    }

    #[test]
    fn announced_next_page_is_not_a_complete_summary() {
        let start = "2026-11-01";
        let html = page(&[("20261101", 410000, 2)], start);
        for nav in ["<nav><a href='?page=2'>다음</a></nav>", "<a rel='next' href='?p=2'>›</a>"] {
            assert!(parse_term_page(&(html.clone() + nav), start, "2026-11-30").is_err());
        }
        let disabled = html + "<nav><span class='disabled'><a rel='next' href='?page=2'>다음</a></span></nav>";
        assert_eq!(parse_term_page(&disabled, start, "2026-11-30").unwrap().len(), 1);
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
