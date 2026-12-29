// 은행이 쉬는 평일을 규칙으로 계산한다. 해마다 고칠 필요가 없다.
use chrono::{Datelike, Days, NaiveDate, Weekday};
use std::collections::{BTreeMap, BTreeSet};

/// (해, 설날, 부처님오신날, 추석)의 양력 월일. .NET KoreanLunisolarCalendar로 뽑았다(2050년까지 지원).
/// 이 밖의 해는 양력 공휴일만 뺀다.
const LUNAR: &[(i32, u32, u32, u32)] = &[
    (2024, 210, 515, 917),
    (2025, 129, 505, 1006),
    (2026, 217, 524, 925),
    (2027, 207, 513, 915),
    (2028, 127, 502, 1003),
    (2029, 213, 520, 922),
    (2030, 203, 509, 912),
    (2031, 123, 528, 1001),
    (2032, 211, 516, 919),
    (2033, 131, 506, 908),
    (2034, 219, 525, 927),
    (2035, 208, 515, 916),
    (2036, 128, 503, 1004),
    (2037, 215, 522, 924),
    (2038, 204, 511, 913),
    (2039, 124, 430, 1002),
    (2040, 212, 518, 921),
    (2041, 201, 507, 910),
    (2042, 122, 526, 928),
    (2043, 210, 516, 917),
    (2044, 130, 505, 1005),
    (2045, 217, 524, 925),
    (2046, 206, 513, 915),
    (2047, 126, 502, 1004),
    (2048, 214, 520, 922),
    (2049, 202, 509, 911),
    (2050, 123, 528, 930),
];

/// 규칙으로 정해지지 않는 임시공휴일과 선거일. 없어도 되지만 알면 더한다.
const EXTRA: &[(i32, u32)] = &[(2024, 410), (2024, 1001), (2025, 127), (2025, 603), (2026, 603)];

/// 겹쳤을 때 대체공휴일이 생기는 조건.
#[derive(Clone, Copy, PartialEq)]
enum Substitute {
    Never,
    /// 설·추석 연휴: 일요일이나 다른 공휴일
    Sunday,
    /// 그 밖: 토·일요일이나 다른 공휴일
    Weekend,
}

fn closed(year: i32) -> BTreeSet<NaiveDate> {
    use Substitute::*;
    let date = |md: u32| NaiveDate::from_ymd_opt(year, md / 100, md % 100).unwrap();
    // 노동절과 제헌절은 2026년부터 공휴일이다. 노동절은 그 전에도 은행이 쉬었다.
    let mut days = vec![
        (date(101), Never),
        (date(301), Weekend),
        (date(501), if year < 2026 { Never } else { Weekend }),
        (date(505), Weekend),
        (date(606), Never),
        (date(815), Weekend),
        (date(1003), Weekend),
        (date(1009), Weekend),
        (date(1225), Weekend),
    ];
    if year >= 2026 {
        days.push((date(717), Weekend));
    }
    if let Some(&(_, seollal, buddha, chuseok)) = LUNAR.iter().find(|l| l.0 == year) {
        days.push((date(buddha), Weekend));
        for middle in [date(seollal), date(chuseok)] {
            days.extend([middle - Days::new(1), middle, middle + Days::new(1)].map(|d| (d, Sunday)));
        }
    }
    let mut by_day = BTreeMap::<NaiveDate, Vec<Substitute>>::new();
    for (day, rule) in days {
        by_day.entry(day).or_default().push(rule);
    }
    let mut out: BTreeSet<_> = by_day.keys().copied().collect();
    for (&day, rules) in &by_day {
        let moved = match day.weekday() {
            Weekday::Sun => rules.iter().any(|r| *r != Never),
            Weekday::Sat => rules.contains(&Weekend),
            _ => rules.len() > 1 && rules.iter().any(|r| *r != Never),
        };
        if moved {
            let free = |d: &NaiveDate| !weekend(*d) && !out.contains(d);
            let next = day.iter_days().skip(1).find(free).unwrap();
            out.insert(next);
        }
    }
    out.extend(EXTRA.iter().filter(|(y, _)| *y == year).map(|&(_, md)| date(md)));
    out
}

fn weekend(day: NaiveDate) -> bool {
    matches!(day.weekday(), Weekday::Sat | Weekday::Sun)
}

pub(super) struct Calendar(BTreeSet<NaiveDate>);

impl Calendar {
    pub fn new(years: std::ops::RangeInclusive<i32>) -> Self {
        Self(years.flat_map(closed).collect())
    }

    pub fn open(&self, day: NaiveDate) -> bool {
        !weekend(day) && !self.0.contains(&day)
    }

    /// from 다음 날부터 to까지의 영업일 수.
    pub fn business_days(&self, from: NaiveDate, to: NaiveDate) -> usize {
        from.iter_days().skip(1).take_while(|d| *d <= to).filter(|d| self.open(*d)).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 확정된 해의 평일 휴무일 전부(2027년은 월력요항). 2028년은 추석과 개천절이 겹친다.
    #[test]
    fn rules_reproduce_the_announced_holidays() {
        for (year, expected) in [
            (2024, &[101, 209, 212, 301, 410, 501, 506, 515, 606, 815, 916, 917, 918, 1001, 1003, 1009, 1225][..]),
            (2025, &[101, 127, 128, 129, 130, 303, 501, 505, 506, 603, 606, 815, 1003, 1006, 1007, 1008, 1009, 1225]),
            (2026, &[101, 216, 217, 218, 302, 501, 505, 525, 603, 717, 817, 924, 925, 1005, 1009, 1225]),
            (2027, &[101, 208, 209, 301, 503, 505, 513, 719, 816, 914, 915, 916, 1004, 1011, 1227]),
            (2028, &[126, 127, 128, 301, 501, 502, 505, 606, 717, 815, 1002, 1003, 1004, 1005, 1009, 1225]),
        ] {
            let days: Vec<_> =
                closed(year).into_iter().filter(|d| !weekend(*d)).map(|d| d.month() * 100 + d.day()).collect();
            assert_eq!(days, expected, "{year}");
        }
        assert!((2024..=2050).eq(LUNAR.iter().map(|l| l.0)));
        for year in [1999, 2050, 2051] {
            assert!(!closed(year).is_empty());
        }
    }

    #[test]
    fn weekends_and_holidays_are_skipped() {
        let calendar = Calendar::new(2026..=2026);
        let d = |text: &str| format!("2026-{text}").parse::<NaiveDate>().unwrap();
        for (sale, paid) in [
            ("11-25", "11-27"),
            ("11-27", "12-01"),
            ("07-15", "07-20"),
            ("08-13", "08-18"),
            ("10-07", "10-12"),
            ("09-22", "09-28"),
            ("04-29", "05-04"),
        ] {
            assert_eq!(calendar.business_days(d(sale), d(paid)), 2, "{sale}");
            assert!(calendar.open(d(paid)));
        }
    }
}
