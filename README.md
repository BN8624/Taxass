# Taxass

급여·소득 집계(Payroll), 부가세 집계(Tally), 건별산출(cpc), 카드매출(card_sales), 제로페이(zeropay), 거래처 원장 대조(ledger)를 한 창에서 쓰는 Windows 데스크톱 앱(Rust, egui)입니다. 실행 파일 하나(`Taxass.exe`)로 동작하며 원본 파일은 PC 안에서만 처리합니다.

지금까지의 결정, 원본과 달라진 점, 작업 방식은 [`docs/HANDOFF.md`](docs/HANDOFF.md)에 있습니다.

로컬 급여 신고 장부의 입력·마감·정정 절차는 [급여 신고 검토 장부](docs/PAYROLL-FILING.md)를 참고하세요.

## 이식 현황

| 기능 | 원래 저장소 | 상태 |
|---|---|---|
| 건별산출 | [BN8624/cpc](https://github.com/BN8624/cpc) `건별_v5.0.html` | **완료**. 원본과 결과가 같음을 테스트로 확인 |
| 급여·소득 집계 | [BN8624/Payroll](https://github.com/BN8624/Payroll) `f3dadd1` | **완료**. 원본과 결과 엑셀이 셀 단위로 같음을 테스트로 확인 |
| 부가세 집계 | [BN8624/tally](https://github.com/BN8624/tally) `93509b1`(정본 v3.4) | **완료**. 원본과 결과 엑셀이 셀 단위로 같음을 테스트로 확인 |
| 거래처 원장 대조 | [BN8624/ledger](https://github.com/BN8624/ledger) `4d5dcea`(v0.1.10) | **완료**. 계산·엑셀·인쇄 코드와 테스트를 그대로 옮기고 화면은 egui로 다시 그림 |
| 카드매출 | PC의 card_sales `43fa3ea` | **완료**. 받기·변환 코드와 테스트를 그대로 옮기고 화면은 Taxass 안에 둠 |
| 제로페이 | PC의 zeropay | **완료**. 받기·합치기 코드와 테스트를 그대로 옮기고, 대시보드는 Taxass 화면으로, 제로페이 창은 작업 프로세스로 둠 |

## 개발

Rust 1.95 이상이 필요합니다(egui 0.38 기준).

```
crates/
  cpc/      건별산출 계산(엑셀 읽기·배분·결과 쓰기)
  payroll/  급여·소득 집계(원천 엑셀 읽기·집계·양식에 채워 결과 쓰기), 위하고 T에서 원천 엑셀을 받는 크롬 확장 프로그램(extension/)
  vat/      부가세 집계(매입매출장 읽기·업종 틀 배치·요약·검산·결과 쓰기)
  ledger/   거래처 원장 대조(초기이월·계정별 원장 읽기·잔액 유형 분류·원장 엑셀·인쇄 HTML)
  cardsales/ 카드매출(cardsales.or.kr) 매입내역 받기·'신용카드 매출' 양식 변환, 크롬·엣지 확장 프로그램(extension/)
  zeropay/  제로페이 결제내역 받기(WebView2 창, Windows 전용)·엑셀 합치기
  app/      egui 화면. 실행 파일 이름은 Taxass.exe
tools/
  cpc-parity/      원본 HTML로 기대값을 만드는 Node 스크립트
  payroll-parity/  원본 C#을 Mono로 돌려 기대값을 만드는 스크립트
  vat-parity/      원본 파이썬 Tally로 기대값을 만들고 Rust 결과와 셀 단위로 비교하는 스크립트
```

테스트:

```
cargo test --workspace
```

Windows에서 빌드:

```
cargo build --release -p taxass
```

결과는 `target\release\Taxass.exe`입니다. Linux에서 Windows용으로 빌드할 때는 MinGW를 설치하고(`apt install gcc-mingw-w64-x86-64`, `rustup target add x86_64-pc-windows-gnu`) 다음을 실행합니다.

```
cargo build --release --target x86_64-pc-windows-gnu -p taxass
```

일반 브랜치(예: `main`)에 코드를 push하면 CI 검사만 실행하며 배포용 exe를 만들지 않습니다. 문서만 바꾼 push는 검사도 생략합니다.

- exe만 필요하면 Actions의 `CI → Run workflow`에서 빌드할 브랜치를 고르고 태그 입력을 **비워** 두세요. 검사가 통과하면 실행 결과물 `Taxass-windows`에서 받을 수 있습니다.
- 릴리스는 `v0.1.0` 같은 태그를 push하거나 수동 실행에 태그 이름을 입력합니다. 없는 태그는 수동 빌드한 커밋에 만들고, 기존 태그가 다른 커밋이면 릴리스를 중단합니다. `v0.1.0-beta.1`처럼 하이픈이 있으면 시험판입니다.

### 원본과 결과가 같은지 확인하는 방법

이식할 때는 원본 코드를 그대로 실행한 결과를 기대값으로 두고 Rust 결과와 비교합니다.

- `crates/cpc/tests/golden_distribute.rs`: 원본 저장소의 배분 골든 케이스 14개. 금액과 평균값까지 비트 단위로 같아야 합니다.
- `crates/cpc/tests/parity.rs`: 가짜 원장 엑셀 7개, 입력 조합 13개를 원본 `runProc`와 Rust로 각각 처리해 결과 행·로그·오류 문구·파일 이름을 비교합니다.

- `crates/payroll/tests/parity.rs`: 가짜 원천 자료 6묶음(전체 자료, 급여대장만, 오류 4가지)을 원본 Payroll과 Rust로 각각 처리해 결과 엑셀의 셀 값·수식·서식 번호·열 너비·숨김 열·병합과 오류 문구를 비교합니다.
- `crates/payroll/tests/real_data.rs`: 실제 자료로 같은 비교를 합니다. 자료는 저장소에 넣지 않고, `PAYROLL_REAL_DIR`에 묶음별 폴더(원천 엑셀과 원본이 만든 `expected.xlsx`)를 두고 `--ignored`로 실행합니다.

- `crates/vat/tests/parity.rs`, `tools/vat-parity/check.py`: 가짜 매입매출장 15개(업종 6개, 정본 요약 사례, 연도 넘김, 전자세금 열 없음, 오류 6가지)로 만든 사례 39개를 원본 Tally와 Rust로 각각 처리합니다. 오류 문구·검산 통과 여부·과세기간은 `cargo test`에서, 결과 엑셀의 셀 값·수식·서식·병합·열 너비·틀 고정·인쇄 설정은 `check.py`에서 비교합니다(CI에서 둘 다 실행).
- `crates/vat/tests/summary.rs`: 정본 CANON-12의 요약 산식 사례(카드공제 한도, 택시 경감·배분, 건별 역산 등).

건별산출 기대값을 다시 만들 때(원본 HTML을 고쳤을 때 등):

```
cd tools/cpc-parity
npm install
node make-fixtures.mjs ../../crates/cpc/tests/fixtures/parity
cp cases.json ../../crates/cpc/tests/fixtures/parity/
TZ=UTC node run-original.mjs <cpc 저장소>/건별_v5.0.html cases.json ../../crates/cpc/tests/fixtures/parity ../../crates/cpc/tests/fixtures/parity/expected.json
```

`TZ=UTC`가 필요합니다. Node는 한국 시간대에서 엑셀 날짜 셀을 전날 23:59:08로 읽는데, 브라우저(Chromium)에서는 이 문제가 없어 원본 도구의 실제 동작과 다르기 때문입니다.

급여·소득 집계 기대값을 다시 만들 때(원본 Payroll을 고쳤을 때 등). Mono(`apt install mono-devel`)와 Python `openpyxl`이 필요합니다.

```
cd tools/payroll-parity
python3 make_fixtures.py ../../crates/payroll/tests/fixtures
./run_original.sh <Payroll 저장소> ../../crates/payroll/tests/fixtures
```

부가세 집계 기대값을 다시 만들 때(원본 Tally를 고쳤을 때 등). Python `pandas`·`openpyxl`이 필요합니다.

```
cd tools/vat-parity
python3 make_fixtures.py ../../crates/vat/tests/fixtures
python3 run_original.py <tally 저장소> ../../crates/vat/tests/fixtures
```

Rust 결과를 셀 단위로 비교:

```
cargo run -p vat --example run_cases -- crates/vat/tests/fixtures /tmp/vat-out
cd tools/vat-parity && python3 check.py ../../crates/vat/tests/fixtures /tmp/vat-out
```

## 자료 관리

이 저장소는 공개입니다. 실제 업체명·거래처명·주민번호·거래 자료를 커밋하지 않습니다. 테스트에는 가짜 자료만 씁니다. `data/`, `samples/`, `outputs/`, `*.local.xlsx`는 `.gitignore`로 막혀 있습니다.
