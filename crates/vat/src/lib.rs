//! 부가세 집계(Tally)
//!
//! 회계프로그램에서 내보낸 매입매출장 엑셀 한 개를 읽어, 선택한 과세기간의 부가가치세 신고 내용을
//! 업종별 집계양식의 틀로 월별·항목별로 펼친다. 원본 BN8624/tally(파이썬)와 같은 결과를 낸다.

pub mod core;
pub mod export;
pub mod parse;
pub mod profiles;
pub mod review;
pub mod settings;

pub use core::{Period, ProcessingResult, process_classic, process_transactions};
pub use export::{export_workbook, workbook_bytes};
pub use parse::{Transaction, parse_workbook};
pub use profiles::INDUSTRIES;
pub use settings::{CompanySettings, SettingsStore};
