# TaxLoom

급여·소득 집계(Payroll), 부가세 집계(Tally), 건별산출(cpc)을 한 창에서 쓰는 Windows 데스크톱 앱입니다. 실행 파일 하나(`TaxLoom.exe`)로 동작하며, 설치나 런타임·인터넷 연결이 필요 없습니다. 원본 파일은 PC 안에서만 처리하고 어디에도 올리지 않습니다.

## 이식 현황

| 기능 | 원래 저장소 | 상태 |
|---|---|---|
| 건별산출 | [BN8624/cpc](https://github.com/BN8624/cpc) `건별_v5.0.html` | **완료**. 원본과 결과가 같음을 테스트로 확인 |
| 급여·소득 집계 | [BN8624/Payroll](https://github.com/BN8624/Payroll) | 예정. 그동안은 기존 `Payroll.exe` 사용 |
| 부가세 집계 | [BN8624/tally](https://github.com/BN8624/tally) | 예정. 그동안은 기존 Tally 사용 |

## 실행

1. [Releases](https://github.com/BN8624/taxloom/releases)나 [Actions](https://github.com/BN8624/taxloom/actions)의 `TaxLoom-windows` 결과물에서 `TaxLoom.exe`를 받습니다.
2. 실행합니다. 서명하지 않은 실행 파일이라 처음에 Windows SmartScreen 경고가 나오면 `추가 정보` → `실행`을 누릅니다.
3. Windows 10 이상이 필요합니다. 한글은 맑은 고딕으로 표시합니다.

### 건별산출

1. 매출 원장 엑셀(`.xlsx`, `.xlsm`, `.xls`)을 `엑셀 선택`으로 고르거나 창에 끌어 놓습니다. 엑셀 파일을 `TaxLoom.exe` 아이콘에 끌어 놓아도 됩니다.
2. 과세·면세, 기수별·월별을 고르고 배분할 금액을 넣습니다.
3. `실행`을 누르고 결과 엑셀을 저장할 위치를 고릅니다. 기본 이름은 `원본이름_결과_과세.xlsx`입니다.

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
  cpc/   건별산출 계산(엑셀 읽기·배분·결과 쓰기). 화면과 분리되어 있어 Linux에서도 테스트한다.
  app/   egui 화면. 실행 파일 이름은 TaxLoom.exe
tools/
  cpc-parity/  원본 HTML로 기대값을 만드는 Node 스크립트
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

기대값을 다시 만들 때(원본 HTML을 고쳤을 때 등):

```
cd tools/cpc-parity
npm install
node make-fixtures.mjs ../../crates/cpc/tests/fixtures/parity
cp cases.json ../../crates/cpc/tests/fixtures/parity/
TZ=UTC node run-original.mjs <cpc 저장소>/건별_v5.0.html cases.json ../../crates/cpc/tests/fixtures/parity ../../crates/cpc/tests/fixtures/parity/expected.json
```

`TZ=UTC`가 필요합니다. Node는 한국 시간대에서 엑셀 날짜 셀을 전날 23:59:08로 읽는데, 브라우저(Chromium)에서는 이 문제가 없어 원본 도구의 실제 동작과 다르기 때문입니다.

## 자료 관리

이 저장소는 공개입니다. 실제 업체명·거래처명·주민번호·거래 자료를 커밋하지 않습니다. 테스트에는 가짜 자료만 씁니다. `data/`, `samples/`, `outputs/`, `*.local.xlsx`는 `.gitignore`로 막혀 있습니다.
