// 조회 기간을 월 단위로 나누고, 하루별 건수를 사이트 한도(10,000건) 이하 묶음으로 쪼개는 모듈
use anyhow::{Result, bail};
use chrono::NaiveDate;

/// 사이트가 상세조회·엑셀에서 허용하는 최대 건수.
pub const MAX_ROWS_PER_REQUEST: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Month {
    pub year: i32,
    pub month: u32,
}

impl Month {
    pub fn first_day(self) -> NaiveDate {
        NaiveDate::from_ymd_opt(self.year, self.month, 1).expect("valid month")
    }

    pub fn last_day(self) -> NaiveDate {
        self.next().first_day().pred_opt().expect("valid date")
    }

    pub fn next(self) -> Self {
        if self.month == 12 {
            Self { year: self.year + 1, month: 1 }
        } else {
            Self { year: self.year, month: self.month + 1 }
        }
    }

    pub fn label(self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }
}

/// 한 달 안에서 실제로 조회할 날짜 범위.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonthRange {
    pub month: Month,
    pub start: NaiveDate,
    pub end: NaiveDate,
}

/// from~to 사이의 달을 차례로 만들고, 마지막 조회 가능일(latest) 이후는 잘라낸다.
pub fn month_ranges(from: Month, to: Month, latest: NaiveDate) -> Result<Vec<MonthRange>> {
    if from > to {
        bail!("시작 월({})이 끝 월({})보다 늦습니다", from.label(), to.label());
    }
    if from.first_day() > latest {
        bail!("{}은(는) 아직 조회할 수 없습니다 (조회 가능일: {latest} 까지)", from.label());
    }
    let mut out = Vec::new();
    let mut m = from;
    while m <= to {
        if m.first_day() > latest {
            break;
        }
        out.push(MonthRange { month: m, start: m.first_day(), end: m.last_day().min(latest) });
        m = m.next();
    }
    Ok(out)
}

/// 하루치 매입 요약 (조회 결과 한 줄).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaySummary {
    /// 사이트 체크박스 값과 같은 YYYYMMDD.
    pub date: String,
    pub count: u64,
    pub amount: i64,
}

/// 하루 단위 요약을 합계 건수가 limit 이하가 되도록 순서대로 묶는다.
pub fn chunk_days(days: &[DaySummary], limit: u64) -> Result<Vec<Vec<DaySummary>>> {
    let mut chunks: Vec<Vec<DaySummary>> = Vec::new();
    let mut cur: Vec<DaySummary> = Vec::new();
    let mut cur_cnt = 0u64;
    for d in days {
        if d.count > limit {
            bail!("{} 하루 매입이 {}건으로 사이트 한도({limit}건)를 넘습니다", d.date, d.count);
        }
        if !cur.is_empty() && cur_cnt + d.count > limit {
            chunks.push(std::mem::take(&mut cur));
            cur_cnt = 0;
        }
        cur_cnt += d.count;
        cur.push(d.clone());
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    Ok(chunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn month_bounds_handle_leap_years_and_december() {
        assert_eq!(Month { year: 2028, month: 2 }.last_day(), d("2028-02-29"));
        assert_eq!(Month { year: 2026, month: 2 }.last_day(), d("2026-02-28"));
        assert_eq!(Month { year: 2026, month: 12 }.last_day(), d("2026-12-31"));
        assert_eq!(Month { year: 2026, month: 12 }.next(), Month { year: 2027, month: 1 });
    }

    #[test]
    fn splits_range_into_months_and_clamps_to_latest() {
        let m = |y, mo| Month { year: y, month: mo };
        let r = month_ranges(m(2026, 11), m(2027, 2), d("2026-12-07")).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].start, r[0].end), (d("2026-11-01"), d("2026-11-30")));
        assert_eq!((r[1].start, r[1].end), (d("2026-12-01"), d("2026-12-07")));
        assert!(month_ranges(m(2027, 1), m(2027, 1), d("2026-12-07")).is_err());
        assert!(month_ranges(m(2026, 3), m(2026, 1), d("2026-12-07")).is_err());
    }

    #[test]
    fn chunks_days_under_limit() {
        let days: Vec<DaySummary> = [4000, 5000, 3000, 10000, 1]
            .iter()
            .enumerate()
            .map(|(i, &c)| DaySummary { date: format!("202601{:02}", i + 1), count: c, amount: 0 })
            .collect();
        let chunks = chunk_days(&days, 10_000).unwrap();
        let sizes: Vec<u64> = chunks.iter().map(|c| c.iter().map(|d| d.count).sum()).collect();
        assert_eq!(sizes, vec![9000, 3000, 10000, 1]);
        let too_big = [DaySummary { date: "20260101".into(), count: 10_001, amount: 0 }];
        assert!(chunk_days(&too_big, 10_000).is_err());
        assert!(chunk_days(&[], 10_000).unwrap().is_empty());
    }
}
