//! 원천징수이행상황신고서(정기신고)와 장부의 대조. 신고서 값은 비교에만 쓰고 장부에 넣지 않는다. [PAY-D20]
//! 인원은 참고로만 보인다(사용자 2026-12-24 "인원은 신고서랑 같을 필요없어").
use crate::filing::{Book, Period, SETTLEMENT_MONTH, Status};
use crate::{PayoutKind, TYPES, num};

/// 신고서 한 줄. 읽지 못한 칸은 Err다.
#[derive(Debug, Clone)]
pub struct FiledRow {
    pub code: String,
    /// 인원·총지급액·소득세
    pub values: [Result<i64, String>; 3],
}

#[derive(Debug, Clone)]
pub struct Filed {
    pub semiannual: bool,
    pub earned: (i32, u32),
    pub paid: (i32, u32),
    pub rows: Vec<FiledRow>,
}

impl Filed {
    fn value(&self, code: &str, c: usize) -> Result<i64, String> {
        self.rows.iter().find(|r| r.code == code).map_or(Ok(0), |r| r.values[c].clone())
    }
    fn blank(&self, code: &str) -> bool {
        (0..3).all(|c| self.value(code, c) == Ok(0))
    }

    /// 이 신고서가 장부의 어느 신고기간인지
    pub fn period(&self, book: &Book) -> Result<Period, String> {
        let l = book.ledger();
        let name = |half: bool| if half { "반기" } else { "매월" };
        if self.semiannual != l.semiannual {
            return Err(format!(
                "이 PDF는 {} 신고서이고 장부는 {} 신고입니다. 대조하지 않았습니다.",
                name(self.semiannual),
                name(l.semiannual)
            ));
        }
        // 위하고의 반기 신고서는 익월지급이어도 귀속을 그 반기 첫 달로 찍는다. 반기는 지급월로 정한다.
        let year = if self.semiannual { self.paid.0 } else { self.earned.0 };
        if year != l.year {
            return Err(format!("이 PDF는 {year}년 신고서이고 장부는 {}년입니다. 대조하지 않았습니다.", l.year));
        }
        Ok(match (self.semiannual, self.paid.1) {
            (true, ..=6) => Period::First,
            (true, _) => Period::Second,
            _ => Period::Month(self.earned.1 as u8),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Line {
    pub code: &'static str,
    pub label: &'static str,
    pub filed: [Result<i64, String>; 3],
    /// None은 장부에 자료가 없어 모르는 값(인원 계는 세지 않는다)
    pub book: [Option<i64>; 3],
}

impl Line {
    /// 장부 − 신고서. 어느 한쪽을 모르면 None. 1 총지급액, 2 소득세
    pub fn difference(&self, c: usize) -> Option<i64> {
        Some(self.book[c]? - self.filed[c].as_ref().ok()?)
    }
    pub fn matches(&self) -> bool {
        [1, 2].iter().all(|&c| self.difference(c) == Some(0))
    }
}

#[derive(Debug, Clone)]
pub struct Comparison {
    pub period: Period,
    pub lines: Vec<Line>,
    pub notes: Vec<String>,
}

impl Comparison {
    pub fn differing(&self) -> usize {
        self.lines.iter().filter(|l| !l.matches()).count()
    }
}

type Amounts = [Option<i64>; 3];

fn daily(book: &Book, months: impl Iterator<Item = usize>) -> Amounts {
    let l = book.ledger();
    let mut out = [0; 3];
    for m in months {
        for (sum, c) in out.iter_mut().zip([13, 14, 15]) {
            *sum += l.v[m][c].unwrap_or(0);
        }
    }
    out.map(Some)
}

pub fn compare(book: &Book, filed: &Filed) -> Result<Comparison, String> {
    let p = filed.period(book)?;
    let l = book.ledger();
    let of = |k: usize| (0..=12).filter(move |&m| p.contains(book.column_month(k, m)));
    let sum = |k: usize, c: usize| -> i64 { of(k).map(|m| l.v[m][c].unwrap_or(0)).sum() };
    let mut notes = Vec::new();

    let last = of(0).filter_map(|m| l.v[m][2]).next_back();
    let salary = [last, Some(sum(0, 3) - sum(0, 12)), Some(sum(0, 5))];
    let exits = [Some(sum(4, 7)), Some(sum(4, 8)), Some(sum(4, 9))];

    // 매월 신고는 2월분 신고서에 넣는 것이 보통이지만 다음 달에 넣기도 하므로 신고서에 적힌 달에도 비교한다.
    let due = p.contains(book.column_month(0, SETTLEMENT_MONTH));
    let settled = if !due && filed.blank("A04") {
        [Some(0); 3]
    } else if let Some(s) = &l.settlement {
        let withheld = l.extra("E1").zip(l.extra("E2")).map(|(a, b)| a + b);
        if let Some(w) = withheld.filter(|w| *w != s.tax) {
            notes.push(format!(
                "연말정산 소득세가 급여대장은 {}원, 전년도 연말정산현황은 {}원으로 다릅니다.",
                num(w),
                num(s.tax)
            ));
        }
        if s.untaxed != 0 {
            notes.push(format!(
                "전년도 연말정산현황에 제출비과세 {}원이 있습니다. 장부의 연말정산 금액은 총급여만이라 신고서와 그만큼 다를 수 있습니다.",
                num(s.untaxed)
            ));
        }
        [Some(s.people), Some(s.pay), Some(s.tax)]
    } else if filed.blank("A04") && [l.extra("E1"), l.extra("E2")].iter().all(|v| v.unwrap_or(0) == 0) {
        [Some(0); 3]
    } else {
        notes.push(
            "장부에 전년도 연말정산현황이 없습니다. ‘위하고에서 받기’로 급여대장을 받으면 함께 들어옵니다.".into(),
        );
        [None; 3]
    };

    let retired: Vec<_> = l
        .exits
        .iter()
        .filter(|e| e.month.is_some_and(|m| p.contains(book.column_month(5, m as usize))))
        .filter_map(|e| e.retirement)
        .collect();
    let retirement = [
        Some(retired.len() as i64),
        Some(retired.iter().map(|r| r[0]).sum()),
        Some(retired.iter().map(|r| r[1]).sum()),
    ];
    let income = |k: usize, c: usize| [c, c + 1, c + 2].map(|c| Some(sum(k, c)));
    // 다음 해 1월 지급은 마감에서만 12월에 두며, 반기 신고서로는 다음 해 상반기다.
    let payouts = |kind: PayoutKind| -> Amounts {
        let now: Vec<_> = l
            .payouts
            .iter()
            .filter(|x| x.kind == kind && p.contains(x.slot(l.year, l.semiannual)))
            .filter(|x| !l.semiannual || x.half(l.year) < 2)
            .collect();
        let people: std::collections::HashSet<_> = now.iter().map(|x| x.label()).collect();
        let sum = |i: usize| now.iter().map(|x| x.amounts[i]).sum();
        [Some(people.len() as i64), Some(sum(0)), Some(sum(1))]
    };
    let daily_now = daily(book, of(1));
    let add =
        |parts: &[Amounts]| -> Amounts { [None, parts.iter().map(|a| a[1]).sum(), parts.iter().map(|a| a[2]).sum()] };
    let labor = add(&[salary, exits, daily_now, settled]);
    let rest = [
        ("A20", "퇴직소득", retirement),
        ("A30", "사업소득", income(2, 17)),
        ("A40", "기타소득", income(3, 21)),
        ("A50", "이자소득", payouts(PayoutKind::Interest)),
        ("A60", "배당소득", payouts(PayoutKind::Dividend)),
        ("A80", "법인원천", payouts(PayoutKind::Corporate)),
    ];
    let total = add(&[&[labor][..], &rest.map(|r| r.2)].concat());

    let mut all = vec![
        ("A01", "간이세액", salary),
        ("A02", "중도퇴사", exits),
        ("A03", "일용근로", daily_now),
        ("A04", "연말정산", settled),
        ("A10", "근로소득 계", labor),
    ];
    all.extend(rest);
    all.push(("A99", "총합계", total));
    let lines: Vec<Line> = all
        .into_iter()
        .filter(|(code, _, b)| matches!(*code, "A10" | "A99") || !filed.blank(code) || b.iter().any(|v| *v != Some(0)))
        .map(|(code, label, book)| Line { code, label, filed: [0, 1, 2].map(|c| filed.value(code, c)), book })
        .collect();

    if lines.iter().any(|x| x.code == "A03" && !x.matches())
        && l.semiannual
        && l.deferred
        && let Some((name, other)) = other_daily_basis(book, p)
        && [1, 2].iter().all(|&c| filed.value("A03", c).ok() == other[c])
    {
        notes.push(format!("일용직 신고를 ‘{name}’(으)로 바꿔 계산하면 신고서의 일용근로와 같습니다."));
    }
    for (code, label) in [
        ("A47", "연금소득"),
        ("A69", "저축 등 해지 추징세액"),
        ("A70", "비거주자 양도소득"),
        ("A71", "금융투자소득"),
        ("A90", "수정신고(세액)"),
    ] {
        if !filed.blank(code) {
            notes.push(format!("신고서의 {label}({code})은 장부에 없는 항목이라 총합계가 그만큼 다릅니다."));
        }
    }
    if !filed.blank("A05") {
        notes.push("신고서에 연말정산 분납금액(A05)이 있어 근로소득 계와 총합계의 소득세가 그만큼 다릅니다.".into());
    }
    let prior = |k: usize| (k == 0 && l.deferred) || (k == 1 && l.daily_follows_pay());
    let missing: Vec<&str> = (0..TYPES.len())
        .filter(|&k| of(k).any(|m| (m != 0 || prior(k)) && book.status()[k][m] == Status::Missing))
        .map(|k| TYPES[k])
        .collect();
    if !missing.is_empty() {
        notes.push(format!("이 기간에 장부에 다 들어오지 않은 자료가 있습니다: {}", missing.join(", ")));
    }
    if l.exits.iter().any(|e| e.month.is_none()) {
        notes.push("퇴사월을 정하지 못한 중도퇴사자가 있어 대조에서 빠졌습니다.".into());
    }
    for (paid, kind) in l.paid_later.iter().zip([TYPES[2], TYPES[3]]) {
        if l.semiannual && paid.as_ref().is_some_and(|x| !x.crossing.is_empty()) {
            notes.push(format!("{kind}에 귀속월과 다른 반기에 지급한 건이 있어 신고서와 다를 수 있습니다."));
        }
    }
    if l.payouts.iter().any(|x| x.kind == PayoutKind::Unknown) {
        notes.push("이자인지 배당인지 알 수 없는 지급이 있어 대조에서 빠졌습니다.".into());
    }
    Ok(Comparison { period: p, lines, notes })
}

/// 일용직 신고 기준을 지금과 반대로 했을 때의 금액. 전년도 12월 일용직을 모르면 `맞춤` 쪽은 짐작하지 않는다.
fn other_daily_basis(book: &Book, p: Period) -> Option<(&'static str, Amounts)> {
    let l = book.ledger();
    let first = p == Period::First;
    if l.daily_follows {
        let months = if first { 1..=6 } else { 7..=12 };
        return Some(("지급월대로", daily(book, months)));
    }
    if first && l.v[0][14].is_none() {
        return None;
    }
    Some(("급여 귀속월에 맞춤", daily(book, if first { 0..=5 } else { 6..=11 })))
}
