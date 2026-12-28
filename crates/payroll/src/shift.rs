//! 귀속월로 놓인 반기와 지급 반기가 다른 사업·기타·퇴직소득 건(사용자 2026-12-28 시안 승인). [PAY-D23]
//! 월별 줄·계·총계는 바꾸지 않고, 계에 더하고 뺄 금액과 신고서에 적을 금액만 따로 낸다. 화면·엑셀·신고서 대조가 함께 쓴다.
use crate::ledger::{Halves, Ledger, Moved};
use crate::source::{TYPES, num};

pub const TITLE: &str = "* 귀속과 다른 반기에 지급한 건";
pub const HEADERS: [&str; 5] = ["구분", "내용", "지급액", "소득세", "지방세"];
const RETIREMENT_KIND: usize = 5;

/// `[지급액, 소득세, 지방세]`. 세액을 저장하지 않던 때 받은 건은 세액이 None이다.
pub type Amounts = [Option<i64>; 3];

/// 반기: 0 전년도, 1 상반기, 2 하반기, 3 다음 해 상반기
#[derive(Debug, Clone, PartialEq)]
pub struct Shift {
    /// `TYPES` 순서: 2 사업소득, 3 기타소득, 5 퇴직소득
    pub kind: usize,
    /// 표의 귀속월 줄. 0은 전년도 귀속분
    pub month: usize,
    pub text: String,
    pub amounts: Amounts,
    pub from: u8,
    pub to: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: String,
    pub text: String,
    pub amounts: Amounts,
    /// 신고서에 적을 금액 줄
    pub filing: bool,
}

/// (year, month)에 지급한 것이 들어가는 신고 반기
fn half_of(ledger_year: i32, year: i32, month: u32) -> u8 {
    match year.cmp(&ledger_year) {
        std::cmp::Ordering::Less => 0,
        std::cmp::Ordering::Greater => 3,
        _ if month <= 6 => 1,
        _ => 2,
    }
}

fn filing_name(half: u8) -> &'static str {
    ["전년도 신고서", "상반기 신고서", "하반기 신고서", "다음 해 상반기 신고서"][half as usize]
}

fn plus(a: Amounts, b: Amounts, sign: i64) -> Amounts {
    std::array::from_fn(|i| Some(a[i]? + sign * b[i]?))
}

impl Moved {
    /// 표에서 이 건이 놓인 줄(0은 전년도 이전 귀속분)
    pub(crate) fn row(&self, year: i32) -> usize {
        if self.year == year { self.month as usize } else { 0 }
    }
}

impl Ledger {
    fn halves_for(&self, kind: usize) -> Halves {
        match kind {
            RETIREMENT_KIND if self.deferred => Halves::NEXT_MONTH,
            2 | 3 => self.paid_later[kind - 2].as_ref().map_or(Halves::SAME_MONTH, |p| p.halves),
            _ => Halves::SAME_MONTH,
        }
    }

    /// 반기 신고에서 놓인 계와 지급 반기가 다른 건. 같은 달 귀속·같은 날 지급은 한 줄로 더한다.
    pub fn shifts(&self) -> Vec<Shift> {
        use chrono::Datelike;
        if !self.semiannual {
            return vec![];
        }
        let mut out: Vec<Shift> = vec![];
        for kind in [2, 3] {
            let mut items: Vec<&Moved> = self.paid_later[kind - 2].iter().flat_map(|p| &p.crossing).collect();
            items.sort_by_key(|x| (x.year, x.month, x.paid));
            for x in items {
                let earned = match x.year == self.year {
                    true => format!("{}월 귀속", x.month),
                    false => format!("{}년 {}월 귀속", x.year, x.month),
                };
                let paid = match x.paid.year() == self.year {
                    true => format!("{}/{} 지급", x.paid.month(), x.paid.day()),
                    false => format!("{}년 {}/{} 지급", x.paid.year(), x.paid.month(), x.paid.day()),
                };
                let to = half_of(self.year, x.paid.year(), x.paid.month());
                let text = format!("{earned} · {paid} → {}", filing_name(to));
                let amounts = [Some(x.amount), x.taxes.map(|t| t[0]), x.taxes.map(|t| t[1])];
                let month = x.row(self.year);
                match out.iter_mut().find(|s| s.kind == kind && s.text == text) {
                    Some(s) => s.amounts = plus(s.amounts, amounts, 1),
                    None => out.push(Shift { kind, month, text, amounts, from: self.halves_for(kind).half(month), to }),
                }
            }
        }
        for e in &self.exits {
            let Some(month) = e.month else { continue };
            let from = self.halves_for(RETIREMENT_KIND).half(month as usize);
            for p in &e.payments {
                let to = half_of(self.year, p.year, p.month);
                if to == from {
                    continue;
                }
                let paid = match p.year == self.year {
                    true => format!("{}월 지급", p.month),
                    false => format!("{}년 {}월 지급", p.year, p.month),
                };
                out.push(Shift {
                    kind: RETIREMENT_KIND,
                    month: month as usize,
                    text: format!("{} · {month}월 퇴사 · {paid} → {}", e.name, filing_name(to)),
                    amounts: p.amounts.map(Some),
                    from,
                    to,
                });
            }
        }
        out
    }

    /// `half` 신고서에 적을 금액 − 표의 계(전년도 귀속분 포함)
    pub fn shifted(&self, kind: usize, half: u8) -> Amounts {
        self.shifts().iter().filter(|s| s.kind == kind).fold([Some(0); 3], |sum, s| {
            let sum = if s.from == half { plus(sum, s.amounts, -1) } else { sum };
            if s.to == half { plus(sum, s.amounts, 1) } else { sum }
        })
    }

    /// 작은 표의 줄. 그런 건이 없으면 비어 있다. `retirement`면 퇴직소득 시트, 아니면 사업·기타소득 시트에 둔다.
    pub fn shift_rows(&self, retirement: bool) -> Vec<Row> {
        let shifts = self.shifts();
        let mut out = vec![];
        for kind in if retirement { vec![RETIREMENT_KIND] } else { vec![2, 3] } {
            let mine: Vec<&Shift> = shifts.iter().filter(|s| s.kind == kind).collect();
            let name = TYPES[kind];
            out.extend(mine.iter().map(|s| Row {
                name: name.into(),
                text: s.text.clone(),
                amounts: s.amounts,
                filing: false,
            }));
            for half in [1u8, 2] {
                let sum = |out_of: bool| {
                    let part: Vec<_> = mine.iter().filter(|s| if out_of { s.from } else { s.to } == half).collect();
                    (!part.is_empty()).then(|| part.iter().filter_map(|s| s.amounts[0]).sum::<i64>())
                };
                let (less, more) = (sum(true), sum(false));
                if less.is_none() && more.is_none() {
                    continue;
                }
                let prior = half == 1 && !retirement && self.v[0][13 + 4 * (kind - 1)].is_some();
                let mut text = format!(
                    "{name} {}{} 계",
                    if prior { "전년도 귀속 + " } else { "" },
                    if half == 1 { "상반기" } else { "하반기" }
                );
                for (sign, v) in [("−", less), ("+", more)] {
                    if let Some(v) = v {
                        text.push_str(&format!(" {sign} {}", num(v)));
                    }
                }
                let amounts = plus(self.placed(kind, half), self.shifted(kind, half), 1);
                out.push(Row { name: filing_name(half).into(), text, amounts, filing: true });
            }
        }
        out
    }

    /// 표에서 그 반기 계에 놓인 금액(상반기는 전년도 귀속분 포함)
    fn placed(&self, kind: usize, half: u8) -> Amounts {
        let halves = self.halves_for(kind);
        std::array::from_fn(|i| {
            Some(if kind == RETIREMENT_KIND {
                let here = |m: Option<u32>| m.is_some_and(|m| halves.half(m as usize) == half);
                self.exits.iter().filter(|e| here(e.month)).filter_map(|e| e.retirement).map(|r| r[i]).sum()
            } else {
                let c = 13 + 4 * (kind - 1) + 1 + i;
                (0..=12).filter(|&m| halves.half(m) == half).map(|m| self.v[m][c].unwrap_or(0)).sum()
            })
        })
    }
}
