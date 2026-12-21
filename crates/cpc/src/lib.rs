//! 건별산출(cpc)
//!
//! 매출 원본 엑셀의 날짜별 합계를 바탕으로, 기간별 목표 금액을 날짜들에 자연스럽게 나눠
//! 회계프로그램에 올릴 매출 자료(건별 행)를 만든다. 원본 `건별_v5.0.html`과 같은 결과를 낸다.

pub mod distribute;
pub mod js;
pub mod parse;
pub mod run;
pub mod table;

pub use run::{
    Failure, Output, Period, PeriodSummary, PreparedOutput, Request, RunResult, TermInput, month_periods, prepare_file,
    run, run_file, term_periods,
};
pub use table::{Table, read_first_sheet, write_output};
