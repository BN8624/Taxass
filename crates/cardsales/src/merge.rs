// 사이트에서 직접 받은 엑셀 여러 개를 결과 양식 하나로 합친다. 저장 자료(archive)와 사이트에는 닿지 않는다.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use sha2::{Digest, Sha256};

use crate::archive::unique;
use crate::deposit::{self, Deposit};
use crate::sheet::{self, Approval, Record};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 기간별 매입내역 상세 → '신용카드 매출' 양식
    Purchase,
    /// 기간별 입금내역 세부내역 → '통장 엑셀업로드' 양식
    Deposit,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Purchase => "매입내역",
            Kind::Deposit => "입금내역",
        }
    }
}

#[derive(Debug, Clone)]
enum Rows {
    Purchase(Vec<Record>),
    Deposit(Vec<Deposit>),
}

#[derive(Debug, Clone)]
pub struct Part {
    pub path: PathBuf,
    pub first: NaiveDate,
    pub last: NaiveDate,
    rows: Rows,
    digest: [u8; 32],
}

impl Part {
    pub fn read(path: &Path, kind: Kind) -> Result<Self> {
        let name = file_name(path);
        ensure!(path.metadata()?.len() <= 64 * 1024 * 1024, "{name} · 파일이 너무 큽니다.");
        let bytes = std::fs::read(path)?;
        let (rows, days): (_, Vec<NaiveDate>) = match kind {
            Kind::Purchase => sheet::parse_upload(&bytes).map(|rows| {
                let days = rows.iter().map(|r| r.purchase_date).collect();
                (Rows::Purchase(rows), days)
            }),
            Kind::Deposit => deposit::parse(&bytes).map(|rows| {
                let days = rows.iter().map(|r| r.date).collect();
                (Rows::Deposit(rows), days)
            }),
        }
        .with_context(|| format!("{name} · 카드매출 사이트의 기간별 {}에서 받은 엑셀인지 확인하세요", kind.label()))?;
        let (Some(&first), Some(&last)) = (days.iter().min(), days.iter().max()) else {
            anyhow::bail!("{name} · {}이 비어 있습니다.", kind.label());
        };
        Ok(Self { path: path.to_owned(), first, last, rows, digest: Sha256::digest(&bytes).into() })
    }

    /// 넣은 뒤 원본이 그대로인지. 합치기는 읽어 둔 내용을 쓰므로 바뀌었으면 다시 골라야 한다.
    fn check(&self) -> Result<()> {
        let same = std::fs::read(&self.path).is_ok_and(|b| <[u8; 32]>::from(Sha256::digest(&b)) == self.digest);
        ensure!(same, "{} 파일이 넣은 뒤 바뀌었거나 읽을 수 없습니다. 파일을 다시 고르세요.", self.name());
        Ok(())
    }

    pub fn name(&self) -> String {
        file_name(&self.path)
    }

    pub fn count(&self) -> usize {
        match &self.rows {
            Rows::Purchase(rows) => rows.len(),
            Rows::Deposit(rows) => rows.len(),
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// 날짜 순서로 합친다. 여러 파일에 똑같이 든 날은 한 번만 넣고, 날의 내용이 다르면 멈춘다.
fn by_day<'a, T: Clone>(
    parts: &[(&Part, &'a [T])],
    day: fn(&T) -> NaiveDate,
    content: fn(&[&'a T]) -> Vec<String>,
) -> Result<Vec<T>> {
    let mut days = BTreeMap::<NaiveDate, (&Part, Vec<&T>)>::new();
    for &(part, rows) in parts {
        let mut own = BTreeMap::<NaiveDate, Vec<&T>>::new();
        for row in rows {
            own.entry(day(row)).or_default().push(row);
        }
        for (day, rows) in own {
            if let Some((other, seen)) = days.get(&day) {
                ensure!(
                    content(seen) == content(&rows),
                    "{day} 자료가 {}과(와) {}에서 서로 다릅니다. 맞는 파일만 남겨 주세요.",
                    other.name(),
                    part.name()
                );
            } else {
                days.insert(day, (part, rows));
            }
        }
    }
    Ok(days.into_values().flat_map(|(_, rows)| rows).cloned().collect())
}

// 행 순서와 파일 안의 행 번호는 내용이 아니다.
fn content(rows: &[&Record]) -> Vec<String> {
    let mut keys: Vec<_> = rows
        .iter()
        .map(|r| {
            let mut r = (*r).clone();
            if let Approval::Held { source_row, .. } = &mut r.approval_no {
                *source_row = 0;
            }
            format!("{r:?}")
        })
        .collect();
    keys.sort();
    keys
}

/// 합친 파일의 경로와 건수. 같은 이름이 있으면 덮어쓰지 않는다.
pub fn write(kind: Kind, parts: &[Part], out: &Path) -> Result<(PathBuf, usize)> {
    parts.iter().try_for_each(Part::check)?;
    join(kind, parts, out)
}

fn join(kind: Kind, parts: &[Part], out: &Path) -> Result<(PathBuf, usize)> {
    let first = parts.iter().map(|p| p.first).min().context("합칠 엑셀을 넣어 주세요.")?;
    let last = parts.iter().map(|p| p.last).max().unwrap_or(first);
    let [first, last] = [first, last].map(|d| d.format("%Y-%m").to_string());
    let period = if first == last { first } else { format!("{first}_{last}") };
    let path = out.join(format!("카드{}_합침_{period}.xlsx", kind.label()));
    let mixed = "매입내역과 입금내역은 함께 합칠 수 없습니다.";
    match kind {
        Kind::Purchase => {
            let parts: Option<Vec<_>> = parts
                .iter()
                .map(|p| if let Rows::Purchase(rows) = &p.rows { Some((p, rows.as_slice())) } else { None })
                .collect();
            let rows = by_day(&parts.context(mixed)?, |r| r.purchase_date, content)?;
            // 매입일이 바뀐 거래가 두 파일에 나뉘어 들면 금액이 두 번 잡힌다.
            unique(&rows)?;
            std::fs::create_dir_all(out)?;
            Ok((sheet::write_xlsx(&path, &rows)?, rows.len()))
        }
        Kind::Deposit => {
            let parts: Option<Vec<_>> = parts
                .iter()
                .map(|p| if let Rows::Deposit(rows) = &p.rows { Some((p, rows.as_slice())) } else { None })
                .collect();
            let same = |rows: &[&Deposit]| {
                let mut rows: Vec<_> = rows.iter().map(|r| format!("{r:?}")).collect();
                rows.sort();
                rows
            };
            let rows = by_day(&parts.context(mixed)?, |r| r.date, same)?;
            std::fs::create_dir_all(out)?;
            Ok((deposit::write(&path, &rows)?, rows.len()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::{Data, Reader, Xlsx, open_workbook};

    fn part(name: &str, rows: Vec<Record>) -> Part {
        let days = || rows.iter().map(|r| r.purchase_date);
        Part {
            path: name.into(),
            first: days().min().unwrap(),
            last: days().max().unwrap(),
            rows: Rows::Purchase(rows),
            digest: [0; 32],
        }
    }

    fn row(day: &str, approval: &str, amount: f64) -> Record {
        Record {
            trade_date: day.into(),
            purchase_date: day.parse().unwrap(),
            approval_no: Approval::Known(approval.into()),
            card_company: "가상카드".into(),
            card_no: "0000".into(),
            card_type: "신용".into(),
            sales_amount: amount,
            fee: 10.0,
            payout: amount - 10.0,
            pay_date: "2026-09-30".into(),
        }
    }

    #[test]
    fn months_join_in_purchase_order_and_a_repeated_day_counts_once() {
        let (a, b, c) =
            (row("2026-07-31", "0001", 100.0), row("2026-07-31", "0002", 200.0), row("2026-08-01", "3", 300.0));
        let parts = [part("8월.xls", vec![c, b.clone(), a.clone()]), part("7월.xls", vec![a, b])];
        let dir = tempfile::tempdir().unwrap();
        let (path, count) = join(Kind::Purchase, &parts, dir.path()).unwrap();
        assert_eq!((count, file_name(&path).as_str()), (3, "카드매입내역_합침_2026-07_2026-08.xlsx"));
        let mut wb: Xlsx<_> = open_workbook(&path).unwrap();
        let range = wb.worksheet_range_at(0).unwrap().unwrap();
        assert_eq!(range.height(), 4);
        assert_eq!(range[(3, 0)], Data::String("2026-08-01".into()));
        assert!((1..=2).any(|i| range[(i, 1)] == Data::String("0001".into())));
        let (again, _) = join(Kind::Purchase, &parts, dir.path()).unwrap();
        assert_ne!(again, path);
    }

    #[test]
    fn differing_days_and_a_purchase_listed_twice_write_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut moved = row("2026-08-01", "0001", 100.0);
        moved.trade_date = "2026-07-31".into();
        for (other, reason) in
            [(row("2026-07-31", "0001", 150.0), "2026-07-31 자료가 7월.xls과(와) 다른.xls에서"), (moved, "중복")]
        {
            let parts = [part("7월.xls", vec![row("2026-07-31", "0001", 100.0)]), part("다른.xls", vec![other])];
            assert!(join(Kind::Purchase, &parts, dir.path()).unwrap_err().to_string().contains(reason));
        }
        assert!(write(Kind::Purchase, &[], dir.path()).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn only_site_details_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("사이트.xls");
        std::fs::write(&source, include_bytes!("../tests/fixtures/synthetic-dates.xls")).unwrap();
        let part = Part::read(&source, Kind::Purchase).unwrap();
        assert_eq!((part.count(), part.name().as_str()), (2, "사이트.xls"));
        assert_eq!((part.first.to_string(), part.last.to_string()), ("2026-01-10".into(), "2026-01-19".into()));
        let (result, _) = write(Kind::Purchase, std::slice::from_ref(&part), dir.path()).unwrap();
        let count = || std::fs::read_dir(dir.path()).unwrap().count();
        let before = count();
        std::fs::write(&source, "바뀐 내용").unwrap();
        let changed = write(Kind::Purchase, std::slice::from_ref(&part), dir.path()).unwrap_err().to_string();
        assert!(changed.contains("사이트.xls") && changed.contains("다시 고르세요") && count() == before);
        std::fs::remove_file(&source).unwrap();
        assert!(write(Kind::Purchase, &[part], dir.path()).is_err());
        assert!(Part::read(&result, Kind::Purchase).unwrap_err().to_string().contains("받은 엑셀인지"));
    }

    fn deposit_file(dir: &Path, name: &str, rows: &[(&str, &str, f64)], count: usize, sum: &str) -> PathBuf {
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet();
        ws.write(0, 0, "기간별 입금내역 조회 - 세부내역").unwrap();
        for (c, v) in ["건수", &count.to_string(), "합계", sum].into_iter().enumerate() {
            ws.write(1, c as u16, v).unwrap();
        }
        let labels = ["No.", "입금일자", "카드사", "가맹점번호", "결제계좌", "매출금액", "실입금"];
        for (c, v) in labels.into_iter().enumerate() {
            ws.write(2, c as u16, v).unwrap();
        }
        for (i, (day, card, paid)) in rows.iter().enumerate() {
            let r = i as u32 + 3;
            for (c, v) in [&(i + 1).to_string(), *day, *card, "0000  ", "0000***"].into_iter().enumerate() {
                ws.write(r, c as u16, v).unwrap();
            }
            ws.write(r, 5, paid + 7.0).unwrap();
            ws.write(r, 6, *paid).unwrap();
        }
        let path = dir.join(name);
        wb.save(&path).unwrap();
        path
    }

    #[test]
    fn deposits_become_the_bankbook_upload_form() {
        let dir = tempfile::tempdir().unwrap();
        let july = [("2026-07-30", "가상카드", 1000.0), ("2026-07-31", "나라카드", -200.0)];
        let august = [("2026-07-31", "나라카드", -200.0), ("2026-08-03", "가상카드", 1234567.0)];
        let files = [
            deposit_file(dir.path(), "8월.xlsx", &august, 2, "1,234,367"),
            deposit_file(dir.path(), "7월.xlsx", &july, 2, "800"),
        ];
        let parts = files.map(|f| Part::read(&f, Kind::Deposit).unwrap());
        let (path, count) = write(Kind::Deposit, &parts, dir.path()).unwrap();
        assert_eq!((count, file_name(&path).as_str()), (3, "카드입금내역_합침_2026-07_2026-08.xlsx"));
        let mut wb: Xlsx<_> = open_workbook(&path).unwrap();
        let range = wb.worksheet_range("Sheet1").unwrap();
        let row = |i: u32| (0..5).map(|c| range.get_value((i, c)).cloned().unwrap_or_default()).collect::<Vec<_>>();
        let text = |s: &str| Data::String(s.into());
        assert_eq!(row(0)[0], text("통장 엑셀업로드"));
        assert_eq!(row(1), ["거래일자", "적요", "입금액", "출금액", "잔액"].map(text));
        for (i, day, card, paid) in [
            (2, "2026-07-30", "가상카드", 1000.0),
            (3, "2026-07-31", "나라카드", -200.0),
            (4, "2026-08-03", "가상카드", 1234567.0),
        ] {
            assert_eq!(row(i), [text(day), text(card), Data::Float(paid), Data::Empty, Data::Empty]);
        }
        assert!(range.get_value((5, 0)).is_none());
    }

    #[test]
    fn deposits_that_disagree_with_their_totals_or_kind_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let rows = [("2026-07-30", "가상카드", 1000.0)];
        for (name, count, sum) in [("건수.xlsx", 2, "1,000"), ("합계.xlsx", 1, "1,001")] {
            let file = deposit_file(dir.path(), name, &rows, count, sum);
            let error = format!("{:#}", Part::read(&file, Kind::Deposit).unwrap_err());
            assert!(error.contains("다릅니다"), "{error}");
        }
        let good = deposit_file(dir.path(), "가.xlsx", &rows, 1, "1,000");
        assert!(Part::read(&good, Kind::Purchase).is_err());
        let purchase = dir.path().join("매입.xls");
        std::fs::write(&purchase, include_bytes!("../tests/fixtures/synthetic-dates.xls")).unwrap();
        assert!(Part::read(&purchase, Kind::Deposit).unwrap_err().to_string().contains("기간별 입금내역"));
        let other = deposit_file(dir.path(), "나.xlsx", &[("2026-07-30", "가상카드", 999.0)], 1, "999");
        let parts = [good, other].map(|f| Part::read(&f, Kind::Deposit).unwrap());
        assert!(write(Kind::Deposit, &parts, dir.path()).unwrap_err().to_string().contains("서로 다릅니다"));
        assert!(write(Kind::Purchase, &parts, dir.path()).is_err());
    }
}
