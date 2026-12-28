//! 위하고에 저장된 부가가치세신고서와 결과의 대조. PDF 대신 확장이 조회한 칸 값을 쓴다. [VAT-D06]
use super::pdf::Return;
use super::{Report, read_limited, reconcile, workbook};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// 위하고 칸 번호 앞자리 → 2026. 3. 20. 개정 서식의 번호(0은 ㉰). 뒤 세 자리는 004 금액, 006 세액이다.
/// 위하고는 서식이 바뀌어 번호가 밀려도 칸 번호를 그대로 둔다(2026-12-28 `SAVF0101` 화면 정의와 합계로 확인).
const CELLS: [(u32, u8); 31] = [
    (3, 1),
    (4, 2),
    (29, 3),
    (5, 4),
    (6, 5),
    (7, 6),
    (8, 7),
    (9, 8),
    (10, 9),
    (11, 10),
    (31, 11),
    (12, 12),
    (13, 13),
    (14, 14),
    (15, 15),
    (16, 16),
    (17, 17),
    (18, 18),
    (19, 0),
    (20, 19),
    (21, 20),
    (22, 21),
    (33, 22),
    (23, 23),
    (24, 24),
    (34, 25),
    (30, 26),
    (28, 27),
    (32, 28),
    (25, 29),
    (26, 30),
];
/// 예전 서식에 없던 칸. 다른 칸이 없으면 0으로 보지 않는다.
const LATER: [u32; 4] = [31, 32, 33, 34];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Filed {
    pub label: String,
    pub cells: BTreeMap<String, String>,
}

impl Filed {
    fn value(&self, cell: u32, col: u32) -> Result<i64, String> {
        match self.cells.get(&format!("{cell}{col:03}")).map(|s| s.trim()) {
            Some("") => Ok(0),
            Some(s) => s.parse().map_err(|_| "금액을 읽지 못했습니다.".into()),
            None if LATER.contains(&cell) => Ok(0),
            None => Err("신고서에 칸이 없습니다.".into()),
        }
    }
}

/// 결과 엑셀 하나를 여러 신고서와 비교한다. 업체와 신고기간은 조회할 때 이미 맞춘 것이어야 한다.
pub fn compare(xlsx: &[u8], filed: &[Filed]) -> Result<Vec<Report>, String> {
    let s = workbook::read(xlsx)?;
    Ok(filed
        .iter()
        .map(|f| {
            let values = CELLS.iter().map(|&(cell, n)| (n, [f.value(cell, 4), f.value(cell, 6)])).collect();
            let r = Return {
                name: s.name.clone(),
                representative: None,
                start: s.start,
                end: s.end,
                half: s.period.half,
                kind: f.label.clone(),
                values,
                pages: 1,
            };
            reconcile(&s, r).confirm()
        })
        .collect())
}

/// 사용자가 녹색 칸을 채워 저장한 결과 엑셀. 업체와 기간이 화면과 같아야 한다.
pub fn compare_file(xlsx: &Path, company: &str, period: &str, filed: &[Filed]) -> Result<Vec<Report>, String> {
    let bytes = read_limited(xlsx, 64 * 1024 * 1024)?;
    let s = workbook::read(&bytes)?;
    if super::name(&s.name) != super::name(company) || s.period.label() != period {
        return Err(format!(
            "놓은 엑셀은 {} · {}입니다. 대조하는 것은 {company} · {period}이라 쓰지 않았습니다.",
            s.name,
            s.period.label()
        ));
    }
    compare(&bytes, filed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOK: &[u8] = include_bytes!("../../tests/review-fixtures/finalized.xlsx");

    /// 같은 신고서를 PDF로 읽은 값을 위하고 칸으로 옮긴다.
    fn from_pdf(pdf: &[u8]) -> Filed {
        let r = super::super::pdf::read(pdf).unwrap();
        let mut cells = BTreeMap::new();
        for (cell, n) in CELLS {
            for (col, v) in [4, 6].into_iter().zip(&r.values[&n]) {
                if let Ok(v) = v {
                    cells.insert(format!("{cell}{col:03}"), if *v == 0 { String::new() } else { v.to_string() });
                }
            }
        }
        Filed { label: "정기".into(), cells }
    }

    #[test]
    fn wehago_cells_compare_like_the_printed_return() {
        let pdf = include_bytes!("../../tests/review-fixtures/one-won.pdf");
        let printed = super::super::prepare_bytes(BOOK, pdf).unwrap().confirm();
        let filed = from_pdf(pdf);
        let mut old = filed.clone();
        old.cells.retain(|k, _| !["31", "32", "33", "34"].contains(&&k[..2]));
        for f in [&filed, &old] {
            let read = &compare(BOOK, std::slice::from_ref(f)).unwrap()[0];
            assert_eq!(read.outside, printed.outside);
            for (a, b) in read.rows.iter().zip(&printed.rows) {
                assert_eq!((&a.item, a.difference()), (&b.item, b.difference()));
            }
        }
        assert_eq!(printed.rows.iter().filter(|r| r.difference() != Some(0)).count(), 1);
    }

    #[test]
    fn a_missing_or_unreadable_cell_is_never_zero() {
        let mut f = from_pdf(include_bytes!("../../tests/review-fixtures/one-won.pdf"));
        f.cells.remove("3004");
        f.cells.insert("3006".into(), "1,2x".into());
        let report = &compare(BOOK, &[f]).unwrap()[0];
        assert!(report.rows[..2].iter().all(|r| r.difference().is_none()), "{:?}", &report.rows[..2]);
    }
}
