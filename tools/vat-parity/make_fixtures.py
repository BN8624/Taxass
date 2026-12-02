"""부가세 집계 비교용 가짜 매입매출장과 처리 조건(cases.json)을 만든다. 실제 업체·거래처 자료는 쓰지 않는다.

사용법: python3 make_fixtures.py <출력 폴더>

원장은 회계프로그램에서 내보낸 모양을 흉내 낸다: 제목 행, 열 제목의 공백·줄바꿈, 번호 접두사가 붙은 유형,
여러 Code 열, 월계·누계 행, 반복된 열 제목, 빈 행, 날짜 셀과 날짜 문자열, 쉼표·괄호 금액, 전자세금 열.
"""

import datetime as dt
import json
import os
import random
import shutil
import sys

import openpyxl

OUT = sys.argv[1]

HEADER = ["번호", "구분", "전표일자", "Code", "거래처", "사업자번호", "품명", "공급가액", "부가세", "합계",
          "매입/매출\n유형", "Code", "계정과목", "카드사명", "카드번호", "전자세금"]

PURCHASE_TYPES = ["51.과세", "51.과세", "51.과세", "54.불공", "55.공통", "53.면세", "58.의제", "52.영세",
                  "57.카과", "57.카과", "61.현과", "62.카면", "63.현면", "64.카영", "65.현영"]
SALES_TYPES = ["11.과세", "11.과세", "12.영세", "13.면세", "17.카과", "17.카과", "17.카과", "22.현과",
               "14.건별", "18.카면", "19.면건", "23.현면"]
PURCHASE_CODES = ["146", "153", "156", "208", "212", "511", "530", "612", "813", "830", "811", "146", "153", "156", ""]
PURCHASE_ACCOUNTS = {"146": "상품", "153": "원재료", "156": "원재료(도급)", "208": "차량운반구", "212": "비품",
                     "511": "복리후생비(제조)", "530": "소모품비(제조)", "612": "외주공사비", "813": "기업업무추진비",
                     "830": "소모품비", "811": "복리후생비", "": ""}
SALES_ACCOUNTS = [("401", "상품매출"), ("404", "제품매출"), ("406", "회사설정계정과목"), ("206", "기계장치"), ("411", "공사수입금")]
VENDORS = ["가상상사", "테스트물산", "예시유통", "우아한형제들", "위대한상상", "쿠팡이츠", "쿠팡", "네이버파이낸셜",
           "제로페이가맹", "주유소갑", "카센터을", "개인사용처", "=1+2", "가나다 마트"]
ITEMS = ["원자재", "소모품", "식자재", "차량유지비 주유", "타이어 교체", "판매", "배달 매출", "제로 페이 결제", "세차", "사무용품"]


def money(n):
    return f"{n:,}"


def date_cell(rng, year, month):
    day = rng.randint(1, 28)
    value = dt.datetime(year, month, day)
    style = rng.random()
    if style < 0.75:
        return value
    if style < 0.85:
        return value.strftime("%Y-%m-%d")
    if style < 0.95:
        return value.strftime("%Y.%m.%d")
    return f"{year}/{month}/{day}"


def amount_cell(rng, n):
    style = rng.random()
    if style < 0.8:
        return n
    if style < 0.9:
        return money(n)
    if n < 0:
        return f"({money(-n)})"
    return str(n)


def random_row(rng, year, month, *, electronic=True, sales_bias=0.4):
    sales = rng.random() < sales_bias
    if sales:
        kind = rng.choice(SALES_TYPES)
        code, account = rng.choice(SALES_ACCOUNTS)
        vendor = rng.choice(VENDORS)
    else:
        kind = rng.choice(PURCHASE_TYPES)
        code = rng.choice(PURCHASE_CODES)
        account = PURCHASE_ACCOUNTS[code]
        vendor = rng.choice(VENDORS)
    supply = rng.choice([rng.randint(1, 400) * 1000, rng.randint(1, 99999) * 10, rng.randint(-50, -1) * 1000])
    exempt_kind = kind.split(".")[1] in {"면세", "의제", "영세", "카면", "현면", "카영", "현영", "면건"}
    tax = 0 if exempt_kind else supply // 10
    total = supply + tax
    card = "신한카드" if "카" in kind and rng.random() < 0.7 else ""
    card_no = f"1234-****-****-{rng.randint(1000, 9999)}" if card else ""
    if "제로" in vendor and rng.random() < 0.5:
        card = "제로페이"
    row = [None, "매출" if sales else "매입", date_cell(rng, year, month), f"0{rng.randint(1000, 9999)}", vendor,
           f"{rng.randint(100, 999)}-{rng.randint(10, 99)}-{rng.randint(10000, 99999)}", rng.choice(ITEMS),
           amount_cell(rng, supply), amount_cell(rng, tax), amount_cell(rng, total), kind,
           int(code) if code and rng.random() < 0.3 else code, account, card, card_no,
           rng.choice(["전자입력", "전자", "", "종이", ""]) if electronic else None]
    return row


def write_ledger(path, body, *, electronic=True, title=True, header=None, extra_sheets=()):
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "매입매출장"
    header = list(header or HEADER)
    if not electronic:
        header = header[:-1]
    r = 1
    if title:
        ws.cell(1, 1, "매입매출장 (가상 자료)")
        ws.cell(2, 1, "기간: 2026-01-01 ~ 2026-12-31")
        r = 4
    for c, h in enumerate(header, 1):
        ws.cell(r, c, h)
    r += 1
    number = 1
    for row in body:
        if row is None:
            r += 1
            continue
        values = row[: len(header)]
        if values and values[0] is None and isinstance(values[1], str) and values[1] in {"매입", "매출"}:
            values = [number] + values[1:]
            number += 1
        for c, v in enumerate(values, 1):
            if v is None:
                continue
            cell = ws.cell(r, c, v)
            if isinstance(v, str) and v.startswith("="):
                cell.data_type = "s"  # 거래처 이름이 =로 시작해도 문자열
            if isinstance(v, dt.datetime):
                cell.number_format = "yyyy-mm-dd"
        r += 1
    for name, rows in extra_sheets:
        other = wb.create_sheet(name)
        for i, row in enumerate(rows, 1):
            for c, v in enumerate(row, 1):
                other.cell(i, c, v)
    wb.save(path)


def ledger_body(rng, months, *, electronic=True, per_month=(8, 14), sales_bias=0.4, extras=()):
    body = []
    for (year, month) in months:
        rows = [random_row(rng, year, month, electronic=electronic, sales_bias=sales_bias) for _ in range(rng.randint(*per_month))]
        body.extend(rows)
        # 월계·누계 행과 빈 행
        body.append([None, "월계", None, None, None, None, None, rng.randint(1, 9) * 10000, 0, 0, None, None, None, None, None, None])
        body.append([None, None, "누  계", None, None, None, None, 999999, 99999, 9999999, None, None, None, None, None, None])
        body.append(None)
        if month == months[len(months) // 2][1]:
            body.append(list(HEADER))  # 반복된 열 제목
    body.extend(extras)
    body.append([None, None, None, None, "합  계", None, None, money(1234567), money(123456), money(1358023)] + [None] * 6)
    body.append([None, None, None, None, None, None, None, 5000, 500, 5500] + [None] * 6)  # 이름 없이 금액만
    body.append([None, None, None, None, "12건", None, None, None, None, None] + [None] * 6)
    return body


def canon_rows(year=2026, month=7):
    """정본 CANON-12 요약 산식 사례(기본 업체)."""
    d = dt.datetime(year, month, 1)
    def row(div, kind, supply, tax, code="", name="", vendor="거래처", item="품목", e="전자입력"):
        return [None, div, d, None, vendor, None, item, supply, tax, supply + tax, kind, code, name, "", "", e]
    return [
        row("매입", "51.과세", 1005, 100, "153", "원재료"),
        row("매입", "54.불공", 200, 20, "830", "소모품비"),
        row("매입", "51.과세", 1000, 99, "208", "차량운반구"),
        row("매입", "57.카과", 300, 30, "830", "소모품비"),
        row("매출", "11.과세", 3000, 300, "401", "상품매출"),
        row("매출", "17.카과", 2000, 200, "401", "상품매출"),
        row("매출", "22.현과", 1000, 100, "401", "상품매출"),
        row("매출", "14.건별", 500, 50, "401", "상품매출"),
    ]


def main():
    if os.path.exists(OUT):
        for entry in os.listdir(OUT):
            p = os.path.join(OUT, entry)
            if os.path.isdir(p):
                shutil.rmtree(p)
    os.makedirs(OUT, exist_ok=True)
    cases = []

    def case(name, ledger, company, periods=(None,), expect_error=False):
        cases.append({"name": name, "ledger": ledger, "company": company, "periods": list(periods)})

    def company(name, industry="기본", **kw):
        c = {"name": name, "industry": industry}
        c.update(kw)
        return c

    months_2026 = [(2026, m) for m in range(1, 11)]
    for i, industry in enumerate(["기본", "건설", "도소매", "음식점", "제조", "택시"]):
        rng = random.Random(100 + i)
        name = f"ledger_{i}_{industry}.xlsx"
        write_ledger(os.path.join(OUT, name), ledger_body(rng, months_2026, sales_bias=0.45))
        settings = company(f"가상{industry}", industry)
        if industry == "건설":
            settings.update(fixed_asset_codes=["899"], account_overrides={"899": "도급", "777": "없는열", "530": "기타"})
        if industry == "제조":
            settings.update(account_overrides={"146": "기타"})
        if industry == "택시":
            settings.update(card_deduction_eligible=False, vehicle_keywords=[])
        if industry == "도소매":
            settings.update(vendor_keywords=["카센터"], personal_keywords=["개인사용"])
        case(f"{industry}-기본기간", name, settings)
        case(f"{industry}-기간선택", name, settings, periods=["2026년 1기 확정(6개월)", "2026년 1기 예정", "2026년 2기 예정"])

    # 연도를 넘는 원장, 전자세금 열 없음
    rng = random.Random(7)
    write_ledger(os.path.join(OUT, "cross_year.xlsx"),
                 ledger_body(rng, [(2025, 11), (2025, 12), (2026, 1), (2026, 2), (2026, 3)], electronic=False), electronic=False)
    case("연도넘김-전자없음", "cross_year.xlsx", company("가상연도", "기본"),
         periods=[None, "2025년 2기 확정", "2025년 2기 확정(6개월)", "2026년 1기 예정"])

    # 정본 요약 산식 사례(기본·택시·비대상), 매출만 있는 원장
    write_ledger(os.path.join(OUT, "canon.xlsx"), canon_rows(), title=False)
    case("정본요약-기본", "canon.xlsx", company("요약사례", "기본"))
    case("정본요약-택시", "canon.xlsx", company("요약택시", "택시"))
    case("정본요약-비대상", "canon.xlsx", company("요약비대상", "기본", card_deduction_eligible=False))
    case("정본요약-건설", "canon.xlsx", company("요약건설", "건설"))

    # 오류 사례
    rng = random.Random(9)
    body = ledger_body(rng, [(2026, 1), (2026, 2)], per_month=(3, 4))
    bad = list(body)
    bad.insert(2, [None, "매입", None, None, "날짜없는거래처", None, "품목", 1000, 100, 1100, "51.과세", "830", "소모품비", "", "", ""])
    write_ledger(os.path.join(OUT, "err_no_date.xlsx"), bad)
    case("오류-날짜없음", "err_no_date.xlsx", company("오류", "기본"))
    bad = list(body)
    bad.insert(2, [None, "매입", "2026-02-30", None, "거래처", None, "품목", 1000, 100, 1100, "51.과세", "830", "소모품비", "", "", ""])
    write_ledger(os.path.join(OUT, "err_bad_date.xlsx"), bad)
    case("오류-날짜형식", "err_bad_date.xlsx", company("오류", "기본"))
    bad = list(body)
    bad.insert(2, [None, "매입", dt.datetime(2026, 1, 3), None, "거래처", None, "품목", "1,000원", 100, 1100, "51.과세", "830", "소모품비", "", "", ""])
    write_ledger(os.path.join(OUT, "err_amount.xlsx"), bad)
    case("오류-금액", "err_amount.xlsx", company("오류", "기본"))
    bad = list(body)
    bad.insert(2, [None, "기타", dt.datetime(2026, 1, 3), None, "거래처", None, "품목", 1000, 100, 1100, "51.과세", "830", "소모품비", "", "", ""])
    write_ledger(os.path.join(OUT, "err_division.xlsx"), bad)
    case("오류-구분", "err_division.xlsx", company("오류", "기본"))
    write_ledger(os.path.join(OUT, "err_two_sheets.xlsx"), body, extra_sheets=[("두번째원장", [HEADER])])
    case("오류-원장두개", "err_two_sheets.xlsx", company("오류", "기본"))
    no_header = [r for r in body if r != list(HEADER)]
    write_ledger(os.path.join(OUT, "err_columns.xlsx"), no_header, header=[h if h != "카드번호" else "카드" for h in HEADER])
    case("오류-열없음", "err_columns.xlsx", company("오류", "기본"))
    # 지원하지 않는 유형(검산 실패지만 결과는 나온다)
    bad = list(body)
    bad.insert(2, [None, "매입", dt.datetime(2026, 1, 3), None, "수입거래처", None, "품목", 1000, 100, 1100, "70.수입", "830", "소모품비", "", "", ""])
    write_ledger(os.path.join(OUT, "unsupported.xlsx"), bad)
    case("미집계유형", "unsupported.xlsx", company("검산실패", "도소매"))

    with open(os.path.join(OUT, "cases.json"), "w", encoding="utf-8") as f:
        json.dump(cases, f, ensure_ascii=False, indent=1)
    print(f"{len(cases)} cases")


main()
