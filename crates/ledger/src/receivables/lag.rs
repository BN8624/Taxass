// 카드 매출이 며칠 만에 입금됐는지 원장에서 읽는다. 주말과 평일 공휴일은 건너뛴다.
use super::{Daily, calendar::Calendar};
use crate::output::comma;
use chrono::{Datelike, Days, NaiveDate};
use std::collections::BTreeMap;

/// 짝지은 입금의 90%가 들어온 영업일 수. 짝이 다섯 건보다 적으면 None.
/// 입금 하루가 앞선 21일 안에서 이어진 매출일들의 합과 같으면 짝으로 보고, 묶음의 첫 매출부터 센다.
fn usual(days: &BTreeMap<NaiveDate, [i64; 2]>, calendar: &Calendar) -> Option<usize> {
    let mut lags: Vec<_> = days
        .iter()
        .filter(|(_, v)| v[1] > 0)
        .filter_map(|(&paid, &[_, credit])| {
            let sales: Vec<_> =
                days.range(paid - Days::new(21)..paid).filter(|(_, v)| v[0] != 0).map(|(&d, v)| (d, v[0])).collect();
            (0..sales.len()).rev().find_map(|end| {
                let mut sum = 0;
                for &(first, amount) in sales[..=end].iter().rev() {
                    sum += amount;
                    if amount < 0 || sum > credit {
                        return None;
                    }
                    if sum == credit {
                        return Some(calendar.business_days(first, paid));
                    }
                }
                None
            })
        })
        .collect();
    lags.sort_unstable();
    (lags.len() >= 5).then(|| lags[(lags.len() * 9).div_ceil(10) - 1])
}

/// 남은 매출 중 평소라면 end까지 들어왔을 것이 있으면 그 사유. 입금 기간을 모르면 2영업일로 본다.
pub(super) fn overdue(days: &BTreeMap<NaiveDate, [i64; 2]>, pending: &Daily, end: NaiveDate) -> Option<String> {
    let calendar = Calendar::new(days.first_key_value()?.0.year()..=end.year());
    let usual = usual(days, &calendar);
    let limit = usual.unwrap_or(2).max(1);
    let late: Vec<_> = pending.iter().filter(|(day, _)| calendar.business_days(**day, end) >= limit).collect();
    let (first, last) = (late.first()?.0, late.last()?.0);
    let text = |d: &NaiveDate| d.format("%m/%d").to_string();
    let period = if first == last { text(first) } else { format!("{}~{}", text(first), text(last)) };
    let paid = days.iter().rev().find(|(_, v)| v[1] > 0);
    let paid = paid.map_or_else(|| "입금 기록이 없습니다".into(), |(d, _)| format!("마지막 입금은 {}입니다", text(d)));
    let habit = match usual {
        Some(n) => format!("보통 {n}영업일 안에 들어왔고"),
        None => "입금 기간을 알 수 있는 기록이 적고".into(),
    };
    let sum = comma(late.iter().map(|(_, v)| **v).sum());
    Some(format!("{period} 매출 {sum}원이 아직 남아 있습니다. {habit}, {paid}. 지급예정일 대조로 확인하세요."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> NaiveDate {
        format!("2026-{text}").parse().unwrap()
    }

    /// 11/2(월)부터 평일마다 매출, lag영업일 뒤 입금.
    fn book(lag: usize, stop: NaiveDate) -> BTreeMap<NaiveDate, [i64; 2]> {
        let calendar = Calendar::new(2026..=2026);
        let mut days = BTreeMap::<NaiveDate, [i64; 2]>::new();
        for (i, sale) in d("11-02").iter_days().take(29).filter(|d| calendar.open(*d)).enumerate() {
            let amount = 1000 + 37 * i as i64;
            days.entry(sale).or_default()[0] += amount;
            let paid = sale.iter_days().find(|x| calendar.business_days(sale, *x) == lag).unwrap();
            if paid <= stop {
                days.entry(paid).or_default()[1] += amount;
            }
        }
        days
    }

    fn unpaid(days: &BTreeMap<NaiveDate, [i64; 2]>) -> Daily {
        let balance = days.values().map(|v| v[0] - v[1]).sum();
        super::super::Book { days: days.clone(), ..Default::default() }.reverse(balance).unwrap()
    }

    #[test]
    fn each_card_is_judged_by_its_own_history() {
        let end = d("11-30");
        for lag in [2, 4] {
            let days = book(lag, end);
            assert_eq!(usual(&days, &Calendar::new(2026..=2026)), Some(lag));
            assert_eq!(overdue(&days, &unpaid(&days), end), None);
        }
        let days = book(2, d("11-13"));
        let text = overdue(&days, &unpaid(&days), end).unwrap();
        assert!(text.starts_with("11/12~11/26 매출 "), "{text}");
        assert!(text.contains("2영업일") && text.contains("마지막 입금은 11/13") && text.contains("지급예정일 대조"));
    }

    #[test]
    fn little_history_still_flags_old_sales_only() {
        let days = BTreeMap::from([(d("11-13"), [500, 0]), (d("11-27"), [300, 0])]);
        let text = overdue(&days, &unpaid(&days), d("11-30")).unwrap();
        assert!(text.starts_with("11/13 매출 500원") && text.contains("입금 기록이 없습니다"), "{text}");
        assert_eq!(overdue(&days, &Daily::from([(d("11-27"), 300)]), d("11-30")), None);
    }
}
