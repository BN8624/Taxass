# TaxLoom

급여·소득 집계(Payroll), 부가세 집계(Tally), 건별산출(cpc)을 한 창에서 쓰는 Windows 데스크톱 앱입니다. 실행 파일 하나(`TaxLoom.exe`)로 동작하며, 설치나 런타임·인터넷 연결이 필요 없습니다. 원본 파일은 PC 안에서만 처리하고 어디에도 올리지 않습니다.

## 이식 현황

| 기능 | 원래 저장소 | 상태 |
|---|---|---|
| 건별산출 | [BN8624/cpc](https://github.com/BN8624/cpc) `건별_v5.0.html` | **완료**. 원본과 결과가 같음을 테스트로 확인 |
| 급여·소득 집계 | [BN8624/Payroll](https://github.com/BN8624/Payroll) `f3dadd1` | **완료**. 원본과 결과 엑셀이 셀 단위로 같음을 테스트로 확인 |
| 부가세 집계 | [BN8624/tally](https://github.com/BN8624/tally) `93509b1`(정본 v3.4) | **완료**. 원본과 결과 엑셀이 셀 단위로 같음을 테스트로 확인 |

## 실행

1. [Releases](https://github.com/BN8624/taxloom/releases)나 [Actions](https://github.com/BN8624/taxloom/actions)의 `TaxLoom-windows` 결과물에서 `TaxLoom.exe`를 받습니다.
2. 실행합니다. 서명하지 않은 실행 파일이라 처음에 Windows SmartScreen 경고가 나오면 `추가 정보` → `실행`을 누릅니다.
3. Windows 10 이상이 필요합니다. 한글은 맑은 고딕으로 표시합니다.
4. 창 제목과 오른쪽 위에 버전과 빌드 번호(커밋 앞 7자리)가 나옵니다. 문제를 알릴 때 같이 적어 주세요.

업체 설정과 건별산출 기본값은 사용자 폴더 `%APPDATA%\TaxLoom`(`companies.json`, `cpc_presets.json`)에 저장하므로, 새 버전의 `TaxLoom.exe`를 어느 폴더에 받아도 그대로 이어집니다. 예전 버전처럼 `TaxLoom.exe` 옆에 `data\companies.json`이 있으면 처음 실행할 때 한 번 가져옵니다.

### 급여·소득 집계

1. 같은 사업장·연도의 월별 급여대장 12개를 `엑셀 파일 선택`으로 고르거나 창에 끌어 놓습니다. 일용직급여일괄입력, 사업소득조회, 기타소득조회(소득구분별)는 자료가 있는 유형만 1개씩 추가합니다. 엑셀 여러 개를 `TaxLoom.exe` 아이콘에 끌어 놓아도 됩니다.
   중도퇴사자 목록(연말정산 프로그램에서 내려받은 `Code`·`사원명`·`완료` 열 파일)도 1개 추가할 수 있습니다. 넣으면 반기별 시트 A29부터 `2. 홍길동`처럼 "퇴사월. 성명"을 퇴사월 순으로 적습니다. 퇴사월은 사원코드(없으면 성명)로 급여대장에서 찾은 중도퇴사 정산월(마지막 등재월)이고, 급여대장에서 찾지 못하면 `?`로 적고 `작성 안내`에 알립니다.
2. 월별 급여대장 파일 이름은 **사업장명-YYYYMM.xlsx** 형식이어야 합니다.
3. `월별 집계`에서 급여 부분 미리보기를 확인합니다. 일용직·사업소득·기타소득은 원천 자료 그대로 결과 엑셀에 들어가므로 건수만 보여 줍니다.
4. `결과 엑셀 저장`을 누릅니다. 기본 이름은 `사업장명_최종결과물_YYYY.xlsx`입니다. 반기별·월별 시트의 A1(A1:B1 병합)에 사업장명이 들어가고, 인쇄는 A4 가로입니다. 급여 자료만 있으면 한 페이지에 맞추고, 일용직·사업소득·기타소득 자료가 있으면 급여(A~L열)와 그 밖(M~X열) 두 페이지로 나누며 두 페이지 모두 왼쪽에 월(A열)을 반복합니다. 두 페이지일 때는 엑셀이 '한 페이지에 맞춤'에서 페이지 나누기를 무시하므로 열 너비로 계산한 고정 배율을 넣습니다. 신고서·연말 조정 칸(D1, H23~H25, I23·J23)은 저장한 엑셀에서 직접 채웁니다.

미리보기 아래와 결과 엑셀 `작성 안내` 맨 아래(`확인할 사원`)에 급여대장 실물과 대조할 사원을 안내합니다. 환급 없이 대장에서 빠짐(휴직?), 12월 환급(연말정산 환급?), 중간에 빈 달(재입사?), 지급액 0원인 달, 환급 후 계속 등재처럼 대장만으로 판단하기 어려운 경우에, 앱이 어떻게 집계했고 어느 열을 보면 되는지 한 줄씩 적습니다. 실물과 다르면 결과 엑셀에서 고칩니다.

집계 규칙은 원본 Payroll과 같습니다. 결과 엑셀의 `작성 안내` 시트에 기준과 확인 사항이 나옵니다.

- 급여 인원은 지급액계가 양수인 사원 수입니다. 지급액이 0원인 무급 육아휴직자는 그 달 인원에서 뺍니다.
- 중도퇴사는 마지막 등재월과 환급 내역으로 추정합니다.
- 식대는 제출비과세(K열), 자가운전·자가운전보조비는 미제출비과세(L열)로 나눕니다. 신고서 계산액은 지급액에서 미제출비과세를 뺀 값입니다.
- 일용직·사업소득·기타소득 자료가 없으면 해당 열을 숨깁니다.
- 일용직·사업소득·기타소득의 인원은 주민등록번호로 구분합니다. 번호가 가려졌거나 비어 있으면 성명으로 구분하고 `작성 안내`에 동명이인 확인을 안내합니다(원본 Payroll은 번호가 비면 오류로 멈췄습니다).

### 부가세 집계

1. `새 업체`에서 업체명과 업종(기본·건설·도소매·음식점·제조·택시)을 고릅니다. 필요하면 고정자산 계정코드, 계정 예외(예: `899=도급`), 불공 후보 키워드, 카드매출 세액공제 대상 여부를 넣습니다. 고른 업체는 `설정 수정`(업체명 변경 포함)·`삭제`할 수 있고, `설정 가져오기`로 기존 Tally의 `data\companies.json`을 골라 업체 설정을 합칠 수 있습니다(같은 이름의 업체는 그대로 둡니다).
2. 매입매출장 엑셀(`.xlsx`, `.xlsm`)을 고르거나 끌어 놓고 `처리 시작`을 누릅니다.
3. 과세기간을 확인합니다. 기본값은 원장의 마지막 거래 월까지 끝난 가장 최근 분기이며, 예정·확정·확정(6개월) 중에서 바꿀 수 있습니다.
4. `엑셀 저장`으로 결과를 저장하고, 엑셀의 녹색 칸에 필요한 값을 넣습니다.

업종에 맞지 않는 상품·원재료 계정(146·153·156) 매입이 있으면 `구분요망`을 알립니다. 의도한 계정이면 `예`를 누르면 계정 예외(`146=기타` 등)를 넣은 설정 수정 창이 열리고, 저장하면 바로 다시 처리합니다. `=` 뒤를 다른 열 이름으로 바꿔도 됩니다.

계산 규칙과 결과 시트는 원본 Tally 정본(TALLY_CANON.md v3.4)과 같습니다. 업체 설정 파일 형식은 원본 Tally의 `companies.json`과 같습니다. 처리한 뒤 파일·업체·업체 설정이 바뀌면 `재처리 필요`가 표시되고 과세기간 변경과 저장이 막힙니다.

### 건별산출

1. 업체를 고르면 그 업체가 과세·면세별로 마지막으로 성공한 실행의 품명·계정·유형·단위·최소·최대금액을 채웁니다. 업체 목록은 부가세 집계의 업체 설정과 같고, 고르지 않으면 원본과 같은 기본값을 씁니다.
2. 매출 원장 엑셀(`.xlsx`, `.xlsm`, `.xls`)을 `엑셀 선택`으로 고르거나 창에 끌어 놓습니다. 엑셀 파일을 `TaxLoom.exe` 아이콘에 끌어 놓아도 됩니다.
3. 과세·면세, 기수별·월별을 고르고 배분할 금액을 넣습니다.
4. `실행`을 누르고 결과 엑셀을 저장할 위치를 고릅니다. 기본 이름은 `원본이름_결과_과세.xlsx`입니다.

계산 규칙은 원본 v5.0과 같습니다.

- 첫 시트의 첫 행을 머리글로 읽습니다. 날짜 열은 `전표일자`, 없으면 이름에 `일자`·`날짜`가 들어간 첫 열입니다. 금액 열은 `합계`, 없으면 이름에 `합계`·`금액`이 들어간 첫 열입니다.
- 각 금액은 "기간 목표 ÷ 사용일수"의 ±30% 범위에 들어가고, 기간 합계는 정확히 맞춥니다. 단위로 나누고 남은 자투리는 한 건에 붙으므로 그 한 건은 단위 배수가 아닐 수 있습니다.
- 가장 많이 나온 연도와 다른 연도의 행, 해석할 수 없는 날짜는 빼고 로그에 건수를 남깁니다.
- 요청한 기간에 원본 날짜가 하나도 없으면 결과를 만들지 않습니다.
- 같은 파일 이름과 같은 금액이면 언제 실행해도 같은 결과가 나옵니다(원본과 같은 난수 시드).

## 개발

Rust 1.88 이상이 필요합니다.

```
crates/
  cpc/      건별산출 계산(엑셀 읽기·배분·결과 쓰기)
  payroll/  급여·소득 집계(원천 엑셀 읽기·집계·양식에 채워 결과 쓰기)
  vat/      부가세 집계(매입매출장 읽기·업종 틀 배치·요약·검산·결과 쓰기)
  app/      egui 화면. 실행 파일 이름은 TaxLoom.exe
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
cargo build --release -p taxloom
```

결과는 `target\release\TaxLoom.exe`입니다. Linux에서 Windows용으로 빌드할 때는 MinGW를 설치하고(`apt install gcc-mingw-w64-x86-64`, `rustup target add x86_64-pc-windows-gnu`) 다음을 실행합니다.

```
cargo build --release --target x86_64-pc-windows-gnu -p taxloom
```

`main`에 올리면 GitHub Actions가 테스트를 돌리고 Windows 실행 파일을 만듭니다. `v0.1.0` 같은 태그를 올리면 릴리스에 실행 파일을 첨부합니다. `v0.1.0-beta.1`처럼 하이픈이 붙은 태그는 시험판으로 표시합니다. 태그 없이 Actions의 `CI` 워크플로에서 `Run workflow`를 눌러 태그 이름을 넣어도 릴리스를 만듭니다.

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
