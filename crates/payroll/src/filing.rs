//! 로컬 급여 장부. 원본 엑셀, 주민번호, 브라우저 인증 정보는 저장하지 않는다.
//! 신고기간은 지급 기준, 화면·엑셀의 행은 귀속 기준이다. 두 기준은 여기에서만 변환한다.

use crate::ledger::same_code;
use crate::source::Row;
use crate::{EXITS, Halves, INTEREST, Ledger, MONTHLY, SETTLEMENT, Settlement, Sheet, TYPES};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, String>;

/// 원천 유형 수(`TYPES` 순서)
const KINDS: usize = TYPES.len();
/// `TYPES`에서 기타소득·이자배당소득의 자리
const OTHER_KIND: usize = 3;
const INTEREST_KIND: usize = 6;
const DAILY_KIND: usize = 1;
/// 전년도 연말정산은 이 해 2월 급여와 함께 신고한다. [PAY-D21]
pub(crate) const SETTLEMENT_MONTH: usize = 2;
/// 전년도 12월 일용직에서 온 확인 사항의 머리말. 올해 일용직을 다시 받아도 지우지 않는다.
const PRIOR_DAILY: &str = "일용직 전년도 12월";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    #[default]
    Missing,
    Empty,
    Data,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Period {
    #[default]
    All,
    First,
    Second,
    Month(u8),
}

impl Period {
    pub fn label(self) -> String {
        match self {
            Self::All => "전체".into(),
            Self::First => "상반기".into(),
            Self::Second => "하반기".into(),
            Self::Month(m) => format!("{m}월"),
        }
    }

    pub(crate) fn contains(self, month: usize) -> bool {
        match self {
            Self::All => true,
            Self::First => month <= 6,
            Self::Second => (7..=12).contains(&month),
            Self::Month(m) => month == usize::from(m),
        }
    }
}

/// 다음 달이 추가될 때 퇴사 추정과 누적 급여를 재계산할 최소 열만 보관한다.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Salary {
    rows: BTreeMap<u32, Row>,
}

impl Salary {
    fn extract(s: &Sheet) -> Self {
        let mut columns = vec![s.header(1, "사원코드"), s.header(1, "사원명")];
        for key in [
            "지급액계",
            "소득세",
            "지방소득세",
            "식대",
            "자가운전",
            "자가운전보조비",
            "기타비과세",
            "연말정산소득세",
            "연말정산지방소득세",
        ] {
            columns.push(s.header(2, key));
        }
        let mut rows = s.rows.clone();
        for cells in rows.values_mut() {
            cells.retain(|(c, _)| *c > 0 && columns.contains(c));
        }
        Self { rows }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Data {
    ledger: Ledger,
    // TYPES 순서로 저장한다. 0행은 전년도 이월분이다.
    #[serde(deserialize_with = "read_status")]
    status: [[Status; 13]; KINDS],
    salary: BTreeMap<usize, Salary>,
    // 이어 받은 전년 장부의 E~J열. 확정된 명단 없이 원천만 수동 입력한 때는 재추정한다.
    #[serde(default)]
    prior_exit_columns: Option<[Option<i64>; 6]>,
    rows: [[i64; 13]; 3],
    // 예전 원천 파일도 결과 저장으로 덮어쓰지 않도록 경로를 보존한다.
    sources: Vec<PathBuf>,
}

/// 유형이 늘기 전 장부는 뒤 유형의 줄이 없다. 없는 줄은 아직 확인하지 않은 것(미입력)으로 읽는다.
fn read_status<'de, D: serde::Deserializer<'de>>(de: D) -> std::result::Result<[[Status; 13]; KINDS], D::Error> {
    let rows: Vec<[Status; 13]> = Deserialize::deserialize(de)?;
    if !(INTEREST_KIND..=KINDS).contains(&rows.len()) {
        return Err(serde::de::Error::custom("원천 유형 수가 다릅니다."));
    }
    let mut out = [[Status::Missing; 13]; KINDS];
    out[..rows.len()].copy_from_slice(&rows);
    Ok(out)
}

impl Data {
    fn new(name: &str, year: i32, semiannual: bool, deferred: bool) -> Self {
        let mut ledger = Ledger::empty();
        ledger.year = year;
        ledger.employer = name.into();
        ledger.semiannual = semiannual;
        ledger.deferred = semiannual && deferred;
        ledger.monthly_deferred = !semiannual && deferred;
        ledger.daily_follows = ledger.deferred;
        Self {
            ledger,
            status: [[Status::Missing; 13]; KINDS],
            salary: BTreeMap::new(),
            prior_exit_columns: None,
            sources: vec![],
            rows: [[0; 13]; 3],
        }
    }

    fn column_month(&self, kind: usize, m: usize) -> usize {
        if !self.ledger.semiannual {
            return m.max(1);
        }
        let halves = match kind {
            0 | 4 | 5 if self.ledger.deferred => Halves::NEXT_MONTH,
            DAILY_KIND if self.ledger.daily_follows_pay() => Halves::NEXT_MONTH,
            2 | 3 => self.ledger.paid_later[kind - 2].as_ref().map(|p| p.halves).unwrap_or(Halves::SAME_MONTH),
            _ => Halves::SAME_MONTH,
        };
        half_column(halves, m)
    }

    fn rebuild(&mut self, mask: &Mask) -> Result<()> {
        let l = &mut self.ledger;
        let mut fresh = Ledger::empty();
        fresh.year = l.year;
        let sheet = |m: usize, v: &Salary| Sheet {
            path: PathBuf::from(format!("{}월 급여대장", if m == 0 { "전년도 12".to_string() } else { m.to_string() })),
            employer: l.employer.clone(),
            kind: MONTHLY,
            month: if m == 0 { 12 } else { m as u32 },
            payroll_year: l.year - i32::from(m == 0),
            date1904: false,
            rows: v.rows.clone(),
        };
        let months: Vec<Sheet> = self.salary.range(1..).map(|(&m, v)| sheet(m, v)).collect();
        // 중도퇴사 명단은 한 해 전체이고, 다음 달 자료 미입력은 퇴사가 아니다.
        let listed: std::collections::HashMap<_, _> =
            l.exits.iter().filter_map(|e| Some((e.employee.as_deref()?, e))).collect();
        let given = l.exits_given;
        fresh.read_months(
            &months.iter().collect::<Vec<_>>(),
            |m| mask[0][m],
            |code, m, refund| {
                use crate::ledger::ExitCall::{Inferred, Listed, Stay};
                let absent_next = m < 12 && self.status[0][m + 1] != Status::Missing;
                match listed.get(code).map(|e| e.listed_month(m as u32)) {
                    Some(Some(reported)) if reported as usize == m => Listed,
                    Some(Some(_)) => Stay,
                    Some(None) if m == 12 || absent_next => Listed,
                    Some(None) => Stay,
                    None if given => Stay,
                    None if absent_next || refund => Inferred,
                    None => Stay,
                }
            },
        )?;
        if let Some(prior) = self.salary.get(&0) {
            fresh.read_prior_december(&sheet(0, prior))?;
            if let Some(cols) = self.prior_exit_columns {
                fresh.v[0][5..=10].copy_from_slice(&cols);
            }
        }
        l.no_pay.clear();
        for m in 0..=12 {
            if self.status[0][m] == Status::Empty {
                if m != 0 {
                    l.no_pay.push(m as u32);
                }
                for c in [2, 3, 5, 6, 7, 8, 9, 10, 11, 12] {
                    fresh.v[m][c] = Some(0);
                }
                fresh.net[m] = [Some(0); 2];
            }
            if mask[0][m] {
                l.v[m][2..=12].copy_from_slice(&fresh.v[m][2..=12]);
                l.net[m] = fresh.net[m];
            }
        }
        // 마감한 기간의 퇴사 판정은 새 대장이 들어와도 고정한다.
        let prior: std::collections::HashMap<_, _> = l.employees.iter().map(|e| (&e.code, e.inferred_exit)).collect();
        for e in &mut fresh.employees {
            let old = prior.get(&e.code).copied().flatten();
            if old.into_iter().chain(e.inferred_exit).any(|m| !mask[0][m as usize]) {
                e.inferred_exit = old;
            }
        }
        l.employees = fresh.employees;
        l.continuing_meals = fresh.continuing_meals;
        l.continuing_taxable_pay = fresh.continuing_taxable_pay;
        l.extra = fresh.extra;
        l.notes.retain(|s| {
            s.starts_with("일용직") || s.starts_with("사업소득") || s.starts_with("기타소득") || s.starts_with(INTEREST)
        });
        l.notes.extend(fresh.notes);
        if l.no_pay.len() == 12 {
            l.notes.push("급여대장이 없는 업체로 보고 1~12월 급여를 0으로 집계했습니다.".into());
        } else if !l.no_pay.is_empty() {
            l.notes.push(format!(
                "{}은 급여가 없는 달로 보고 급여를 0으로 집계했습니다.",
                l.no_pay.iter().map(|m| format!("{m}월")).collect::<Vec<_>>().join("·")
            ));
        }
        Ok(())
    }

    /// 연간 파일은 한 번 검산하고 허용한 월만 교체한다. 인적 식별번호는 이 함수 밖에 남지 않는다.
    fn annual(&mut self, k: usize, sheets: &[&Sheet], scope: &Scope, both: bool) -> Result<()> {
        let mut fresh = Ledger::empty();
        fresh.year = self.ledger.year;
        let counts = match sheets {
            [] => [0; 13],
            [s] if k == 1 => fresh.daily(s)?,
            _ => fresh.income(sheets, k == OTHER_KIND)?,
        };
        // 장부에는 월별 합계만 있어 거주·비거주 한쪽만 바꿀 수 없다. 한쪽 파일만 넣으면 그 파일로 모두 바뀌므로 알린다.
        if let [s] = sheets
            && k == OTHER_KIND
            && !both
            && !s.has_residence()
        {
            let (now, rest, code) = if s.is_nonresident() {
                ("비거주자", "거주자", "1.거주")
            } else {
                ("거주자", "비거주자", "2.비거주")
            };
            fresh.notes.push(format!(
                "{0}은 이번에 넣은 {now} 파일의 금액만 들어 있습니다. {rest}에게 지급한 것이 있으면 위하고 {0}조회에서 구분 ‘{code}’로 받은 파일까지 두 파일을 함께 넣으세요. 비거주 파일은 이름을 ‘업체-{0}(비거주)-연도.xlsx’로 합니다.",
                TYPES[k]
            ));
        }
        let crossed = if k >= 2 { self.ledger.paid_later[k - 2].clone() } else { None };
        if k >= 2 {
            let old = &self.ledger.paid_later[k - 2];
            let new = &fresh.paid_later[k - 2];
            let boundary = |d: &Option<crate::PaidLater>| d.as_ref().map_or(Halves::SAME_MONTH, |v| v.halves);
            let c = 13 + 4 * (k - 1);
            let filled = |l: &Ledger, m: usize| l.v[m][c..c + 4].iter().any(|v| v.unwrap_or_default() != 0);
            // 경계가 바뀌어도 마감한 계에 들거나 빠지는 금액이 없으면 막지 않는다. 월별 신고에는 반기 계가 없다.
            let disturbs = |m: usize| {
                let (from, to) = (half_column(boundary(old), m), half_column(boundary(new), m));
                let split = || new.iter().flat_map(|p| &p.crossing).any(|x| x.row(self.ledger.year) == m);
                from != to
                    && (scope.locked[from] && (filled(&self.ledger, m) || split())
                        || scope.locked[to] && (filled(&self.ledger, m) || filled(&fresh, m)))
            };
            if !sheets.is_empty() && self.ledger.semiannual && (0..=12).any(disturbs) {
                return Err(format!(
                    "{}의 지급 반기 경계가 마감 당시와 다릅니다. 원천의 지급일을 확인하세요.",
                    TYPES[k]
                ));
            }
            if !sheets.is_empty() {
                self.ledger.paid_later[k - 2] = new.clone();
            }
        }
        let mask = scope.mask(self);
        if k >= 2 {
            let new = if sheets.is_empty() { None } else { fresh.paid_later[k - 2].as_ref() };
            let now = &mut self.ledger.paid_later[k - 2];
            *now = merge_paid(now.as_ref(), crossed.as_ref(), new, self.ledger.year, |m| mask[k][m]);
        }
        let c = 13 + 4 * (k - 1);
        for m in 0..=12 {
            if !mask[k][m] || (k == 1 && m == 0) {
                continue;
            }
            self.rows[k - 1][m] = counts[m];
            self.status[k][m] = if fresh.v[m][c].unwrap_or_default() > 0 { Status::Data } else { Status::Empty };
            for j in c..c + 4 {
                self.ledger.v[m][j] = fresh.v[m][j].or_else(|| (m != 0).then_some(0));
            }
        }
        let l = &mut self.ledger;
        l.notes.retain(|n| !n.starts_with(TYPES[k]) || n.starts_with(PRIOR_DAILY));
        l.notes.extend(fresh.notes);
        let n = self.rows[k - 1].iter().sum();
        let partial = mask[k][1..].contains(&false);
        match k {
            1 => {
                l.has_daily = true;
                l.day_records = if partial { n } else { fresh.day_records };
            }
            2 => {
                l.has_business = true;
                l.biz_records = if partial { n } else { fresh.biz_records };
            }
            _ => {
                l.has_other = true;
                l.other_records = if partial { n } else { fresh.other_records };
            }
        }
        Ok(())
    }

    /// 전년도 일용직 자료에서 12월분만 `v[0]`에 넣는다. None은 전년도 12월 일용직이 없다고 확인한 것이다. [PAY-D19]
    fn prior_daily(&mut self, sheet: Option<&Sheet>) -> Result<()> {
        let mut fresh = Ledger::empty();
        fresh.year = self.ledger.year - 1;
        let mut values = [Some(0); 4];
        if let Some(s) = sheet {
            let mut december = s.clone();
            let month = s.need(1, "지급월")?;
            december.rows.retain(|&row, _| {
                row <= 2 || !s.at(row, month).trim_end_matches('월').parse().is_ok_and(|m: u32| (1..12).contains(&m))
            });
            fresh.daily(&december)?;
            values.copy_from_slice(&fresh.v[12][13..=16]);
        }
        let l = &mut self.ledger;
        l.has_daily = true;
        l.v[0][13..=16].copy_from_slice(&values);
        l.notes.retain(|n| !n.starts_with(PRIOR_DAILY));
        l.notes.extend(fresh.notes.iter().map(|n| {
            format!("{PRIOR_DAILY}: {}", n.trim_start_matches(TYPES[DAILY_KIND]).trim_start_matches(['의', ' ']))
        }));
        self.status[DAILY_KIND][0] = if values[0].unwrap_or_default() > 0 { Status::Data } else { Status::Empty };
        Ok(())
    }

    /// 이자배당소득. 허용한 달의 지급만 교체한다. 화면에서 거주·비거주 파일 하나만 받았으면 나머지 쪽은 그대로 둔다.
    fn interest(&mut self, sheets: &[&Sheet], mask: &Mask, both: bool) -> Result<()> {
        let (year, semiannual) = (self.ledger.year, self.ledger.semiannual);
        let mut fresh = Ledger::empty();
        fresh.year = year;
        fresh.semiannual = semiannual;
        if !sheets.is_empty() {
            fresh.read_interest(sheets, both)?;
        }
        let only = match sheets {
            [s] if !both && !s.has_residence() => Some(s.is_nonresident()),
            _ => None,
        };
        let open = |p: &crate::Payout| mask[INTEREST_KIND][p.slot(year, semiannual)];
        let l = &mut self.ledger;
        l.payouts.retain(|p| !open(p) || only.is_some_and(|nonresident| p.nonresident != nonresident));
        let kept = l.payouts.iter().filter(|p| open(p)).count();
        if let Some(nonresident) = only
            && kept > 0
        {
            let (now, other) = if nonresident { ("비거주자", "거주자") } else { ("거주자", "비거주자") };
            fresh.notes.push(format!(
                "{INTEREST}은 이번에 {now} 파일만 넣어 전에 넣은 {other} 자료 {kept}줄을 그대로 두었습니다. 위하고와 다르면 두 파일을 함께 넣으세요."
            ));
        }
        l.payouts.extend(fresh.payouts.into_iter().filter(open));
        l.payouts.sort_by_key(|p| (p.year, p.month));
        l.notes.retain(|n| !n.starts_with(INTEREST));
        l.notes.extend(fresh.notes);
        for m in 1..=12 {
            if mask[INTEREST_KIND][m] {
                let data = l.payouts.iter().any(|p| p.slot(year, semiannual) == m);
                self.status[INTEREST_KIND][m] = if data { Status::Data } else { Status::Empty };
            }
        }
        Ok(())
    }

    // 연간 명단은 반기·월별 급여보다 먼저 올 수 있다. 잘린 마지막 등재월은
    // 퇴사 근거가 아니다. 다음 달 부재가 확인되거나 연말에 도달해야 한다.
    fn exit_month(&self, e: &crate::Exit) -> Option<u32> {
        let person = e.match_employee(&self.ledger.employees)?;
        let last = *person.listed().last()?;
        if let Some(m) = e.listed_month(last) {
            return (last == m).then_some(m);
        }
        (last == 12 || self.status[0][last as usize + 1] != Status::Missing).then_some(last)
    }

    fn pending_exit_at(&self, m: usize) -> bool {
        self.ledger.exits.iter().filter(|e| e.month.is_none()).any(|e| {
            if let Some(known) = e.reported_month.or_else(|| self.exit_month(e)) {
                return known as usize == m;
            }
            // 등재 내역이 전혀 없을 때는 특정 반기에서 임의로 제외할 수 없다.
            e.match_employee(&self.ledger.employees)
                .and_then(|p| p.listed().last().copied())
                .is_none_or(|last| m >= last as usize)
        })
    }

    // 새 급여대장으로 아직 마감하지 않은 명단의 귀속만 다시 판단한다.
    // 금액을 다시 가져오는 범위(선택 기간)와 추정을 보정할 범위(열린 기간)를 구분한다.
    fn reconcile_exits(&mut self, open: &Mask) {
        let mut exits = std::mem::take(&mut self.ledger.exits);
        for e in &mut exits {
            if e.month.is_some_and(|m| !open[4][m as usize]) {
                continue;
            }
            let candidate = self.exit_month(e);
            if candidate.is_some_and(|m| !open[4][m as usize]) {
                // 정정 범위 밖의 대장으로 기존 마감분을 옮기지 않는다.
                continue;
            }
            e.employee = e.match_employee(&self.ledger.employees).map(|p| p.code.clone());
            e.month = candidate;
        }
        self.ledger.exits = exits;
    }

    fn leavers(&mut self, mask: &Mask, inputs: &[Option<&Sheet>; KINDS], touched: &[bool; KINDS]) -> Result<()> {
        let l = &self.ledger;
        let mut fresh = Ledger::empty();
        fresh.year = l.year;
        fresh.deferred = l.deferred;
        fresh.monthly_deferred = l.monthly_deferred;
        fresh.employees = l.employees.clone();
        if let Some(s) = inputs[4] {
            fresh.read_exits(s)?;
        } else if !touched[4] {
            fresh.exits = l.exits.clone();
        }
        let eligible = |e: &crate::Exit| e.month.is_some_and(|m| mask[4][m as usize]);
        // 선택한 기간의 '자료 없음'은 연간 명단 교체가 아니다. 다른 기간의 보류분은 남긴다.
        for old in l.exits.iter().filter(|e| e.month.is_none()) {
            let outside = old.reported_month.is_some_and(|m| !mask[4][m as usize]);
            if (inputs[4].is_none() || outside) && !fresh.exits.iter().any(|e| e.same_person(old)) {
                fresh.exits.push(old.clone());
            }
        }
        for e in &mut fresh.exits {
            e.employee = e.match_employee(&l.employees).map(|p| p.code.clone());
            if touched[5] {
                e.retirement = None;
                e.payments.clear();
            }
        }
        if let Some(s) = inputs[5] {
            fresh.read_retirement(s)?;
            if !fresh.retirement_unmatched.is_empty() {
                return Err("퇴직소득을 연결할 중도퇴사자와 급여대장을 먼저 등록하세요.".into());
            }
        }

        let mut merged: Vec<_> = l.exits.iter().filter(|e| e.month.is_some() && !eligible(e)).cloned().collect();
        for mut e in fresh.exits {
            let prior = l.exits.iter().find(|x| x.same_person(&e));
            if let Some(old) = prior {
                if !touched[5] || (inputs[5].is_none() && old.month.is_none()) {
                    e.retirement = old.retirement;
                    e.payments = old.payments.clone();
                }
                if e.reported_month.is_none() {
                    (e.reported_month, e.settled_month) = (old.reported_month, old.settled_month);
                }
            }
            if touched[4] || e.month.is_none() || e.reported_month.is_some() {
                e.month = self.exit_month(&e);
            }
            if prior.is_some_and(|x| x.month.is_some() && !eligible(x)) {
                if eligible(&e) {
                    return Err("같은 사원의 퇴사월이 다른 신고기간과 겹칩니다.".into());
                }
                continue;
            }
            if e.month.is_some() && !eligible(&e) {
                if let Some(old) = prior.filter(|x| x.month.is_none()) {
                    merged.push(old.clone());
                }
                continue;
            }
            merged.push(e);
        }
        if touched[4]
            && !touched[5]
            && l.exits.iter().filter(|e| eligible(e) && e.retirement.is_some()).any(|old| {
                !merged.iter().any(|e| e.same_person(old) && old.month == e.month && old.retirement == e.retirement)
            })
        {
            return Err("이미 연결된 퇴직소득이 있습니다. 중도퇴사자와 퇴직소득을 함께 갱신하세요.".into());
        }
        let l = &mut self.ledger;
        l.exits = merged;
        l.exits_given |= touched[4];
        Ok(())
    }

    fn exit_status(&mut self, open: &Mask, mask: &Mask, touched: &[bool; KINDS]) -> Result<()> {
        let l = &mut self.ledger;
        l.exits.sort_by_key(|e| e.month.unwrap_or(13));
        let mut unique = HashSet::new();
        if l.exits.iter().filter_map(|e| e.employee.as_ref()).any(|id| !unique.insert(id)) {
            return Err("같은 사원의 퇴사월이 다른 신고기간과 겹칩니다.".into());
        }
        for k in 4..=5 {
            for m in 1..=12 {
                if !open[k][m] {
                    continue;
                }
                if l.exits.iter().any(|e| e.month == Some(m as u32) && (k == 4 || e.retirement.is_some())) {
                    self.status[k][m] = Status::Data;
                } else if (mask[k][m] && touched[k]) || self.status[k][m] == Status::Data {
                    self.status[k][m] = Status::Empty;
                }
            }
        }
        Ok(())
    }

    fn import(&mut self, scope: &Scope, batch: Batch<'_>) -> Result<()> {
        let mask = scope.mask(self);
        let mut inputs = [None; KINDS];
        let mut touched = [false; KINDS];
        let last_year = self.ledger.year - 1;
        let of_kind = |k: usize| -> Vec<&Sheet> {
            let year = |s: &&Sheet| k != DAILY_KIND || s.payroll_year != last_year;
            batch.files.iter().filter(|s| s.kind == TYPES[k]).filter(year).collect()
        };
        let mut salary = [false; 13];
        let mut prior_daily = None;
        for &k in batch.empty_types {
            if !(1..KINDS).contains(&k) || touched[k] {
                return Err("자료 없음 유형을 확인하세요.".into());
            }
            touched[k] = true;
        }
        let mut settlement = None;
        for s in batch.files {
            if s.kind == SETTLEMENT {
                if (s.employer != self.ledger.employer
                    && !(batch.mapped && s.employer == safe_name(&self.ledger.employer)))
                    || s.payroll_year != last_year
                {
                    return Err("연말정산현황의 업체가 다르거나 전년도 자료가 아닙니다.".into());
                }
                if !mask[0][SETTLEMENT_MONTH] {
                    return Err("2월 급여를 신고한 기간이 마감되어 연말정산현황을 바꿀 수 없습니다.".into());
                }
                if settlement.replace(Settlement::read(s)?).is_some() {
                    return Err("연말정산현황을 한 번만 선택하세요.".into());
                }
                if !self.sources.contains(&s.path) {
                    self.sources.push(s.path.clone());
                }
                continue;
            }
            let k = TYPES.iter().position(|kind| *kind == s.kind).ok_or("원천 유형을 확인하세요.")?;
            let prior = k == 0 && self.ledger.deferred && s.month == 12 && s.payroll_year == self.ledger.year - 1;
            let daily = k == DAILY_KIND && self.ledger.daily_follows_pay() && s.payroll_year == self.ledger.year - 1;
            if (!s.employer.is_empty()
                && s.employer != self.ledger.employer
                && !(batch.mapped && s.employer == safe_name(&self.ledger.employer)))
                || (!prior && !daily && s.payroll_year != self.ledger.year && s.payroll_year != 0)
                || ((s.employer.is_empty() || s.payroll_year == 0) && (!batch.mapped || k == 0))
            {
                return Err("원천 파일의 업체·연도가 다르거나 확인되지 않았습니다.".into());
            }
            if daily {
                if prior_daily.replace(s).is_some() || batch.empty_prior_daily {
                    return Err("전년도 12월 일용직 자료를 한 번만 선택하세요.".into());
                }
                if !self.sources.contains(&s.path) {
                    self.sources.push(s.path.clone());
                }
                continue;
            }
            if k == 0 {
                if !(1..=12).contains(&s.month) {
                    return Err("급여 귀속월을 확인하세요.".into());
                }
                let m = if prior { 0 } else { s.month as usize };
                if !mask[0][m] || salary[m] {
                    return Err(
                        "마감·범위 밖·중복 급여가 있습니다. 해당 월을 제외하거나 수정 모드를 선택하세요.".into()
                    );
                }
                // 사람이 넣은 0원 대장도 그 달 급여 없음이다. 전년도 12월은 없음으로 단정하지 않아, 있던 자료나 미입력을 그대로 둔다. [EXT-D03]
                if s.zero_pay() {
                    if m == 0 {
                        continue;
                    }
                    self.salary.remove(&m);
                    self.status[0][m] = Status::Empty;
                } else {
                    self.salary.insert(m, Salary::extract(s));
                    self.status[0][m] = Status::Data;
                }
                salary[m] = true;
            } else if k == OTHER_KIND || k == INTEREST_KIND {
                // 화면에서 받은 거주·비거주 파일은 둘일 수 있다(`Sheet::check_pair`가 짝을 확인한다).
                if batch.empty_types.contains(&k) {
                    return Err("같은 유형의 자료를 한 번씩만 선택하세요.".into());
                }
            } else {
                if touched[k] {
                    return Err("같은 유형의 자료를 한 번씩만 선택하세요.".into());
                }
                inputs[k] = Some(s);
            }
            touched[k] = true;
            if !self.sources.contains(&s.path) {
                self.sources.push(s.path.clone());
            }
        }
        if settlement.is_some() {
            self.ledger.settlement = settlement;
        }
        for &m in batch.empty_pay {
            let m = m as usize;
            if m > 12 || !mask[0][m] || salary[m] {
                return Err("급여 없음 확인 대상 월이 중복되었거나 마감된 달입니다.".into());
            }
            self.salary.remove(&m);
            self.status[0][m] = Status::Empty;
            salary[m] = true;
        }
        if salary[0] {
            // 수동 재입력·정정은 이전의 연결 원천에서 가져온 분류를 재사용하지 않는다.
            self.prior_exit_columns = None;
        }
        for k in 1..KINDS {
            if touched[k] && !mask[k][1..].contains(&true) {
                return Err(format!("{}에 반영할 수 있는 열린 기간이 없습니다.", TYPES[k]));
            }
        }
        let open = if scope.correcting { mask } else { Scope { period: Period::All, ..scope.clone() }.mask(self) };
        let payroll_changed = salary.contains(&true);
        if payroll_changed {
            self.rebuild(&open)?;
            self.reconcile_exits(&open);
        }
        for k in 1..=3 {
            if touched[k] {
                self.annual(k, &of_kind(k), scope, batch.both_residences)?;
            }
        }
        if prior_daily.is_some() || batch.empty_prior_daily {
            if !mask[DAILY_KIND][0] {
                return Err("전년도 12월 일용직을 넣을 수 없는 기간입니다. 상반기나 전체를 선택하세요.".into());
            }
            self.prior_daily(prior_daily)?;
        }
        if touched[INTEREST_KIND] {
            self.interest(&of_kind(INTEREST_KIND), &mask, batch.both_residences)?;
        }
        if touched[4] || touched[5] {
            self.leavers(&mask, &inputs, &touched)?;
            self.rebuild(&open)?;
        }
        if payroll_changed || touched[4] || touched[5] {
            self.exit_status(&open, &mask, &touched)?;
        }
        Ok(())
    }
}

fn safe_name(name: &str) -> String {
    name.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_")
}

type Mask = [[bool; 13]; KINDS];

/// 반기 신고에서 귀속월이 들어가는 마감 칸: 6 상반기, 12 하반기, 13 다음 해
fn half_column(halves: Halves, month: usize) -> usize {
    match halves.half(month) {
        1 => 6,
        2 => 12,
        _ => 13,
    }
}

#[derive(Clone)]
struct Scope {
    period: Period,
    locked: [bool; 14],
    correcting: bool,
}

impl Scope {
    fn mask(&self, data: &Data) -> Mask {
        std::array::from_fn(|k| {
            std::array::from_fn(|m| {
                let p = data.column_month(k, m);
                (m != 0
                    || (k == 0 && data.ledger.deferred)
                    || (k == DAILY_KIND && data.ledger.daily_follows_pay())
                    || (k == 2 || k == 3))
                    && self.period.contains(p)
                    && self.locked[p] == self.correcting
                    && (!self.correcting || p <= 12)
            })
        })
    }
}

/// 월 값과 같은 범위로 지급 반기가 다른 건을 합친다. `take`인 귀속월은 `new`, 나머지는 `old`에서 가져온다.
fn merge_paid(
    base: Option<&crate::PaidLater>,
    old: Option<&crate::PaidLater>,
    new: Option<&crate::PaidLater>,
    year: i32,
    take: impl Fn(usize) -> bool,
) -> Option<crate::PaidLater> {
    let pick = |p: Option<&crate::PaidLater>, on: bool| -> Vec<crate::Moved> {
        p.iter().flat_map(|p| &p.crossing).filter(|x| take(x.row(year)) == on).cloned().collect()
    };
    let crossing = [pick(old, false), pick(new, true)].concat();
    let base = base.or(if crossing.is_empty() { None } else { old.or(new) })?;
    Some(crate::PaidLater { crossing, ..base.clone() })
}

/// mapped는 사용자가 업체 매핑을 확인한 경우만 허용한다. 수동 미표기 연간 파일 또는
/// 위하고의 원래 회사명과 탭을 재검증한 뒤 받은 파일명의 금지문자 치환에 한정한다.
#[derive(Default)]
pub struct Batch<'a> {
    pub files: &'a [Sheet],
    pub empty_pay: &'a [u32],
    pub empty_types: &'a [usize],
    /// 전년도 12월 일용직이 없다고 사용자가 확인함 [PAY-D19]
    pub empty_prior_daily: bool,
    pub mapped: bool,
    /// 위하고 받기는 거주·비거주를 모두 조회한다. 파일이 하나여도 나머지 쪽은 자료 없음이다. [PAY-D18]
    pub both_residences: bool,
}

/// 회사 이름은 식별자가 아니다. 사무실에서 쓰는 업체 코드에 명시적으로 연결한다.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Office {
    pub code: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub office: Office,
    pub year: i32,
    /// None: 장부 상태를 읽지 못함
    pub closed: Option<Vec<Period>>,
    pub draft: Option<Period>,
    /// history.created(UTC, "YYYY-MM-DD HH:MM:SS")
    pub changed: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Draft {
    period: Period,
    data: Data,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Book {
    office: Office,
    // 재생성된 같은 업체·연도가 옛 버전과 같아도 구분한다. 기존 장부는 빈 값으로 호환.
    #[serde(default)]
    creation_id: String,
    version: i64,
    current: Data,
    original: Option<Ledger>,
    /// 각 기간을 처음 마감한 시점의 연말정산 집계 재구성용. 열린 기간은 현재 자료와 합친다.
    frozen_salary: BTreeMap<usize, Salary>,
    carry_bound: bool,
    /// 전년도 12월 일용직을 전년도 장부에서 이어받음
    #[serde(default)]
    daily_bound: bool,
    draft: Option<Draft>,
    locked: [bool; 14],
    // 신고와 정정본 확정은 별개. 신고 기록은 해당 확정본의 버전을 참조한다.
    pending: BTreeMap<i64, Period>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version(String, i32, String, i64);

/// 미리보기 생성을 통과한 장부에서만 발급한다. 수신용 Version만으로는 마감할 수 없다.
#[derive(Clone)]
pub struct Review(Version);

impl Review {
    pub fn matches(&self, book: &Book) -> bool {
        self.0 == book.version()
    }
}

const GUARDED: &str = "마감한 장부라 덮어쓸 수 없습니다. (당초 신고값 보호)";

impl Book {
    fn blank(office: Office, creation_id: String, year: i32, semiannual: bool, deferred: bool) -> Self {
        Self {
            current: Data::new(&office.name, year, semiannual, deferred),
            office,
            creation_id,
            version: 0,
            original: None,
            frozen_salary: BTreeMap::new(),
            carry_bound: false,
            daily_bound: false,
            draft: None,
            locked: [false; 14],
            pending: BTreeMap::new(),
        }
    }
    pub fn office(&self) -> &Office {
        &self.office
    }
    pub fn version(&self) -> Version {
        Version(self.office.code.clone(), self.current.ledger.year, self.creation_id.clone(), self.version)
    }
    pub fn pending(&self) -> &BTreeMap<i64, Period> {
        &self.pending
    }
    fn active(&self) -> &Data {
        self.draft.as_ref().map_or(&self.current, |d| &d.data)
    }
    /// 위하고가 붙인 이름의 연말정산현황 엑셀은 계속근무자와 중도퇴사자의 표가 같다. 정산한 달 뒤에도 급여대장에 있으면
    /// 전년도 연말정산이고 없으면 중도퇴사자다. 정산하고 바로 그만둔 사람은 급여총액이 올해 받은 급여보다 많으면
    /// 전년도 1년치이므로 연말정산으로 본다. 가릴 수 없으면 넣지 않는다. 전년도 연말정산으로 바꾼 것이 있으면 true. [PAY-D37]
    pub fn sort_settlement(&self, sheets: &mut [Sheet]) -> Result<bool> {
        let l = self.ledger();
        let mut paid: Vec<(String, String, [Option<i64>; 13])> = vec![];
        let mut add = |code: &str, name: &str, month: usize, gross: i64| {
            if code.is_empty() || name.is_empty() {
                return;
            }
            match paid.iter_mut().find(|(c, n, _)| c == code && n == name) {
                Some(p) => p.2[month] = Some(gross),
                None => {
                    let mut months = [None; 13];
                    months[month] = Some(gross);
                    paid.push((code.into(), name.into(), months));
                }
            }
        };
        // 함께 넣는 급여대장이 바꿀 달은 장부의 옛 대장을 근거로 쓰지 않는다.
        let replaced =
            |m: usize| sheets.iter().any(|s| s.kind == TYPES[0] && s.payroll_year == l.year && s.month as usize == m);
        for e in &l.employees {
            for (m, v) in e.months.iter().enumerate().skip(1).filter(|(m, _)| !replaced(*m)) {
                if let Some(v) = v {
                    add(&e.code, &e.name, m, v.gross);
                }
            }
        }
        for s in sheets.iter().filter(|s| s.kind == TYPES[0] && s.payroll_year == l.year) {
            let (code, name, gross) = (s.header(1, "사원코드"), s.header(1, "사원명"), s.need(2, "지급액계")?);
            for row in s.rows_after(2).into_iter().filter(|r| !s.at(*r, name).is_empty()) {
                add(s.at(row, code), s.at(row, name), s.month as usize, s.money(row, gross, false)?);
            }
        }
        let later = |months: &[Option<i64>; 13], m: usize| months[m + 1..].iter().any(Option::is_some);
        // 앞의 0만 다른 코드가 둘 이상이면, 같은 달에 함께 있어 다른 사람임이 분명할 때만 코드가 똑같은 쪽으로 본다. [PAY-D35]
        let find = |code: &str, name: &str| {
            let same: Vec<_> = paid.iter().filter(|(c, n, _)| same_code(c, code) && n == name).collect();
            if let [one] = same[..] {
                return Some(one);
            }
            let own = *same.iter().find(|p| p.0 == code)?;
            same.iter().all(|p| (1..=12).any(|m| p.2[m].is_some() && own.2[m].is_some())).then_some(own)
        };
        let mut sorted = false;
        for s in sheets.iter_mut().filter(|s| s.kind == EXITS && s.payroll_year == 0) {
            let people = s.settled()?;
            // 전년도 연말정산은 2월까지 정산한다. 그 밖의 달이 있으면 중도퇴사자다.
            if people.is_empty() || people.iter().any(|p| p.year != l.year || p.month > 2) {
                continue;
            }
            let (mut annual, mut left, mut unknown) = (0, 0, 0);
            for x in &people {
                let m = x.month as usize;
                // 앞 달 급여대장이 빠져 있으면 올해 받은 급여를 몰라 금액으로 가리지 않는다.
                let whole = (1..=m).all(|k| paid.iter().any(|p| p.2[k].is_some()));
                match find(&x.code, &x.name) {
                    Some(p) if later(&p.2, m) || (whole && x.gross > p.2[..=m].iter().flatten().sum()) => annual += 1,
                    Some(_) if paid.iter().any(|p| later(&p.2, m)) => left += 1,
                    _ => unknown += 1,
                }
            }
            if left == 0 && annual > unknown {
                s.kind = SETTLEMENT;
                s.payroll_year = l.year - 1;
                s.employer = l.employer.clone();
                sorted = true;
            } else if annual > 0 || left <= unknown {
                return Err(format!(
                    "‘{}’이 전년도 연말정산현황인지 중도퇴사자 현황인지 급여대장으로 가릴 수 없습니다. 파일 이름을 연말정산현황이면 ‘{name}-연말정산-{}.xlsx’, 중도퇴사자이면 ‘{name}-중도퇴사자-{}.xlsx’로 바꿔 다시 넣으세요.",
                    s.path.file_name().unwrap_or_default().to_string_lossy(),
                    l.year - 1,
                    l.year,
                    name = safe_name(&l.employer),
                ));
            }
        }
        Ok(sorted)
    }

    pub fn ledger(&self) -> &Ledger {
        &self.active().ledger
    }
    pub fn draft(&self) -> Option<Period> {
        self.draft.as_ref().map(|d| d.period)
    }
    pub fn status(&self) -> &[[Status; 13]; KINDS] {
        &self.active().status
    }
    pub fn pending_exit_at(&self, month: usize) -> bool {
        self.active().pending_exit_at(month)
    }

    fn check_exits(&self, p: Period) -> Result<()> {
        let data = self.active();
        // 명단의 퇴사월과 대장 마지막 등재월은 다를 수 없다. 다르면 두 달을 함께 알린다.
        let conflicts: Vec<String> = data
            .ledger
            .exits
            .iter()
            .filter(|e| e.month.is_none())
            .filter_map(|e| {
                let (reported, last) = e.month_conflict(&data.ledger.employees)?;
                p.contains(data.column_month(4, reported as usize)).then(|| {
                    format!(
                        "{} {}: 명단의 퇴사월({reported}월)과 급여대장 마지막 등재월({last}월)이 다릅니다.",
                        e.code, e.name
                    )
                })
            })
            .collect();
        if !conflicts.is_empty() {
            return Err(format!(
                "퇴사월 미확정(?) 건이 있습니다. {} 명단 또는 급여대장을 확인하세요.",
                conflicts.join(" ")
            ));
        }
        if (1..=12).any(|m| p.contains(data.column_month(4, m)) && data.pending_exit_at(m)) {
            return Err("퇴사월 미확정(?) 건이 있습니다. 다음 달 급여대장을 추가하거나 퇴사일이 있는 명단으로 해당 기간을 다시 반영하세요.".into());
        }
        Ok(())
    }

    pub fn sources(&self) -> Vec<Sheet> {
        self.active()
            .sources
            .iter()
            .map(|path| Sheet {
                path: path.clone(),
                kind: MONTHLY,
                month: 0,
                payroll_year: 0,
                employer: String::new(),
                rows: BTreeMap::new(),
                date1904: false,
            })
            .collect()
    }

    pub fn periods(&self) -> Vec<Period> {
        if self.ledger().semiannual {
            vec![Period::First, Period::Second]
        } else {
            (1..=12).map(Period::Month).collect()
        }
    }

    pub fn locked(&self, p: Period) -> bool {
        (1..=12).filter(|m| p.contains(*m)).all(|m| self.locked[m])
    }

    fn scope(&self, period: Period) -> Result<Scope> {
        if matches!(period, Period::Month(_)) && !self.periods().contains(&period) {
            return Err("신고 주기와 기간을 확인하세요.".into());
        }
        if self.draft().is_some_and(|p| p != period) {
            return Err("정정 중인 기간만 수정할 수 있습니다.".into());
        }
        if self.draft.is_none()
            && self.locked(period)
            && !(period == Period::All && self.ledger().deferred && !self.locked[13])
        {
            return Err("마감된 기간입니다. 수정 버튼으로 들어가세요.".into());
        }
        Ok(Scope { period, locked: self.locked, correcting: self.draft.is_some() })
    }

    pub fn allowed(&self, p: Period) -> bool {
        self.scope(p).is_ok()
    }
    pub fn accepts(&self, period: Period, k: usize) -> bool {
        k < KINDS && self.scope(period).is_ok_and(|s| s.mask(self.active())[k][1..].contains(&true))
    }

    pub fn months(&self, p: Period) -> Result<Vec<u32>> {
        let mask = self.scope(p)?.mask(self.active());
        Ok((1..=12).filter(|&m| mask[0][m as usize]).collect())
    }
    /// 위하고에 요청할 급여 귀속월. 0은 전년도 12월(익월지급)이며, 전년도 장부에서 이어받은 이월은 다시 받지 않는다.
    pub fn fetch_months(&self, p: Period) -> Result<Vec<u32>> {
        let mask = self.scope(p)?.mask(self.active());
        Ok((0..=12).filter(|&m| mask[0][m] && (m != 0 || !self.carry_bound)).map(|m| m as u32).collect())
    }
    /// 예전에 일용직을 지급월대로 묶던 익월지급 장부를 급여와 같은 귀속월로 바꾼다. 마감·정정 중인 기간이 있으면 이미
    /// 신고한 묶음이 달라지므로 그대로 두고, 마감을 풀면 바꾼다. [PAY-D19]
    fn unify_daily(&mut self) -> bool {
        let l = &self.current.ledger;
        if !l.semiannual || !l.deferred || l.daily_follows || self.draft.is_some() || self.locked.contains(&true) {
            return false;
        }
        let data = &mut self.current;
        data.ledger.daily_follows = true;
        data.ledger.v[0][13..=16].fill(None);
        data.status[DAILY_KIND][0] = Status::Missing;
        self.daily_bound = false;
        true
    }
    fn opens_prior_daily(&self, p: Period) -> bool {
        self.scope(p).is_ok_and(|s| s.mask(self.active())[DAILY_KIND][0])
    }
    /// 위하고에 전년도 12월 일용직을 요청할지. 전년도 장부에서 이어받았으면 다시 받지 않는다. [PAY-D19]
    pub fn fetch_prior_daily(&self, p: Period) -> bool {
        !self.daily_bound && self.opens_prior_daily(p)
    }
    /// 위하고에 전년도 연말정산현황을 요청할지: 2월 급여를 신고하는 기간이 열려 있을 때 [PAY-D21]
    pub fn fetch_settlement(&self, p: Period) -> bool {
        self.scope(p).is_ok_and(|s| s.mask(self.active())[0][SETTLEMENT_MONTH])
    }
    pub(crate) fn column_month(&self, k: usize, m: usize) -> usize {
        self.active().column_month(k, m)
    }
    pub fn prior_daily_missing(&self, p: Period) -> bool {
        self.opens_prior_daily(p) && self.status()[DAILY_KIND][0] == Status::Missing
    }
    pub fn unfilled(&self, p: Period, k: usize) -> bool {
        k < KINDS
            && self
                .scope(p)
                .is_ok_and(|s| (1..=12).any(|m| s.mask(self.active())[k][m] && self.status()[k][m] == Status::Missing))
    }

    pub fn missing(&self, p: Period) -> Result<Vec<u32>> {
        let mask = self.scope(p)?.mask(self.active());
        Ok((0..=12).filter(|&m| mask[0][m] && self.status()[0][m] == Status::Missing).map(|m| m as u32).collect())
    }

    /// 열린 월은 현재값을 그대로 쓰고, 마감한 월만 당초 신고분을 씌운다.
    pub fn original(&self) -> Result<Ledger> {
        let mut out = self.ledger().clone();
        if let Some(old) = &self.original {
            let mask = Scope { period: Period::All, locked: self.locked, correcting: true }.mask(self.active());
            for m in 0..=12 {
                if mask[0][m] {
                    out.v[m][2..=12].copy_from_slice(&old.v[m][2..=12]);
                    out.net[m] = old.net[m];
                }
                for k in 1..=3 {
                    if mask[k][m] {
                        let c = 13 + (k - 1) * 4;
                        out.v[m][c..c + 4].copy_from_slice(&old.v[m][c..c + 4]);
                    }
                }
            }
            for k in 2..=3 {
                let (then, now) = (old.paid_later[k - 2].as_ref(), self.ledger().paid_later[k - 2].as_ref());
                out.paid_later[k - 2] = merge_paid(now, now, then, out.year, |m| mask[k][m]);
            }
            let is_locked = |e: &crate::Exit| e.month.is_some_and(|m| mask[4][m as usize]);
            out.exits.retain(|e| !is_locked(e));
            out.exits.extend(old.exits.iter().filter(|e| is_locked(e)).cloned());
            out.exits.sort_by_key(|e| e.month);
            let (year, semiannual) = (out.year, out.semiannual);
            let is_locked = |p: &crate::Payout| mask[INTEREST_KIND][p.slot(year, semiannual)];
            out.payouts.retain(|p| !is_locked(p));
            out.payouts.extend(old.payouts.iter().filter(|p| is_locked(p)).cloned());
            out.payouts.sort_by_key(|p| (p.year, p.month));
            if mask[0][SETTLEMENT_MONTH] {
                out.settlement = old.settlement.clone().or(out.settlement);
            }
        }
        if self.original.is_some() {
            let mut yearly = self.active().clone();
            for m in 1..=12 {
                if self.locked[yearly.column_month(0, m)] {
                    if let Some(v) = self.frozen_salary.get(&m) {
                        yearly.salary.insert(m, v.clone());
                        yearly.status[0][m] = Status::Data;
                    } else {
                        yearly.salary.remove(&m);
                        yearly.status[0][m] = Status::Empty;
                    }
                }
            }
            yearly.rebuild(&[[false; 13]; KINDS])?;
            out.extra = yearly.ledger.extra;
            out.continuing_meals = yearly.ledger.continuing_meals;
            out.continuing_taxable_pay = yearly.ledger.continuing_taxable_pay;
            out.no_pay = yearly.ledger.no_pay;
        }
        Ok(out)
    }

    pub fn output_pair(&self, display_name: &str) -> Result<(Ledger, Ledger)> {
        let mut current = self.ledger().clone();
        let mut original = self.original()?;
        // 결과표의 `연말` 칸은 전년도 연말정산현황의 총급여다. [PAY-D21]
        for l in [&mut current, &mut original] {
            l.set_extra("D1", l.settlement.as_ref().map(|s| s.pay));
        }
        if !display_name.trim().is_empty() {
            current.employer = display_name.trim().to_string();
            original.employer = current.employer.clone();
        }
        Ok((current, original))
    }

    pub fn review(&self, display_name: &str) -> Result<(Review, crate::output::Sheets)> {
        let (l, o) = self.output_pair(display_name)?;
        let cells = crate::output::preview(&crate::output::review_bytes(&l, &o)?)?;
        if cells.iter().all(|(_, rows)| rows.is_empty()) {
            return Err("결과 엑셀에 표시할 행이 없습니다.".into());
        }
        Ok((Review(self.version()), cells))
    }

    fn reviewed(&self, version: &Review) -> Result<()> {
        if !version.matches(self) {
            return Err("자료가 달라졌습니다. 최신 결과 엑셀을 다시 확인하세요.".into());
        }
        Ok(())
    }

    fn apply(&mut self, cmd: Change<'_>) -> Result<(&'static str, Period, Option<i64>)> {
        let mut reference = None;
        let (event, p) = match cmd {
            Change::Import(p, batch) => {
                let scope = self.scope(p)?;
                let target = match &mut self.draft {
                    Some(d) => &mut d.data,
                    None => &mut self.current,
                };
                if self.carry_bound
                    && !scope.correcting
                    && (batch.empty_pay.contains(&0)
                        || batch.files.iter().any(|s| s.kind == MONTHLY && s.payroll_year == target.ledger.year - 1))
                {
                    return Err("전년도에서 이미 연결한 12월입니다. 전년도 장부에서 먼저 갱신하세요.".into());
                }
                if self.daily_bound
                    && !scope.correcting
                    && (batch.empty_prior_daily
                        || batch
                            .files
                            .iter()
                            .any(|s| s.kind == TYPES[DAILY_KIND] && s.payroll_year == target.ledger.year - 1))
                {
                    return Err("전년도에서 이미 연결한 12월 일용직입니다. 전년도 장부에서 먼저 갱신하세요.".into());
                }
                target.import(&scope, batch)?;
                ("import", p)
            }
            Change::Close(p, version) => {
                self.reviewed(version)?;
                if self.draft.is_some() || !self.periods().contains(&p) || self.locked(p) {
                    return Err("마감할 수 없는 기간입니다.".into());
                }
                if !self.missing(p)?.is_empty() {
                    return Err("미입력된 급여가 있습니다. 원천을 넣거나 급여 없음을 확인하세요.".into());
                }
                if self.prior_daily_missing(p) {
                    return Err("전년도 12월 일용직이 미입력입니다. 자료를 넣거나 없음을 확인하세요.".into());
                }
                self.check_exits(p)?;
                let mask = self.scope(p)?.mask(&self.current);
                for k in 1..KINDS {
                    if (1..=12).any(|m| mask[k][m] && self.current.status[k][m] == Status::Missing) {
                        return Err(format!(
                            "{} 미입력: 자료를 넣거나 해당 기간에 자료가 없음을 확인하세요.",
                            TYPES[k]
                        ));
                    }
                }
                self.original = Some(self.original()?);
                for (&m, s) in &self.current.salary {
                    if mask[0][m] {
                        self.frozen_salary.insert(m, s.clone());
                    }
                }
                for m in 1..=12 {
                    self.locked[m] |= p.contains(m);
                }
                ("close", p)
            }
            Change::Correct(p) => {
                if self.draft.is_some() || !self.periods().contains(&p) || !self.locked(p) {
                    return Err("마감한 신고기간을 선택하세요.".into());
                }
                self.draft = Some(Draft { period: p, data: self.current.clone() });
                ("draft", p)
            }
            Change::Reopen(p) => {
                if self.draft.is_some() || !self.periods().contains(&p) || !self.locked(p) {
                    return Err("마감을 해제할 수 없는 기간입니다. 정정 중이면 먼저 정정을 취소하세요.".into());
                }
                // Close가 고정한 월과 같은 범위의 frozen_salary만 지운다. 익월지급은 귀속월≠신고기간.
                let mask = Scope { period: p, locked: self.locked, correcting: true }.mask(&self.current);
                self.frozen_salary.retain(|m, _| !mask[0][*m]);
                for m in 1..=12 {
                    if p.contains(m) {
                        self.locked[m] = false;
                    }
                }
                self.pending.retain(|_, q| *q != p);
                if !self.locked[1..=12].contains(&true) {
                    self.original = None;
                }
                ("reopen", p)
            }
            Change::Cancel => {
                let d = self.draft.take().ok_or("정정 중이 아닙니다.")?;
                ("cancel", d.period)
            }
            Change::Confirm(version) => {
                self.reviewed(version)?;
                self.check_exits(self.draft().ok_or("정정 중이 아닙니다.")?)?;
                let d = self.draft.take().ok_or("정정 중이 아닙니다.")?;
                if d.data.ledger == self.current.ledger && d.data.status == self.current.status {
                    return Err("변경된 값이 없습니다.".into());
                }
                self.current = d.data;
                self.pending.insert(self.version + 1, d.period);
                ("revision", d.period)
            }
            Change::Filed(v) => {
                let p = self.pending.remove(&v).ok_or("수정신고를 기록할 정정본을 찾지 못했습니다.")?;
                reference = Some(v);
                ("filed", p)
            }
        };
        Ok((event, p, reference))
    }
}

pub enum Change<'a> {
    Import(Period, Batch<'a>),
    Close(Period, &'a Review),
    Correct(Period),
    Reopen(Period),
    Cancel,
    Confirm(&'a Review),
    Filed(i64),
}

/// 이미 있는 장부의 신고 방식. 받거나 열기 전에 고른 방식과 견준다. [PAY-D24]
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub semiannual: bool,
    pub deferred: bool,
    /// 마감·정정 중이거나 12월분을 이어받은 다음 해 상반기가 마감돼 덮어쓸 수 없음
    pub guarded: bool,
    /// UTC `YYYY-MM-DD HH:MM:SS`
    pub changed: String,
}

pub struct Store(Connection);
fn db_error(e: rusqlite::Error) -> String {
    format!("급여 DB 작업을 완료하지 못했습니다: {e}")
}
fn codec(e: serde_json::Error) -> String {
    format!("급여 장부 형식을 확인하세요: {e}")
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let c = Connection::open(path).map_err(db_error)?;
        c.busy_timeout(std::time::Duration::from_secs(3)).map_err(db_error)?;
        c.execute_batch(
            "PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS office(code TEXT PRIMARY KEY,name TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS book(code TEXT REFERENCES office(code),year INTEGER,version INTEGER NOT NULL,
              state TEXT NOT NULL,PRIMARY KEY(code,year));
            CREATE TABLE IF NOT EXISTS history(code TEXT,year INTEGER,version INTEGER,event TEXT,period TEXT,
              filed_version INTEGER,snapshot TEXT,created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
              PRIMARY KEY(code,year,version),FOREIGN KEY(code,year) REFERENCES book(code,year));
            CREATE TABLE IF NOT EXISTS tax_books(code TEXT,year INTEGER,state TEXT NOT NULL,PRIMARY KEY(code,year));
            CREATE TABLE IF NOT EXISTS wehago(code TEXT PRIMARY KEY,company TEXT NOT NULL UNIQUE);
            DELETE FROM wehago WHERE code NOT IN (SELECT code FROM office);
            CREATE TRIGGER IF NOT EXISTS history_no_edit BEFORE UPDATE ON history
              BEGIN SELECT RAISE(ABORT,'immutable'); END;
            DROP TRIGGER IF EXISTS history_no_delete;
            CREATE TRIGGER history_no_delete BEFORE DELETE ON history
              WHEN EXISTS(SELECT 1 FROM book WHERE book.code=OLD.code AND book.year=OLD.year)
              BEGIN SELECT RAISE(ABORT,'immutable'); END;",
        )
        .map_err(db_error)?;
        Ok(Self(c))
    }
    pub fn registered(&self, office: &Office, year: i32) -> Result<bool> {
        self.0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM book JOIN office USING(code) WHERE code=?1 AND name=?2 AND year=?3)",
                params![office.code, office.name, year],
                |r| r.get(0),
            )
            .map_err(db_error)
    }

    pub fn years(&self, code: &str) -> Result<Vec<i32>> {
        self.0
            .prepare("SELECT year FROM book WHERE code=?1 ORDER BY year DESC")
            .map_err(db_error)?
            .query_map(params![code], |r| r.get(0))
            .map_err(db_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_error)
    }

    pub fn recent_year(&self, code: &str) -> Result<Option<i32>> {
        self.0
            .query_row(
                "SELECT year FROM history WHERE code=?1 ORDER BY created DESC, rowid DESC LIMIT 1",
                params![code],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)
    }

    pub fn books(&self) -> Result<Vec<Entry>> {
        let rows = self
            .0
            .prepare(
                "SELECT b.code,o.name,b.year,b.state,
                   (SELECT MAX(created) FROM history h WHERE h.code=b.code AND h.year=b.year)
                 FROM book b JOIN office o USING(code) ORDER BY o.name,b.code,b.year",
            )
            .map_err(db_error)?
            .query_map([], |r| {
                Ok((
                    Office { code: r.get(0)?, name: r.get(1)? },
                    r.get::<_, i32>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(db_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_error)?;
        Ok(rows
            .into_iter()
            .map(|(office, year, state, changed)| {
                let book = serde_json::from_str::<Book>(&state).ok();
                Entry {
                    office,
                    year,
                    closed: book.as_ref().map(|b| b.periods().into_iter().filter(|p| b.locked(*p)).collect()),
                    draft: book.as_ref().and_then(Book::draft),
                    changed: changed.unwrap_or_default(),
                }
            })
            .collect())
    }

    // 이력은 장부가 있는 동안 지울 수 없다(트리거). 장부를 먼저 지우고 외래키 검사를 커밋 시점으로 미룬다.
    pub fn delete(&mut self, code: &str, year: i32) -> Result<()> {
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
        tx.execute_batch("PRAGMA defer_foreign_keys=ON").map_err(db_error)?;
        if tx.execute("DELETE FROM book WHERE code=?1 AND year=?2", params![code, year]).map_err(db_error)? != 1 {
            return Err("삭제할 장부를 찾지 못했습니다.".into());
        }
        tx.execute("DELETE FROM history WHERE code=?1 AND year=?2", params![code, year]).map_err(db_error)?;
        tx.execute("DELETE FROM tax_books WHERE code=?1 AND year=?2", params![code, year]).map_err(db_error)?;
        tx.execute("DELETE FROM office WHERE code=?1 AND NOT EXISTS(SELECT 1 FROM book WHERE code=?1)", params![code])
            .map_err(db_error)?;
        tx.execute("DELETE FROM wehago WHERE code NOT IN (SELECT code FROM office)", []).map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    /// 장부의 업체 코드 → 위하고 업체코드. 이름이 같은 업체를 가린다. [PAY-D33]
    pub fn linked(&self) -> Result<BTreeMap<String, String>> {
        self.0
            .prepare("SELECT code,company FROM wehago")
            .map_err(db_error)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(db_error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(db_error)
    }

    /// 장부의 자료는 그대로 둔다. 다음에 받을 때 다시 묻는다.
    pub fn unlink(&self, code: &str) -> Result<()> {
        self.0.execute("DELETE FROM wehago WHERE code=?1", params![code]).map_err(db_error)?;
        Ok(())
    }

    /// 이미 다른 상대와 연결된 장부나 위하고 업체는 바꾸지 않는다.
    pub fn link(&mut self, code: &str, company: &str) -> Result<()> {
        if company.is_empty() || !company.bytes().all(|b| b.is_ascii_digit()) {
            return Err("위하고 업체코드를 확인하지 못했습니다.".into());
        }
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
        tx.execute("INSERT OR IGNORE INTO wehago SELECT code,?2 FROM office WHERE code=?1", params![code, company])
            .map_err(db_error)?;
        let same: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM wehago WHERE code=?1 AND company=?2)",
                params![code, company],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        if !same {
            return Err("장부나 위하고 업체가 이미 다른 업체와 연결돼 있습니다.".into());
        }
        tx.commit().map_err(db_error)
    }

    /// 회계 원장의 세금 줄. 장부 상태와 따로 두어 마감·정정·버전에 영향이 없다. [PAY-D22]
    pub fn save_tax_books(&self, code: &str, year: i32, books: &crate::tax::Books) -> Result<()> {
        let state = serde_json::to_string(books).map_err(codec)?;
        self.0
            .execute("INSERT OR REPLACE INTO tax_books VALUES(?1,?2,?3)", params![code, year, state])
            .map_err(db_error)?;
        Ok(())
    }

    pub fn tax_books(&self, code: &str, year: i32) -> Result<Option<crate::tax::Books>> {
        let state: Option<String> = self
            .0
            .query_row("SELECT state FROM tax_books WHERE code=?1 AND year=?2", params![code, year], |r| r.get(0))
            .optional()
            .map_err(db_error)?;
        state.map(|s| serde_json::from_str(&s).map_err(codec)).transpose()
    }

    /// 읽기만 한다. `load`와 달리 없는 장부를 만들지 않는다.
    pub fn peek(&self, code: &str, year: i32) -> Result<Option<Ledger>> {
        Ok(Self::read(&self.0, code, year)?.map(|b| b.ledger().clone()))
    }

    pub fn offices(&self) -> Result<Vec<Office>> {
        self.0
            .prepare("SELECT code,name FROM office ORDER BY name,code")
            .map_err(db_error)?
            .query_map([], |r| Ok(Office { code: r.get(0)?, name: r.get(1)? }))
            .map_err(db_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_error)
    }
    fn read(c: &Connection, code: &str, year: i32) -> Result<Option<Book>> {
        let row: Option<(i64, String)> = c
            .query_row("SELECT version,state FROM book WHERE code=?1 AND year=?2", params![code, year], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(db_error)?;
        let Some((version, state)) = row else { return Ok(None) };
        let b: Book = serde_json::from_str(&state).map_err(codec)?;
        if b.version != version || b.office.code != code || b.ledger().year != year {
            return Err("급여 장부의 키가 일치하지 않습니다.".into());
        }
        Ok(Some(b))
    }
    fn persist(c: &Connection, b: &mut Book, event: &str, period: Period, reference: Option<i64>) -> Result<()> {
        let old = b.version;
        b.version += 1;
        let code = &b.office.code;
        let year = b.ledger().year;
        let json = serde_json::to_string(b).map_err(codec)?;
        let n = c
            .execute(
                "INSERT INTO book(code,year,version,state) VALUES(?1,?2,?3,?4)
            ON CONFLICT(code,year) DO UPDATE SET version=excluded.version,state=excluded.state WHERE book.version=?5",
                params![code, year, b.version, json, old],
            )
            .map_err(db_error)?;
        if n != 1 {
            return Err("다른 창에서 장부를 변경했습니다. 다시 불러오세요.".into());
        }
        let snapshot = matches!(event, "close" | "revision" | "reopen").then_some(&json);
        c.execute(
            "INSERT INTO history(code,year,version,event,period,filed_version,snapshot) VALUES(?,?,?,?,?,?,?)",
            params![code, year, b.version, event, period.label(), reference, snapshot],
        )
        .map_err(db_error)?;
        Ok(())
    }

    /// 다음 연도 장부가 열려 있어도 확정값과 정정 초안은 건드리지 않는다.
    fn rollover(c: &Connection, b: &mut Book) -> Result<()> {
        if !b.ledger().deferred {
            return Ok(());
        }
        let y = b.ledger().year;
        let code = &b.office.code;
        b.locked[13] = Self::read(c, code, y + 1)?.is_some_and(|next| next.locked[1] && next.ledger().deferred);
        if b.unify_daily() {
            Self::persist(c, b, "daily_basis", Period::All, None)?;
        }
        let code = &b.office.code;
        if b.locked[1] || b.draft.is_some() {
            return Ok(());
        }
        let prev = Self::read(c, code, y - 1)?.filter(|p| p.current.ledger.deferred);
        let salary = Self::carry_salary(b, prev.as_ref())?;
        let daily = Self::carry_daily(b, prev.as_ref());
        if salary || daily {
            Self::persist(c, b, "rollover", Period::First, None)?;
        }
        Ok(())
    }

    /// 전년도 장부도 같은 방식으로 묶었을 때만 12월을 이어받는다. 지급월대로 신고한 해의 12월은 그해 하반기에 이미 들어갔다.
    /// 12월이 비어 있으면 아직 안 받은 것일 수 있어 이어받지 않고 따로 확인하게 둔다. [PAY-D19]
    fn carry_daily(b: &mut Book, prev: Option<&Book>) -> bool {
        if !b.current.ledger.daily_follows_pay() {
            return false;
        }
        let prev = prev
            .map(|p| &p.current)
            .filter(|p| p.ledger.daily_follows_pay() && p.status[DAILY_KIND][12] == Status::Data);
        let data = &mut b.current;
        let (values, status) = match prev {
            Some(p) => (std::array::from_fn(|i| p.ledger.v[12][13 + i]), Status::Data),
            None if b.daily_bound => ([None; 4], Status::Missing),
            None => return false,
        };
        let bound = prev.is_some();
        if b.daily_bound == bound && data.status[DAILY_KIND][0] == status && data.ledger.v[0][13..=16] == values {
            return false;
        }
        b.daily_bound = bound;
        data.status[DAILY_KIND][0] = status;
        data.ledger.v[0][13..=16].copy_from_slice(&values);
        data.ledger.notes.retain(|n| !n.starts_with(PRIOR_DAILY));
        true
    }

    /// 1월 초에 받으면 아직 넣지 않은 12월이 `급여 없음`으로 남으므로 자료가 있을 때만 이어받는다. [EXT-D03]
    fn carry_salary(b: &mut Book, prev: Option<&Book>) -> Result<bool> {
        let y = b.ledger().year;
        let prev = prev.filter(|p| p.current.status[0][12] == Status::Data);
        let data = &mut b.current;
        let mut mask = [[false; 13]; KINDS];
        mask[0][0] = true;
        let Some(prev) = prev else {
            if b.carry_bound {
                // 연결해 온 원본이 사라졌다. 잠그지 않은 이월만 미입력으로 돌려 원천을 다시 받는다.
                b.carry_bound = false;
                data.status[0][0] = Status::Missing;
                data.salary.remove(&0);
                data.prior_exit_columns = None;
                data.rebuild(&mask)?;
                return Ok(true);
            }
            return Ok(false);
        };
        let incoming = prev.current.status[0][12];
        let cols = (prev.current.status[4][12] != Status::Missing && prev.current.ledger.exits_given).then(|| {
            let mut values = std::array::from_fn(|i| prev.current.ledger.v[12][5 + i]);
            // H열은 퇴사자의 연간 누적급여다. 대장이 일부만 있으면 총액인 것처럼 넘기지 않는다.
            if prev.current.status[0][1..].contains(&Status::Missing) {
                values[3] = None;
            }
            values
        });
        if b.carry_bound
            && data.status[0][0] == incoming
            && data.salary.get(&0) == prev.current.salary.get(&12)
            && data.prior_exit_columns == cols
        {
            return Ok(false);
        }
        b.carry_bound = true;
        data.prior_exit_columns = cols;
        data.status[0][0] = incoming;
        if let Some(value) = prev.current.salary.get(&12) {
            data.salary.insert(0, value.clone());
        } else {
            data.salary.remove(&0);
        }
        for path in prev
            .current
            .sources
            .iter()
            .filter(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().ends_with(&format!("{}12", y - 1))))
        {
            if !data.sources.contains(path) {
                data.sources.push(path.clone());
            }
        }
        data.rebuild(&mask)?;
        Ok(true)
    }

    /// 파일 선택/인쇄 확인 도중 다른 창이 바꾼 장부나 전년 이월을 출력하지 않는다.
    pub fn require_current(&self, book: &Book) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate).map_err(db_error)?;
        let mut current = Self::read(&tx, &book.office.code, book.ledger().year)?.ok_or("장부가 삭제됐습니다.")?;
        Self::rollover(&tx, &mut current)?;
        tx.commit().map_err(db_error)?;
        if book.version() != current.version() || book.locked[13] != current.locked[13] {
            return Err("장부 또는 이월분이 변경됐습니다. 다시 불러오세요.".into());
        }
        Ok(())
    }

    fn guarded(c: &Connection, b: &Book) -> Result<bool> {
        let l = b.ledger();
        Ok(b.draft.is_some()
            || b.locked[..13].contains(&true)
            || (l.deferred
                && Self::read(c, &b.office.code, l.year + 1)?.is_some_and(|n| n.locked[1] && n.ledger().deferred)))
    }

    /// 그 해 급여대장에서 사원마다 뗀 소득세(연말정산분 제외). 12개월이 다 있지 않으면 None [PAY-D29]
    pub fn withheld(&self, code: &str, year: i32) -> Result<Option<Vec<(String, i64)>>> {
        let Some(b) = Self::read(&self.0, code, year)? else { return Ok(None) };
        if b.status()[0][1..].contains(&Status::Missing) {
            return Ok(None);
        }
        Ok(Some(b.ledger().employees.iter().map(|e| (e.code.clone(), e.withheld())).collect()))
    }

    pub fn saved(&self, code: &str, year: i32) -> Result<Option<Saved>> {
        let Some(b) = Self::read(&self.0, code, year)? else { return Ok(None) };
        let changed: Option<String> = self
            .0
            .query_row("SELECT MAX(created) FROM history WHERE code=?1 AND year=?2", params![code, year], |r| r.get(0))
            .map_err(db_error)?;
        Ok(Some(Saved {
            semiannual: b.ledger().semiannual,
            deferred: b.ledger().pays_next_month(),
            guarded: Self::guarded(&self.0, &b)?,
            changed: changed.unwrap_or_default(),
        }))
    }

    /// 저장된 장부를 덮어쓸 빈 장부. 저장하지 않고 돌려주며 `overwrite`로만 저장된다. 함께 주는 것은 바뀔 장부의 버전이다.
    /// 전년도 장부에서 이어받을 것까지 채워 무엇을 받을지 미리 정할 수 있게 한다. [PAY-D24]
    pub fn blank_over(&mut self, code: &str, year: i32, semiannual: bool, deferred: bool) -> Result<(Book, Version)> {
        // 이월이 저장까지 하므로 거래 안에서 셈하고 되돌린다.
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
        let old = Self::read(&tx, code, year)?.ok_or("장부를 찾지 못했습니다.")?;
        if Self::guarded(&tx, &old)? {
            return Err(GUARDED.into());
        }
        let creation_id = tx.query_row("SELECT hex(randomblob(16))", [], |r| r.get(0)).map_err(db_error)?;
        let mut b = Book::blank(old.office.clone(), creation_id, year, semiannual, deferred);
        b.version = old.version;
        Self::rollover(&tx, &mut b)?;
        b.version = old.version;
        tx.rollback().map_err(db_error)?;
        Ok((b, old.version()))
    }

    /// 받은 자료를 넣은 새 장부로 한 거래에 바꾼다. 실패하면 저장된 장부가 그대로 남는다. 업체 코드·이력·원장은 유지된다.
    pub fn overwrite(&mut self, book: &mut Book, old: &Version, cmd: Change<'_>) -> Result<()> {
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
        let now = Self::read(&tx, &book.office.code, book.ledger().year)?.ok_or("장부를 찾지 못했습니다.")?;
        if now.version() != *old {
            return Err("다른 창에서 장부를 변경했습니다. 다시 불러오세요.".into());
        }
        if Self::guarded(&tx, &now)? {
            return Err(GUARDED.into());
        }
        let mut b = book.clone();
        Self::rollover(&tx, &mut b)?;
        let (_, p, reference) = b.apply(cmd)?;
        Self::persist(&tx, &mut b, "overwrite", p, reference)?;
        Self::rollover(&tx, &mut b)?;
        tx.commit().map_err(db_error)?;
        *book = b;
        Ok(())
    }

    /// 신고 방식은 새 장부에만 쓴다. 이미 있는 장부는 저장된 방식 그대로 연다.
    pub fn load(&mut self, office: Office, year: i32, semiannual: bool, deferred: bool) -> Result<Book> {
        if office.code.trim().is_empty() || office.name.trim().is_empty() || !(1900..=9999).contains(&year) {
            return Err("업체 코드, 업체명, 연도를 확인하세요.".into());
        }
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
        tx.execute("INSERT OR IGNORE INTO office VALUES(?,?)", params![office.code, office.name]).map_err(db_error)?;
        let name: String = tx
            .query_row("SELECT name FROM office WHERE code=?", params![office.code], |r| r.get(0))
            .map_err(db_error)?;
        if name != office.name {
            return Err("다른 업체에 연결된 코드입니다. 업체를 직접 선택하세요.".into());
        }
        let mut book = if let Some(found) = Self::read(&tx, &office.code, year)? {
            found
        } else {
            let creation_id = tx.query_row("SELECT hex(randomblob(16))", [], |r| r.get(0)).map_err(db_error)?;
            let mut b = Book::blank(office, creation_id, year, semiannual, deferred);
            Self::persist(&tx, &mut b, "new", Period::All, None)?;
            b
        };
        Self::rollover(&tx, &mut book)?;
        tx.commit().map_err(db_error)?;
        Ok(book)
    }

    /// 한 다운로드 묶음/정정/마감이 한 거래다. 같은 회사의 다른 연도와도 이월 직전에 대조한다.
    pub fn change(&mut self, book: &mut Book, cmd: Change<'_>) -> Result<()> {
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
        let mut b = Self::read(&tx, &book.office.code, book.ledger().year)?.ok_or("장부를 찾지 못했습니다.")?;
        Self::rollover(&tx, &mut b)?;
        if b.version() != book.version() || b.locked[13] != book.locked[13] {
            return Err("장부 또는 이월분이 변경됐습니다. 다시 불러오세요.".into());
        }
        let (event, p, reference) = b.apply(cmd)?;
        Self::persist(&tx, &mut b, event, p, reference)?;
        Self::rollover(&tx, &mut b)?;
        tx.commit().map_err(db_error)?;
        *book = b;
        Ok(())
    }

    /// 여러 신고기간을 한 거래로 마감한다. 하나라도 막히면 모두 마감하지 않고 막힌 기간과 까닭을 다 알린다. 이력은 기간마다 남긴다. [PAY-D26]
    pub fn close_all(&mut self, book: &mut Book, periods: &[Period], review: &Review) -> Result<()> {
        if periods.is_empty() {
            return Err("마감할 기간을 고르세요.".into());
        }
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
        let mut b = Self::read(&tx, &book.office.code, book.ledger().year)?.ok_or("장부를 찾지 못했습니다.")?;
        Self::rollover(&tx, &mut b)?;
        if b.version() != book.version() || b.locked[13] != book.locked[13] {
            return Err("장부 또는 이월분이 변경됐습니다. 다시 불러오세요.".into());
        }
        b.reviewed(review)?;
        let mut blocked = vec![];
        for &p in periods {
            let now = Review(b.version());
            match b.apply(Change::Close(p, &now)) {
                Ok((event, p, reference)) => Self::persist(&tx, &mut b, event, p, reference)?,
                Err(e) => blocked.push(format!("{}: {e}", p.label())),
            }
        }
        if !blocked.is_empty() {
            return Err(blocked.join("\n"));
        }
        Self::rollover(&tx, &mut b)?;
        tx.commit().map_err(db_error)?;
        *book = b;
        Ok(())
    }
}
