# 점검 목록

병합 검수와 전체 점검에서 넣어 볼 입력, 지금 결과, 목표 결과. 가짜 자료로만 돌린다([HANDOFF 2.1](HANDOFF.md#21-자료보안)).

- 결과: **막힘**(저장·반영·마감 안 함), **사용자 확인**(확인하면 진행, 확인 기록이 남음), **재조회 안내**(그 자료를 반영하지 않고 다시 받거나 원천을 다시 넣게 함), **비교 불가**(결과는 내되 대조 못 한 부분을 표시), **통과**. `미확인`은 실자료로 보지 않음, `미정`은 목표를 정하지 않음.
- 현재와 목표가 다른 행이 고칠 것이다. 목표의 `같음`은 현재와 일치한다. 목록은 맨 아래.
- 확인 위치: 파일(결과 엑셀·인쇄), 창(확인 창·화면 경고), 로그(작업 기록).
- 시험: 그 시험이 실제로 보는 범위만 적는다. 넘는 부분은 `시험 없음:`. Rust는 함수 이름, `ext`는 `crates/payroll/tests/extension.test.cjs`, `zp`는 `crates/zeropay/tests/portal.test.cjs`의 시험 이름 앞부분, `사례`는 `crates/vat/tests/fixtures/cases.json`.
- 검수 기준: `main`의 병합 커밋 `a3cc2b0`. 그 뒤 추가한 행은 적힌 시험으로만 확인했다. 시험이나 동작이 바뀌면 그 행을 고친다.

## 병합 검수

1. 바뀐 함수, 그 함수를 같이 쓰는 경로를 적는다.
2. 그 경로의 행과 해당 공통 입력(C1~C10)을 넣는다. 새로 막은 입력마다 같은 기능의 통과 행을 정상 대조군으로 함께 돌린다.
3. 새 시험이 그 입력을 넣고 결과 값까지 보는지 읽는다. 앞뒤가 같은지만 보는 시험은 둘 다 틀려도 통과한다.
4. 그 행의 현재·시험 칸을 고친다.
5. CI와 같은 가상 시험(fmt, clippy, `cargo test`, 두 node 시험)을 돌린다. 부가세 원본 비교는 부가세 경로가 바뀔 때만.
6. 도우미 버전: 아래 두 명령으로 마지막 릴리스와 비교한다. 첫 명령에 파일이 나오면 둘째 명령에 `version` 줄이 있어야 한다. 사용자가 쓸 빌드를 이미 만든 뒤 확장을 또 고쳤다면 한 번 더 올린다(`[EXT-D06]`).
   - `git diff --name-only <마지막 태그> -- crates/payroll/extension`
   - `git diff <마지막 태그> -- crates/payroll/extension/manifest.json`

## 전체 점검

언제: 배포 전, 공통 입력 처리나 계산이 바뀔 때, 여러 기능에서 비슷한 문제가 나왔을 때.

1. CI와 같은 가상 시험과 부가세 원본 비교([HANDOFF 3](HANDOFF.md#3-작업-절차)). 원본 비교는 기대값 생성기가 없어 계산을 지키는 거의 유일한 장치라 늘 돌린다.
2. 모든 행을 돌린다. 시험이 있는 부분은 시험 통과로 갈음하고, `시험 없음` 부분은 직접 재현한다.
3. 바뀌지 않은 경로에도 C1~C10을 모두 넣는다. 놓친 결함은 주로 예전 경로에 새 입력 유형을 넣지 않아서 생겼다.
4. 표에 없는 입력으로 틀린 결과가 저장되면 행을 추가한다.
5. 병합 검수 6번의 도우미 버전을 확인한다.
6. [직접 써 볼 것](#직접-써-볼-것)에서 이번에 볼 항목을 사용자에게 알리고, 해 보지 않은 것은 통과로 적지 않는다.
7. `미확인`은 사용자 승인 뒤 조회만 한다([HANDOFF 2.4](HANDOFF.md#24-외부-사이트-위하고여신협회제로페이)). 확인한 모양은 가짜 자료 시험으로 고정하고, 관찰은 [HANDOFF 7](HANDOFF.md#7-점검변경-이력-최신이-위-그-전은-git-log), 남은 미확인은 [HANDOFF 6](HANDOFF.md#6-남은-일--미정)에 적는다.

## 공통 입력

| # | 입력 | 목표 |
|---|---|---|
| C1 | 업체: 받는 중 앱의 업체·장부 변경, 사이트의 업체·기수·로그인 계정 변경, 같은 상호의 다른 업체코드, 다른 업체 파일 | 막힘. 상호 표기만 다르면 사용자 확인 |
| C2 | 응답: 요청 실패, 시간 초과, 늦게 온 예전 응답, 이전 조회 결과가 남은 화면, 로그인 화면 | 막힘 또는 재조회 안내. 자료 없음·완료로 보지 않음 |
| C3 | 빈 결과: 이번 요청의 성공 응답이나 사이트의 명시적 무거래 표시만 0건 근거 | 근거 없으면 재조회 안내 |
| C4 | 기간: 요청보다 짧은 조회기간, 빠진 달·날, 요청 밖 날짜, 다음 쪽 남음, 마감된 기간 | 막힘. 진짜 무거래 달은 사용자 확인 |
| C5 | 연도: 다른 연도·기수의 이월이나 파일(합계가 같아도) | 막힘. 연도를 넘는 기수는 통과 |
| C6 | 빠진 값: 필수 열·키 없음, null, 빈칸, 오류 셀 | 막힘(0으로 보지 않음). 0원·음수·쉼표 숫자는 통과 |
| C7 | 날짜·번호 칸: 날짜형, 일련번호, 글자, 1904 기준, 앞자리 0 | 같은 값으로 읽거나 막힘 |
| C8 | 표 여러 개: 자료 시트·표·탭 둘 이상, 안내 탭의 예시 기간, 탭마다 다른 회사 | 자료가 둘이면 막힘. 자료+안내 탭은 통과 |
| C9 | 원천 바뀜: 처리 뒤 같은 경로 교체, 저장 창이 열린 사이 교체, 다른 창의 장부 변경 | 막힘 |
| C10 | 예외 기록: 확인받은 예외, 대조 못 한 부분, 뺀 행 | 결과 파일에 남음 |

## 급여 — `crates/payroll`, `payroll_tab`, 확장 급여 받기

| ID | 입력 | 현재 | 목표 | 위치 | 시험 |
|---|---|---|---|---|---|
| 급여-C1-01 | 결과가 오기 전 장부·업체 변경 | 늦은 결과 버림 | 같음 | 로그 | `late_result_is_ignored_after_book_change`, `new_site_does_not_inherit_last_company_state` |
| 급여-C1-02 | 다른 업체·연도·종류의 원천 | 막힘, 장부 유지 | 같음 | 창 | `download_checks_annual_type_employer_and_year_before_replacing` |
| 급여-C1-03 | 같은 상호 두 업체 | 위하고 업체코드로 가림. 처음 한 번 장부를 고르게 하고, 다른 위하고 업체와 연결된 장부는 고를 수 없음 | 같음 | 창 | `duplicate_company_name_requires_choosing_the_code`, `a_book_and_a_wehago_company_are_linked_one_to_one_until_the_book_is_gone` |
| 급여-C1-08 | 위하고 업체와 연결한 적 없는 기존 장부로 받기·신고서 대조·원장 받기 | 이름이 같으면 한 번 묻고, 취소하면 받지 않음. 이름만 보고 잇지 않음 | 같음 | 창 | `an_unlinked_book_is_asked_about_once_and_never_joined_by_its_name_alone`, `checks_against_wehago_ask_before_using_an_unlinked_book` |
| 급여-C1-09 | 연결한 뒤 위하고에서 상호가 바뀜 / 받는 중 이름이 같은 다른 업체로 바뀜 | 같은 장부에 받음 / 멈춤 | 같음 | 창·로그 | `files_of_a_renamed_company_go_into_its_linked_book`, ext `이름이 같은 다른 업체로 바뀌면` |
| 급여-C1-04 | 확장 확인 뒤 탭·업체·기수 변경 | 막힘 | 같음 | 로그 | ext `확인만으로는 창 이동이나 다운로드가 없고` |
| 급여-C1-05 | 이름에 업체가 없는 일용직·사업·기타 파일을 손으로 넣음 | 사용자 확인(원천 연결 확인 창 경고) | 같음 | 창 | 시험 없음 |
| 급여-C1-06 | 위하고에 열린 연도와 받을 연도가 다름 | 고른 연도(장부가 열려 있으면 그 연도)로 받음. 서버가 막히면 화면을 움직이지 않고 연도를 바꿔 달라고 알림 | 같음 | 창·로그 | `the_chosen_year_is_received_whatever_year_wehago_shows`, ext `위하고 화면이 2026년이어도`, ext `받을 연도를 따로 정하면` |
| 급여-C1-07 | 위하고가 과거데이터로 옮긴 연도 | 빈 답이면 과거데이터로 다시 묻고, 그래도 비어야 자료 없음 | 같음 | 파일 | ext `위하고 화면이 2026년이어도`, ext `익월지급이면 전년도 12월 급여대장도` |
| 급여-C2-01 | 화면 방식, 이번 조회 응답 없이 남은 빈 표 | 재조회 안내(그 종류 미반영) | 같음 | 로그 | ext `화면의 빈 퇴직소득 표`, ext `조회 표를 못 찾은 경우와 빈 표를 구분` |
| 급여-C2-02 | 늦은 예전 완료, 다른 달 파일, 받는 중 새로고침 | 반영 안 함 | 같음 | 로그 | ext `이전 요청의 늦은 완료`, ext `다른 달의 급여대장을`, ext `받는 도중 새로고침` |
| 급여-C2-03 | 서버 길 막힘, 탭의 업체 정보 불일치 | 화면 방식으로 받음 | 같음 | 로그 | ext `서버 길이 막히거나` |
| 급여-C3-01 | 월 구분 목록이 빔 | 그 달 지급 조회의 정상 응답까지 있어야 자료 없음 | 같음 | 로그 | ext `월 구분 목록` |
| 급여-C3-02 | 서버 `pay_right`가 빈 배열 | 그 달 자료 없음, 파일 없음. 서버가 잘못 준 빈 배열과 구별 못 함(한계) | 같음 | 로그 | ext `서버에서 바로 받으면` |
| 급여-C3-03 | 사원코드 빈 퇴직 행에 이름·금액 | 막힘(행 번호) | 같음 | 창 | `audit_retirement_with_name_and_money_without_code_is_not_an_empty_period` |
| 급여-C3-04 | 확인된 빈 종류 | 재조회 안 함, 결과에서 뺌 | 같음 | 파일 | `retry_skips_what_was_confirmed_empty_after_the_download`, `income_confirmed_empty_stays_out_of_the_result` |
| 급여-C3-05 | 아무것도 못 받음 | 재조회 안내, 장부 유지 | 같음 | 창 | `nothing_received_keeps_the_book_and_offers_retry` |
| 급여-C4-01 | 일부 달만 도착 | 받은 것만 반영, 나머지 재조회 안내 | 같음 | 창 | `partial_download_applies_what_arrived_and_retries_only_the_rest` |
| 급여-C4-02 | 빠진 달 | 0으로 안 봄. `빠진 달은 급여 없음` 체크만 0 | 같음 | 파일 | `partial_preview_never_counts_missing_as_zero_and_keeps_prior_separate`, `only_rows_with_unfilled_open_months_offer_the_no_data_check`, `missing_pay_needs_confirmation_and_manual_replacement_affects_one_month` |
| 급여-C4-03 | 중간 한 달만 서버 실패 | 받은 달 재조회 안 함 | 같음 | 로그 | ext `2월의 명시적 빈 응답 뒤` |
| 급여-C4-04 | 마감된 기간 | 받기에서 빠짐, 덮어쓰지 않음 | 같음 | 창 | `a_closed_period_is_excluded_from_import_and_double_checked_on_receipt`, `annual_import_does_not_zero_unselected_or_overwrite_closed_rows` |
| 급여-C4-05 | 올해처럼 아직 끝나지 않은 달이 든 기간을 받음(서버는 빈 배열) | 이번 달과 그 뒤 달은 미입력, 끝난 달의 빈 응답만 급여 없음. 이미 저장된 값은 그대로 | 같음 | 파일·로그 | `months_that_have_not_ended_stay_unfilled_and_do_not_make_everyone_a_leaver` |
| 급여-C4-06 | C4-05와 같고 중도퇴사자만 받기 실패 | 아직 끝나지 않은 달을 근거로 퇴사를 추정하지 않음 | 같음 | 파일 | `months_that_have_not_ended_stay_unfilled_and_do_not_make_everyone_a_leaver` |
| 급여-C5-01 | 익월지급, 전년 12월 퇴사자 | 다음 해 마감까지 분류 유지(`[PAY-D02]`) | 같음 | 파일 | `audit_rollover_preserves_december_listed_leaver_through_next_close` |
| 급여-C5-02 | 익월지급인데 전년 12월 대장 없음 | 막힘 | 같음 | 창 | `deferred_pay_needs_prior_december_and_semiannual_filing` |
| 급여-C5-04 | 익월지급을 위하고에서 받음 | 전년 12월도 함께 받음. 이어받은 이월은 다시 묻지 않고, 비었거나 못 받으면 미입력으로 알림 | 같음 | 파일·로그 | `receiving_deferred_pay_also_brings_the_prior_december`, ext `익월지급이면 전년도 12월 급여대장도` |
| 급여-C5-05 | 익월지급, 일용직을 급여 귀속월에 맞춰 신고 | 전년 12월~5월·6~11월로 묶고 12월은 따로. 전년 12월 일용직이 위하고에 없으면 없음으로 넣고, 못 받으면 확인 전까지 상반기 마감이 막힘 | 같음 | 파일·창 | `daily_pay_can_follow_the_salary_months_with_last_december_in_the_first_half`, `the_first_half_waits_for_last_december_daily_pay_and_the_next_year_inherits_it`, ext `급여 귀속월에 맞추는 업체는` |
| 급여-C5-06 | 월별 신고이면서 익월지급 | 달별 급여는 그대로, 퇴사월만 정산월보다 한 달 앞. 전년 12월 대장은 요구하지 않음 | 같음 | 파일·창 | `monthly_filing_with_next_month_pay_moves_only_the_leavers`, `monthly_filing_can_choose_next_month_pay`, ext `월별 익월지급은` |
| 급여-C5-12 | 마감한 뒤 귀속월과 다른 달에 지급한 사업·기타소득이 들어와 반기 계의 경계가 바뀜 | 월별 신고이거나 마감한 계의 금액이 그대로면 통과. 마감한 계에서 빠지거나 새로 들 금액이 있으면 막힘 | 같음 | 창 | `income_paid_in_a_later_month_is_accepted_after_a_close_unless_it_changes_the_closed_half` |
| 급여-C5-07 | 같은 귀속월 정기신고가 지급월별로 둘 | 더해서 한 번 대조. 반기로 보지 않음 | 같음 | 창 | `split_returns_of_one_month_are_added_before_comparing`, ext `같은 귀속월을 두 달에 걸쳐` |
| 급여-C5-08 | 인정상여 등으로 연말정산을 다시 한 사람 | 기납부세액으로 확인될 때만 첫 정산분을 더해 비교. 아니면 다름으로 두고 알림 | 같음 | 창 | `a_person_settled_again_adds_the_first_settlement_only_when_the_prepaid_tax_proves_it` |
| 급여-C5-09 | 다시 정산한 추가 세금이나 올해 급여대장에 없는 사람의 환급이 원장에 있음 | 금액이 1원까지 같으면 맞음으로 보고 안내. 아니면 다름 | 같음 | 창 | `tax_collected_after_settling_again_is_not_april_pay_only_when_proven_to_the_won`, `a_year_end_refund_of_someone_missing_from_this_years_payroll_explains_the_gap` |
| 급여-C5-10 | 원장에 인정상여라고 적은 예수 전표가 있음 | 급여대장에 없으면 비교하지 않고 금액을 안내. 급여대장에 들어 있으면 함께 비교 | 같음 | 창 | `tax_entered_as_recognized_bonus_is_told_apart_from_pay` |
| 급여-C5-11 | 익월지급 업체에서 퇴사한 달에 바로 정산한 사람 | 급여대장이 정산한 달까지 있으면 그 달을 퇴사월로 봄. 아니면 한 달 앞, 둘 다 아니면 미확정 | 같음 | 창 | `a_leaver_settled_in_the_month_of_leaving_is_not_moved_when_payroll_lists_that_month` |
| 급여-C5-03 | 전년 장부 없음·삭제 | 재조회 안내(전년 원천 다시 넣기), 마감된 이월은 유지 | 같음 | 창 | `audit_missing_previous_book_requires_verification_before_using_carry`, `removing_source_book_does_not_change_closed_carry` |
| 급여-C6-01 | 서버 응답의 합계 키 없음·null, 사원 교체·중복 | 재조회 안내(그 달 미반영). 0원·순서 변경은 통과 | 같음 | 로그 | ext `서버 급여: 필수 합계 누락` |
| 급여-C6-02 | 연말정산 세목 상세와 합계 다름 | 막힘 | 같음 | 창 | `audit_mismatched_annual_settlement_total_rejects_source` |
| 급여-C6-03 | 사업·기타소득 파일에 연간소득계 줄이 없음 | 집계하되 결과 안내에 확인 사항(건수·합계). 일용직은 원래 합계 줄이 없어 안내 없음 | 같음 | 파일 | `income_file_without_its_total_line_asks_for_a_check` |
| 급여-C6-04 | 저장된 신고서의 목록·총합계(A99) 금액이 없거나 null·빈칸, 같은 신고서 안에 같은 코드가 두 번 | 막힘. 숫자 0과 상세 빈칸은 통과(위하고는 0원을 숫자 0으로 보냄, 2026-12-29 1곳 4건 확인) | 같음 | 로그 | ext `급여 신고서: 총합계 금액이 없거나` |
| 급여-C6-05 | 월별 예수 전표 없이 연말정산·퇴직·이자배당 세금만 있는 원장, 그 일부만 있는 원장, 장부에 자료가 없는 연간 세금 | 있는 칸은 비교, 없는 칸은 `원장 없음`(0원으로 비교 안 함), 장부에 없으면 `확인할 것` | 같음 | 창 | `yearly_taxes_are_compared_even_without_monthly_postings` |
| 급여-C7-01 | 지급일이 일련번호·날짜 글자 | 같은 날짜 | 같음 | 파일 | `pay_dates` |
| 급여-C7-02 | 귀속년월이 날짜형 칸(일련번호, 1904 기준 포함) | 같은 연월 | 같음 | 파일 | `year_months_from_date_cells`(함수만). 시험 없음: 급여대장 파일 |
| 급여-C8-01 | 지원 원천 시트가 둘인 파일 | 막힘 | 같음 | 창 | `a_file_with_two_source_sheets_is_refused_and_keeps_the_book` |
| 급여-C9-01 | 대기 파일을 넣기 전에 교체 | 막힘, 장부 안 바뀜 | 같음 | 창 | `changed_queued_source_never_updates_the_book_after_confirmation` |
| 급여-C9-02 | 다른 창이 장부 변경·재생성 | 막힘 | 같음 | 창 | `audit_other_window_changed_the_book_so_output_is_not_current`, `audit_recreated_book_does_not_accept_previous_review` |
| 급여-C4-07 | 받기 진행 중 끝났다는 말 없이 다음 달로 넘어감, 일부만 도착 | 그 달을 빨간 `확인`으로 보이고, 다 들어오기 전에는 저장 단추를 파랗게 하지 않음 | 같음 | 창 | `the_month_table_follows_the_receiving_steps`, `after_everything_arrived_the_result_comes_first_until_the_book_changes` |
| 급여-C9-03 | 받은 자료를 반영하지 않음 | 기존 장부 유지 | 같음 | 창 | `download_checks_annual_type_employer_and_year_before_replacing`. 시험 없음: 원천 파일 보존 |
| 급여-이자-01 | 이자배당소득 합계 줄이 상세와 다름, 귀속월이 지급일보다 늦음, 거주 구분이 빔 | 막힘 | 같음 | 창 | `a_file_whose_total_disagrees_is_refused` |
| 급여-이자-02 | 모르는 소득구분 코드, 법인인지 모르는 소득자 | 짐작하지 않고 확인 사항으로 알림 | 같음 | 파일 | `an_unknown_income_code_is_reported_instead_of_guessed`, `the_corporate_tax_total_settles_unclear_recipients` |
| 급여-이자-03 | 비거주만 있음, 비거주 조회만 막힘, 거주·비거주 파일을 따로 또는 겹쳐 넣음 | 비거주를 빠뜨리거나 두 번 더하지 않음 | 같음 | 파일·창 | ext `이자배당소득`, ext `기타·이자배당소득 화면 방식`, `files_received_from_the_screen_keep_residents_and_nonresidents_apart` |
| 급여-기타-01 | 기타소득이 거주만·비거주만·둘 다 있음, 비거주 조회만 막힘 | 둘을 더하고 비거주자 건수·금액·소득구분을 확인 사항으로 알림. 한쪽이 막히면 화면 방식으로 받음 | 같음 | 파일·로그 | ext `기타소득: 거주만`, ext `기타·이자배당소득 화면 방식`, `nonresidents_in_the_helper_file_are_added_and_reported` |
| 급여-기타-02 | 기타소득 거주·비거주 파일을 함께, 겹쳐, 또는 한쪽만 손으로 넣음 | 두 번 더하지 않음. 겹치면 막힘, 한쪽만이면 그 파일로 바꾸고 확인 사항으로 알림 | 같음 | 파일·창 | `files_received_from_the_screen_are_added_together_once` |
| 급여-기타-03 | 기타소득에 법인 소득자가 있음 | 세액 합계가 상세와 같으면 통과, 다르면 막힘. 실제 위하고 응답은 `미확인` | 같음 | 창 | ext `기타소득: 거주만`, `a_corporate_recipient_passes_only_when_the_tax_total_covers_it` |
| 급여-이자-04 | 이자배당 유형이 없던 때의 장부 | 열리고 이자배당만 미입력 | 같음 | 창 | `books_saved_before_interest_was_added_still_open` |
| 급여-대조-01 | 신고서 PDF: 정상, 인원만 다름, 금액 다름, 못 읽는 칸, 장부에 없는 자료, 수정신고서 | 같음 / 같음 / 차이 / 비교 불가 / 비교 불가 / 고친 금액을 정정값과 비교. 장부는 그대로 | 같음 | 창 | `the_return_window_compares_without_touching_the_book_or_the_checkbox`, `a_deferred_half_matches_the_return_and_people_never_count_as_a_difference`, `unknown_values_are_never_shown_as_equal`, `an_amended_return_gives_the_corrected_line_and_never_a_neighbour_or_the_first_amount`, `a_first_return_is_checked_against_the_filed_values_and_an_amended_one_against_the_corrected` |
| 급여-대조-02 | 다른 업체·연도·매월/반기·기간, 매월·반기 표시나 줄을 알아볼 수 없음, 다른 서식 | 이유를 알리고 대조하지 않음 | 같음 | 창 | `another_cycle_or_year_is_not_compared`, `unclear_returns_are_refused`, `shipped_withholding_worker_refuses_another_form` |
| 급여-대조-04 | 위하고에서 신고서 가져오기: 정기·수정, 다음 해에 낸 것, 과거데이터, 없음, 본표와 목록이 다름, 다른 업체, 장부를 바꿈 | 가장 나중 것부터 보임 / 고름 / 가져옴 / 없다고 알림 / 막힘 / 막힘 / 창을 닫고 멈춤 | 같음 | 창·파일 | `saved_returns_come_from_wehago_and_the_latest_is_shown_first`, `saved_returns_are_read_whole_or_not_at_all`, ext `급여 신고서:` |
| 급여-대조-03 | 전년도 연말정산현황: 정상, 총계 다름, 다른 연도, 마감 뒤, 못 받음(옛 도우미 포함) | D1과 대조에 씀 / 막힘 / 막힘 / 막힘 / 나머지만 반영하고 알림 | 같음 | 창·파일 | `the_year_end_report_is_kept_once_and_fills_the_result_cell`, `last_years_settlement_comes_with_the_leavers_and_never_blocks_them`, ext `전년도 연말정산현황은` |
| 급여-대조-04 | 여러 달 한번에 마감: 모두 같음, 하나라도 마감 못 함, 다름·신고서 없음·수정신고만 있음, 옛 확인 결과 | 고른 달만 마감 / 모두 막힘 / 고를 수 없음 / 막힘 | 같음 | 창·파일 | `months_that_match_their_return_close_together`, `a_month_that_cannot_close_keeps_every_chosen_month_open`, `several_months_close_together_or_not_at_all` |

## 부가세 — `crates/vat`, `vat_tab`, 확장 부가세 받기

| ID | 입력 | 현재 | 목표 | 위치 | 시험 |
|---|---|---|---|---|---|
| 부가세-C1-01 | 받는 중 앱에서 업체 변경 | 완료 결과 적용 안 함 | 같음 | 창 | `completed_download_uses_only_the_approved_company_settings`(앱 선택 변경만), `no_local_company_means_no_direct_download` |
| 부가세-C1-02 | 위하고 상호와 Taxass 업체 이름 다름 | 받기 전 사용자 확인 | 같음 | 창 | 시험 없음 |
| 부가세-C1-03 | 인사 메인화면, 제목의 기수와 같은 기간이 화면 칸·주소에 없음 | 막힘 | 같음 | 로그 | ext `부가세: 연도만 표시하는 인사 탭`, ext `거래처원장·부가세: 주소의 기수와 제목의 기수가` |
| 부가세-C1-04 | 수동 파일 머리말의 회사명이 선택 업체와 다름 | 명시적 상호가 다르거나 양쪽 법인·본지점 표기가 충돌하면 기간과 함께 한 번 확인. 회사명 없음·공백·한쪽 표기 생략은 추가 확인 없음 | 같음 | 창·파일 | `manual_company_mismatch_shares_one_confirmation_with_period_and_records_it`, `manual_company_only_compares_labeled_data_headers_and_legal_name_variants`, `manual_company_uses_explicit_header_fields_and_requires_confirmation_for_conflicting_qualifiers` |
| 부가세-C2-01 | 서버 실패 | 막힘, 파일 없음 | 같음 | 로그 | ext `부가세 매입매출장을 받다 서버가 막히면` |
| 부가세-C2-02 | 받은 거래의 건수·금액이 위하고 월계와 다름, 월계 줄이 없거나 모양이 바뀜 | 파일은 반영하고 빨간 경고(맞다고 하지 않음) | 같음 | 로그 | ext `부가세: 받은 거래의 건수·금액을 위하고 월계와`, ext `부가세: 월계와 다르면` |
| 부가세-C2-03 | 복수거래 매입이 있는데 분개장을 받지 못함 | 매입매출장은 반영하고 그 건만 미분류, 빨간 경고 | 같음 | 로그·파일 | ext `부가세 복수거래: 있는 날짜만` |
| 부가세-C2-04 | 옛 도우미가 받은 매입매출장(복수거래 계정 열 없음)에 복수거래가 있음 | 반영하고 빨간 경고(건수) | 같음 | 로그 | `compound_purchase_from_an_old_helper_is_reported` |
| 부가세-C4-01 | 수동 조회기간이 과세기간보다 짧음, 서로 다른 기간 둘, 시작이 끝보다 늦음 | 막힘. 같은 기간 반복은 통과 | 같음 | 창 | `manual_period_compares_full_days_and_only_the_transaction_sheet_heading` |
| 부가세-C4-02 | 기간 이름표는 있으나 날짜를 못 읽음, 머리말 없음 | 사용자 확인(출처·기간마다 한 번, 검산 시트에 기록) | 같음 | 창·파일 | `unreadable_manual_heading_requires_one_confirmation_for_the_same_source_and_period`, `manual_ledger_without_a_period_heading_asks_once_before_saving` |
| 부가세-C4-03 | 과세기간 안 무거래 달 | 수동은 사용자 확인, 직접 받기는 정보 줄 | 같음 | 창·파일 | `manual_missing_month_does_not_export_without_consent`, `each_filing_period_flags_a_month_with_no_purchase_or_sale_without_failing_amount_checks` |
| 부가세-C4-04 | 수동 원장의 거래일이 머리말 조회기간 밖(앞뒤 하루, 다른 연도) | 막힘(건수·행·날짜 안내, 확인으로 넘길 수 없음). 조회기간 안이면 다른 과세기간 거래가 있어도 통과. 직접 받기는 확장이 막음 | 같음 | 창 | `a_row_outside_the_heading_range_blocks_the_export` |
| 부가세-C4-05 | 직접 받기의 처음 응답이나 과거데이터 응답에 요청한 날짜 밖 거래 | 막힘, 파일 안 넘김(월계가 맞아도) | 같음 | 로그 | ext `부가세: 처음 받은 거래도` |
| 부가세-C5-01 | 연도를 넘는 기수 | 기간마다 원본과 같은 검산 결과(통과·실패가 섞임) | 같음 | 파일 | 사례 `연도넘김-전자없음`, ext `9월말 법인은 기수 시작 연도` |
| 부가세-C6-01 | 응답 금액 키 없음·null, 공급가액+세액≠합계 | 막힘, 파일 안 넘김 | 같음 | 로그 | ext `부가세: 공급가액·세액·합계 누락` |
| 부가세-C6-02 | 수동 필수 열 없음, 금액·날짜 오류 | 막힘 | 같음 | 창 | 사례 `오류-열없음`·`오류-금액`·`오류-날짜없음`·`오류-날짜형식` |
| 부가세-C6-03 | 세목 사용 업체의 5자리 계정 | 5자리 개별 규칙 먼저, 없으면 앞 3자리 계정 | 같음 | 파일 | `detailed_asset_account_keeps_source_code_and_specific_override` |
| 부가세-C6-04 | 55.수입 행의 공급가액+부가세≠합계 | 막힘(파일 전체) | 미정(`미확인`, HANDOFF 6) | 창 | 시험 없음 |
| 부가세-C6-05 | 카드공제가 연 1,000만원을 넘음, 앞선 신고에서 이미 공제받음 | 한도에서 이미 받은 금액을 뺀 만큼만 공제 | 같음 | 파일 | `card_credit_stops_at_the_annual_limit_minus_what_was_already_taken`, `workbook_saved_before_the_limit_is_read_with_its_own_formula` |
| 부가세-C6-06 | 복수거래 전표의 합이 공급가액과 다름, 매입매출장에 없는 손입력 줄이 섞임, 똑같은 전표 둘 | 정확히 맞을 때만 나누고 아니면 후보를 적어 미분류 | 같음 | 파일 | ext `부가세 복수거래: 같은 번호의 분개에서`, `compound_purchase_counts_once_on_the_largest_account_and_divides_amounts`, `compound_accounts_must_add_up_to_the_supply_amount` |
| 부가세-C6-07 | 카드·현금 매입의 계정별 구분, 예전 모양으로 저장한 결과의 신고서 검토 | 금액은 예전 모양과 같고 의제만 카면·현면 원재료만큼 늘어남. 예전 결과는 그때 틀로 읽음 | 같음 | 파일 | `new_form_keeps_every_amount_of_the_original_form`, `unchanged_taxass_exports_reopen_without_excel_for_every_industry` |
| 부가세-C6-08 | 전표일자에 `계`가 든 글자(`계약일 미정`), 유형·계정이 있는 줄의 `합계` | 날짜 오류로 막힘. 유형·계정이 없는 월계·누계·합계 줄과 반복 머리말만 건너뜀 | 같음 | 창 | `a_date_mentioning_a_total_word_is_an_error_not_a_total_row` |
| 부가세-C7-01 | 수동 파일 날짜가 엑셀 날짜형 | 같은 날짜 | 같음 | 파일 | `every_case_matches_original_outcome`(사례 원장의 날짜 칸이 날짜형, 출력 날짜까지 비교) |
| 부가세-C8-01 | 필수 열을 갖춘 원장 시트 둘 | 막힘 | 같음 | 창 | 사례 `오류-원장두개` |
| 부가세-C9-01 | 처리 뒤 같은 경로 파일 교체 | 저장·기간 변경 막힘 | 같음 | 창 | `same_path_replaced_workbook_cannot_export_or_change_period` |
| 부가세-C9-02 | 결과 뒤 업체 설정 파일 손상 | 막힘 | 같음 | 창 | `unreadable_settings_do_not_allow_export_of_cached_result` |
| 부가세-C9-03 | 신고서 대조 창(`PDF로 대조`)에 엑셀·PDF를 끌어다 놓음(함께, 하나씩, 다른 형식) | 두 파일이 모이면 바로 읽고, 다른 형식은 빨간 안내 | 같음 | 창 | `files_dropped_on_the_open_dialog_are_compared` |
| 부가세-C10-01 | 위하고 월계와 다르거나 맞춰 보지 못한 매입매출장으로 처리한 뒤 과세기간을 바꾸거나 저장하거나 다시 처리 | 화면 경고가 다시 받거나 다른 파일을 고를 때까지 남고, 결과 엑셀 검산 시트 첫 줄에 `확인 필요`로 남음 | 같음 | 파일·창 | `unmatched_totals_stay_on_screen_and_in_the_saved_workbook` |
| 부가세-C10-02 | 금액은 모두 같지만 결과 엑셀의 `검산`에 `확인 필요`가 남은 자료로 신고서 대조 | `비교한 금액은 모두 같습니다`와 확인할 항목을 따로 보임. 검산이 끝난 것처럼 적지 않음 | 같음 | 창 | `equal_amounts_do_not_hide_a_source_that_still_needs_checking`, `checks_left_open_in_the_workbook_reach_the_review` |
| 부가세-신고-01 | 신고서: 다른 업체 | 막힘 | 같음 | 창 | `wrong_company_blocks_even_when_all_amounts_match`, `shipped_worker_accepts_real_files_and_rejects_wrong_company` |
| 부가세-신고-02 | 신고서: 다른 기간, 예정·확정 체크 없음, 회전 | 막힘 | 같음 | 창 | `wrong_period_unchecked_kind_and_rotation_are_blocked` |
| 부가세-신고-03 | 신고서: 본지 중복, 글자 없음 | 막힘 | 같음 | 창 | `duplicate_body_and_missing_text_are_blocked` |
| 부가세-신고-05 | 위하고에서 신고서 가져오기: 정기·수정 차수, 과거데이터, 없음, 기간이 다름, 칸이 없음, 녹색 칸을 채운 엑셀을 놓음 | 가장 나중 것부터 보임 / 가져옴 / 없다고 알림 / 막힘 / 비교 불가 / 그 값으로 비교(다른 업체·기간이면 막힘) | 같음 | 창·파일 | `saved_returns_are_compared_with_the_result_on_screen`, `wehago_cells_compare_like_the_printed_return`, `a_missing_or_unreadable_cell_is_never_zero`, `shipped_filed_worker_needs_the_same_company_and_period`, ext `부가세 신고서:` |
| 부가세-신고-04 | 신고서: 위하고에서 인쇄한 PDF(글자마다 따로 그림, 상호 뒤에 대표자 이름) | 홈택스 PDF와 같은 값. 대표자 이름이 신고서의 대표자와 다르거나 모르는 개정 서식이면 막힘 | 같음 | 창 | `wehago_style_print_reads_the_same_return`, `separate_text_objects_join_only_when_the_whole_page_is_painted_that_way`, `a_narrow_next_column_is_not_the_table_edge`, `only_the_printed_representative_may_follow_the_business_name` |

## 거래처 원장 — `crates/ledger`, `ledger_tab`, 확장 원장 받기

| ID | 입력 | 현재 | 목표 | 위치 | 시험 |
|---|---|---|---|---|---|
| 원장-C1-01 | 데이터 탭이나 반복 머리말의 회사가 다름 | 막힘 | 같음 | 창 | `refuses_mixed_companies_in_either_data_workbook`, `different_companies_in_first_or_repeated_page_headers_block_both_workbooks` |
| 원장-C1-02 | 한 탭만 회사명 없음 | 미리보기만, 출력은 사용자 확인 | 같음 | 창 | `unlabeled_tab_can_be_previewed_but_not_output_without_confirmation`, `approval_is_bound_to_the_original_pair_even_after_a_save_dialog` |
| 원장-C1-03 | 두 파일 모두 회사 근거 없음 | 막힘 | 같음 | 창 | `a_cover_is_neither_a_data_company_nor_a_confirmation_requirement` |
| 원장-C1-04 | 앱이 정한 업체코드·기수·조회기간과 다름 | 막힘 | 같음 | 창·로그 | `selected_company_code_term_and_range_must_match_both_files`, ext `거래처원장: Taxass에서 정한 업체와 기수가`, ext `거래처원장: 같은 상호·기수라도` |
| 원장-C2-01 | 원장 응답 누락·다른 업체·금액 이상·서버 실패 | 막힘(파일 쌍 안 넘김) | 같음 | 로그 | ext `거래처원장: 누락·다른 업체` |
| 원장-C2-02 | 계정 고를 때 본 이월과 받은 이월 다름 | 재조회 안내(파일 안 넘김) | 같음 | 로그 | ext `거래처원장: 계정선택의 이월과` |
| 원장-C3-01 | 기중에 생긴 계정만 선택 | 통과(이월 빔) | 같음 | - | ext `거래처원장: 기중에 생긴 계정만` |
| 원장-C4-01 | 수동 원장 연중 일부 기간, 예전 초기이월 | 막힘 | 같음 | 창 | `manual_partial_period_or_different_openings_cannot_produce_balances`, `a_short_manual_range_needs_more_than_a_helper_looking_ledger` |
| 원장-C4-02 | 연초부터 중간 마감월까지 누적 원장 | 통과 | 같음 | 파일 | `year_to_date_keeps_opening_and_ignores_later_settlement` |
| 원장-C4-03 | 직접 받기 파일 엑셀 재입력(진행 중 기수, 짧은 첫 기수, 거래 없음) | 직접 받기와 같은 결과 | 같음 | 파일 | `print_export_and_direct_pair_give_identical_reviews`, `reopened_helper_fiscal_year_uses_last_posting_month_and_same_buckets`, `reopened_helper_short_first_term_uses_last_posting_month`, `reopened_helper_without_postings_uses_fiscal_end` |
| 원장-C4-04 | 직접 받기 모양인데 업체·기수·조회 범위 다름 / 구형 짧은 기수 | 막힘 / 재조회 안내 | 같음 | 창 | `reimported_helper_needs_matching_company_term_and_entire_query`, `only_legacy_short_helper_reimports_need_the_new_helper` |
| 원장-C4-05 | 초기이월 합계와 전기이월 차이 | 직접 받기는 비교 불가('거래처 없음' 한 줄), 수동은 막힘 | 같음 | 파일 | `partial_vendor_openings_leave_the_gap_as_one_line_without_a_vendor`, `manual_partial_period_or_different_openings_cannot_produce_balances` |
| 원장-C5-01 | 다른 연도 초기이월(합계 같음) | 막힘(직접·엑셀 모두) | 같음 | 창 | `direct_rejects_prior_year_openings_even_if_the_total_matches`, `names_both_years_when_the_files_disagree` |
| 원장-C5-02 | 9월말 기수 | 통과 | 같음 | 파일 | `direct_print_pair_keeps_fiscal_dates_accounts_and_closing_balances`, ext `거래처원장: 9월말 법인의 초기이월은` |
| 원장-C5-03 | 거래처별 이월이 틀렸으나 총액은 같음 | 통과(총액만 대조) | 미정(대조할 기준 없음) | - | 시험 없음 |
| 원장-C6-01 | 마지막 거래 행 날짜 없음 | 소계로 보지 않음 | 같음 | 파일 | `missing_date_on_last_posting_is_not_a_subtotal` |
| 원장-C6-02 | 시산표 반대 부호, 줄 없음, 0원 줄 | 비교 불가(불일치와 대조 못 함을 구분해 경고) | 같음 | 로그 | ext `거래처원장: 반대편 기말잔액은` |
| 원장-C7-01 | 원장 날짜 칸이 엑셀 날짜형 | 같은 날짜 | 같음 | 파일 | `excel_date_cells_give_the_same_postings_as_text_dates` |
| 원장-C8-01 | 안내 탭의 예시 기간, 데이터 탭끼리 기간 다름 | 자료 탭만 읽음 / 막힘 | 같음 | 창 | `direct_uses_corresponding_data_headers_not_an_example_tab`, `conflicting_declared_periods_name_both_data_tabs_and_ranges` |
| 원장-C9-01 | 확인 뒤 원천 교체, 저장 창 사이 교체 | 막힘 | 같음 | 창 | `confirm_in_preview_and_reject_an_overwritten_source`, `replacing_a_confirmed_input_while_choosing_a_filename_keeps_existing_output` |
| 원장-C10-01 | 시산표 불일치·미확인, 이월 차액 | 엑셀 첫 시트와 인쇄 머리에 남음(`[LED-D01]`) | 같음 | 파일 | `coverage_survives_selected_workbook_and_print`(라이브러리), ext `거래처원장: 합계잔액시산표와 잔액이 다르거나`(확장). 시험 없음: 확장 경고가 앱을 거쳐 결과 파일까지 |

## 카드매출 — `crates/cardsales`, `card_tab`

| ID | 입력 | 현재 | 목표 | 위치 | 시험 |
|---|---|---|---|---|---|
| 카드-C1-01 | 로그인 계정에 가맹점 그룹 둘 이상 | 막힘 | 같음 | 로그 | `picks_single_group_only` |
| 카드-C1-02 | 받는 중 계정·탭 변경 또는 회원 ID 소실 | 같은 연결·탭에서 처음과 각 구간의 끝(저장 전)에 가맹점 그룹과 회원 ID 대조(구간 도중 바뀌었다가 되돌아온 것은 못 봄). 불명·변경이면 해당 받기 보류, 기존 파일 보존 | 같음 | 로그·파일 | `changed_or_unidentified_batch_never_replaces_the_monthly_export`, ext `받기를 시작한 탭만 사용하고`, ext `끊긴 연결의 응답을`, ext `에고라이트도 같은 작업공간` |
| 카드-C2-01 | 로그인 화면·조회 화면 아님, 엑셀 대신 HTML | 막힘 | 같음 | 로그 | `empty_result_and_wrong_pages`, `checks_xls_magic` |
| 카드-C2-02 | 브라우저가 재워 둔 탭, 읽을 수 없는 탭 | 재워 둔 탭은 한 번만 다시 불러와 읽음. 읽을 수 없으면 새로고침 안내 | 같음 | 로그 | ext `카드매출: 재워 둔 탭은` |
| 카드-C2-03 | 로그인·연결 안내 문구가 바뀜 | 문제 종류로 가려 같은 화면을 보임 | 같음 | 창 | `login_and_connection_problems_carry_their_kind`, `a_login_problem_is_told_by_its_kind_not_its_words`. 시험 없음: 설치 안내 펼치기 |
| 카드-C2-04 | 정상 조회 화면에 보이지 않는 제한 문구·비밀번호 칸이 들어 있음 / 제한 문구만 있는 화면 | 요청한 기간의 조회 결과이면 통과 / 바로 멈추고 걸린 문구를 보임(크롬·엣지, 에고라이트) | 같음 | 로그 | ext `카드매출은 시작 시 접속하지 않고`, ext `카드매출: 에고라이트도 같은` |
| 카드-C2-05 | 여러 달을 한 번에 사이트 수집 | 계정 확인은 구간마다 한 번, 요청 사이는 3초씩 쉼. 거절되면 다시 시도하지 않음 | 같음 | 로그 | `changed_or_unidentified_batch_never_replaces_the_monthly_export`, ext `카드매출은 시작 시 접속하지 않고`, ext `카드매출: 에고라이트도 같은` |
| 카드-C3-01 | 무거래 문구가 표의 유일한 행 | 0건, 기존 파일 보존 | 같음 | 파일 | `empty_result_and_wrong_pages`, `empty_export_preserves_previous_file` |
| 카드-C3-02 | 무거래 문구와 거래 행이 함께 | 막힘 | 같음 | 로그 | `an_empty_notice_together_with_days_is_refused_in_either_order` |
| 카드-C3-03 | 재수집 때 전에 받은 거래가 사라짐 | 파일 이름에 `확인필요`, 화면에 날짜. 업로드 양식인 엑셀 안은 그대로 | 같음 | 창·파일 | `a_collection_that_lost_trades_is_marked_in_the_file_name_and_the_note_only` |
| 카드-C4-01 | 다른 달 행, 같은 날 중복 | 막힘 | 같음 | 로그 | `daily_query_rejects_another_month_or_duplicated_day` |
| 카드-C4-02 | 31일 달 | 빠짐·중복 없이 조회 | 같음 | 파일 | `month_with_31_purchase_days_has_no_unqueried_or_repeated_date`(조회 날짜만). 시험 없음: 최종 출력 |
| 카드-C4-03 | 다음 쪽이 남음 | 막힘 | 같음 | 로그 | `announced_next_page_is_not_a_complete_summary` |
| 카드-C4-04 | 일별 요약과 상세의 순액·매입일 다름 | 막힘 | 같음 | 로그 | `monthly_total_does_not_hide_wrong_purchase_days_or_daily_amounts`. 시험 없음: 순액은 같고 건수만 다름 |
| 카드-C4-05 | 이번 달이나 미래 달이 든 기간 | 어제까지만 받고 미래 달은 뺌. 파일 이름은 달만 적어 일부 기간 표시가 없음 | 같음(2026-12-22 사용자: 위하고에 넣을 때 중복이 걸러짐) | 파일 | `splits_range_into_months_and_clamps_to_latest`(날짜 자르기만). 시험 없음: 파일 이름·안내 |
| 카드-C4-06 | 저장된 거래의 매입일이 다른 달로 바뀐 채 전체 재수집 | 예전 매입일도 받을 기간에 있으면 두 구간을 함께 저장하고 예전 날짜는 `확인 필요`로 남김. 기간 밖이면 저장하지 않고 그 날짜까지 전체 재수집하라고 알림 | 같음 | 로그·파일 | `a_purchase_moved_to_an_earlier_month_is_saved_with_the_month_it_left` |
| 카드-C6-01 | 상세 열 없음 | 막힘 | 같음 | 로그 | `missing_column_is_an_error` |
| 카드-C6-02 | HTML 서식이 섞인 요약 표 | 날 안 빠뜨림 | 같음 | 로그 | `handles_html_formatting_without_silently_dropping_days`. 시험 없음: 읽은 날짜 값 |
| 카드-C6-03 | 수수료·지급금액 빈칸 또는 `-` | 필수 금액이 비거나 숫자가 아니면 행·열을 알리고 차단, 기존 출력 보존. 0·음수는 통과 | 같음 | 로그·파일 | `required_amounts_reject_blanks_and_non_numbers_by_source_row`, `invalid_detail_amount_preserves_previous_monthly_export` |
| 카드-C7-01 | 날짜형·글자 날짜, 지급예정일 빈칸·`-` | 같은 날짜 / 그 달 막힘 | 같음 | 파일 | `biff_date_cells_and_site_text_round_trip_to_final_xlsx`, `invalid_or_missing_dates_stop_transaction_import` |
| 카드-C7-02 | 글자·0 채움 숫자·일반 숫자·해석 불가 승인번호 | 글자는 유지, 숫자는 원본 0 채움일 때만 앞 0 보존. 일반 숫자는 자릿수 추정 안 함. 서식 불명이면 그 행 승인번호만 보류 | 같음 | 파일 | `biff_approval_formats_survive_export_without_inventing_digits` |
| 카드-C7-03 | 보류 행의 지급예정일 | `미확인`(HANDOFF 6) | 미정 | 파일 | 시험 없음 |
| 카드-C8-01 | 상세 엑셀에 자료 시트 둘 | 자료 표 둘은 차단. 자료와 안내는 순서와 무관하게 통과 | 같음 | 로그 | `detail_xls_accepts_guides_but_not_two_data_sheets` |
| 카드-C9-01 | 여러 달 수집이 중간에 멈춤 | 고른 첫 달부터 빠진 날 없이 저장된 달까지 엑셀로 바로 꺼내는 버튼을 보임(사이트 접속 없음). 첫 달부터 빠졌으면 버튼 없음 | 같음 | 창·파일 | `a_stopped_collection_offers_what_was_saved_until_the_choice_changes`, `interrupted_second_month_keeps_first_and_resumes_with_overlap` |
| 카드-C9-02 | 직접 받은 월별 상세 엑셀 합치기. 날이 겹치는 파일, 다른 엑셀 | 매입일 순서로 한 파일. 똑같은 날은 한 번만, 내용이 다르거나 같은 거래가 두 번이면 만들지 않고 알림. 다른 엑셀은 넣지 않음. 같은 파일을 다시 고르면 새로 읽어 바꾸고, 읽지 못하면 목록에서 뺌. 기존 파일 보존 | 같음 | 창·파일 | `months_join_in_purchase_order_and_a_repeated_day_counts_once`, `differing_days_and_a_purchase_listed_twice_write_nothing`, `only_site_details_are_read`. 시험 없음: 다른 업체 파일이 섞임(가리지 못함) |
| 카드-C9-03 | 직접 받은 기간별 입금내역 합치기. 건수·합계가 안 맞는 파일, 매입내역 엑셀 | 통장 업로드 양식 한 파일(입금일자·카드사·실입금, 출금액·잔액 공란). 표 위 건수·합계와 다르거나 다른 엑셀이면 넣지 않고 알림. 겹친 날은 카드-C9-02와 같음 | 같음 | 창·파일 | `deposits_become_the_bankbook_upload_form`, `deposits_that_disagree_with_their_totals_or_kind_are_refused` |
| 카드-C9-04 | 입금내역 사이트 수집. 화면과 엑셀이 다름, 달 끝에 계정이 바뀜, 목록이 아닌 응답 | 날마다 매출건수·입금합계를 맞추고 통장 양식으로 저장. 문제가 있으면 그 달에서 멈추고 앞 달까지는 꺼낼 수 있음 | 같음 | 로그·파일 | `payment_list_and_excel_follow_the_site_buttons`, `deposits_are_checked_by_day_and_finished_months_survive_a_stop` |

## 제로페이 — `crates/zeropay`, `zeropay_tab`

| ID | 입력 | 현재 | 목표 | 위치 | 시험 |
|---|---|---|---|---|---|
| 제로-C1-01 | 받는 중 가맹점 선택 변경 | 결과 무효 | 같음 | 로그 | zp `actual rows render for a new query and changing stores` |
| 제로-C1-02 | 신규·기존 등록의 첫 사용, 매장 불일치·별칭 | 사업장·매장이 하나씩뿐이면 묻지 않고 연결(`[ZERO-D03]`), 여럿이면 사용자가 처음 한 번 고르고, 목록을 못 읽으면 `확인 필요`. 이후 별칭 허용, 식별값 불일치는 차단 | 같음 | 창·로그 | `old_registration_needs_confirmation_and_keeps_the_portal_pair_after_reload`, zp `the only business and store connect without asking`, zp `several businesses or stores are listed for the user`, zp `an empty or unreadable store list`, zp `a confirmed portal pair`, zp `manual export requires` |
| 제로-C1-03 | 사업장·매장이 여럿인 첫 연결 | Taxass 화면에 매장 이름·사업자번호 목록이 뜨고 고르기 전에는 받기 단추가 꺼져 있음. 이름과 사업자번호가 같으면 관리번호도 보임. 취소하면 멈추고 `이어서 받기`로 다시 고름 | 같음 | 화면 | `several_stores_are_chosen_here_and_nothing_is_chosen_in_advance`. 시험 없음: 취소·이어서 받기(2026-12-23 가짜 매장을 끼워 확인) |
| 제로-C2-01 | 새 조회 실패 | 대기 | 같음 | 로그 | zp `failed new query leaves previous empty result` |
| 제로-C2-02 | 다른 기간 요청, 응답 전 다시 그림 | 대기 | 같음 | 로그 | zp `unrelated request with matching dates`, zp `a redraw before the response`, zp `redrawn rows do not enable download` |
| 제로-C2-03 | 응답 `COMMON_HEAD.ERROR`가 true | 대기 | 같음 | 로그 | zp `an empty reply to this period`, zp `redrawn rows do not enable download` |
| 제로-C2-04 | 로그인 HTML을 내려받음 | 막힘 | 같음 | 로그 | `does_not_treat_html_login_as_a_transaction_export` |
| 제로-C2-05 | `직접 다운로드`에서 실제 클릭으로 조회 | 그 조회를 확인하고 다운로드를 허용 | 같음 | 창·파일 | zp `manual export requires`. 시험 없음: 파일 저장까지 |
| 제로-C2-08 | `직접 다운로드`에서 조회한 결과가 0건 | 확인된 매장·기간으로 새로 누른 조회가 성공하고 빈 목록일 때만 `내역 없음`으로 완료. 빈 화면·실패·목록 없음·지난 조회·다른 매장은 대기 | 같음(실사이트 `미확인`) | 창 | zp `manual zero is confirmed only` |
| 제로-C2-06 | 서버 받기 실패(HTTP 오류, 오류 응답, JSON 아님) 또는 로그인 끊김, 앞 구간의 늦은 응답 | `확인 필요`에 이유, 로그인 끊김은 로그인 요청. 늦은 응답은 버림 | 같음 | 로그·창 | zp `a failed or expired direct request`, zp `a late reply to the previous period` |
| 제로-C2-07 | 서버 받기가 보내는 요청 | 목록·요약·거래 조회(`01`·`02`·`03`·`06`)만. 메모 저장(`04`)은 보내지 않음 | 같음 | 사이트 | zp `the direct request asks only`, zp `a payment arriving between` |
| 제로-C3-01 | 서버 응답 0건 | 연결한 사업장·매장이 이 로그인의 목록에 있고 요약도 0건일 때만 빈 달. 아니면 `확인 필요` | 같음 | 파일 | `a_wrong_store_answering_zero_rows_is_not_an_empty_period` |
| 제로-C3-02 | 받은 거래의 건수·금액이 사이트 요약과 다르거나 다른 매장·기간이 섞임 | `확인 필요`. 모르는 상태가 있으면 금액 합은 비교하지 않고 건수만 봄 | 같음 | 로그 | `rows_must_match_the_site_count_and_amount`, `a_reply_for_another_period_or_store_is_refused` |
| 제로-C3-03 | 서버 응답을 엑셀 열로 바꿈 | 포털이 만드는 엑셀과 같음 | 같음 | 파일 | `columns_match_the_portal_workbook`, `a_direct_reply_merges_like_the_portal_workbook` |
| 제로-C4-01 | 3개월 넘는 기간 | 구간마다 한 번 | 같음 | 파일 | `periods_cover_user_dates_once_with_three_month_limit` |
| 제로-C4-02 | 끊긴 작업 재개 | 끝난 구간 건너뜀 | 같음 | 파일 | `saved_job_resumes_only_unfinished_periods`(상태 복원만). 시험 없음: 재개 뒤 합친 결과 |
| 제로-C4-03 | 파일 조회기간·거래일이 요청 기간 밖 | 막힘 | 같음 | 로그 | `reads_portal_xls_and_rejects_the_wrong_export_period`, `checks_approval_and_use_dates`, `separates_export_columns_and_checks_transaction_dates` |
| 제로-C4-04 | 거르고 나니 거래 행 없음 | 막힘 | 같음 | 로그 | `rejects_missing_transactions_after_filtering`(유효 행이 전혀 없을 때만). 시험 없음: 일부 행만 빠짐 |
| 제로-C4-05 | 종료일이 미래인 기간(`현재월`·`올해`) | `조회 범위`에 미래 종료일까지 `다운로드 완료`·`내역 없음`. 나중에 이어 받아도 끝난 구간은 다시 조회하지 않음 | 같음(2026-12-22 사용자: 위하고에 넣을 때 중복이 걸러짐) | 파일 | 시험 없음(시트 표시는 2026-12-22 재현, 이어 받기는 코드로만) |
| 제로-C6-01 | 금액 칸이 숫자로 안 읽힘 | 필수 결제금액이 없거나 숫자가 아니면 차단. 0·음수는 통과 | 같음 | 로그·파일 | `required_payment_amount_is_numeric_or_export_is_refused` |
| 제로-C7-01 | 거래일 칸이 날짜형 | 같은 날짜 | 같음 | 파일 | `excel_date_cells_are_checked_and_merged_as_the_same_moment` |
| 제로-C8-01 | 결제내역 시트 둘, HTML 결제 표 둘 | 막힘, 이전 결과 보존 | 같음 | 로그 | `merge_does_not_lose_or_double_count_a_second_transaction_sheet`, `html_merge_requires_one_transaction_table_and_preserves_previous_output` |
| 제로-C8-02 | 같은 업체와 기간을 다시 받음, 여러 업체를 함께 받음, 상호에 `/` 같은 글자 | 앞 파일을 두고 ` (2)`, `첫 상호 외 N곳`, `_`로 바꿈 | 같음 | 파일 | `output_name_shows_the_period_and_the_shop`, `receiving_the_same_shop_and_period_again_keeps_the_earlier_file` |
| 제로-C9-01 | 받은 구간 파일을 같은 기간의 다른 파일로 교체 | 받은 파일과 다르면 합치지 않음. 지문 없는 옛 파일 구간만 다시 받음 | 같음 | 로그·파일 | `replaced_segment_with_same_period_cannot_overwrite_output`, `legacy_resume_requeues_only_files_without_receipts` |
| 제로-C10-01 | 결제상태 `환불` 행 | 빼고 조회 범위 시트에 건수 | 같음 | 파일 | `leaves_refund_rows_out_of_the_merged_sheet` |
| 제로-C10-02 | 결제상태가 `결제완료`도 `환불`도 아닌 행(부분환불, 빈칸, 상태 열 없음) | 금액을 그대로 남기고, 화면 빨간 줄과 조회 범위 시트에 상태별 건수를 `확인 필요`로 알림 | 같음(부분환불의 실제 표기와 금액 뜻은 `미확인`) | 파일·창 | `rows_neither_paid_nor_refunded_stay_and_are_reported`. 시험 없음: 작업 쪽이 붙이는 화면 문구(2026-12-23 배포용 빌드로 확인) |

## 건별산출 — `crates/cpc`, `cpc_tab`

파일만 읽으므로 받기·응답 입력(C1~C3)은 없다.

| ID | 입력 | 현재 | 목표 | 위치 | 시험 |
|---|---|---|---|---|---|
| 건별-01 | 글자 날짜 중 한 줄 오타 | 그 줄만 제외, 나머지 날짜 순서 유지 | 같음 | 로그 | `impossible_day_is_not_evidence_for_reversing_the_entire_file`, `detect_date_order_boundaries`(날짜 파서만). 시험 없음: 최종 출력 |
| 건별-02 | 날짜형 셀, 1904 기준, 일련번호, `YYYYMMDD` 숫자 | 같은 날짜 | 같음 | 파일 | `excel_date_respects_the_workbook_epoch`, `parse_date_from_serial`, `numeric_yyyymmdd_is_a_calendar_date`, `plain_serial_dates_follow_the_workbook_epoch`(1904 xlsx), `xls_epoch_record_is_read_from_the_workbook_part_only`(xls 레코드만). 시험 없음: 1904 xls·xlsb 파일 |
| 건별-03 | 금액 칸이 오류 셀 | 막힘, 결과 없음 | 같음 | 창 | `excel_error_is_not_a_confirmed_zero_amount`(`#VALUE!` 셀), `file_with_a_formula_error_in_the_original_amount_has_no_export`(`#DIV/0!` 파일) |
| 건별-04 | 배분 목표 0, 배분할 자료 없음, 원본 금액이 0·빈칸·글자인 날 | 모두 없으면 '데이터 없음'으로 끝. 일부 날짜만 그러면 그 날짜를 빼고 일수를 로그에 | 같음 | 로그 | `empty_and_zero_return_early`, `dates_without_an_original_amount_receive_nothing` |
| 건별-05 | 상한·하한 충돌 | 막힘 | 같음 | 창 | `conflicting_limits_are_rejected` |
| 건별-06 | 여러 연도 섞임, 날짜 못 읽는 행 | 최빈 연도만 남기고 제외 건수·제외율을 로그에 | 같음 | 로그 | `matches_original_end_to_end`(로그까지 비교), `mode_year_boundaries`. 시험 없음: 최빈 연도가 동률 |
| 건별-07 | 자료 시트 둘 | 자료 표 둘은 차단. 자료와 안내는 순서와 무관하게 통과 | 같음 | 창 | `only_one_data_sheet_is_used_regardless_of_guide_position` |
| 건별-08 | 저장 창이 열린 사이 원본 교체 | 저장 선택 후 원본이 바뀌면 기존 출력 보존·저장 차단 | 같음 | 창 | `replacing_source_while_save_dialog_is_open_preserves_existing_target` |
| 건별-09 | 금액 칸에 음수·소수·글자, 15자리 넘는 숫자 | 적은 글을 그대로 두고 빨갛게 보이며 실행을 막음. 쓰지 않는 칸은 보지 않음 | 같음 | 창 | `a_text_that_is_not_an_amount_blocks_the_run_only_where_it_is_used`, `amounts_stop_at_fifteen_digits` |

## 확장 공통 — `crates/payroll/extension`, `payroll_link`

| ID | 입력 | 현재 | 목표 | 위치 | 시험 |
|---|---|---|---|---|---|
| 확장-01 | 구버전 확장, 확인 번호 없는 명령 | 막힘, 다시 불러오기 안내 | 같음 | 창 | `an_outdated_extension_is_told_to_reload_once_and_cannot_start_a_fetch`, ext `확인 번호 없이 받기·구버전 명령` |
| 확장-02 | 다른 작업의 확인으로 시작 | 막힘 | 같음 | 로그 | ext `부가세 받기는 부가세 확인 뒤에만`(급여↔부가세만). 시험 없음: 원장·카드 |
| 확장-03 | 앱 연결 끊김, 대기 시간 초과 | 실패로 끝, 늦은 답 무시 | 같음 | 로그 | ext `앱 연결이 끊기면`, ext `앱 대기 시간 초과 후`, `timeout_cancels_only_the_waiting_request_and_allows_retry` |
| 확장-04 | 멈추기 | 다음 요청·화면 전환 없음, 늦은 파일 무시 | 같음 | 로그 | ext `Taxass의 멈추기는`, ext `서버에서 받는 중 멈추면`, `stopping_a_fetch_cancels_it_and_ignores_files_that_arrive_late` |
| 확장-05 | 5xx·연결 오류 / 4xx | 새 서명으로 재시도 / 재시도 안 함 | 같음 | 로그 | ext `서버 연결 오류·5xx는`(4xx는 401만). 시험 없음: 다른 4xx |
| 확장-06 | 일반 예/아니오 창이 떠 있음 | 키 안 보내고 멈춤 | 같음 | 로그 | ext `예/아니오 확인 창이 떠 있으면` |
| 확장-07 | 전월 복사 창 | `아니오`로 닫음, 닫을 단추 없으면 멈춤(`[EXT-D02]`) | 같음 | 로그 | ext `복사할지 묻는 창은` |
| 확장-08 | 다른 사이트 파일, 위하고의 엑셀 외 파일 | 건드리지 않음 | 같음 | - | ext `다른 사이트의 파일과` |
| 확장-09 | 사이트 접근 권한이 꺼짐 | 허용 화면을 한 번만 열고 권한 안내. 권한은 있고 탭이 없으면 탭 안내만 | 같음 | 로그·브라우저 | ext `위하고 탭이 안 보일 때` |
| 확장-10 | 확장이 만든 엑셀을 앱에 넘김: 정상, 앱이 저장 못 함, 옛 앱, 넘기는 중 멈춤 | 다운로드 없이 앱 폴더에 저장 / 다운로드로 받아 앱이 옮김 / 다운로드 / 저장 안 함 | 같음 | 파일 | ext `앱이 바로 받겠다고 하면`, `files_handed_over_during_a_run_are_saved_and_answered`, `handed_over_content_is_written_only_under_the_known_folders` |
| 확장-11 | 다운로드로 받은 원천: 끝까지 받음, 멈춤, 사용자가 둔 파일 | 앱 폴더로 옮김 / 이번에 받은 것만 지움 / 그대로 둠 | 같음 | 파일 | `received_files_leave_downloads_and_their_empty_folders_go_too`, `files_the_user_put_there_or_elsewhere_stay`, `a_file_that_cannot_move_keeps_its_path`, ext `받다가 멈추면` |
| 확장-12 | 앱 폴더에 받은 원천으로 만든 결과를 저장, 사용자가 그 폴더에 직접 저장한 뒤 앱을 다시 켬 | 저장 창은 다운로드 폴더에서 열림 / 받은 파일만 지우고 결과는 남김 | 같음 | 파일 | `saving_never_starts_in_the_folder_that_is_cleared`(원장), `a_result_saved_among_the_received_files_survives_the_next_start`. 시험 없음: 부가세 저장 창(2026-12-23 직접 확인) |
| 확장-13 | 결과 상태가 없음(예전 도우미), 모르는 값, 파일과 어긋남, 안내 문구만 바뀜 | 급여는 반영하지 않고 다시 받기, 원장은 초록 줄 없이 직접 확인 안내 / 문구만 바뀌면 결과 같음(`[EXT-D10]`). 급여대장은 상태가 없어도 달마다 확인한 것은 씀 | 같음 | 창 | `a_state_the_app_does_not_know_is_never_taken_as_received_or_empty`, `direct_receipt_chooses_nonzero_accounts_and_runs_the_existing_review`, ext `받은 결과는 문구가 아니라` |
| 확장-14 | 인사·회계 메인화면을 함께 열고 업체 확인·진단·자료 받기 | 급여는 인사, 부가세·원장은 회계 선택. 대상 종류가 중복되거나 확인한 탭이 바뀌면 중단 | 같음 | 창·로그 | ext `인사와 회계를 함께`, ext `부가세: 회계 메인화면에서`, ext `거래처원장: 두 계정`, `the_open_screen_says_what_can_be_received`, `mixed_tabs_only_report_problems_for_the_requested_task` |
| 확장-15 | 원장 받는 중 소식이 계속 옴, 160초 조용함, 10분 넘음 / 급여·부가세가 첫 답 없음, 시작 뒤 오래 조용함 | 계속 받음, 끊김으로 멈춤, 멈춤 / 멈춤, 계속 기다림(`[EXT-D11]`) | 같음 | 창 | `ledger_keeps_going_while_news_arrives_and_stops_when_it_ends`, `news_that_came_with_the_limit_is_not_thrown_away`, `no_answer_stops_every_screen_but_a_started_page_receive_has_no_quiet_limit` |

## 앱 공통 — `crates/app/src/update.rs`, `diagnose.rs`, `single.rs`

| ID | 입력 | 현재 | 목표 | 위치 | 시험 |
|---|---|---|---|---|---|
| 앱-업데이트-01 | 같거나 이전 커밋의 릴리스, 모양이 틀린 `update.json` | 권하지 않음 | 같음 | 창 | `only_a_well_formed_later_build_is_offered` |
| 앱-업데이트-02 | 받다가 끊김·취소, 크기나 SHA-256 다름 | 받은 파일을 지우고 쓰던 exe 유지 | 같음 | 창 | `a_damaged_or_cancelled_download_leaves_nothing` |
| 앱-업데이트-03 | 바꾼 새 버전을 실행할 수 없음(실행 요청이 실패) | 쓰던 버전으로 되돌림. 실행 파일이 아니면 Windows 안내 창을 닫은 뒤 되돌림 | 같음 | 창 | `a_failed_swap_puts_the_running_version_back`(가짜 파일). 시험 없음: 실제 exe(2026-12-23 재현) |
| 앱-업데이트-06 | 바꾼 새 버전이 창을 띄우기 전에 죽음(바로, 조금 뒤, 그래픽 방식을 바꿔 다시 켠 뒤), 백신이 새 파일을 치움 | 쓰던 버전으로 되돌려 다시 켜고 빨간 줄로 알림(`[APP-D05]`) | 같음 | 창 | `a_new_version_that_ends_before_its_window_is_replaced_by_the_old_one`. 시험 없음: 실제 exe(2026-12-23 가짜 배포 주소로 재현) |
| 앱-업데이트-07 | 바꾼 새 버전이 창 없이 1분 넘게 멈춤 | 되돌리지 않고 안내 창을 띄움. 새 버전을 끝내면 되돌림(`[APP-D05]`) | 같음 | 창 | `a_new_version_still_running_is_waited_for_and_not_replaced`. 시험 없음: 실제 exe(2026-12-23 가짜 배포 주소로 재현) |
| 앱-업데이트-04 | 받기·저장 중에 업데이트 | 버튼이 꺼지고 이유를 보임 | 같음 | 창 | 시험 없음 |
| 앱-업데이트-05 | 다시 켤 때 붙는 실행 인자 | 파일로 열지 않음 | 같음 | 창 | `the_restart_argument_is_not_opened_as_a_file` |
| 앱-실행-01 | Taxass를 켜 둔 채 또 실행(업데이트·그래픽 재시도로 다시 켜지는 경우 포함) | 켜진 창을 앞으로 가져오고 두 번째는 끝남. 다시 켜지는 실행은 앞 프로세스를 기다림 | 같음 | 창 | `a_second_window_is_refused_until_the_first_one_ends`(잠금만). 실제 exe 두 번 실행과 업데이트 뒤 다시 켜기는 직접 써 볼 것에 기록 |
| 앱-진단-01 | 도우미 없음·옛 버전·무응답, 권한 꺼짐, 탭 없음·여럿, 메인화면 아님, 급여·부가세 화면이 바뀜 | 막힌 단계마다 다른 할 일 | 같음 | 창 | `each_blocked_step_gets_its_own_advice`, `a_missing_tab_shows_how_much_the_helper_can_see` |
| 앱-진단-02 | 브라우저 여럿 중 하나만 준비됨 | 문제없음. 모두 안 되면 가장 가까운 것을 설명 | 같음 | 창 | `one_ready_browser_is_enough_and_otherwise_the_closest_one_is_explained` |
| 앱-진단-03 | 카드매출 통로 끊김, 재워 둔 탭, 읽을 수 없는 탭 | 통로와 읽을 수 없는 탭은 문제, 재워 둔 카드 탭은 문제 아님 | 같음 | 창 | `card_needs_its_own_pipe_and_ignores_wehago`, `a_tab_that_cannot_be_read_is_a_problem_and_a_sleeping_card_tab_is_not` |
| 앱-진단-04 | 진단 결과를 복사해 전달 | 업체명과 Windows 사용자 이름 없음 | 같음 | 창 | ext `연결 진단은 받는 중에도`, `copied_text_names_the_problem_without_the_windows_user` |
| 앱-알림-01 | 받기·처리·저장 실패, 기록에 문제 줄이 생김 | 창 대신 화면 위 빨간 줄이 다음 동작까지 남고 기록이 저절로 펴짐(`[APP-D04]`) | 같음 | 창 | `record_opens_itself_only_when_trouble_appears`, `problems_stay_on_screen_until_the_next_action`(건별산출), `a_problem_from_the_worker_is_red_and_guidance_is_not`(제로페이 화면). 시험 없음: 카드매출(2026-12-23 재현), 제로페이 작업 쪽이 붙이는 문제 표시(2026-12-23 배포용 빌드로 확인) |
| 앱-알림-02 | 결과 엑셀을 저장한 뒤 과세기간(부가세)이나 업체·금액·기간·품명 등(건별산출)을 바꿈 | 앞 결과의 저장 완료 줄이 사라짐 | 같음 | 창 | `unmatched_totals_stay_on_screen_and_in_the_saved_workbook`(부가세), `the_saved_line_goes_away_when_the_inputs_change`(건별산출) |

## 직접 써 볼 것

자동 시험으로는 실제 창·브라우저·다른 PC를 볼 수 없는 항목. 로그인과 업체 선택은 사용자가 한다. 확인하면 날짜와 버전을 적고, 관련 코드가 바뀌면 `기록 없음`으로 되돌린다.

| 할 일 | 맞는 결과 | 관련 행 | 확인 |
|---|---|---|---|
| 이전 버전이 있는 PC에서 `업데이트` | 새 버전으로 다시 켜지고 설정이 그대로 | 앱-업데이트-03 | 2026-12-23 v0.1.11 → v0.1.12 (업체 설정과 급여 장부가 그대로임. 켜지지 않을 때는 앱-업데이트-03·06·07로 재현) |
| 자료를 받는 중 업데이트 띠 보기 | 버튼이 꺼져 있음 | 앱-업데이트-04 | 2026-12-23 v0.1.11 (제로페이 받는 중 꺼지고 이유가 보임) |
| Taxass를 켜 둔 채 또 실행 | 두 번째는 끝나고 창은 하나 | 앱-실행-01 | 2026-12-23 v0.1.3 |
| 위하고에서 부가세와 거래처 원장 받기 | 받아지고 다운로드 폴더에 새 파일이 없음 | 확장-10 | 2026-12-23 `728cab7` 빌드(확장 0.11.19, 인사·회계 메인화면을 함께 열고 급여까지) |
| `신고서 대조`의 `PDF로 대조`에 엑셀과 PDF 끌어다 놓기 | 두 파일이 모이면 바로 대조 | 부가세-C9-03 | 기록 없음 |
| 받지 못하는 PC에서 연결 진단 | 실제 원인과 할 일이 맞음 | 앱-진단-01 | 2026-12-23 v0.1.15 (탭 없음은 맞았으나 원인인 다른 위하고 주소는 짚지 못함. 도우미 0.11.22가 그 주소도 봄) |
| 도우미의 사이트 액세스를 끄고 받기 | 허용 화면이 뜨고, 허용하면 받아짐 | 확장-09 | 기록 없음 |
| 오래 쓰지 않아 잠든 카드매출 탭으로 받기(한 번만) | 탭이 다시 열리고 받아짐 | 카드-C2-02 | 기록 없음 |
| 카드매출 받기(한 번만) | 앱의 건수와 엑셀이 같고 매출-수수료=지급금액 | 카드-C2-01 | 2026-12-23 v0.1.11 (깨어 있는 탭, 5개월), 2026-12-29 `00d94a6` 빌드 (5개월, 이어받기. 건수 합만 확인) |
| 사이트에서 직접 받은 월별 엑셀을 `엑셀 합치기`에 넣기 | 건수가 파일별 합과 같고 서식이 수집 결과와 같음 | 카드-C9-02 | 2026-12-29 다섯 달 확인(자동 수집 파일과 모든 칸이 같음) |
| 입금내역을 합친 파일을 통장 업로드에 올리기 | 모든 건이 날짜·금액 그대로 올라감 | 카드-C9-03 | 2026-12-29 사용자가 올려 확인 |
| 입금내역 사이트 수집(한 달만 한 번) | 사이트에서 직접 받은 엑셀과 건수·합계가 같음 | 카드-C9-04 | 2026-12-29 한 달 확인(날짜·카드사·금액이 줄마다 같음). 다섯 달도 직접 받아 합친 파일과 모든 칸이 같음 |
| 제로페이 첫 연결 뒤 받기, 다시 받기 | 매장이 하나면 묻지 않고, 여럿이면 처음 한 번만 물음. 엑셀이 원본과 같음 | 제로-C1-02, 제로-C1-03 | 2026-12-23 v0.1.12와 같은 코드의 배포 전 빌드 (매장이 하나인 업체만) |
| 제로페이 `직접 다운로드` | 직접 로그인해 조회하고 다운로드를 누르면 구간이 완료됨 | 제로-C2-05 | 아직 안 해 봄 |

## 고칠 것 (현재 ≠ 목표)

- 목표 미정: 부가세-C6-04, 원장-C5-03, 카드-C7-03
