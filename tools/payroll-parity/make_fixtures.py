"""급여·소득 집계 비교용 가짜 원천 자료를 만든다. 실제 사업장·사람 자료는 쓰지 않는다.

사용법: python3 make_fixtures.py <출력 폴더>

폴더마다 원본 Payroll에 넣을 한 묶음이 생긴다.
- full: 급여대장 12개 + 일용직 + 사업소득 + 기타소득 (퇴사·환급·무급휴직·연말정산·가린 번호 포함)
- payroll_only: 급여대장 12개만 (식대·자가운전·기타비과세 열, 띄어 쓴 머리글)
- err_*: 원본이 오류로 멈춰야 하는 묶음(합계 불일치, 사원코드 중복, 지급연도 불일치, 급여대장 11개)
"""

import os
import shutil
import sys

import openpyxl

OUT = sys.argv[1]


def money_text(n):
    return f"{n:,}"


def write(path, rows):
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "Sheet1"
    for r, row in enumerate(rows, start=1):
        for c, value in enumerate(row, start=1):
            if value is None:
                continue
            cell = ws.cell(row=r, column=c, value=value)
            if isinstance(value, int):
                cell.number_format = "#,##0"
            elif isinstance(value, str):
                cell.number_format = "@"
    wb.save(path)


# ---------------------------------------------------------------- 급여대장
def monthly_ledger(path, employees, month, columns, total_as_text=True):
    """employees: 이번 달 행 목록(dict). columns: (1행 머리글, 2행 머리글, 키) 목록."""
    row1 = ["사원코드", "사원명", "부서", "직급", "직종"] + [None] * len(columns) + ["차인지급액"]
    row2 = [None] * 5 + [c[1] for c in columns] + [None]
    first_allow = 5
    row1[first_allow] = "수당"
    deduction_start = next(i for i, c in enumerate(columns) if c[0] == "공제")
    row1[first_allow + deduction_start] = "공제"
    rows = [row1, row2]
    totals = {}
    for e in employees:
        vals = [e["code"], e["name"], "", "", ""]
        for _, _, key in columns:
            v = e.get(key, 0)
            vals.append(v)
            totals[key] = totals.get(key, 0) + v
        net = e.get("pay", 0) - e.get("deduct", 0)
        vals.append(net)
        totals["net"] = totals.get("net", 0) + net
        rows.append(vals)
    total_row = ["합 계", None, None, None, None]
    for _, _, key in columns:
        v = totals.get(key, 0)
        total_row.append(money_text(v) if total_as_text and v else v)
    total_row.append(money_text(totals.get("net", 0)))
    rows.append(total_row)
    write(path, rows)


FULL_COLUMNS = [
    ("수당", "기본급", "base"),
    ("수당", "상여", "bonus"),
    ("수당", "식대", "meal"),
    ("수당", "자가운전보조비", "car"),
    ("수당", "지급액계", "pay"),
    ("공제", "국민연금", "pension"),
    ("공제", "소득세", "tax"),
    ("공제", "지방소득세", "local"),
    ("공제", "연말정산소득세", "ye_tax"),
    ("공제", "연말정산지방소득세", "ye_local"),
    ("공제", "공제액계", "deduct"),
]

STATION_COLUMNS = [
    ("수당", "기본급", "base"),
    ("수당", "연장근로수당", "overtime"),
    ("수당", "식 대", "meal"),
    ("수당", "기 타 비 과 세", "etc_exempt"),
    ("수당", "자가운전", "car"),
    ("수당", "지급액계", "pay"),
    ("공제", "국민연금", "pension"),
    ("공제", "소득세", "tax"),
    ("공제", "지방소득세", "local"),
    ("공제", "공제액계", "deduct"),
]


def employee(code, name, base, meal=0, car=0, bonus=0, tax=None, extra=None):
    pay = base + bonus + meal + car
    tax = tax if tax is not None else max(0, (base + bonus - 1_500_000) // 20 // 10 * 10)
    e = {
        "code": code,
        "name": name,
        "base": base,
        "bonus": bonus,
        "meal": meal,
        "car": car,
        "pay": pay,
        "pension": base * 45 // 1000 // 10 * 10,
        "tax": tax,
        "local": tax // 10 // 10 * 10 if tax >= 0 else -((-tax) // 10 // 10 * 10),
    }
    if extra:
        e.update(extra)
    e["deduct"] = e["pension"] + e["tax"] + e["local"] + e.get("ye_tax", 0) + e.get("ye_local", 0)
    return e


def full_months(year=2024):
    months = {}
    for m in range(1, 13):
        rows = []
        # 101: 한 해 내내 근무, 식대·자가운전 있음, 3월 상여
        rows.append(employee("101", "가상일", 3_200_000, meal=200_000, car=200_000, bonus=1_000_000 if m == 3 else 0))
        # 102: 1~5월, 5월 퇴사하며 환급
        if m <= 5:
            rows.append(employee("102", "가상이", 2_600_000, meal=150_000, tax=-180_000 if m == 5 else None))
        # 103: 1~8월, 환급 없이 빠짐
        if m <= 8:
            rows.append(employee("103", "가상삼", 2_100_000, car=100_000))
        # 104: 3~12월, 12월 환급(연말 퇴사)
        if m >= 3:
            rows.append(employee("104", "가상사", 2_800_000, meal=200_000, tax=-50_000 if m == 12 else None))
        # 105: 6~7월 무급휴직(지급액 0)
        if m in (6, 7):
            rows.append(employee("105", "가상오", 0, tax=0))
        else:
            rows.append(employee("105", "가상오", 2_400_000, meal=100_000))
        # 106: 2월 환급 후에도 계속 근무, 2월 연말정산 환급·추징
        extra = {"ye_tax": -120_000, "ye_local": -12_000} if m == 2 else None
        rows.append(employee("106", "가상육", 2_900_000, meal=200_000, tax=-30_000 if m == 2 else None, extra=extra))
        if m == 2:
            rows[0]["ye_tax"], rows[0]["ye_local"] = 340_000, 34_000
            rows[0]["deduct"] += 374_000
        # 107: 10월 입사
        if m >= 10:
            rows.append(employee("107", "가상칠", 2_200_000))
        months[m] = rows
    return months


def make_full(folder, name="가상상사", year=2024, months=None, tweak=None):
    os.makedirs(folder, exist_ok=True)
    months = months or full_months(year)
    for m, rows in months.items():
        path = os.path.join(folder, f"{name}-{year}{m:02d}.xlsx")
        if tweak:
            tweak(m, rows)
        monthly_ledger(path, rows, m, FULL_COLUMNS)
    make_daily(os.path.join(folder, "일용직급여.xlsx"))
    make_business(os.path.join(folder, "사업소득조회.xlsx"), year)
    make_other(os.path.join(folder, "기타소득조회.xlsx"), year)


def make_daily(path):
    head1 = ["No", "17.성명", "18.외국인여부", "19.주민등록번호", "20.지급월", "귀속", None, None,
             "24.총지급액(과세소득)", "25.비과세소득", "원천징수세액", None, "마감"]
    head2 = [None, None, None, None, None, "21.근무월", "22.근무일수", "23.최종근무일", None, None,
             "26.소득세", "27.지방소득세", None]
    people = [
        ("일용갑", "800101-1000001"),
        ("일용을", "810202-2******"),
        ("일용병", "820303-1000003"),
        ("일용을", "810202-2******"),  # 가린 번호 + 같은 이름: 같은 사람
    ]
    rows = [head1, head2]
    n = 0
    for m in (1, 3, 3, 4, 7, 9, 11, 12):
        for i, (nm, rid) in enumerate(people[: 1 + (m % 4)]):
            n += 1
            gross = 150_000 * (1 + (m + i) % 3)
            tax = max(0, (gross - 150_000) * 27 // 1000 // 10 * 10)
            month_text = f"{m:02d}" if i % 2 == 0 else f"{m}월"
            exempt = 20_000 if (m == 9 and i == 0) else 0
            rows.append([n, nm, " ", rid, month_text, f"{m:02d}", "3", "28", gross, exempt, tax, tax // 10, "Y"])
    write(path, rows)


def year_month(date):
    """지급일 문자열(yyyy-MM-dd, yyyy/M/d, yyyyMMdd)의 귀속년월(yyyy-MM). 가짜 자료는 귀속 = 지급월이다."""
    digits = date.replace("/", "-").split("-")
    if len(digits) == 3:
        return f"{int(digits[0]):04d}-{int(digits[1]):02d}"
    return f"{date[:4]}-{date[4:6]}"


def income_rows(year, other):
    data = [
        ("자문갑", "750505-1000005", f"{year}-02-21", 7_000_000),
        ("자문을", "760606-2******", f"{year}-05-10", 1_500_000),
        ("자문갑", "750505-1000005", f"{year}-05-31", 2_000_000),
        ("자문병", "770707-1000007", f"{year}/9/3", 800_000),
        ("자문을", "760606-2******", f"{year}1130", 1_200_000),
    ]
    rows = []
    for name, rid, date, amount in data:
        if other:
            expense = amount * 60 // 100
            tax = (amount - expense) * 20 // 100
            rows.append([name, "내", rid, "[76] 강연료 등", year_month(date), date, amount, expense, amount - expense, 20,
                         tax, tax // 10, 0, amount - tax - tax // 10, ""])
        else:
            tax = amount * 3 // 100
            rows.append([name, "내", rid, "[940600]자문/고문", year_month(date), date, amount, "3.000%", 0, tax, tax // 10,
                         0, 0, 0, 0, amount - tax - tax // 10, "", ""])
    return rows


def make_business(path, year):
    head = ["소득자명", "주민(외국인)등록번호", None, "소득구분", "귀속년월", "지급년월일", "지급액", "세율(%)", "학자금상환액",
            "소득세", "지방소득세", "예술인경비", "고용보험료", "특고인경비", "고용보험료", "산재보험료", "차인지급액", "소액", "연말"]
    body = income_rows(year, False)
    gross = sum(r[6] for r in body)
    tax = sum(r[9] for r in body)
    local = sum(r[10] for r in body)
    rows = [head] + body
    rows.append(["", "", "연간소득계", f"(소득자: {len(body)}명  건수: {len(body)})", None, None, money_text(gross), "", "",
                 money_text(tax), money_text(local)])
    rows.append(["", "", "소액징수계", "(소득자: 0명  건수: 0)", None, None, "", "", "", "", ""])
    rows.append(["", "", "소액제외계", "(소득자: 0명  건수: 0)", None, None, "", "", "", "", ""])
    write(path, rows)
    # 한 행의 지급일은 엑셀 날짜 셀(일련번호)로 바꾼다.
    wb = openpyxl.load_workbook(path)
    ws = wb.active
    import datetime
    ws["F5"].value = datetime.datetime(year, 9, 3)
    ws["F5"].number_format = "yyyy-mm-dd"
    wb.save(path)


def make_other(path, year):
    head = ["소득자명", "주민(사업자)등록번호", None, "소득구분", "귀속년월", "지급년월일", "지급금액", "필요경비", "소득금액",
            "세율(%)", "소득/법인세", "지방소득세", "농특세", "차인지급액", "소액"]
    body = income_rows(year, True)
    gross = sum(r[6] for r in body)
    tax = sum(r[10] for r in body)
    local = sum(r[11] for r in body)
    rows = [head] + body
    rows.append(["", "", "연간소득계", f"(소득자 : {len(body)} (건수 : {len(body)}))", None, None, money_text(gross), "", "", "",
                 money_text(tax), money_text(local)])
    write(path, rows)


def make_station(folder, name="테스트주유소", year=2025):
    os.makedirs(folder, exist_ok=True)
    for m in range(1, 13):
        rows = [employee("1", "주유일", 2_000_000, meal=200_000, car=200_000, extra={"overtime": 150_000 if m % 3 == 0 else 0})]
        rows[0]["pay"] += rows[0]["overtime"]
        if m <= 4:
            rows.append(employee("2", "주유이", 2_300_000, meal=200_000))
        if m >= 3:
            rows.append(employee("3", "주유삼", 2_500_000, meal=150_000, car=200_000,
                                 extra={"etc_exempt": 50_000 if m == 7 else 0}))
            if m == 7:
                rows[-1]["pay"] += 50_000
        for e in rows:
            e.setdefault("overtime", 0)
            e.setdefault("etc_exempt", 0)
        monthly_ledger(os.path.join(folder, f"{name}-{year}{m:02d}.xlsx"), rows, m, STATION_COLUMNS)


def main():
    if os.path.exists(OUT):
        for entry in os.listdir(OUT):
            p = os.path.join(OUT, entry)
            if os.path.isdir(p):
                shutil.rmtree(p)
    os.makedirs(OUT, exist_ok=True)
    make_full(os.path.join(OUT, "full"))
    make_station(os.path.join(OUT, "payroll_only"))

    # 오류: 3월 합계 행이 상세행과 다르다
    make_full(os.path.join(OUT, "err_total"))
    wb_path = os.path.join(OUT, "err_total", "가상상사-202403.xlsx")
    wb = openpyxl.load_workbook(wb_path)
    ws = wb.active
    last = ws.max_row
    ws.cell(row=last, column=10).value = "1"  # 지급액계 합계를 틀리게
    wb.save(wb_path)

    # 오류: 같은 달에 사원코드 중복
    def dup(m, rows):
        if m == 4:
            rows.append(dict(rows[0]))
    make_full(os.path.join(OUT, "err_duplicate"), tweak=dup)

    # 오류: 사업소득 지급연도가 급여대장 연도와 다르다
    make_full(os.path.join(OUT, "err_year"))
    make_business(os.path.join(OUT, "err_year", "사업소득조회.xlsx"), 2023)

    # 오류: 급여대장 11개
    make_station(os.path.join(OUT, "err_missing_month"))
    os.remove(os.path.join(OUT, "err_missing_month", "테스트주유소-202506.xlsx"))
    make_daily(os.path.join(OUT, "err_missing_month", "일용직급여.xlsx"))


main()
