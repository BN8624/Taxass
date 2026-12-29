use chrono::{Datelike, NaiveDate};
use std::collections::{BTreeMap, VecDeque};

mod calendar;
mod excel;
mod lag;
#[cfg(test)]
mod tests;
pub use excel::{Kind, compare_payouts, kind, partner_balances, partner_ledger, review, review_direct, review_files};

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    Matched,
    Check,
    NeedDetails,
    /// 매입내역에 빠진 날이 있어 차액을 원장 차이로 볼 수 없음
    MissingPurchases,
    Difference,
    /// 매입내역에는 있으나 원장에 없는 카드사
    NoLedger,
}

pub struct Review {
    pub company: Option<String>,
    pub cards: Vec<Card>,
    pub unassigned: Vec<crate::model::Unassigned>,
    pub ledgers: crate::Sources,
    pub purchases: crate::Sources,
}

pub type Daily = BTreeMap<NaiveDate, i64>;

#[derive(Debug)]
pub struct Payment {
    pub date: NaiveDate,
    pub amount: i64,
    pub sources: Vec<(Option<NaiveDate>, i64)>,
}

/// 월말까지 지급된 매출이 다음 달에 취소된 건. 그 달 잔액에는 없던 일이라 합계에 넣지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LateCancel {
    pub trade: NaiveDate,
    pub bought: NaiveDate,
    pub amount: i64,
}

#[derive(Debug)]
pub struct Card {
    pub name: String,
    pub balance: Option<i64>,
    pub reverse: Option<Daily>,
    pub forward: Option<Daily>,
    pub payments: Vec<Payment>,
    pub scheduled: Option<Daily>,
    pub late_cancels: Vec<LateCancel>,
    pub issues: Vec<String>,
    pub status: Status,
}

#[derive(Default)]
struct Book {
    totals: Option<[i64; 4]>,
    days: BTreeMap<NaiveDate, [i64; 2]>,
    adjustment: bool,
    scheduled: Daily,
}

impl Book {
    fn reverse(&self, balance: i64) -> Option<Daily> {
        let mut remaining = balance;
        let mut pending = Daily::new();
        for (&day, &[debit, _]) in self.days.iter().rev() {
            if remaining <= 0 {
                break;
            }
            if debit < 0 {
                return None;
            }
            if debit != 0 {
                pending.insert(day, debit);
                remaining -= debit;
            }
        }
        (remaining == 0).then_some(pending)
    }

    fn forward(&self, opening: i64, payments: &mut Vec<Payment>) -> Result<Daily, String> {
        let mut queue = VecDeque::new();
        if opening > 0 {
            queue.push_back((None, opening));
        }
        for (&date, &[debit, credit]) in &self.days {
            if credit > 0 {
                let mut remaining = credit;
                let mut sources = vec![];
                while remaining > 0 {
                    let Some((source, amount)) = queue.pop_front() else {
                        return Err(format!(
                            "{date} 입금 {credit}원 중 {remaining}원에 대응하는 선행 매출이 없습니다."
                        ));
                    };
                    if amount > remaining {
                        let label = source.map_or_else(|| "전기이월".to_owned(), |d: NaiveDate| d.to_string());
                        return Err(format!(
                            "{date} 입금 {credit}원 중 {remaining}원이 {label}의 {amount}원과 다릅니다."
                        ));
                    }
                    sources.push((source, amount));
                    remaining -= amount;
                }
                payments.push(Payment { date, amount: credit, sources });
            }
            if debit > 0 {
                queue.push_back((Some(date), debit));
            }
        }
        queue
            .into_iter()
            .map(|(date, amount)| date.map(|d| (d, amount)).ok_or_else(|| format!("전기이월 {amount}원이 남았습니다.")))
            .collect()
    }

    fn check(self, name: String, end: NaiveDate, external: bool) -> Card {
        let mut issues = vec![];
        let [opening, debit, credit, balance] = self.totals.unwrap_or_default();
        let sum = |i: usize| self.days.values().map(|v| v[i]).sum::<i64>();
        let consistent =
            self.totals.is_some() && (debit, credit) == (sum(0), sum(1)) && opening + debit - credit == balance;
        if self.totals.is_none() {
            issues.push("거래처원장에 카드사가 없습니다.".into());
        } else if !consistent {
            issues.push(format!(
                "원장 간 차변 차이 {}원, 대변 차이 {}원, 잔액 차이 {}원",
                sum(0) - debit,
                sum(1) - credit,
                opening + sum(0) - sum(1) - balance
            ));
        }
        let mut payments = vec![];
        let reverse = self.reverse(opening + sum(0) - sum(1));
        let forward = if reverse.is_some() {
            None
        } else if self.adjustment || opening < 0 {
            issues.push("역순으로 잔액이 맞지 않고 음수 조정 또는 취소 전표가 있어 매입내역 확인이 필요합니다.".into());
            None
        } else {
            self.forward(opening, &mut payments).map_err(|e| issues.push(e)).ok()
        };
        let pending = reverse.as_ref().or(forward.as_ref());
        if let Some((&first, _)) = pending.and_then(|daily| daily.first_key_value())
            && (first.year(), first.month()) != (end.year(), end.month())
        {
            issues.push(format!("{first} 매출이 이전 달부터 남았습니다."));
        }
        if !external && let Some(reason) = pending.and_then(|daily| lag::overdue(&self.days, daily, end)) {
            issues.push(reason);
        }
        let scheduled = external.then_some(self.scheduled);
        let status = if self.totals.is_none() {
            Status::NoLedger
        } else if let Some(detail) = &scheduled {
            let diff = detail.values().sum::<i64>() - balance;
            if !consistent {
                Status::Difference
            } else if diff != 0 {
                issues.push(format!("지급예정액과 원장 잔액 차이 {diff}원. 매입내역 기간도 확인하세요."));
                Status::Difference
            } else if pending != Some(detail) {
                issues.push("지급예정 합계는 같지만 매출일별 대응을 확인하세요.".into());
                Status::Check
            } else if issues.is_empty() {
                Status::Matched
            } else {
                Status::Check
            }
        } else if !consistent {
            Status::Difference
        } else if pending.is_none() {
            Status::NeedDetails
        } else if !issues.is_empty() {
            Status::Check
        } else {
            Status::Matched
        };
        Card {
            name,
            balance: self.totals.map(|v| v[3]),
            reverse,
            forward,
            payments,
            scheduled,
            late_cancels: vec![],
            issues,
            status,
        }
    }
}
