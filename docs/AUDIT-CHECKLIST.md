# 점검 목록

병합 검수와 전체 점검에서 넣어 볼 입력과 기대 결과. 가짜 자료로만 돌린다(HANDOFF 2.1·2.4).

- 기대: **막힘**(저장·마감 안 됨), **확인**(사람이 한 번 확인한 뒤 진행, 확인 기록이 결과에 남음), **통과**(정상 대조군).
- 시험: 지금 이 동작을 지키는 시험. Rust는 함수 이름, `ext:`는 `crates/payroll/tests/extension.test.cjs`, `zp:`는 `crates/zeropay/tests/portal.test.cjs`의 시험 이름 앞부분, `사례:`는 `crates/vat/tests/fixtures/cases.json` 사례. **시험 없음**은 시험으로 옮길 것.
- 시험 칸은 `fe3934b` 기준. 시험을 추가·삭제하면 이 표도 고친다.

## 병합 검수 (바뀐 경로만)

1. diff에서 바뀐 함수가 받거나 읽는 입력을 적는다.
2. 아래 공통 C1~C10 중 그 입력에 해당하는 것을 모두 넣어 본다. 고친 경로뿐 아니라 같은 함수를 쓰는 다른 경로도 본다.
3. 새로 막은 입력마다 정상 대조군(같은 표의 통과 행)을 함께 돌린다. 새 차단이 정상 자료를 막으면 확인으로 낮출지 묻는다.
4. 새 시험이 그 입력을 실제로 넣고 결과 값까지 보는지 읽는다. 앞뒤가 같은지만 보는 시험은 둘 다 틀려도 통과한다.
5. 이 문서의 해당 행 시험 칸을 고친다. HANDOFF 3장 명령을 모두 통과시킨다.

## 전체 점검

1. HANDOFF 3장 명령과 부가세 원본 비교를 돌린다.
2. 기능 표의 모든 행을 돌린다. 시험이 있는 행은 시험 통과로 갈음하되 4번(병합 검수)처럼 시험이 그 입력을 넣는지 한 번 읽는다. 시험 없음 행은 직접 재현한다.
3. 최근에 바뀌지 않은 경로에도 C1~C10을 모두 넣는다. 놓친 결함은 주로 예전 경로에 새 입력 유형을 넣지 않아서 생겼다.
4. 표에 없는 입력으로 틀린 결과가 저장되면 행을 추가한다.
5. 실사이트·실자료로만 알 수 있는 것은 `미확인`으로 두고 사용자 승인 뒤 조회만 한다. 확인한 모양은 가짜 자료 시험으로 고정하고 시험 칸을 채운다. 결과는 HANDOFF 7장에 한 줄.

## 공통

| # | 입력 | 기대 |
|---|---|---|
| C1 | 업체 고정: 받는 중 앱의 업체·장부 변경, 사이트 탭의 업체·기수 변경, 같은 상호의 다른 업체코드, 다른 업체 파일 | 막힘 |
| C2 | 응답 실패·이전 화면: 요청 실패, 시간 초과, 늦게 온 예전 응답, 이전 조회 결과가 남은 화면, 로그인 화면이 온 경우 | 막힘 또는 확인. 자료 없음·완료로 보지 않음 |
| C3 | 빈 결과: 0건은 이번 요청의 성공 응답이나 사이트의 명시적 무거래 표시가 있을 때만 | 근거 없으면 확인 |
| C4 | 일부 기간: 요청보다 짧은 조회기간, 빠진 달·날, 요청 밖 날짜의 행, 다음 쪽이 남음, 이미 마감된 기간 | 막힘(진짜 무거래 달은 확인) |
| C5 | 연도 섞임: 다른 연도·기수의 이월이나 파일, 합계가 우연히 같은 경우 포함 | 막힘. 연도를 넘는 기수는 통과 |
| C6 | 빠진 칸: 필수 열·금액 키 없음, null, `#VALUE!` 같은 오류 셀 | 막힘(0으로 보지 않음). 0원·음수·쉼표 글자 숫자는 통과 |
| C7 | 날짜형 칸: 같은 날짜를 엑셀 날짜형, 서식 없는 일련번호, 글자로 | 같은 날짜로 읽거나 막힘. 일련번호 글자로 저장하지 않음 |
| C8 | 표 여러 개: 자료 시트·표·탭 둘 이상, 안내 탭의 예시 기간, 탭마다 다른 회사 | 막힘 또는 확인 |
| C9 | 원천 바뀜: 처리 뒤 같은 경로 파일 교체, 저장 창이 열린 사이 교체, 다른 창의 장부 변경 | 저장·인쇄·마감 막힘 |
| C10 | 확인받은 예외(무거래 달, 기간 못 읽음, 시산표 불일치, 제외한 행) | 결과 파일에 남음 |

## 급여 — `crates/payroll`, `payroll_tab`, 확장 급여 받기

| 입력 | 기대 | 시험 |
|---|---|---|
| C1 결과가 오기 전 장부·업체 변경 | 늦은 결과 버림 | `late_result_is_ignored_after_book_change`, `new_site_does_not_inherit_last_company_state` |
| C1 다른 업체·연도·종류의 원천 | 막힘 | `download_checks_annual_type_employer_and_year_before_replacing` |
| C1 같은 상호 두 업체 | 업체코드 선택 | `duplicate_company_name_requires_choosing_the_code` |
| C1 확장 확인 뒤 탭·업체·기수 변경 | 막힘 | ext `확인만으로는 창 이동이나 다운로드가 없고` |
| C1 이름에 업체가 없는 일용직·사업·기타 파일을 손으로 넣음 | 확인(원천 연결 확인 창 경고, HANDOFF 6) | 시험 없음 |
| C2 화면 방식, 응답 없이 남은 빈 표 | 확인 | ext `화면의 빈 퇴직소득 표`, ext `조회 표를 못 찾은 경우와 빈 표를 구분` |
| C2 늦은 예전 완료, 다른 달 파일, 받는 중 새로고침 | 반영 안 함 | ext `이전 요청의 늦은 완료`, ext `다른 달의 급여대장을`, ext `받는 도중 새로고침` |
| C2 서버 길 막힘, 탭의 업체 정보 불일치 | 화면으로 받음 | ext `서버 길이 막히거나` |
| C3 월 구분 목록이 빔 | 그 달 지급 조회의 정상 응답까지 있어야 자료 없음 | ext `월 구분 목록` |
| C3 서버가 `pay_right` 빈 배열 | 0원 반영(알려진 한계) | 시험 없음 |
| C3 사원코드 빈 퇴직 행에 이름·금액 | 막힘(행 번호) | `audit_retirement_with_name_and_money_without_code_is_not_an_empty_period` |
| C3 확인된 빈 종류 | 재조회 안 함, 결과에서 뺌 | `retry_skips_what_was_confirmed_empty_after_the_download`, `income_confirmed_empty_stays_out_of_the_result` |
| C3 아무것도 못 받음 | 장부 유지, 재시도 | `nothing_received_keeps_the_book_and_offers_retry` |
| C4 일부 달만 도착 | 받은 것만 반영, 나머지만 재시도 | `partial_download_applies_what_arrived_and_retries_only_the_rest` |
| C4 빠진 달 | 0으로 안 봄. `빠진 달은 급여 없음` 체크만 0 | `partial_preview_never_counts_missing_as_zero_and_keeps_prior_separate`, `only_rows_with_unfilled_open_months_offer_the_no_data_check`, `missing_pay_needs_confirmation_and_manual_replacement_affects_one_month` |
| C4 중간 한 달만 서버 실패 | 받은 달 재조회 안 함 | ext `2월의 명시적 빈 응답 뒤` |
| C4 마감된 기간 | 받기에서 빠짐, 덮어쓰지 않음 | `a_closed_period_is_excluded_from_import_and_double_checked_on_receipt`, `annual_import_does_not_zero_unselected_or_overwrite_closed_rows` |
| C5 익월지급, 전년 12월 퇴사자 | 다음 해 마감까지 분류 유지(`[PAY-D02]`) | `audit_rollover_preserves_december_listed_leaver_through_next_close` |
| C5 익월지급인데 전년 12월 대장 없음 | 막힘 | `deferred_pay_needs_prior_december_and_semiannual_filing` |
| C5 전년 장부 없음·삭제 | 이월 사용 전 확인, 마감된 이월 유지 | `audit_missing_previous_book_requires_verification_before_using_carry`, `removing_source_book_does_not_change_closed_carry` |
| C6 서버 응답의 합계 키 없음·null, 사원 교체·중복 | 확인. 0원·순서 변경은 통과 | ext `서버 급여: 필수 합계 누락` |
| C6 연말정산 세목 상세와 합계 다름 | 막힘 | `audit_mismatched_annual_settlement_total_rejects_source` |
| C8 지원 원천 시트가 둘인 파일 | 막힘 | 시험 없음 |
| C9 대기 파일을 넣기 전에 교체 | 장부 안 바뀜 | `changed_queued_source_never_updates_the_book_after_confirmation` |
| C9 다른 창이 장부 변경·재생성 | 저장·인쇄·마감 막힘 | `audit_other_window_changed_the_book_so_output_is_not_current`, `audit_recreated_book_does_not_accept_previous_review` |

## 부가세 — `crates/vat`, `vat_tab`, 확장 부가세 받기

| 입력 | 기대 | 시험 |
|---|---|---|
| C1 받는 중 업체 변경, 완료 때 업체 다름 | 적용 안 함 | `completed_download_uses_only_the_approved_company_settings`, `no_local_company_means_no_direct_download` |
| C1 위하고 상호와 업체 이름 다름 | 확인 | 시험 없음 |
| C1 인사 메인화면(연도 제목), 주소와 제목의 기수 다름 | 막힘 | ext `부가세: 연도만 표시하는 인사 탭`, ext `거래처원장·부가세: 주소의 기수와 제목의 기수가` |
| C2 서버 실패 | 파일 없이 끝, 앱에 알림 | ext `부가세 매입매출장을 받다 서버가 막히면` |
| C4 수동 파일 조회기간이 과세기간보다 짧음, 기간 둘, 시작>끝 | 막힘 | `manual_period_compares_full_days_and_only_the_transaction_sheet_heading` |
| C4 조회기간 이름표는 있으나 날짜를 못 읽음, 머리말 없음 | 확인(출처·기간마다 한 번, 검산 시트에 기록) | `unreadable_manual_heading_requires_one_confirmation_for_the_same_source_and_period`, `manual_ledger_without_a_period_heading_asks_once_before_saving` |
| C4 과세기간 안 무거래 달 | 수동은 확인, 직접 받기는 정보 줄 | `manual_missing_month_does_not_export_without_consent`, `each_filing_period_flags_a_month_with_no_purchase_or_sale_without_failing_amount_checks` |
| C5 연도를 넘는 기수 | 통과 | ext `9월말 법인은 기수 시작 연도`, 사례: `연도넘김-전자없음` |
| C6 응답 금액 키 없음·null, 공급가액+세액≠합계 | 파일 넘기지 않음 | ext `부가세: 공급가액·세액·합계 누락` |
| C6 수동 파일 필수 열 없음, 금액·날짜 오류 | 막힘 | `every_case_matches_original_outcome` 사례: `오류-열없음`·`오류-금액`·`오류-날짜없음`·`오류-날짜형식` |
| C6 세목 사용 업체의 5자리 계정 | 앞 3자리 계정으로 분류 | `detailed_asset_account_keeps_source_code_and_specific_override` |
| C6 55.수입 행의 공급가액+부가세≠합계 | 미확인(HANDOFF 6) | 시험 없음 |
| C7 수동 파일 날짜가 엑셀 날짜형 | 같은 날짜 | 시험 없음(`dates`는 글자와 서식 없는 숫자만) |
| C8 필수 열을 갖춘 원장 시트 둘 | 막힘 | 사례: `오류-원장두개` |
| C9 처리 뒤 같은 경로 파일 교체 | 저장·기간 변경 막힘 | `same_path_replaced_workbook_cannot_export_or_change_period` |
| C9 결과 뒤 업체 설정 파일 손상 | 저장 막힘 | `unreadable_settings_do_not_allow_export_of_cached_result` |
| 신고서 대조: 다른 업체 신고서 | 막힘 | `wrong_company_blocks_even_when_all_amounts_match`, `shipped_worker_accepts_real_files_and_rejects_wrong_company` |

## 거래처 원장 — `crates/ledger`, `ledger_tab`, 확장 원장 받기

| 입력 | 기대 | 시험 |
|---|---|---|
| C1 데이터 탭이나 반복 머리말의 회사가 다름 | 막힘 | `refuses_mixed_companies_in_either_data_workbook`, `different_companies_in_first_or_repeated_page_headers_block_both_workbooks` |
| C1 회사명 없는 탭 | 미리보기만, 출력은 확인 | `unlabeled_tab_can_be_previewed_but_not_output_without_confirmation` |
| C1 앱이 정한 업체코드·기수·조회기간과 파일 다름 | 막힘 | `selected_company_code_term_and_range_must_match_both_files`, ext `거래처원장: Taxass에서 정한 업체와 기수가`, ext `거래처원장: 같은 상호·기수라도` |
| C2 원장 응답 누락·다른 업체·금액 이상·서버 실패 | 파일 쌍 넘기지 않음 | ext `거래처원장: 누락·다른 업체` |
| C2 계정 고를 때 본 이월과 받은 이월 다름 | 재조회 | ext `거래처원장: 계정선택의 이월과` |
| C3 기중에 생긴 계정만 선택 | 이월 비어도 통과 | ext `거래처원장: 기중에 생긴 계정만` |
| C4 수동 원장 연중 일부 기간, 예전 초기이월 | 막힘 | `manual_partial_period_or_different_openings_cannot_produce_balances`, `a_short_manual_range_needs_more_than_a_helper_looking_ledger` |
| C4 직접 받기 파일을 엑셀로 재입력(진행 중 기수, 짧은 첫 기수, 거래 없음) | 직접 받기와 같은 결과 | `print_export_and_direct_pair_give_identical_reviews`, `reopened_helper_fiscal_year_uses_last_posting_month_and_same_buckets`, `reopened_helper_short_first_term_uses_last_posting_month`, `reopened_helper_without_postings_uses_fiscal_end` |
| C4 직접 받기 모양인데 업체·기수·조회 범위 다름, 구형 짧은 기수 | 막힘(구형은 다시 받기 안내) | `reimported_helper_needs_matching_company_term_and_entire_query`, `only_legacy_short_helper_reimports_need_the_new_helper` |
| C4 초기이월 합계와 전기이월 차이 | 직접 받기만 '거래처 없음' 한 줄, 수동은 막힘 | `partial_vendor_openings_leave_the_gap_as_one_line_without_a_vendor`, `manual_partial_period_or_different_openings_cannot_produce_balances` |
| C5 다른 연도 초기이월(합계 같음) | 막힘(직접·엑셀 모두) | `direct_rejects_prior_year_openings_even_if_the_total_matches`, `names_both_years_when_the_files_disagree` |
| C5 9월말 기수 | 통과 | `direct_print_pair_keeps_fiscal_dates_accounts_and_closing_balances`, ext `거래처원장: 9월말 법인의 초기이월은` |
| C6 마지막 거래 행 날짜 없음 | 소계로 보지 않음 | `missing_date_on_last_posting_is_not_a_subtotal` |
| C6 시산표 반대 부호, 줄 없음, 0원 줄 | 불일치와 대조 못 함을 구분 | ext `거래처원장: 반대편 기말잔액은` |
| C7 원장 날짜 칸이 엑셀 날짜형 | 같은 날짜 | 시험 없음 |
| C8 안내 탭의 예시 기간, 데이터 탭끼리 기간 다름 | 자료 탭만 읽음, 다르면 막힘 | `direct_uses_corresponding_data_headers_not_an_example_tab`, `conflicting_declared_periods_name_both_data_tabs_and_ranges` |
| C9 확인 뒤 원천 교체, 저장 창 사이 교체 | 막힘 | `confirm_in_preview_and_reject_an_overwritten_source`, `replacing_a_confirmed_input_while_choosing_a_filename_keeps_existing_output` |
| C10 시산표 불일치·미확인, 이월 차액 | 엑셀 첫 시트와 인쇄 머리에 남음(`[LED-D01]`) | `coverage_survives_selected_workbook_and_print`, ext `거래처원장: 합계잔액시산표와 잔액이 다르거나` |

## 카드매출 — `crates/cardsales`, `card_tab`

| 입력 | 기대 | 시험 |
|---|---|---|
| C1 로그인 계정에 가맹점 그룹 둘 이상 | 막힘 | `picks_single_group_only` |
| C1 받는 중 브라우저 로그인 계정이 바뀜 | 막힘 | 시험 없음 |
| C2 로그인 화면·엉뚱한 쪽, 엑셀 대신 HTML | 막힘 | `empty_result_and_wrong_pages`, `checks_xls_magic` |
| C3 빈 달 | 표의 유일한 행이 알려진 무거래 문구일 때만 0건(HANDOFF 4.6), 기존 파일 보존 | `empty_result_and_wrong_pages`, `empty_export_preserves_previous_file` |
| C4 다른 달 행, 같은 날 중복, 31일 달 | 막힘 / 빠짐·중복 없음 | `daily_query_rejects_another_month_or_duplicated_day`, `month_with_31_purchase_days_has_no_unqueried_or_repeated_date` |
| C4 다음 쪽이 남음 | 막힘 | `announced_next_page_is_not_a_complete_summary` |
| C4 일별 요약과 상세의 건수·순액·매입일 다름 | 막힘 | `monthly_total_does_not_hide_wrong_purchase_days_or_daily_amounts` |
| C6 상세 열 없음, HTML 서식 섞인 요약 표 | 막힘 / 날 빠뜨리지 않음 | `missing_column_is_an_error`, `handles_html_formatting_without_silently_dropping_days` |
| C7 날짜형·글자 날짜, 지급예정일 빈칸·`-` | 같은 날짜 / 그 달 멈춤 | `biff_date_cells_and_site_text_round_trip_to_final_xlsx`, `invalid_or_missing_dates_stop_transaction_import` |
| C7 보류 행의 지급예정일 | 미확인(HANDOFF 6) | 시험 없음 |
| C8 상세 엑셀 시트 둘 | 막힘 | 시험 없음 |

## 제로페이 — `crates/zeropay`, `zeropay_tab`

| 입력 | 기대 | 시험 |
|---|---|---|
| C1 가맹점 선택 변경 | 결과 무효 | zp `actual rows render for a new query and changing stores` |
| C2 새 조회 실패, 다른 기간 요청, 응답 전 다시 그림, `ERROR` true | 대기 | zp `failed new query leaves previous empty result`, zp `redrawn rows do not enable download`, zp `a redraw before the response`, zp `unrelated request with matching dates` |
| C2 로그인 HTML을 내려받음 | 막힘 | `does_not_treat_html_login_as_a_transaction_export` |
| C3 이번 기간 요청의 성공 응답 `LIST` 0건 | 빈 달 | zp `an empty reply to this period` |
| C4 3개월 넘는 기간, 끊긴 작업 재개 | 구간마다 한 번, 끝난 구간 건너뜀 | `periods_cover_user_dates_once_with_three_month_limit`, `saved_job_resumes_only_unfinished_periods` |
| C4 파일 거래일이 요청 기간 밖 | 막힘 | `reads_portal_xls_and_rejects_the_wrong_export_period`, `checks_approval_and_use_dates`, `separates_export_columns_and_checks_transaction_dates` |
| C4 거르고 나니 거래 빠짐 | 막힘 | `rejects_missing_transactions_after_filtering` |
| C7 거래일 칸이 날짜형 | 같은 날짜 | 시험 없음 |
| C8 결제내역 시트 둘, HTML 결제 표 둘 | 막힘, 이전 결과 보존 | `merge_does_not_lose_or_double_count_a_second_transaction_sheet`, `html_merge_requires_one_transaction_table_and_preserves_previous_output` |
| C10 `환불` 행 | 빼고 조회 범위 시트에 건수 | `leaves_refund_rows_out_of_the_merged_sheet` |
| C10 부분환불 행 | 미확인 | 시험 없음 |

## 건별산출 — `crates/cpc`, `cpc_tab`

| 입력 | 기대 | 시험 |
|---|---|---|
| C7 글자 날짜 중 한 줄 오타 | 그 줄만 제외, 나머지 날짜 순서 유지 | `impossible_day_is_not_evidence_for_reversing_the_entire_file`, `detect_date_order_boundaries` |
| C7 날짜형, 일련번호, 1904 기준, `YYYYMMDD` 숫자 | 같은 날짜 | `excel_date_respects_the_workbook_epoch`, `parse_date_from_serial`, `numeric_yyyymmdd_is_a_calendar_date` |
| C6 금액 `#VALUE!` | 막힘, 결과 없음 | `excel_error_is_not_a_confirmed_zero_amount`, `file_with_a_formula_error_in_the_original_amount_has_no_export` |
| C6 금액 0, 상한 충돌 | 바로 끝 / 막힘 | `empty_and_zero_return_early`, `conflicting_limits_are_rejected` |
| C8 시트 둘 이상 | 막힘 | 시험 없음 |
| C9 저장 창이 열린 사이 원본 교체 | 저장 막힘 | 시험 없음 |

## 확장 공통 — `crates/payroll/extension`, `payroll_link`

| 입력 | 기대 | 시험 |
|---|---|---|
| 구버전 확장, 확인 번호 없는 명령 | 다시 불러오기 안내, 받지 않음 | `an_outdated_extension_is_told_to_reload_once_and_cannot_start_a_fetch`, ext `확인 번호 없이 받기·구버전 명령` |
| 다른 작업의 확인으로 시작 | 받지 않음 | ext `부가세 받기는 부가세 확인 뒤에만` |
| 앱 연결 끊김, 대기 시간 초과 | 실패로 끝, 늦은 답 무시 | ext `앱 연결이 끊기면`, ext `앱 대기 시간 초과 후`, `timeout_cancels_only_the_waiting_request_and_allows_retry` |
| 멈추기 | 다음 요청·화면 전환 없음, 늦은 파일 무시 | ext `Taxass의 멈추기는`, ext `서버에서 받는 중 멈추면`, `stopping_a_fetch_cancels_it_and_ignores_files_that_arrive_late` |
| 5xx·연결 오류, 4xx | 새 서명으로 재시도 / 재시도 안 함 | ext `서버 연결 오류·5xx는` |
| 예/아니오 창이 떠 있음 | 키 안 보내고 멈춤(`[EXT-D02]`) | ext `예/아니오 확인 창이 떠 있으면`, ext `복사할지 묻는 창은` |
| 다른 사이트 파일, 위하고의 엑셀 외 파일 | 건드리지 않음 | ext `다른 사이트의 파일과` |
