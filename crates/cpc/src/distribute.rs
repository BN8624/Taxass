//! 목표 합계를 날짜들에 나눠 싣는 분배기. 원본 v5.0의 `chooseDateCount`·`distributeAmounts`와 같다.
//!
//! - 목표 합계는 반드시 맞춘다.
//! - 각 금액은 "목표금액 ÷ 사용일수"의 ±30% 범위에 들어간다.
//! - 전체 평균이 너무 작으면 사용할 날짜 수를 줄여 소액행 도배를 막는다.
//! - 단위로 나누고 남은 자투리는 합계 정확도를 위해 한 건에 붙인다(그 한 건은 단위 배수가 아닐 수 있다).

use crate::js::{self, Rand, group};

fn round_up_to_unit(v: f64, u: i64) -> f64 {
    (v / u as f64).ceil() * u as f64
}

fn round_down_to_unit(v: f64, u: i64) -> f64 {
    (v / u as f64).floor() * u as f64
}

#[derive(Debug, Clone, PartialEq)]
pub struct DateCount {
    pub n: i64,
    pub reason: &'static str,
    pub hard_min: i64,
    pub max_per_row: i64,
    pub min_count_by_max: i64,
}

pub const REASON_ALL_DAYS: &str = "전체일 사용 가능";
pub const REASON_MIN_GUARD: &str = "최소금액 쏠림 방지";
pub const REASON_SMALL_GUARD: &str = "자동 소액행 방지";
pub const REASON_NO_DATA: &str = "데이터 없음";

/// 사용할 날짜 수를 정한다. `min_amount`·`max_amount`가 0이면 미입력이다.
pub fn choose_date_count(target: i64, avail: i64, unit: i64, min_amount: i64, max_amount: i64) -> DateCount {
    let t_a = target;
    let u = unit.max(1);

    // 최소금액은 사용자가 직접 넣었을 때만 의도로 본다.
    let user_has_min = min_amount > 0;
    let hard_min = if user_has_min { round_up_to_unit(min_amount as f64, u) as i64 } else { u };
    let max_per_row = if max_amount > 0 { round_down_to_unit(max_amount as f64, u) as i64 } else { t_a };
    let min_count_by_max = 1.max((t_a as f64 / max_per_row.max(1) as f64).ceil() as i64);

    let all_date_avg = t_a as f64 / avail.max(1) as f64;
    let min_guard = if user_has_min { hard_min as f64 * 1.5 } else { 0.0 };
    let small_row_guard_avg = 30000f64.max(u as f64 * 30.0).max(min_guard);

    let (desired_avg, reason) = if all_date_avg >= small_row_guard_avg * 0.9 {
        (all_date_avg, REASON_ALL_DAYS)
    } else {
        let desired = small_row_guard_avg.max(t_a as f64 * 0.02).max(min_guard);
        // 목표평균이 너무 커져 날짜가 과하게 줄어드는 것을 막는다.
        let soft_cap = min_guard.max(t_a as f64 * 0.05).max(small_row_guard_avg);
        (desired.min(soft_cap), if user_has_min { REASON_MIN_GUARD } else { REASON_SMALL_GUARD })
    };

    let mut n = js::round(t_a as f64 / desired_avg.max(1.0)) as i64;
    if n < 1 {
        n = 1;
    }
    if n > avail {
        n = avail;
    }
    if n < min_count_by_max {
        n = min_count_by_max;
    }
    DateCount { n, reason, hard_min, max_per_row, min_count_by_max }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Distribution {
    /// 입력 날짜 순서대로의 배분 금액. 고르지 않은 날짜는 0이다.
    pub amounts: Vec<i64>,
    pub count: usize,
    pub avg: f64,
    pub low: i64,
    pub high: i64,
    pub available: usize,
    pub reason: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DistError {
    Cancelled,
    Invalid(String),
}

/// 배분 대상 날짜. `weight_base`는 그 날짜의 원본 합계다(배분 가중치의 바탕).
#[derive(Debug, Clone, Copy)]
pub struct Slot<K> {
    pub key: K,
    pub weight_base: f64,
}

struct Pick {
    idx: usize,
    score: f64,
    weight: f64,
    amount: i64,
}

pub struct Options<'a> {
    pub unit: i64,
    pub min_amount: i64,
    pub max_amount: i64,
    pub cancelled: &'a dyn Fn() -> bool,
}

/// `slots`에 `target`을 배분한다. `K`는 날짜처럼 정렬 가능한 키이며, 고른 날짜를 키 순서로 다시 줄 세울 때 쓴다.
pub fn distribute<K: Ord + Copy>(
    slots: &[Slot<K>],
    target: i64,
    rand: &mut Rand,
    opts: &Options<'_>,
) -> Result<Distribution, DistError> {
    let t_a = target;
    let u = opts.unit.max(1);
    let avail = slots.len();
    let mut amounts = vec![0i64; avail];

    if avail == 0 || t_a <= 0 {
        return Ok(Distribution {
            amounts,
            count: 0,
            avg: 0.0,
            low: 0,
            high: 0,
            available: avail,
            reason: REASON_NO_DATA,
        });
    }

    let raw_min = opts.min_amount;
    let raw_max = opts.max_amount;
    let DateCount { n: mut big_n, reason, mut hard_min, mut max_per_row, mut min_count_by_max } =
        choose_date_count(t_a, avail as i64, u, raw_min, raw_max);
    let fail = |msg: String| Err(DistError::Invalid(msg));

    if raw_max > 0 && raw_max < u {
        return fail(format!("최대금액 {}원이 배분 단위 {}원보다 작습니다.", group(raw_max), group(u)));
    }
    if raw_min > 0 && raw_max > 0 && raw_min > raw_max {
        return fail(format!("최소금액 {}원이 최대금액 {}원보다 큽니다.", group(raw_min), group(raw_max)));
    }
    if raw_max > 0 && max_per_row < hard_min && t_a >= hard_min {
        return fail(format!(
            "단위 반영 후 최소금액 {}원이 최대금액 {}원보다 큽니다.",
            group(hard_min),
            group(max_per_row)
        ));
    }

    // 목표액이 최소금액보다 작으면 1건에 목표액 자체를 허용한다.
    if t_a < hard_min {
        hard_min = t_a;
    }
    if max_per_row <= 0 {
        max_per_row = t_a;
        min_count_by_max = 1.max((t_a as f64 / max_per_row.max(1) as f64).ceil() as i64);
    }
    let max_count_by_min = 1.max((t_a as f64 / hard_min as f64).floor() as i64);
    if min_count_by_max > avail as i64 {
        return fail(format!(
            "최대금액 조건을 만족하려면 {min_count_by_max}일이 필요하지만 기간 내 날짜는 {avail}일입니다."
        ));
    }

    let max_feasible = (avail as i64).min(max_count_by_min);
    big_n = big_n.min(max_feasible).max(min_count_by_max);

    let mut found: Option<(f64, i64, i64)> = None;
    if t_a < u {
        big_n = 1;
        found = Some((t_a as f64, t_a, t_a));
    } else {
        let mut candidate = big_n;
        while candidate >= min_count_by_max {
            let c_avg = t_a as f64 / candidate as f64;
            let c_low = (hard_min as f64).max(round_up_to_unit(c_avg * 0.7, u)) as i64;
            let c_high = (max_per_row as f64).min((c_avg * 1.3).floor()) as i64;
            if candidate * c_low <= t_a && candidate * c_high >= t_a {
                big_n = candidate;
                found = Some((c_avg, c_low, c_high));
                break;
            }
            candidate -= 1;
        }
    }

    let Some((avg, low, high)) = found else {
        let f_avg = t_a as f64 / big_n as f64;
        let f_low = (hard_min as f64).max(round_up_to_unit(f_avg * 0.7, u)) as i64;
        let f_high = (max_per_row as f64).min((f_avg * 1.3).floor()) as i64;
        return fail(format!(
            "±30% 범위와 최소/최대금액 조건을 동시에 만족할 수 없습니다. 기간 날짜 {avail}개, 선택 날짜 {big_n}개, 평균 {}원, 허용범위 {}~{}원입니다.",
            group(js::round(f_avg) as i64),
            group(f_low),
            group(f_high)
        ));
    };

    let check_cancel = || if (opts.cancelled)() { Err(DistError::Cancelled) } else { Ok(()) };

    let mut pool = Vec::with_capacity(avail);
    for (idx, slot) in slots.iter().enumerate() {
        check_cancel()?;
        let base = 1f64.max(0f64.max(slot.weight_base));
        // 호출 순서가 결과를 바꾸므로 원본과 같은 순서로 난수를 뽑는다.
        let r1 = rand.next_f64();
        let r2 = rand.next_f64();
        let score = base * (0.75 + r1 * 0.5) + r2 * avg;
        let weight = base * (0.7 + rand.next_f64() * 0.6);
        pool.push(Pick { idx, score, weight, amount: low });
    }
    // 안정 정렬(원본 Array.prototype.sort와 같음)
    pool.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    pool.truncate(big_n as usize);
    let mut sel = pool;
    sel.sort_by_key(|p| slots[p.idx].key);

    let mut remaining = t_a - low * big_n;
    let unit_remaining = remaining.div_euclid(u) * u;
    let total_weight: f64 = sel.iter().fold(0.0, |s, p| s + p.weight);

    for p in sel.iter_mut() {
        check_cancel()?;
        let capacity = high - p.amount;
        let proportional = round_down_to_unit(unit_remaining as f64 * (p.weight / total_weight), u);
        let add = round_down_to_unit((capacity as f64).min(proportional), u) as i64;
        p.amount += add;
        remaining -= add;
    }

    let mut fill_order: Vec<usize> = (0..sel.len()).collect();
    fill_order.sort_by(|&a, &b| {
        let ca = high - sel[a].amount;
        let cb = high - sel[b].amount;
        cb.cmp(&ca).then(sel[a].idx.cmp(&sel[b].idx))
    });
    for &i in &fill_order {
        if remaining < u {
            break;
        }
        check_cancel()?;
        let add = (high - sel[i].amount).min(remaining).div_euclid(u) * u;
        sel[i].amount += add;
        remaining -= add;
    }

    if remaining > 0 {
        let Some(fit) = sel.iter_mut().find(|p| p.amount + remaining <= high) else {
            return fail(format!(
                "자투리 {}원을 넣을 공간이 없습니다. 최대금액 또는 단위 조건을 완화해 주세요.",
                group(remaining)
            ));
        };
        fit.amount += remaining;
    }

    let sum: i64 = sel.iter().map(|p| p.amount).sum();
    if sum != t_a {
        return fail(format!("분배 합계 불일치: 목표 {}원 / 결과 {}원", group(t_a), group(sum)));
    }
    if sel.iter().any(|p| p.amount < low || p.amount > high) {
        return fail(format!("분배 범위 불일치: 허용범위 {}~{}원을 벗어난 금액이 있습니다.", group(low), group(high)));
    }
    if raw_max > 0 && sel.iter().any(|p| p.amount > raw_max) {
        return fail(format!("최대금액 {}원을 초과한 결과가 있습니다.", group(raw_max)));
    }
    if raw_min > 0 && t_a >= raw_min && sel.iter().any(|p| p.amount < raw_min) {
        return fail(format!("최소금액 {}원보다 작은 결과가 있습니다.", group(raw_min)));
    }

    for p in &sel {
        amounts[p.idx] = p.amount;
    }
    Ok(Distribution { amounts, count: sel.len(), avg, low, high, available: avail, reason })
}
