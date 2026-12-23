//! 이자배당소득(위하고 이자배당소득조회). 원천징수이행상황신고서처럼 이자·배당·법인원천으로 나눈다. [PAY-D18]

use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate};
use regex::Regex;

use crate::ledger::{Ledger, parse_pay_date, parse_year_month};
use crate::source::{INTEREST, Sheet, num};

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PayoutKind {
    Interest,
    Dividend,
    /// 소득자가 법인(신고서 A80). 이자·배당을 나누지 않는다.
    Corporate,
    /// 소득구분 코드로 이자인지 배당인지 알 수 없다. 표에 넣지 않고 확인 사항으로 알린다.
    Unknown,
}

/// 같은 사람·같은 귀속월·같은 지급 반기의 지급을 합친 한 줄. 식별번호는 남기지 않는다.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Payout {
    pub kind: PayoutKind,
    pub name: String,
    pub nonresident: bool,
    pub year: i32,
    pub month: u32,
    pub paid: NaiveDate,
    /// 지급총액·소득/법인세·지방소득세·농특세
    pub amounts: [i64; 4],
    /// 원천의 소득구분 글자(`[151] …`)
    pub income: String,
    /// 식별번호와 이름만으로 법인인지 개인인지 정하지 못해 개인으로 둔 줄
    pub uncertain: bool,
}

impl Payout {
    pub fn label(&self) -> String {
        if self.nonresident { format!("{}(비거주)", self.name) } else { self.name.clone() }
    }

    /// 지급 반기: 0 상반기, 1 하반기, 2 다음 해 1월
    pub(crate) fn half(&self, year: i32) -> usize {
        if self.paid.year() > year { 2 } else { usize::from(self.paid.month() > 6) }
    }

    /// 신고 마감에서 이 줄이 들어가는 달. 반기 신고는 지급월(다음 해 1월 지급은 12월), 월별 신고는 귀속월이고
    /// 전년도 이전 귀속분만 지급월이다.
    pub(crate) fn slot(&self, year: i32, semiannual: bool) -> usize {
        if self.paid.year() > year {
            12
        } else if semiannual || self.year < year {
            self.paid.month() as usize
        } else {
            self.month as usize
        }
    }
}

static RE_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\[(\d+)\]").unwrap());
static RE_COMPANY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\(주\)|（주）|㈜|주식회사|유한회사|유한책임회사|합자회사|합명회사|법인").unwrap());
static RE_MAYBE_COMPANY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\((유|재|사|합)\)|조합|은행|금고|재단|공사|공단|협회|투자신탁|펀드|\b(inc|ltd|llc|llp|lp|corp|corporation|company|co|gmbh|ag|s\.?a|b\.?v|plc|limited|fund|trust|bank)\b\.?").unwrap()
});

fn kind_of(income: &str) -> PayoutKind {
    match RE_CODE.captures(income).and_then(|c| c[1].parse::<u32>().ok()) {
        Some(111..=127) => PayoutKind::Interest,
        Some(151..=167) => PayoutKind::Dividend,
        _ => PayoutKind::Unknown,
    }
}

/// 소득자가 법인인지. 정할 수 없으면 None. 13자리 번호는 뒤를 가린 채 온다.
/// 사업자등록번호 가운데 두 자리 81~88은 법인, 80·89는 법인 아닌 단체다.
fn corporate(id: &str, business: &str, name: &str) -> Option<bool> {
    let plain = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '*').collect::<String>();
    let (id, business) = (plain(id), plain(business));
    let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let named = if RE_COMPANY.is_match(name) {
        Some(true)
    } else if RE_MAYBE_COMPANY.is_match(name) {
        None
    } else {
        Some(false)
    };
    if let Some(no) = [&id, &business].into_iter().find(|s| s.len() == 10 && all_digits(s)) {
        return match &no[3..5] {
            "81" | "82" | "83" | "84" | "85" | "86" | "87" | "88" => Some(true),
            "80" | "89" => None,
            _ if named == Some(false) => Some(false),
            _ => None,
        };
    }
    if id.len() == 13 && all_digits(&id[..6]) {
        let part = |r: std::ops::Range<usize>| id[r].parse::<u32>().unwrap_or(0);
        // 앞 여섯 자리가 생년월일이 아니면 법인등록번호다.
        if !(1..=12).contains(&part(2..4)) || !(1..=31).contains(&part(4..6)) {
            return Some(true);
        }
    }
    named
}

struct Row {
    person: String,
    corporate: Option<bool>,
    payout: Payout,
}

impl Ledger {
    /// 이자배당소득 파일(도우미 파일 하나, 또는 화면에서 거주·비거주를 따로 받은 두 파일)을 읽어 `payouts`에 넣는다.
    pub(crate) fn read_interest(&mut self, sheets: &[&Sheet]) -> Result<(), String> {
        // 거주구분이 적힌 파일은 혼자 둘 다 담고 있어 다른 파일과 함께 넣으면 두 번 더해진다.
        if let [a, b, rest @ ..] = sheets
            && (!rest.is_empty() || a.has_residence() || b.has_residence() || a.is_nonresident() == b.is_nonresident())
        {
            return Err("이자배당소득은 거주·비거주 파일을 하나씩만 넣으세요.".into());
        }
        let mut rows: Vec<Row> = Vec::new();
        for s in sheets {
            self.interest_rows(s, &mut rows)?;
        }
        if let [s] = sheets
            && !s.has_residence()
            && !s.is_nonresident()
        {
            self.note(format!(
                "{INTEREST} 파일에 비거주자 구분이 없어 모두 거주자로 보았습니다. 비거주자에게 지급한 것이 있으면 위하고 이자배당소득조회에서 구분 ‘2.비거주’로 받은 파일도 이름을 ‘업체-{INTEREST}(비거주)-연도.xlsx’로 해서 함께 넣으세요."
            ));
        }
        let mut index: HashMap<_, usize> = HashMap::new();
        for r in rows {
            let mut p = r.payout;
            p.uncertain = r.corporate.is_none();
            if r.corporate == Some(true) {
                p.kind = PayoutKind::Corporate;
            }
            // 월별 신고에서 전년도 이전 귀속분은 지급월마다 신고기간이 달라 합치지 않는다.
            let paid = if p.year < self.year { p.paid.month() } else { 0 };
            let half = if self.semiannual { p.half(self.year) } else { 0 };
            let income = if p.kind == PayoutKind::Unknown { p.income.clone() } else { String::new() };
            let key = (p.kind, p.nonresident, r.person, p.year, p.month, half, paid, income);
            match index.get(&key) {
                Some(&i) => {
                    let old: &mut Payout = &mut self.payouts[i];
                    for (sum, x) in old.amounts.iter_mut().zip(p.amounts) {
                        *sum = sum.checked_add(x).ok_or("금액 합계가 너무 큽니다.")?;
                    }
                    old.uncertain |= p.uncertain;
                    old.paid = old.paid.min(p.paid);
                }
                None => {
                    index.insert(key, self.payouts.len());
                    self.payouts.push(p);
                }
            }
        }
        self.payouts.sort_by_key(|p| (p.year, p.month));
        Ok(())
    }

    fn interest_rows(&mut self, s: &Sheet, rows: &mut Vec<Row>) -> Result<(), String> {
        let name = s.need(1, "소득자명")?;
        let id = s.need(1, "주민(사업자)등록번호")? + 1;
        let income = s.need(1, "소득구분")?;
        let attribution = s.need(1, "귀속년월")?;
        let date = s.need(1, "지급년월일")?;
        let cols = [s.need(1, "지급총액")?, s.need(1, "소득/법인세")?, s.need(1, "지방소득세")?, s.need(1, "농특세")?];
        let (residence, business, corporate_tax) =
            (s.header(1, "거주구분"), s.header(1, "사업자등록번호"), s.header(1, "법인세"));
        let first = rows.len();
        let (mut total_row, mut all, mut skipped) = (0, [0i64; 4], 0);
        // 다음 해 귀속이라 뺀 줄도 법인세 합계에는 들어 있다.
        let mut skipped_tax: Vec<(Option<bool>, i64)> = Vec::new();
        for row in s.rows_after(1) {
            let label = s.at(row, id);
            if s.at(row, name).is_empty() && ["연간소득계", "소액징수계", "소액제외계"].contains(&label)
            {
                if label == "연간소득계" {
                    total_row = row;
                }
                continue;
            }
            let person = self.person_key(s, row, id, name)?;
            let paid = parse_pay_date(s.at(row, date), s.date1904).ok_or_else(|| s.err(row, "지급일을 확인하세요."))?;
            if paid.year() != self.year && !(paid.year() == self.year + 1 && paid.month() == 1) {
                return Err(s.err(row, "지급연도가 섞여 있습니다. 한 연도씩 내보내세요."));
            }
            let (year, month) = parse_year_month(s.at(row, attribution), s.date1904)
                .ok_or_else(|| s.err(row, "귀속년월을 확인하세요."))?;
            if (year, month) > (paid.year(), paid.month()) {
                return Err(s.err(row, "귀속년월이 지급일보다 늦습니다."));
            }
            let mut amounts = [0; 4];
            for (i, &c) in cols.iter().enumerate() {
                amounts[i] = s.money(row, c, i == 0)?;
                all[i] = all[i].checked_add(amounts[i]).ok_or("금액 합계가 너무 큽니다.")?;
            }
            let nonresident = match if residence > 0 { s.at(row, residence) } else { "" } {
                "거주" => false,
                "비거주" => true,
                "" if residence == 0 => s.is_nonresident(),
                _ => return Err(s.err(row, "거주 구분을 확인하세요.")),
            };
            let who = s.at(row, name).to_string();
            let corporate = corporate(label, if business > 0 { s.at(row, business) } else { "" }, &who);
            if year > self.year {
                skipped += 1;
                skipped_tax.push((corporate, amounts[1]));
                continue;
            }
            let income = s.at(row, income).to_string();
            let kind = kind_of(&income);
            rows.push(Row {
                person,
                corporate,
                payout: Payout { kind, name: who, nonresident, year, month, paid, amounts, income, uncertain: false },
            });
        }
        let read = rows.len() - first + skipped;
        if total_row != 0 {
            for (i, &c) in cols.iter().enumerate() {
                if all[i] != s.money(total_row, c, false)? {
                    return Err(s.err(total_row, "지급 상세와 연간소득계의 금액 또는 세액이 다릅니다."));
                }
            }
        } else if read > 0 {
            self.note(format!(
                "{INTEREST} 파일에 ‘연간소득계’ 줄이 없어 빠진 건이 있는지 확인하지 못했습니다. 읽은 {read}건, 지급액 합계 {}원을 위하고 화면과 대조하세요.",
                num(all[0])
            ));
        }
        if skipped > 0 {
            self.note(format!(
                "{INTEREST}에서 귀속년월이 {}년인 다음 해 1월 지급분 {skipped}건은 이 해 자료가 아니어서 뺐습니다.",
                self.year + 1
            ));
        }
        // 위하고가 따로 주는 법인세 합계로 이름·번호 판정을 확정하거나 의심한다.
        if total_row != 0 && corporate_tax > 0 && !s.at(total_row, corporate_tax).is_empty() {
            let want = s.money(total_row, corporate_tax, false)?;
            let tax = |state: Option<bool>| -> i64 {
                rows[first..].iter().filter(|r| r.corporate == state).map(|r| r.payout.amounts[1]).sum::<i64>()
                    + skipped_tax.iter().filter(|(c, _)| *c == state).map(|(_, t)| t).sum::<i64>()
            };
            let (sure, unsure) = (tax(Some(true)), tax(None));
            if want == sure || want == sure + unsure {
                for r in rows[first..].iter_mut().filter(|r| r.corporate.is_none() && r.payout.amounts[1] != 0) {
                    r.corporate = Some(want != sure);
                }
            } else {
                self.note(format!(
                    "{INTEREST}의 법인세 합계는 {}원인데 법인으로 본 소득자의 세액은 {}원입니다. 법인원천 표와 원천징수이행상황신고서의 법인원천(A80)을 대조하세요.",
                    num(want),
                    num(sure)
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn income_codes_split_interest_from_dividends() {
        for (text, kind) in [
            ("[111] 가", PayoutKind::Interest),
            ("[127] 가", PayoutKind::Interest),
            ("[151] 가", PayoutKind::Dividend),
            ("[167] 가", PayoutKind::Dividend),
            ("[128] 가", PayoutKind::Unknown),
            ("[150] 가", PayoutKind::Unknown),
            ("[168] 가", PayoutKind::Unknown),
            ("배당", PayoutKind::Unknown),
        ] {
            assert_eq!(kind_of(text), kind, "{text}");
        }
    }

    #[test]
    fn corporate_recipients() {
        for (id, business, name, want) in [
            ("800101-*******", "", "배당갑", Some(false)),
            ("110111-*******", "1238100001", "가상투자", Some(true)),
            ("110111-*******", "", "가상투자(주)", Some(true)),
            ("110111-*******", "", "가상조합", None),
            ("134511-*******", "", "가상투자", Some(true)),
            ("123-86-00001", "", "가상투자", Some(true)),
            ("123-45-00001", "", "배당을", Some(false)),
            ("123-45-00001", "", "가상투자(주)", None),
            ("123-80-00001", "", "가상종중", None),
            ("", "", "VIRTUAL PERSON", Some(false)),
            ("", "", "VIRTUAL HOLDINGS LTD.", None),
            ("M12345678", "", "VIRTUAL PERSON", Some(false)),
        ] {
            assert_eq!(corporate(id, business, name), want, "{id} {business} {name}");
        }
    }
}
