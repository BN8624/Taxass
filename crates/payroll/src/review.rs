//! 급여대장 실물과 대조할 사원 안내.
//!
//! 원본은 급여대장만으로 인원(지급액이 양수인 사원)과 중도퇴사(마지막 등재월, 12월은 환급이 있을 때)를
//! 추정한다. 휴직·재입사·연말 퇴사처럼 대장만으로 확정하기 어려운 사원을 골라, 앱이 어떻게 집계했고
//! 결과 엑셀의 어느 열을 보면 되는지 한 줄씩 알린다. 집계 자체는 바꾸지 않는다.

use crate::ledger::Ledger;

#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmployeeMonth {
    pub gross: i64,
    /// 자가운전(보조비)
    pub vehicle: i64,
    pub meal: i64,
    /// 소득세·지방소득세
    pub tax: [i64; 2],
    /// 연말정산소득세. 예전 장부에는 없어 0이다.
    #[serde(default)]
    pub annual: i64,
}

impl EmployeeMonth {
    pub fn refund(&self) -> bool {
        self.tax.iter().any(|t| *t < 0)
    }
}

#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Employee {
    pub code: String,
    pub name: String,
    pub months: [Option<EmployeeMonth>; 13],
    /// 원본 규칙으로 추정한 퇴사월
    pub inferred_exit: Option<u32>,
}

/// 실물과 대조할 만한 이유
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flag {
    /// 12월 전에 환급 없이 대장에서 빠졌다(휴직일 수 있다).
    LeftWithoutRefund(u32),
    /// 12월에 환급이 있어 연말 퇴사로 추정했다(연말정산 환급일 수 있다).
    DecemberRefund,
    /// 등재된 달 사이에 빈 달이 있다(휴직 후 복귀·재입사일 수 있다).
    Gap { from: u32, to: u32 },
    /// 지급액이 0원 이하인 달이 있어 인원에서 뺐다.
    ZeroPay(Vec<u32>),
    /// 환급이 있었지만 이후에도 등재돼 있다.
    RefundThenStayed(u32),
    /// 대장에서 빠졌지만 중도퇴사자 명단에 없어 퇴사로 보지 않았다(무급휴직일 수도, 정산 안 한 퇴사자일 수도 있다).
    UnpaidLeave(u32),
    /// 마지막 등재월에 환급이 있지만 중도퇴사자 명단에 없어 퇴사로 보지 않았다(정산 안 한 퇴사자일 수 있다).
    UnlistedRefund(u32),
}

fn month_list(ms: &[u32]) -> String {
    ms.iter().map(|m| format!("{m}월")).collect::<Vec<_>>().join(", ")
}

impl Flag {
    /// 무엇이 보였고, 앱이 어떻게 집계했고, 결과 엑셀의 어디를 보면 되는지.
    /// `year_end`는 결과 시트의 계속제비·연말 행(반기별 22·23, 월별 20·21).
    pub fn describe(&self, year_end: [usize; 2]) -> String {
        match self {
            Flag::LeftWithoutRefund(m) => {
                format!("{m}월 이후 환급 없이 대장에서 빠짐 → {m}월 퇴사로 집계(휴직이면 {m}월 G·H열 확인)")
            }
            Flag::DecemberRefund => format!(
                "12월 환급 → 12월 퇴사로 집계(연말정산 환급이면 12월 G~J열과 H{}·H{} 확인)",
                year_end[0], year_end[1]
            ),
            Flag::Gap { from, to } => {
                format!("{from}월과 {to}월 사이 빈 달 → 퇴사로 보지 않음(재입사면 {from}월 G·H열 확인)")
            }
            Flag::ZeroPay(ms) => format!("{} 지급액 0원 → 그 달 급여 인원에서 제외(B열)", month_list(ms)),
            Flag::UnpaidLeave(m) => format!(
                "{m}월 이후 대장에서 빠졌지만 중도퇴사자 목록에 없음 → 중도퇴사(G~J열)에 넣지 않음(세액은 {m}월 E·F열). 무급휴직인지, 중도퇴사 정산을 하지 않은 퇴사자인지 확인하세요"
            ),
            Flag::UnlistedRefund(m) => format!(
                "{m}월 환급이 있지만 중도퇴사자 목록에 없음 → 퇴사로 보지 않음(환급 세액은 {m}월 E·F열). 중도퇴사 정산을 하지 않은 퇴사자인지 확인하세요"
            ),
            Flag::RefundThenStayed(m) => {
                format!("{m}월 환급 후에도 계속 등재 → 환급 세액을 {m}월 급여 세액에 포함(E·F열)")
            }
        }
    }
}

impl Employee {
    /// 한 해 급여에서 뗀 소득세(연말정산분 제외). 다시 정산한 사람의 기납부세액을 확인하는 데 쓴다. [PAY-D29]
    pub(crate) fn withheld(&self) -> i64 {
        self.months[1..].iter().flatten().map(|m| m.tax[0]).sum()
    }

    /// 등재된 달(오름차순)
    pub fn listed(&self) -> Vec<u32> {
        (1..=12u32).filter(|m| self.months[*m as usize].is_some()).collect()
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
        for &m in &listed[..listed.len().saturating_sub(1)] {
            if self.months[m as usize].is_some_and(|r| r.refund()) {
                flags.push(Flag::RefundThenStayed(m));
            }
        }
        flags
    }
}

impl Ledger {
    /// 실물과 대조할 사원 안내(급여대장에 처음 나온 순서). 예: `103 홍길동 · 8월 이후 …`
    /// `year_end`는 결과 시트의 계속제비·연말 행이다(`Flag::describe`).
    pub fn review_notes(&self, year_end: [usize; 2]) -> Vec<String> {
        self.employees
            .iter()
            .filter_map(|e| {
                // 명단이 있으면 명단이 퇴사 여부를 정한다: 명단에 있는 사람의 대장 추정 안내는 필요 없고,
                // 명단에 없어 퇴사로 보지 않은 사람은 실제 처리(무급휴직, 세액은 E·F열)대로 알린다.
                let in_list = self.exits.iter().any(|x| x.employee.as_ref() == Some(&e.code));
                let decided = self.exits_given && e.inferred_exit.is_none();
                let mut flags: Vec<Flag> = e
                    .flags()
                    .into_iter()
                    .filter_map(|f| match f {
                        Flag::LeftWithoutRefund(_) | Flag::DecemberRefund if self.exits_given && in_list => None,
                        Flag::LeftWithoutRefund(_) | Flag::DecemberRefund if decided => None,
                        f => Some(f),
                    })
                    .collect();
                // 명단에 없는데 퇴사처럼 보이는 사람은 사용자가 걸러야 한다(무급휴직일 수도, 중도퇴사 정산을 안 한
                // 퇴사자일 수도 있다). 마지막 등재월의 환급, 그리고 12월 전에 대장에서 빠진 것을 알린다.
                // 빠졌다고 보는 것은 다음 달이 확정됐을 때뿐이다: 대장이 들어왔거나 급여 없음(0)으로 확정해
                // v[다음 달][2]가 있을 때. 아직 넣지 않은 달(연도 중간까지만 넣은 장부)은 빠진 것이 아니다.
                if decided
                    && !in_list
                    && let Some(&last) = e.listed().last()
                {
                    if e.months[last as usize].is_some_and(|r| r.refund()) {
                        flags.insert(0, Flag::UnlistedRefund(last));
                    }
                    if last < 12 && self.v[last as usize + 1][2].is_some() {
                        flags.insert(0, Flag::UnpaidLeave(last));
                    }
                }
                if flags.is_empty() {
                    return None;
                }
                let reasons = flags.iter().map(|f| f.describe(year_end)).collect::<Vec<_>>().join(" / ");
                Some(format!("{} {} · {reasons}", e.code, e.name))
            })
            .chain(self.exit_mismatches())
            .chain(self.split_codes())
            .collect()
    }

    /// 앞의 0만 다른 사원코드로 이름이 같고 같은 달에 함께 나오지 않는 두 사람. 이어서 일한 동명이인일 수 있어
    /// 합치지 않고 알리기만 한다. [PAY-D35]
    fn split_codes(&self) -> Vec<String> {
        let plain = |s: &str| s.split_whitespace().collect::<String>();
        let mut out = vec![];
        for (i, a) in self.employees.iter().enumerate() {
            for b in &self.employees[i + 1..] {
                if crate::ledger::same_code(&a.code, &b.code)
                    && plain(&a.name) == plain(&b.name)
                    && a.months.iter().zip(&b.months).all(|(x, y)| x.is_none() || y.is_none())
                {
                    out.push(format!(
                        "{}·{} {} · 이름이 같고 사원코드는 앞의 0만 다름 → 두 명으로 집계해 인원과 퇴사 추정(B열·G~J열)이 틀릴 수 있음. 같은 사람인지 확인하세요. 같은 사람이면 급여대장을 위하고에서 다시 받으세요(마감한 달은 수정·재마감으로만 바꿉니다). 다른 사람이면 그대로 두세요",
                        a.code, b.code, a.name
                    ));
                }
            }
        }
        out
    }

    /// 중도퇴사자 목록과 급여대장으로 추정한 퇴사가 다른 사원. 목록을 넣지 않았으면 없다.
    pub fn exit_mismatches(&self) -> Vec<String> {
        if !self.exits_given {
            return self
                .retirement_unmatched
                .iter()
                .map(|(code, name)| {
                    format!("{code} {name} · 퇴직소득 자료는 중도퇴사자 목록과 함께 넣어야 결과에 들어갑니다.")
                })
                .collect();
        }
        let mut out = Vec::new();
        for x in &self.exits {
            let found = x.employee.as_ref().and_then(|code| self.employees.iter().find(|e| &e.code == code));
            match found {
                None => out.push(format!(
                    "{} {} · 중도퇴사자 목록에 있지만 급여대장에서 찾지 못했습니다. 목록에는 퇴사월을 ?로 적었습니다.",
                    x.code, x.name
                )),
                Some(e) if x.month.is_none() => out.push(match x.month_conflict(&self.employees) {
                    Some((reported, last)) => format!(
                        "{} {} · 퇴사월 미확정(?). 명단의 퇴사월({reported}월)과 급여대장 마지막 등재월({last}월)이 다릅니다. 명단 또는 급여대장을 확인하세요.",
                        e.code, e.name
                    ),
                    None => format!(
                        "{} {} · 퇴사월 미확정(?). 다음 달 급여대장 또는 명단의 퇴사일을 확인하세요.",
                        e.code, e.name
                    ),
                }),
                Some(e) if e.inferred_exit.is_none() && x.month != Some(12) => out.push(format!(
                    "{} {} · 명단의 퇴사월과 급여대장상 퇴사 여부가 다릅니다. 중도퇴사(G~J열)를 확인하세요.",
                    e.code, e.name
                )),
                Some(e) if e.inferred_exit.is_none() => out.push(format!(
                    "{} {} · 중도퇴사자 목록에 있지만 급여대장으로는 퇴사로 보지 않아(12월까지 등재, 12월 환급 없음) 중도퇴사(G~J열)에 넣지 않았습니다.",
                    e.code, e.name
                )),
                Some(_) => {}
            }
        }
        for (code, name) in &self.retirement_unmatched {
            out.push(format!("{code} {name} · 퇴직소득 자료에 있지만 중도퇴사자 목록에 없어 결과에 넣지 않았습니다."));
        }
        for e in &self.employees {
            if let Some(m) = e.inferred_exit
                && !self.exits.iter().any(|x| x.employee.as_ref() == Some(&e.code))
            {
                out.push(format!(
                    "{} {} · 급여대장으로는 {m}월 퇴사로 보아 중도퇴사(G~J열)에 넣었지만 중도퇴사자 목록에 없습니다.",
                    e.code, e.name
                ));
            }
        }
        out
    }
}
