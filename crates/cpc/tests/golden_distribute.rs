//! 원본 저장소(BN8624/cpc) test/verify-issue5.js의 골든 케이스를 그대로 돌린다.
//! 같은 시드에서 배분 금액이 원본과 1원 단위까지 같아야 한다.

use chrono::NaiveDate;
use cpc::distribute::{Options, Slot, choose_date_count, distribute};
use cpc::js::Rand;
use serde::Deserialize;

#[derive(Deserialize)]
struct Golden {
    name: String,
    choose: Choose,
    result: GResult,
    amounts: Vec<i64>,
    sum: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choose {
    n: i64,
    reason: String,
    hard_min: i64,
    max_per_row: i64,
}

#[derive(Deserialize)]
struct GResult {
    count: usize,
    avg: f64,
    low: i64,
    high: i64,
    available: usize,
    reason: String,
}

struct Case {
    name: &'static str,
    target: i64,
    avail: usize,
    unit: i64,
    min: i64,
    max: i64,
}

const CASES: &[Case] = &[
    Case { name: "normal-mid", target: 5_000_000, avail: 20, unit: 1000, min: 0, max: 0 },
    Case { name: "normal-min", target: 3_000_000, avail: 30, unit: 1000, min: 50000, max: 0 },
    Case { name: "normal-max", target: 10_000_000, avail: 40, unit: 1000, min: 0, max: 500_000 },
    Case { name: "normal-minmax", target: 8_000_000, avail: 25, unit: 1000, min: 100_000, max: 800_000 },
    Case { name: "unit-100", target: 1_234_500, avail: 15, unit: 100, min: 0, max: 0 },
    Case { name: "unit-10", target: 555_550, avail: 12, unit: 10, min: 10000, max: 100_000 },
    Case { name: "small-target", target: 500, avail: 10, unit: 1000, min: 0, max: 0 },
    Case { name: "tiny-target", target: 50, avail: 10, unit: 1000, min: 0, max: 0 },
    Case { name: "sp250-mid", target: 2_500_000, avail: 20, unit: 250, min: 1000, max: 0 },
    Case { name: "sp250-small", target: 50_000, avail: 15, unit: 250, min: 1000, max: 0 },
    Case { name: "sp250-large", target: 15_000_000, avail: 50, unit: 250, min: 1000, max: 0 },
    Case { name: "all-days", target: 50_000_000, avail: 30, unit: 1000, min: 0, max: 0 },
    Case { name: "few-days-max", target: 1_000_000, avail: 5, unit: 1000, min: 0, max: 250_000 },
    Case { name: "boundary-min-eq-avg", target: 1_500_000, avail: 10, unit: 1000, min: 150_000, max: 0 },
];

/// 원본 makeItems: 2024-01-(1 + i % 28), 원본 합계 10000 + i * 100
fn make_slots(n: usize) -> Vec<Slot<NaiveDate>> {
    (0..n)
        .map(|i| Slot {
            key: NaiveDate::from_ymd_opt(2024, 1, 1 + (i % 28) as u32).unwrap(),
            weight_base: 10000.0 + i as f64 * 100.0,
        })
        .collect()
}

fn never() -> bool {
    false
}

#[test]
fn matches_original_golden_cases() {
    let golden: Vec<Golden> = serde_json::from_str(include_str!("fixtures/golden-issue5-baseline.json")).unwrap();
    assert_eq!(golden.len(), CASES.len());

    for (c, g) in CASES.iter().zip(&golden) {
        assert_eq!(g.name, c.name);

        let cdc = choose_date_count(c.target, c.avail as i64, c.unit, c.min, c.max);
        assert_eq!(cdc.n, g.choose.n, "{} n", c.name);
        assert_eq!(cdc.reason, g.choose.reason, "{} reason", c.name);
        assert_eq!(cdc.hard_min, g.choose.hard_min, "{} hardMin", c.name);
        assert_eq!(cdc.max_per_row, g.choose.max_per_row, "{} maxPerRow", c.name);
        assert!(cdc.min_count_by_max >= 1);

        let slots = make_slots(c.avail);
        let mut rand = Rand::new(&format!("golden-{}", c.name));
        let opts = Options { unit: c.unit, min_amount: c.min, max_amount: c.max, cancelled: &never };
        let r = distribute(&slots, c.target, &mut rand, &opts).unwrap();

        let mut amounts: Vec<i64> = r.amounts.iter().copied().filter(|a| *a > 0).collect();
        amounts.sort_unstable();
        let sum: i64 = amounts.iter().sum();

        assert_eq!(r.count, g.result.count, "{} count", c.name);
        assert_eq!(r.avg.to_bits(), g.result.avg.to_bits(), "{} avg {} vs {}", c.name, r.avg, g.result.avg);
        assert_eq!(r.low, g.result.low, "{} low", c.name);
        assert_eq!(r.high, g.result.high, "{} high", c.name);
        assert_eq!(r.available, g.result.available, "{} available", c.name);
        assert_eq!(r.reason, g.result.reason, "{} reason", c.name);
        assert_eq!(sum, g.sum, "{} sum", c.name);
        assert_eq!(sum, c.target, "{} sum == target", c.name);
        assert_eq!(amounts, g.amounts, "{} amounts", c.name);
    }
}

#[test]
fn empty_and_zero_return_early() {
    let opts = Options { unit: 1000, min_amount: 0, max_amount: 0, cancelled: &never };
    let empty: Vec<Slot<NaiveDate>> = Vec::new();
    let r = distribute(&empty, 1000, &mut Rand::new("empty"), &opts).unwrap();
    assert_eq!((r.count, r.reason), (0, "데이터 없음"));
    let r = distribute(&make_slots(5), 0, &mut Rand::new("zero"), &opts).unwrap();
    assert_eq!((r.count, r.reason), (0, "데이터 없음"));
}

#[test]
fn conflicting_limits_are_rejected() {
    let opts = |min, max| Options { unit: 1000, min_amount: min, max_amount: max, cancelled: &never };
    let slots = make_slots(10);
    let err = |min, max| distribute(&slots, 1_000_000, &mut Rand::new("x"), &opts(min, max)).unwrap_err();
    assert_eq!(
        err(0, 500),
        cpc::distribute::DistError::Invalid("최대금액 500원이 배분 단위 1,000원보다 작습니다.".into())
    );
    assert_eq!(
        err(200_000, 100_000),
        cpc::distribute::DistError::Invalid("최소금액 200,000원이 최대금액 100,000원보다 큽니다.".into())
    );
}

#[test]
fn cancel_stops_distribution() {
    let yes = || true;
    let opts = Options { unit: 1000, min_amount: 0, max_amount: 0, cancelled: &yes };
    let r = distribute(&make_slots(10), 1_000_000, &mut Rand::new("x"), &opts);
    assert_eq!(r.unwrap_err(), cpc::distribute::DistError::Cancelled);
}
