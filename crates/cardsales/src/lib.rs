//! 카드매출: 브라우저(에고라이트 또는 크롬·엣지 확장 프로그램)에 미리 로그인해 둔 cardsales.or.kr 계정의
//! 매입내역을 월별로 받아 '신용카드 매출' 양식의 엑셀로 만든다. 원본은 PC의 card_sales 앱(`43fa3ea`).

mod approval;
pub mod archive;
pub mod bridge;
pub mod browser;
pub mod credentials;
mod deposit;
mod ego;
pub mod fetch;
pub mod launch;
pub mod merge;
pub mod native_host;
pub mod period;
pub mod settings;
mod sheet;
mod site;

pub use sheet::{Approval, Record};
pub use site::BASE_URL;
