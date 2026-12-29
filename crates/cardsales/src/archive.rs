pub use crate::sheet::{Approval, Record};
use crate::{period::MonthRange, sheet};
use anyhow::{Context, Result, ensure};
use chrono::{Days, NaiveDate};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub struct Archive(Connection);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub records: Vec<Record>,
    pub missing: Vec<NaiveDate>,
    pub changed: usize,
    pub unresolved: Vec<(NaiveDate, i64)>,
    pub last: String,
    pub manual: bool,
    pub history: Vec<String>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Identity<'a> {
    trade: &'a str,
    company: &'a str,
    card: &'a str,
    approval: &'a str,
    amount: Option<i64>,
}

/// 같은 거래가 이번에 받지 않은 매입일 `saved`에 이미 있다.
#[derive(Debug)]
struct Moved {
    saved: NaiveDate,
    trade: String,
}

impl std::fmt::Display for Moved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} 거래가 다른 매입일({})에 이미 저장되어 있습니다. 매입일이 바뀌었으면 그 날짜까지 넣어 전체 재수집하고, 아니면 매입일자와 승인번호를 확인하세요.",
            self.trade, self.saved
        )
    }
}

impl std::error::Error for Moved {}

fn identity(row: &Record) -> Identity<'_> {
    let approval = match &row.approval_no {
        Approval::Known(v) => v,
        Approval::Held { raw, .. } => raw,
    }
    .trim();
    Identity {
        trade: &row.trade_date,
        company: row.card_company.trim(),
        card: row.card_no.trim(),
        approval,
        amount: (approval.is_empty() || row.sales_amount < 0.).then_some(row.sales_amount as i64),
    }
}

pub(crate) fn unique<'a>(records: impl IntoIterator<Item = &'a Record>) -> Result<BTreeMap<Identity<'a>, NaiveDate>> {
    let mut seen = BTreeMap::new();
    for r in records {
        valid(r)?;
        ensure!(
            seen.insert(identity(r), r.purchase_date).is_none(),
            "{} {} 승인 거래가 중복됩니다. 매입일자와 승인번호를 확인하세요.",
            r.trade_date,
            r.card_company
        );
    }
    Ok(seen)
}

fn valid(r: &Record) -> Result<()> {
    ensure!(!r.card_company.trim().is_empty(), "카드사가 비었습니다.");
    r.trade_date.parse::<NaiveDate>()?;
    r.pay_date.parse::<NaiveDate>()?;
    for n in [r.sales_amount, r.fee, r.payout] {
        ensure!(n.fract() == 0. && n.abs() < (1u64 << 53) as f64, "원 단위 금액을 확인하세요.");
    }
    Ok(())
}

fn merge(old: &[Record], fresh: &[Record], complete: bool) -> Result<(Vec<Record>, bool)> {
    let mut rows = fresh.to_vec();
    let mut matched = vec![false; fresh.len()];
    let mut missing = false;
    let mut positions = BTreeMap::new();
    for (i, r) in fresh.iter().enumerate() {
        positions.entry(identity(r)).or_insert_with(Vec::new).push(i);
    }
    let mut unmatched = Vec::new();
    for previous in old {
        let exact = positions
            .get(&identity(previous))
            .and_then(|ids| ids.iter().copied().find(|&i| !matched[i] && fresh[i] == *previous));
        if let Some(i) = exact {
            matched[i] = true;
        } else {
            unmatched.push(previous);
        }
    }
    for previous in unmatched {
        if let Some(i) = positions.get(&identity(previous)).and_then(|ids| ids.iter().copied().find(|&i| !matched[i])) {
            ensure!(
                !identity(previous).approval.is_empty() || complete,
                "승인번호가 비어 있는 거래가 겹칩니다. 해당 일자를 다시 수집하세요."
            );
            matched[i] = true;
        } else if complete {
            missing = true;
        } else {
            rows.push(previous.clone());
        }
    }
    Ok((rows, missing))
}

fn ensure_trade_index(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let indexed: bool =
        tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='trade_days')", [], |r| {
            r.get(0)
        })?;
    if indexed {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE trade_days(account TEXT,trade TEXT,day TEXT,PRIMARY KEY(account,trade,day)) WITHOUT ROWID;
         CREATE INDEX trade_days_purchase ON trade_days(account,day);
         CREATE INDEX changes_run_day ON changes(run,day);
         INSERT INTO trade_days SELECT DISTINCT d.account,json_extract(j.value,'$.trade_date'),d.day
            FROM days d, json_each(d.records) j;
         CREATE TRIGGER index_purchase AFTER INSERT ON days BEGIN
            DELETE FROM trade_days WHERE account=NEW.account AND day=NEW.day;
            INSERT INTO trade_days SELECT DISTINCT NEW.account,json_extract(value,'$.trade_date'),NEW.day FROM json_each(NEW.records);
         END;
         CREATE TRIGGER reindex_purchase AFTER UPDATE OF records,account,day ON days BEGIN
            DELETE FROM trade_days WHERE account=OLD.account AND day=OLD.day;
            INSERT INTO trade_days SELECT DISTINCT NEW.account,json_extract(value,'$.trade_date'),NEW.day FROM json_each(NEW.records);
         END;
         CREATE TRIGGER unindex_purchase AFTER DELETE ON days BEGIN
            DELETE FROM trade_days WHERE account=OLD.account AND day=OLD.day;
         END;"
    )?;
    Ok(())
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(3))?;
        db.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS accounts(id TEXT PRIMARY KEY,label TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS links(company TEXT PRIMARY KEY,account TEXT NOT NULL UNIQUE REFERENCES accounts(id));
            CREATE TABLE IF NOT EXISTS runs(id INTEGER PRIMARY KEY,account TEXT NOT NULL REFERENCES accounts(id),start TEXT,end TEXT,source TEXT,at TEXT DEFAULT(datetime('now','localtime')));
            CREATE TABLE IF NOT EXISTS days(account TEXT,day TEXT,run INTEGER REFERENCES runs(id),records TEXT NOT NULL,verified INTEGER,missing INTEGER,PRIMARY KEY(account,day));
            CREATE TABLE IF NOT EXISTS changes(run INTEGER REFERENCES runs(id),day TEXT,previous TEXT,current TEXT,missing INTEGER);
            CREATE TABLE IF NOT EXISTS checks(account TEXT,month TEXT,at TEXT DEFAULT(datetime('now','localtime')),result TEXT);
            CREATE INDEX IF NOT EXISTS runs_account ON runs(account,id);")?;
        let has_name = |db: &Connection| {
            db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('links') WHERE name='company_name')", [], |r| {
                r.get::<_, bool>(0)
            })
        };
        if !has_name(&db)? {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if !has_name(&tx)? {
                tx.execute("ALTER TABLE links ADD COLUMN company_name TEXT", [])?;
            }
            tx.commit()?;
        }
        Ok(Self(db))
    }

    pub fn register(&self, id: &str, label: &str) -> Result<()> {
        ensure!(!id.is_empty() && !label.trim().is_empty(), "업체를 확인하세요.");
        self.0.execute(
            "INSERT INTO accounts VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET label=excluded.label",
            params![id, label],
        )?;
        Ok(())
    }

    pub fn accounts(&self) -> Result<Vec<(String, String)>> {
        Ok(self
            .0
            .prepare("SELECT id,label FROM accounts ORDER BY label")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn linked(&self, company: &str, name: &str) -> Result<Option<String>> {
        Self::linked_account(&self.0, company, name)
    }

    fn linked_account(db: &Connection, company: &str, name: &str) -> Result<Option<String>> {
        Ok(db
            .query_row("SELECT account FROM links WHERE company=? AND company_name=?", [company, name.trim()], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn link(&self, company: &str, name: &str, id: &str) -> Result<()> {
        ensure!(!company.trim().is_empty(), "업체코드가 없습니다.");
        ensure!(!name.trim().is_empty(), "업체명이 없습니다.");
        self.0
            .execute(
                "INSERT INTO links(company,account,company_name) VALUES(?1,?2,?3) ON CONFLICT(company) DO UPDATE SET account=excluded.account,company_name=excluded.company_name",
                params![company, id, name.trim()],
            )
            .context("다른 업체와 이미 연결된 계정인지 확인하세요.")?;
        Ok(())
    }

    fn check_company(db: &Connection, id: &str, company: Option<&(String, String)>) -> Result<()> {
        if let Some((code, name)) = company {
            ensure!(
                Self::linked_account(db, code, name)?.as_deref() == Some(id),
                "업체 연결이 변경되었습니다. 연결을 다시 확인하세요."
            );
        }
        Ok(())
    }

    pub fn save_check<T>(
        &mut self,
        id: &str,
        (start, end): (NaiveDate, NaiveDate),
        company: Option<&(String, String)>,
        compare: impl FnOnce(&Summary) -> Result<(T, String)>,
    ) -> Result<(T, Summary)> {
        let tx = self.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::check_company(&tx, id, company)?;
        let data = Self::read_summary(&tx, id, start, end)?;
        let (value, result) = compare(&data)?;
        tx.execute("INSERT INTO checks(account,month,result) VALUES(?,?,?)", params![id, start.to_string(), result])?;
        tx.commit()?;
        Ok((value, data))
    }

    pub fn plan(&self, id: &str, ranges: &[MonthRange], full: bool) -> Result<Vec<MonthRange>> {
        if full || ranges.is_empty() {
            return Ok(ranges.to_vec());
        }
        let first = ranges[0].start;
        let last = ranges.last().unwrap().end;
        let dates = self
            .0
            .prepare("SELECT day FROM days WHERE account=? AND day BETWEEN ? AND ? AND verified=1")?
            .query_map(params![id, first.to_string(), last.to_string()], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        let overlap = dates.last().map(|s| s.parse::<NaiveDate>()).transpose()?.map(|d| d - Days::new(6));
        let mut out = vec![];
        for range in ranges {
            let mut start = None;
            for d in range.start.iter_days().take_while(|d| *d <= range.end) {
                if overlap.is_none_or(|cut| d >= cut) || !dates.contains(&d.to_string()) {
                    start.get_or_insert(d);
                } else if let Some(begin) = start.take() {
                    out.push(MonthRange { start: begin, end: d.pred_opt().unwrap(), ..*range });
                }
            }
            if let Some(start) = start {
                out.push(MonthRange { start, ..*range });
            }
        }
        Ok(out)
    }

    /// 파일의 매입일을 고른 범위 밖까지 모두 저장하고, 저장한 첫 매입일과 끝 매입일을 돌려준다.
    pub fn import(
        &mut self,
        id: &str,
        files: &[PathBuf],
        (start, end): (NaiveDate, NaiveDate),
        company: Option<&(String, String)>,
    ) -> Result<Option<(NaiveDate, NaiveDate)>> {
        ensure!(start <= end, "매입일자 범위를 확인하세요.");
        let mut by_day = BTreeMap::<NaiveDate, Vec<Record>>::new();
        for path in files {
            ensure!(path.metadata()?.len() <= 64 * 1024 * 1024, "매입내역 파일이 너무 큽니다.");
            let mut part = BTreeMap::<NaiveDate, Vec<Record>>::new();
            for row in
                sheet::parse_upload(&std::fs::read(path)?).with_context(|| format!("{} 읽기 실패", path.display()))?
            {
                part.entry(row.purchase_date).or_default().push(row);
            }
            ensure!(!part.is_empty(), "매입내역이 비어 있습니다.");
            ensure!(
                part.range(start..=end).next().is_some(),
                "매입내역 기간 확인 · {} · {} ~ {}\n선택 기간 {start} ~ {end}과 겹치지 않아 저장하지 않았습니다. 해당 월을 선택하거나 파일을 제외해 주세요.",
                path.file_name().unwrap_or_default().to_string_lossy(),
                part.keys().next().unwrap(),
                part.keys().next_back().unwrap()
            );
            for (day, rows) in part {
                if let Some(old) = by_day.get(&day) {
                    ensure!(old == &rows, "{day} 자료가 파일마다 다릅니다. 최신 파일만 선택하세요.");
                }
                by_day.insert(day, rows);
            }
        }
        let stored = by_day.keys().next().copied().zip(by_day.keys().next_back().copied());
        self.store(id, by_day, false, company)?;
        Ok(stored)
    }

    #[cfg(test)]
    pub(crate) fn commit_range(&mut self, id: &str, range: MonthRange, rows: Vec<Record>) -> Result<()> {
        self.commit_ranges(id, &mut vec![(range, rows)], &[]).map(|_| ())
    }

    /// 받은 구간을 한 번에 저장하고 비운다. 매입일이 바뀐 거래의 예전 매입일이 아직 받지 않은 `rest`에 있으면 저장하지
    /// 않고 남겨 두고 false를 돌려준다. 그 구간까지 받아 함께 저장해야 예전 매입일의 거래가 빠진다.
    pub(crate) fn commit_ranges(
        &mut self,
        id: &str,
        held: &mut Vec<(MonthRange, Vec<Record>)>,
        rest: &[MonthRange],
    ) -> Result<bool> {
        let mut days = BTreeMap::new();
        for (range, rows) in held.iter() {
            let mut part: BTreeMap<_, _> =
                range.start.iter_days().take_while(|d| *d <= range.end).map(|d| (d, vec![])).collect();
            for r in rows {
                part.get_mut(&r.purchase_date).context("조회 범위 밖의 매입일입니다.")?.push(r.clone());
            }
            days.append(&mut part);
        }
        match self.store(id, days, true, None) {
            Ok(()) => {
                held.clear();
                Ok(true)
            }
            Err(e) => match e.downcast_ref::<Moved>() {
                Some(m) if rest.iter().any(|r| (r.start..=r.end).contains(&m.saved)) => Ok(false),
                _ => Err(e),
            },
        }
    }

    fn store(
        &mut self,
        id: &str,
        days: BTreeMap<NaiveDate, Vec<Record>>,
        complete: bool,
        company: Option<&(String, String)>,
    ) -> Result<()> {
        let start = days.keys().next().context("저장할 자료가 없습니다.")?.to_string();
        let end = days.keys().next_back().unwrap().to_string();
        let incoming = unique(days.values().flatten())?;
        let tx = self.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        Self::check_company(&tx, id, company)?;
        ensure_trade_index(&tx)?;
        if !incoming.is_empty() {
            let mut lookup = tx.prepare("SELECT day FROM trade_days WHERE account=? AND trade=?")?;
            let mut candidates = BTreeSet::new();
            for trade in incoming.keys().map(|key| key.trade).collect::<BTreeSet<_>>() {
                for day in lookup.query_map([id, trade], |row| row.get::<_, String>(0))? {
                    candidates.insert(day?.parse::<NaiveDate>()?);
                }
            }
            let mut prior = tx.prepare("SELECT records FROM days WHERE account=? AND day=?")?;
            for date in candidates {
                if complete && days.contains_key(&date) {
                    continue;
                }
                let json: String = prior.query_row(params![id, date.to_string()], |r| r.get(0))?;
                let saved: Vec<Record> = serde_json::from_str(&json)?;
                for r in saved {
                    if incoming.get(&identity(&r)).is_some_and(|new| *new != date) {
                        return Err(Moved { saved: date, trade: format!("{} {}", r.trade_date, r.card_company) }.into());
                    }
                }
            }
        }
        tx.execute(
            "INSERT INTO runs(account,start,end,source) VALUES(?,?,?,?)",
            params![id, start, end, if complete { "자동" } else { "엑셀" }],
        )?;
        let run = tx.last_insert_rowid();
        for (day, records) in days {
            let day = day.to_string();
            let old = tx
                .query_row(
                    "SELECT records,missing,verified FROM days WHERE account=? AND day=?",
                    params![id, day],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, bool>(2)?)),
                )
                .optional()?;
            let mut verified = complete;
            let mut lost = false;
            let mut current = serde_json::to_string(&records)?;
            if let Some((previous, flag, checked)) = old {
                let prior: Vec<Record> = serde_json::from_str(&previous)?;
                let (merged, missing) = merge(&prior, &records, complete)?;
                current = serde_json::to_string(&merged)?;
                lost = flag || missing;
                if previous != current {
                    tx.execute("INSERT INTO changes VALUES(?,?,?,?,?)", params![run, day, previous, current, missing])?;
                } else {
                    verified |= checked;
                }
            }
            tx.execute(
                "INSERT OR REPLACE INTO days VALUES(?,?,?,?,?,?)",
                params![id, day, run, current, verified, lost],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn acknowledge(&self, id: &str, day: NaiveDate, run: i64) -> Result<()> {
        let n = self.0.execute(
            "UPDATE days SET missing=0 WHERE account=? AND day=? AND run=? AND missing=1",
            params![id, day.to_string(), run],
        )?;
        ensure!(n == 1, "자료가 변경되었습니다. 다시 조회하세요.");
        Ok(())
    }

    pub fn summary(&self, id: &str, start: NaiveDate, end: NaiveDate) -> Result<Summary> {
        Self::read_summary(&self.0, id, start, end)
    }

    fn read_summary(db: &Connection, id: &str, start: NaiveDate, end: NaiveDate) -> Result<Summary> {
        let mut s = Summary::default();
        let mut stmt = db.prepare(
            "SELECT day,records,missing,verified,run FROM days WHERE account=? AND day BETWEEN ? AND ? ORDER BY day",
        )?;
        let args = params![id, start.to_string(), end.to_string()];
        let mut rows = stmt.query(args)?;
        let mut days = BTreeSet::new();
        while let Some(r) = rows.next()? {
            let day = r.get::<_, String>(0)?.parse::<NaiveDate>()?;
            days.insert(day);
            if r.get::<_, bool>(2)? {
                s.unresolved.push((day, r.get(4)?));
            }
            s.manual |= !r.get::<_, bool>(3)?;
            s.records.extend(serde_json::from_str::<Vec<Record>>(&r.get::<_, String>(1)?)?);
        }
        unique(&s.records)?;
        s.missing = start.iter_days().take_while(|d| *d <= end).filter(|d| !days.contains(d)).collect();
        s.changed = db.query_row(
            "SELECT count(*) FROM changes c JOIN runs r ON c.run=r.id WHERE account=? AND day BETWEEN ? AND ?",
            args,
            |r| r.get(0),
        )?;
        let last = "SELECT at || ' · ' || source || ' · ' || start || ' ~ ' || end FROM runs
            WHERE account=? AND end>=? AND start<=? ORDER BY id DESC LIMIT 1";
        s.last = db.query_row(last, args, |r| r.get(0)).optional()?.unwrap_or_default();
        let history = "SELECT at,source,day,previous,current,c.missing FROM changes c JOIN runs r ON c.run=r.id
            WHERE account=? AND day BETWEEN ? AND ? ORDER BY c.run DESC,day LIMIT 100";
        s.history = db
            .prepare(history)?
            .query_map(args, |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, bool>(5)?,
                ))
            })?
            .map(|item| -> Result<_> {
                let (at, source, day, old, new, missing) = item?;
                let before: Vec<Record> = serde_json::from_str(&old)?;
                let after: Vec<Record> = serde_json::from_str(&new)?;
                let sum = |rows: &[Record]| rows.iter().map(|r| r.payout as i128).sum::<i128>();
                let mark = if missing { " · 사라진 거래 있음" } else { "" };
                Ok(format!(
                    "{at} · {source} · {day} 매입 · {}건 {}원 → {}건 {}원{mark}",
                    before.len(),
                    sum(&before),
                    after.len(),
                    sum(&after)
                ))
            })
            .collect::<Result<_>>()?;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::period::{Month, month_ranges};
    #[test]
    fn open_connections_see_the_first_imports_index() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("shared.db");
        let mut first = Archive::open(&file)?;
        first.register("A", "가")?;
        let mut second = Archive::open(&file)?;
        first.commit_range("A", range(), sample())?;
        second.commit_range("A", range(), sample())?;
        assert_eq!(first.summary("A", range().start, range().end)?.records, sample());
        Ok(())
    }
    #[test]
    fn existing_days_are_indexed_once_and_replacements_remove_old_entries() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("old.db");
        let mut db = Archive::open(&file)?;
        db.register("A", "가")?;
        let original = sample().remove(0);
        let day = original.purchase_date;
        db.0.execute("INSERT INTO runs(account) VALUES('A')", [])?;
        db.0.execute(
            "INSERT INTO days VALUES('A',?,1,?,1,0)",
            params![day.to_string(), serde_json::to_string(&[&original])?],
        )?;
        let mut moved = original.clone();
        moved.purchase_date = day.succ_opt().unwrap();
        let next = MonthRange { start: moved.purchase_date, end: moved.purchase_date, ..range() };
        assert!(db.commit_range("A", next, vec![moved.clone()]).unwrap_err().to_string().contains("다른 매입일"));
        let old = MonthRange { start: day, end: day, ..range() };
        db.commit_range("A", old, vec![])?;
        let mut reopened = Archive::open(&file)?;
        reopened.commit_range("A", next, vec![moved.clone()])?;
        assert!(reopened.commit_range("A", old, vec![original]).is_err());
        assert_eq!(reopened.summary("A", old.start, next.end)?.records, [moved]);
        let count: i64 = reopened.0.query_row("SELECT count(*) FROM trade_days", [], |r| r.get(0))?;
        assert_eq!(count, 1);
        Ok(())
    }

    #[test]
    fn duplicate_and_shifted_purchases_cannot_double_the_payout() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Archive::open(&dir.path().join("test.db"))?;
        db.register("A", "가")?;
        db.register("B", "나")?;
        let r = range();
        let mut a = sample().remove(0);
        a.approval_no = "007".into();
        let original = a.purchase_date;
        let save = |db: &mut Archive, id: &str, rows: Vec<Record>| {
            db.store(id, BTreeMap::from([(rows[0].purchase_date, rows)]), false, None)
        };
        assert!(save(&mut db, "A", vec![a.clone(), a.clone()]).is_err());
        save(&mut db, "A", vec![a.clone()])?;
        save(&mut db, "A", vec![a.clone()])?;
        let mut moved = a.clone();
        moved.purchase_date = original.succ_opt().unwrap();
        assert!(save(&mut db, "A", vec![moved.clone()]).is_err());
        let mut other = a.clone();
        other.approval_no = "008".into();
        assert!(
            db.store(
                "A",
                BTreeMap::from([(original, vec![other]), (moved.purchase_date, vec![moved.clone()])]),
                false,
                None
            )
            .is_err()
        );
        save(&mut db, "B", vec![moved.clone()])?;
        assert_eq!(db.summary("A", r.start, r.end)?.records, [a.clone()]);
        let mut cancel = a.clone();
        cancel.sales_amount = -a.sales_amount;
        cancel.payout = -a.payout;
        save(&mut db, "A", vec![cancel.clone()])?;
        assert_eq!(db.summary("A", r.start, r.end)?.records.len(), 2);
        let mut partial = cancel.clone();
        partial.sales_amount -= 1.;
        save(&mut db, "A", vec![partial])?;
        assert_eq!(db.summary("A", r.start, r.end)?.records.len(), 3);
        db.commit_range("A", r, vec![moved.clone(), cancel])?;
        assert_eq!(db.summary("A", r.start, r.end)?.records.len(), 2);
        Ok(())
    }
    fn collect_all(db: &mut Archive, plan: &[MonthRange], rows: &[Record]) -> Result<()> {
        let mut held = vec![];
        for (i, r) in plan.iter().enumerate() {
            let part = rows.iter().filter(|x| (r.start..=r.end).contains(&x.purchase_date)).cloned().collect();
            held.push((*r, part));
            db.commit_ranges("A", &mut held, &plan[i + 1..])?;
        }
        assert!(held.is_empty());
        Ok(())
    }

    #[test]
    fn a_purchase_moved_to_an_earlier_month_is_saved_with_the_month_it_left() -> Result<()> {
        let month = Month { year: 2026, month: 1 };
        let plan = month_ranges(month, Month { year: 2026, month: 3 }, "2026-03-31".parse()?)?;
        let at = |day: &str, no: &str| {
            let mut r = sample().remove(0);
            r.purchase_date = day.parse().unwrap();
            r.approval_no = no.into();
            r
        };
        // 앞으로·뒤로 옮긴 거래가 함께 있고, 옮기지 않은 거래도 있다.
        let before = [at("2026-01-31", "1"), at("2026-02-02", "2"), at("2026-03-05", "3"), at("2026-03-06", "4")];
        let after = [at("2026-01-30", "2"), at("2026-02-01", "1"), at("2026-02-03", "3"), at("2026-03-06", "4")];
        let dir = tempfile::tempdir()?;
        let mut db = Archive::open(&dir.path().join("moved.db"))?;
        db.register("A", "가")?;
        collect_all(&mut db, &plan, &before)?;
        let (start, end) = (plan[0].start, plan[2].end);
        for _ in 0..2 {
            collect_all(&mut db, &plan, &after)?;
            let s = db.summary("A", start, end)?;
            assert_eq!(s.records, after);
            assert!(s.missing.is_empty() && !s.manual);
            let left: Vec<_> = s.unresolved.iter().map(|(d, _)| d.to_string()).collect();
            assert_eq!(left, ["2026-01-31", "2026-02-02", "2026-03-05"], "빠진 날은 확인할 때까지 남는다");
        }

        // 예전 매입일이 받을 기간 밖이면 저장하지 않고 할 일을 알린다.
        let mut db = Archive::open(&dir.path().join("outside.db"))?;
        db.register("A", "가")?;
        collect_all(&mut db, &plan, &before)?;
        let error = collect_all(&mut db, &plan[..1], &after).unwrap_err().to_string();
        assert!(error.contains("다른 매입일(2026-02-02)") && error.contains("전체 재수집"), "{error}");
        assert_eq!(db.summary("A", start, end)?.records, before);
        Ok(())
    }

    fn range() -> MonthRange {
        let month = Month { year: 2026, month: 1 };
        month_ranges(month, month, month.last_day()).unwrap()[0]
    }
    fn sample() -> Vec<Record> {
        sheet::parse_upload(include_bytes!("../tests/fixtures/synthetic-dates.xls")).unwrap()
    }
    #[test]
    fn legacy_link_needs_name_confirmation_and_cannot_cross_companies() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.sqlite3");
        Connection::open(&path)?.execute_batch(
            "CREATE TABLE links(company TEXT PRIMARY KEY,account TEXT NOT NULL UNIQUE);
            INSERT INTO links VALUES('001','A');",
        )?;
        let mut db = Archive::open(&path)?;
        db.register("A", "카드")?;
        assert!(db.linked("001", "가")?.is_none());
        db.link("001", "가", "A")?;
        assert_eq!(db.linked("001", " 가 ")?.as_deref(), Some("A"));
        assert!(db.linked("001", "나")?.is_none());
        db.link("001", "나", "A")?;
        let r = range();
        assert!(db.store("A", BTreeMap::from([(r.start, vec![])]), false, Some(&("001".into(), "가".into()))).is_err());
        assert_eq!(Archive::open(&path)?.linked("001", "나")?.as_deref(), Some("A"));
        Ok(())
    }
    #[test]
    fn overlap_updates_and_reopen_preserve_history_and_scope() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("archive.sqlite3");
        let mut db = Archive::open(&path)?;
        db.register("A", "업체 가")?;
        db.register("B", "업체 나")?;
        db.link("001", "가", "A")?;
        assert!(db.link("002", "나", "A").is_err());
        let r = range();
        let mut records = sample();
        db.commit_range("A", r, records.clone())?;
        db.commit_range("A", r, records.clone())?;
        assert_eq!(db.summary("A", r.start, r.end)?.changed, 0);
        let mut first = r;
        first.end = r.start + Days::new(9);
        db.commit_range("B", first, vec![])?;
        assert_eq!(db.plan("B", &[r], false)?[0].start, r.start + Days::new(3));
        assert_eq!(db.plan("A", &[r], false)?[0].start, r.end - Days::new(6));
        assert_eq!(db.plan("A", &[r], true)?, [r]);
        let removed = records.pop().unwrap();
        records[0].payout += 1.;
        db.commit_range("A", r, records.clone())?;
        drop(db);
        let db = Archive::open(&path)?;
        assert_eq!(db.linked("001", "가")?.as_deref(), Some("A"));
        let s = db.summary("A", r.start, r.end)?;
        assert_eq!(s.records, records);
        assert_eq!(s.unresolved.iter().map(|(d, _)| *d).collect::<Vec<_>>(), [removed.purchase_date]);
        assert_eq!(s.changed, 2);
        assert_eq!(s.history.len(), 2);
        let (day, run) = s.unresolved[0];
        assert!(db.acknowledge("B", day, run).is_err());
        db.acknowledge("A", day, run)?;
        assert!(db.summary("A", r.start, r.end)?.unresolved.is_empty());
        assert!(db.summary("B", r.start, r.end)?.records.is_empty());
        Ok(())
    }
    #[test]
    fn checks_use_current_data_and_reject_relinked_company() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("check.db");
        let mut db = Archive::open(&file)?;
        db.register("A", "가")?;
        let company = ("001".into(), "업체".into());
        db.link("001", "업체", "A")?;
        let r = range();
        db.commit_range("A", r, sample())?;
        let shown = db.summary("A", r.start, r.end)?;
        let mut other = Archive::open(&file)?;
        let mut rows = sample();
        rows[0].payout += 200.;
        other.commit_range("A", r, rows.clone())?;
        let (_, updated) = db.save_check("A", (r.start, r.end), Some(&company), |data| {
            assert_ne!(data, &shown);
            assert_eq!(data.records, rows);
            Ok(((), data.records[0].payout.to_string()))
        })?;
        assert_eq!(updated.records, rows);
        other.link("001", "새 업체", "A")?;
        assert!(db.save_check("A", (r.start, r.end), Some(&company), |_| Ok(((), "stale".into()))).is_err());
        let results =
            db.0.prepare("SELECT result FROM checks")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(results, [rows[0].payout.to_string()]);
        Ok(())
    }
    #[test]
    fn partial_upload_is_idempotent_and_invalid_range_rolls_back() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Archive::open(&dir.path().join("sample.db"))?;
        db.register("A", "가")?;
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/synthetic-dates.xls");
        let r = range();
        let other = path.with_file_name("synthetic-guides-and-detail.xls");
        let day = sample()[0].purchase_date;
        let err = db.import("A", &[path.clone(), other], (day, day), None).unwrap_err().to_string();
        assert!(err.contains("synthetic-guides-and-detail.xls") && err.contains("겹치지"), "{err}");
        assert!(db.summary("A", r.start, r.end)?.last.is_empty());
        db.import("A", std::slice::from_ref(&path), (day, day), None)?;
        db.import("A", &[path], (r.start, r.end), None)?;
        let before = db.summary("A", r.start, r.end)?;
        assert_eq!(before.records, sample());
        assert!(before.manual && !before.missing.is_empty());
        let mut broken = sample();
        broken[1].payout = 0.5;
        assert!(db.commit_range("A", r, broken).is_err());
        let after = db.summary("A", r.start, r.end)?;
        assert_eq!(after.records, before.records);
        assert_eq!(after.missing, before.missing);
        Ok(())
    }
}
