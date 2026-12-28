//! 급여·소득 집계(Payroll)
//!
//! 같은 사업장·연도의 월별 급여대장 12개와 일용직·사업소득·기타소득·퇴직소득·이자배당소득 자료(있는 것만)를 읽어
//! 반기별·월별 집계 엑셀을 만든다. 원본 BN8624/Payroll(C#)과 같은 결과를 낸다.

// 월·열 번호를 원본과 같은 첨자로 다루므로 번호 반복문을 그대로 둔다.
#![allow(clippy::needless_range_loop)]

pub mod compare;
pub mod extension;
pub mod filing;
pub mod interest;
pub mod ledger;
pub mod output;
pub mod review;
pub mod shift;
pub mod source;
pub mod tax;
pub mod xml;

pub use interest::{Payout, PayoutKind};
pub use ledger::{Exit, Halves, LABELS, Ledger, Moved, PaidLater, RetirementPaid, Settlement};
pub use output::{CHECK_KEY, REVIEW_KEY, guide_lines, prior_december_missing, save, workbook_bytes};
pub use review::{Employee, EmployeeMonth, Flag};
pub use source::{
    BUSINESS, DAILY, EXITS, INTEREST, MONTHLY, OTHER, RETIREMENT, SETTLEMENT, Sheet, TYPES, num, num_opt,
};
