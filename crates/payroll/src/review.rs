//! 월별 인원·퇴사 검토.
//!
//! 원본은 급여대장만으로 인원(지급액이 양수인 사원)과 중도퇴사(마지막 등재월, 12월은 환급이 있을 때)를
//! 추정한다. 휴직·재입사·12월 퇴사처럼 대장만으로 확정하기 어려운 경우를 사람이 사원 단위로 판단하면,
//! 그 판단으로 월별 인원·퇴사 인원·누적급여·퇴사 세액·급여 세액과 연말 대조(H22·H23)를 다시 계산한다.
//! 판단을 바꾸지 않으면 결과는 원본과 같다.

use crate::ledger::Ledger;

/// 한 사원의 한 달 급여대장 행
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmployeeMonth {
    /// 지급액계
    pub gross: i64,
    /// 자가운전(보조비)
    pub vehicle: i64,
    /// 식대
    pub meal: i64,
    /// 소득세·지방소득세
    pub tax: [i64; 2],
}

impl EmployeeMonth {
    pub fn refund(&self) -> bool {
        self.tax.iter().any(|t| *t < 0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Employee {
    pub code: String,
    pub name: String,
    /// [월] 1~12
    pub months: [Option<EmployeeMonth>; 13],
}

/// 검토할 만한 이유
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flag {
    /// 12월 전에 환급 없이 대장에서 빠졌다(휴직일 수 있다).
    LeftWithoutRefund(u32),
    /// 12월에 환급이 있어 연말 퇴사로 추정했다.
    DecemberRefund,
    /// 등재된 달 사이에 빈 달이 있다(휴직·재입사일 수 있다).
    Gap { from: u32, to: u32 },
    /// 지급액이 0원 이하인 달이 있어 인원에서 뺐다.
    ZeroPay(Vec<u32>),
    /// 환급이 있었지만 이후에도 등재돼 있다.
    RefundThenStayed(u32),
}

impl Flag {
    pub fn describe(&self) -> String {
        match self {
            Flag::LeftWithoutRefund(m) => format!("{m}월 이후 환급 없이 대장에서 빠짐(휴직 여부 확인)"),
            Flag::DecemberRefund => "12월 환급이 있어 연말 퇴사로 추정".into(),
            Flag::Gap { from, to } => format!("{from}월과 {to}월 사이 빈 달(휴직·재입사 확인)"),
            Flag::ZeroPay(ms) => {
                let list = ms.iter().map(|m| format!("{m}월")).collect::<Vec<_>>().join(", ");
                format!("{list} 지급액 0원(인원에서 제외)")
            }
            Flag::RefundThenStayed(m) => format!("{m}월 환급 후에도 계속 등재"),
        }
    }
}

impl Employee {
    /// 등재된 달(오름차순)
    pub fn listed(&self) -> Vec<u32> {
        (1..=12u32).filter(|m| self.months[*m as usize].is_some()).collect()
    }

    pub fn last_month(&self) -> Option<u32> {
        self.listed().last().copied()
    }

    /// 그 달까지의 누적 지급액(자가운전 제외). 원본의 퇴사 누적급여와 같다.
    pub fn cumulative(&self, upto: u32) -> i64 {
        (1..=upto as usize).filter_map(|m| self.months[m]).map(|r| r.gross - r.vehicle).sum()
    }

    pub fn meals(&self, upto: u32) -> i64 {
        (1..=upto as usize).filter_map(|m| self.months[m]).map(|r| r.meal).sum()
    }

    pub fn flags(&self) -> Vec<Flag> {
        let listed = self.listed();
        let mut flags = Vec::new();
        if let Some(&last) = listed.last() {
            let refund_last = self.months[last as usize].is_some_and(|r| r.refund());
            if last < 12 && !refund_last {
                flags.push(Flag::LeftWithoutRefund(last));
            }
            if last == 12 && refund_last {
                flags.push(Flag::DecemberRefund);
            }
        }
        for w in listed.windows(2) {
            if w[1] > w[0] + 1 {
                flags.push(Flag::Gap { from: w[0], to: w[1] });
            }
        }
        let zero: Vec<u32> =
            listed.iter().copied().filter(|m| self.months[*m as usize].is_some_and(|r| r.gross <= 0)).collect();
        if !zero.is_empty() {
            flags.push(Flag::ZeroPay(zero));
        }
        for &m in listed.iter().filter(|m| Some(**m) != listed.last().copied()) {
            if self.months[m as usize].is_some_and(|r| r.refund()) {
                flags.push(Flag::RefundThenStayed(m));
            }
        }
        flags
    }
}

/// 사원별 판단. `counted[e][m]`: 그 달 급여 인원에 넣는지, `exit[e]`: 퇴사월(없으면 계속 근무)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Review {
    pub counted: Vec<[bool; 13]>,
    pub exit: Vec<Option<u32>>,
}

/// 검토 결과로 계산한 월별 값
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewTotals {
    /// [월] 급여 인원
    pub count: [i64; 13],
    /// [월] 퇴사 인원
    pub exits: [i64; 13],
    /// [월] 퇴사 누적급여
    pub exit_pay: [i64; 13],
    /// [월][소득세·지방세] 퇴사 세액(퇴사월의 음수 세액)
    pub exit_tax: [[i64; 2]; 13],
    /// 연말 계속근무자의 연간 식대(H22)
    pub continuing_meals: i64,
    /// 연말 계속근무자의 연말 급여(H23)
    pub continuing_taxable_pay: i64,
}

impl Ledger {
    /// 판단으로 월별 값을 계산한다(아직 반영하지 않는다).
    pub fn review_totals(&self, review: &Review) -> ReviewTotals {
        let mut t = ReviewTotals::default();
        for (i, e) in self.employees.iter().enumerate() {
            for m in 1..=12usize {
                let Some(row) = e.months[m] else { continue };
                if review.counted[i][m] {
                    t.count[m] += 1;
                }
                if review.exit[i] == Some(m as u32) {
                    t.exits[m] += 1;
                    t.exit_pay[m] += e.cumulative(m as u32);
                    for k in 0..2 {
                        if row.tax[k] < 0 {
                            t.exit_tax[m][k] += row.tax[k];
                        }
                    }
                }
            }
            if e.months[12].is_some() && review.exit[i] != Some(12) {
                let meals = e.meals(12);
                t.continuing_meals += meals;
                t.continuing_taxable_pay += e.cumulative(12) - meals;
            }
        }
        t
    }

    /// 판단을 반영한다. 급여 세액(E·F)은 월 합산세액에서 퇴사 세액을 뺀 값으로 다시 계산한다.
    pub fn apply_review(&mut self, review: Review) {
        let t = self.review_totals(&review);
        for m in 1..=12 {
            self.v[m][2] = Some(t.count[m]);
            self.v[m][7] = Some(t.exits[m]);
            self.v[m][8] = Some(t.exit_pay[m]);
            for k in 0..2 {
                self.v[m][9 + k] = Some(t.exit_tax[m][k]);
                self.v[m][5 + k] = self.net[m][k].map(|net| net - t.exit_tax[m][k]);
            }
        }
        self.continuing_meals = t.continuing_meals;
        self.continuing_taxable_pay = t.continuing_taxable_pay;
        self.set_extra("H22", Some(t.continuing_meals));
        self.set_extra("H23", Some(t.continuing_taxable_pay));
        self.review = review;
    }

    /// 원래 추정과 달라진 사원별 판단(작성 안내에 남긴다)
    pub fn review_changes(&self) -> Vec<String> {
        let mut out = Vec::new();
        let months = |ms: &[u32]| ms.iter().map(|m| format!("{m}월")).collect::<Vec<_>>().join(", ");
        let exit_text = |x: Option<u32>| x.map_or("계속 근무".to_string(), |m| format!("{m}월 퇴사"));
        for (i, e) in self.employees.iter().enumerate() {
            let (Some(cur), Some(def)) = (self.review.counted.get(i), self.default_review.counted.get(i)) else {
                continue;
            };
            let mut parts = Vec::new();
            if self.review.exit[i] != self.default_review.exit[i] {
                parts.push(format!("{} → {}", exit_text(self.default_review.exit[i]), exit_text(self.review.exit[i])));
            }
            let added: Vec<u32> = (1..=12u32).filter(|&m| cur[m as usize] && !def[m as usize]).collect();
            let removed: Vec<u32> = (1..=12u32).filter(|&m| !cur[m as usize] && def[m as usize]).collect();
            if !added.is_empty() {
                parts.push(format!("인원 포함 {}", months(&added)));
            }
            if !removed.is_empty() {
                parts.push(format!("인원 제외 {}", months(&removed)));
            }
            if !parts.is_empty() {
                out.push(format!("{} {} · {}", e.code, e.name, parts.join(" · ")));
            }
        }
        out
    }
}
