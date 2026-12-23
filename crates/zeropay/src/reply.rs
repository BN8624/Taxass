// 제로페이 서버 응답(portal.js의 request가 모은 JSON)을 검사하고, 포털이 만들던 결제내역 엑셀과 같은 열로 바꾸는 모듈 [ZERO-D02]
//! 서버는 매장 식별값이 틀려도 오류 없이 0건으로 답한다(2026-12-23 실제 확인). 그래서 이 로그인의 사업장·매장
//! 목록에 연결한 매장이 있는지 보고, 요약의 건수·금액이 받은 행과 같을 때만 쓴다.

use anyhow::{Context, Result, ensure};
use calamine::Data;
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::state::{Period, PortalKey};

#[derive(Deserialize)]
pub struct Reply {
    from: NaiveDate,
    to: NaiveDate,
    business: String,
    store: String,
    businesses: Vec<String>,
    stores: Vec<String>,
    summary: Map<String, Value>,
    rows: Option<Vec<Map<String, Value>>>,
}

const HEADERS: [&str; 11] = [
    "거래일시",
    "사업자등록번호",
    "가맹점명",
    "거래고유번호",
    "결제구분(결제수단)",
    "결제상태",
    "결제(취소)금액",
    "즉시환급금",
    "수수료",
    "정산일",
    "비고",
];

/// 칸이 아예 없으면 사이트가 바뀐 것이므로 막고, null은 빈칸으로 본다.
fn text(row: &Map<String, Value>, name: &str) -> Result<String> {
    match row.get(name).with_context(|| format!("제로페이 응답에 {name} 칸이 없습니다."))? {
        Value::Null => Ok(String::new()),
        Value::String(text) => Ok(text.trim().to_owned()),
        Value::Number(number) => Ok(number.to_string()),
        _ => anyhow::bail!("제로페이 응답의 {name} 칸을 읽지 못했습니다."),
    }
}

fn number(row: &Map<String, Value>, name: &str) -> Result<i64> {
    text(row, name)?.parse().with_context(|| format!("제로페이 응답의 {name} 값이 비어 있거나 숫자가 아닙니다."))
}

fn day(text: String) -> String {
    match NaiveDate::parse_from_str(&text, "%Y%m%d") {
        Ok(date) if text.len() == 8 => date.to_string(),
        _ => text,
    }
}

fn time(text: String) -> String {
    if text.len() == 6 && text.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}:{}:{}", &text[..2], &text[2..4], &text[4..])
    } else {
        text
    }
}

fn business_no(text: String) -> String {
    if text.len() == 10 && text.is_ascii() { format!("{}-{}-{}", &text[..3], &text[3..5], &text[5..]) } else { text }
}

fn minus(text: String) -> String {
    if text.is_empty() || text == "0" { text } else { format!("-{text}") }
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
impl Reply {
    pub fn parse(json: &str) -> Result<Self> {
        let reply: Self = serde_json::from_str(json).context("제로페이 서버 응답을 읽지 못했습니다.")?;
        reply.reconcile()?;
        Ok(reply)
    }

    /// 요청한 기간과 연결한 매장의 응답인지 확인한다.
    pub fn check(&self, period: Period, key: &PortalKey) -> Result<()> {
        ensure!(period == Period { from: self.from, to: self.to }, "응답의 조회 기간이 요청한 기간과 다릅니다.");
        ensure!(
            self.business == key.business && self.store == key.store,
            "응답의 사업장·매장이 연결한 매장과 다릅니다."
        );
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.rows.as_ref().is_none_or(Vec::is_empty)
    }

    fn reconcile(&self) -> Result<()> {
        ensure!(
            self.businesses.contains(&self.business) && self.stores.contains(&self.store),
            "연결한 사업장·매장이 이 로그인의 목록에 없습니다. 로그인한 계정을 확인하세요."
        );
        let business = self.business.get(..10).context("연결한 사업장 번호를 확인하지 못했습니다.")?;
        let rows = self.rows.as_deref().unwrap_or_default();
        let total = number(&self.summary, "TOTAL_CNT")?;
        ensure!(
            i64::try_from(rows.len())? == total,
            "제로페이 합계는 {total}건인데 받은 거래는 {}건입니다. 다시 받아 주세요.",
            rows.len()
        );
        let mut amount = 0i64;
        let mut known = true;
        for row in rows {
            ensure!(
                text(row, "BIZ_NO")? == business && text(row, "AFLT_MANAGEMENT_NO")? == self.store,
                "연결한 매장이 아닌 거래가 들어 있습니다."
            );
            amount = amount
                .checked_add(number(row, "TRAN_AMT")?)
                .context("제로페이 거래금액 합계를 계산하지 못했습니다.")?;
            known &= matches!(text(row, "TRAN_STATE")?.as_str(), "결제완료" | "환불");
        }
        // 다른 상태(취소완료·부분환불)가 합계에 어떻게 들어가는지는 실제로 본 적이 없다. 그 행은 [ZERO-D01]이 알린다.
        if known {
            let total = number(&self.summary, "TOT_TRAN_AMT")?;
            ensure!(amount == total, "제로페이 합계는 {total}원인데 받은 거래는 {amount}원입니다. 다시 받아 주세요.");
        }
        Ok(())
    }

    /// 포털이 만드는 엑셀(`UI_HP_002_03_01.js`의 download)과 같은 열·부호·문구.
    pub fn table(&self) -> Result<Vec<Vec<Data>>> {
        let mut table = vec![
            vec![Data::String(format!("{} ~ {}", self.from, self.to))],
            HEADERS.iter().map(|name| Data::String((*name).into())).collect(),
        ];
        for row in self.rows.iter().flatten() {
            let mut means = text(row, "PAY_TYPE")?;
            let bank = text(row, "OTRAN_BANK_NM")?;
            if !bank.is_empty() {
                means.push_str(&format!("({bank})"));
            }
            let refund = text(row, "TAX_REFUND")?;
            if refund.parse::<f64>().is_ok_and(|n| n > 0.0) {
                means.push_str("(TAX FREE)");
            }
            let state = text(row, "TRAN_STATE")?;
            let mut amount = text(row, "TRAN_AMT")?;
            let mut fee = text(row, "AFLT_FEE")?;
            if state == "취소완료" {
                amount = minus(amount);
                fee = minus(fee);
            }
            if text(row, "OTRAN_BANK_CD")? == "PHC" {
                fee = "정산확인".into();
            }
            let at = format!("{} {}", day(text(row, "TRAN_OCC_DATE")?), time(text(row, "OTRAN_TIME")?));
            table.push(
                [
                    at.trim().to_owned(),
                    business_no(text(row, "BIZ_NO")?),
                    text(row, "AFLT_NM")?,
                    text(row, "TRAN_ID")?,
                    means,
                    state,
                    amount,
                    refund,
                    fee,
                    day(text(row, "DEPOSIT_SCH")?),
                    text(row, "MEMO")?.replace('"', "'"),
                ]
                .map(Data::String)
                .into(),
            );
        }
        Ok(table)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn row(id: &str, state: &str, amount: i64) -> Value {
        json!({"TRAN_OCC_DATE":"20260415","OTRAN_TIME":"090503","BIZ_NO":"0000000000","AFLT_MANAGEMENT_NO":"S1",
            "AFLT_NM":"가상 & 매장","TRAN_ID":id,"PAY_TYPE":"가상 상품권","OTRAN_BANK_NM":"가상은행","OTRAN_BANK_CD":"PKP",
            "TAX_REFUND":null,"TRAN_STATE":state,"TRAN_AMT":amount.to_string(),"AFLT_FEE":"10","DEPOSIT_SCH":"20260416","MEMO":""})
    }

    pub(crate) fn reply(rows: Vec<Value>) -> Value {
        let amount: i64 = rows.iter().map(|r| r["TRAN_AMT"].as_str().unwrap().parse::<i64>().unwrap()).sum();
        json!({"from":"2026-04-01","to":"2026-06-30","business":"00000000000000","store":"S1",
            "businesses":["00000000000000"],"stores":["S0","S1"],
            "summary":{"TOTAL_CNT":rows.len().to_string(),"TOT_TRAN_AMT":amount.to_string()},"rows":rows})
    }

    fn error(value: Value) -> String {
        Reply::parse(&value.to_string()).err().expect("막혀야 한다").to_string()
    }

    #[test]
    fn a_wrong_store_answering_zero_rows_is_not_an_empty_period() {
        let mut value = reply(vec![]);
        assert!(Reply::parse(&value.to_string()).unwrap().is_empty());
        value["stores"] = json!(["S0"]);
        assert!(error(value).contains("목록에 없습니다"));
        let mut value = reply(vec![]);
        value["businesses"] = json!([]);
        assert!(error(value).contains("목록에 없습니다"));
        let mut value = reply(vec![]);
        value["summary"]["TOTAL_CNT"] = json!(null);
        assert!(error(value).contains("TOTAL_CNT"));
    }

    #[test]
    fn rows_must_match_the_site_count_and_amount() {
        let good = reply(vec![row("1", "결제완료", 1000), row("2", "환불", 300)]);
        assert!(!Reply::parse(&good.to_string()).unwrap().is_empty());
        let mut value = good.clone();
        value["rows"].as_array_mut().unwrap().pop();
        assert!(error(value).contains("2건인데 받은 거래는 1건"));
        let mut value = good.clone();
        value["rows"] = json!(null);
        assert!(error(value).contains("받은 거래는 0건"));
        let mut value = good.clone();
        value["rows"][0]["TRAN_AMT"] = json!("999");
        assert!(error(value).contains("1300원인데 받은 거래는 1299원"));
        let mut value = good.clone();
        value["rows"][0]["TRAN_AMT"] = json!(null);
        assert!(error(value).contains("TRAN_AMT"));
        let mut value = good.clone();
        value["rows"][1]["AFLT_MANAGEMENT_NO"] = json!("S0");
        assert!(error(value).contains("연결한 매장이 아닌"));
        // 처음 보는 상태는 합계에 드는 방식을 모르므로 막지 않는다.
        let mut value = reply(vec![row("1", "결제완료", 1000), row("2", "부분환불", 300)]);
        value["summary"]["TOT_TRAN_AMT"] = json!("1000");
        assert!(Reply::parse(&value.to_string()).is_ok());
    }

    #[test]
    fn a_reply_for_another_period_or_store_is_refused() {
        let reply = Reply::parse(&reply(vec![row("1", "결제완료", 1000)]).to_string()).unwrap();
        let period = Period::from_months("2026-04", "2026-06").unwrap();
        let key = |business: &str, store: &str| PortalKey { business: business.into(), store: store.into() };
        assert!(reply.check(period, &key("00000000000000", "S1")).is_ok());
        assert!(reply.check(period, &key("00000000000000", "S0")).is_err());
        assert!(reply.check(period, &key("00000000000001", "S1")).is_err());
        assert!(reply.check(Period::from_months("2026-04", "2026-05").unwrap(), &key("00000000000000", "S1")).is_err());
    }

    #[test]
    fn columns_match_the_portal_workbook() {
        let mut taxfree = row("3", "결제완료", 2000);
        taxfree["TAX_REFUND"] = json!("150");
        taxfree["OTRAN_BANK_CD"] = json!("PHC");
        taxfree["MEMO"] = json!("가상 \"메모\"");
        let value = reply(vec![row("1", "결제완료", 1000), row("2", "취소완료", 300), taxfree]);
        let table = Reply::parse(&value.to_string()).unwrap().table().unwrap();
        let cells = |i: usize| table[i].iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(cells(0), ["2026-04-01 ~ 2026-06-30"]);
        assert_eq!(cells(1), HEADERS);
        assert_eq!(
            cells(2),
            [
                "2026-04-15 09:05:03",
                "000-00-00000",
                "가상 & 매장",
                "1",
                "가상 상품권(가상은행)",
                "결제완료",
                "1000",
                "",
                "10",
                "2026-04-16",
                ""
            ]
        );
        assert_eq!(cells(3)[5..9], ["취소완료", "-300", "", "-10"]);
        assert_eq!(cells(4)[4], "가상 상품권(가상은행)(TAX FREE)");
        assert_eq!(cells(4)[6..], ["2000", "150", "정산확인", "2026-04-16", "가상 '메모'"]);
        let mut value = reply(vec![row("1", "결제완료", 1000)]);
        value["rows"][0].as_object_mut().unwrap().remove("DEPOSIT_SCH");
        assert!(Reply::parse(&value.to_string()).unwrap().table().unwrap_err().to_string().contains("DEPOSIT_SCH"));
    }
}
