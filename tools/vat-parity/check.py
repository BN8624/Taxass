"""Rust 결과(run_cases 예제의 출력)를 원본 기대값과 비교한다.

사용법: python3 check.py <자료 폴더> <Rust 출력 폴더>
차이가 있으면 사례별로 처음 몇 개를 보이고 1로 끝난다.
"""

import json
import os
import re
import sys

from openpyxl.utils import column_index_from_string, get_column_letter
from openpyxl.utils.cell import coordinate_from_string

from normalize import workbook_model

data, out = sys.argv[1], sys.argv[2]
expected_dir = os.path.join(data, "expected")
failures = 0


def diff(path, a, b, found, limit=12):
    if len(found) >= limit:
        return
    if isinstance(a, dict) and isinstance(b, dict):
        for k in sorted(set(a) | set(b), key=str):
            diff(f"{path}.{k}", a.get(k, "<없음>"), b.get(k, "<없음>"), found, limit)
    elif isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for i, (x, y) in enumerate(zip(a, b)):
            diff(f"{path}[{i}]", x, y, found, limit)
    elif a != b:
        found.append(f"{path}: 기대 {a!r} / 실제 {b!r}")


def resolve_styles(sheet):
    """서식 번호 대신 서식 내용으로 비교한다."""
    styles = sheet["styles"]
    return {k: [v[0], v[1], styles[v[2]]] for k, v in sheet["cells"].items()}


def without_credit_limit(sheet, key, found):
    """원본에 없는 카드공제 연 한도(맨 아래 두 행과 카드공제 수식)를 확인하고 걷어 내 나머지를 원본과 비교하게 한다."""
    cells = sheet["cells"]
    at = [k for k, v in cells.items() if v[0] == "올해 이미 받은 카드공제"]
    credit = [k for k, v in cells.items() if v[0] == "카드공제"]
    if not credit and not at:
        return
    if len(credit) != 1 or len(at) != 1:
        found.append(f"{key}: 카드공제 행 {credit} / 한도 행 {at}")
        return
    column, row = coordinate_from_string(at[0])
    first = column_index_from_string(column)
    tax = get_column_letter(first + 2)
    line = f"{tax}{coordinate_from_string(credit[0])[1]}"
    match = re.fullmatch(
        rf"=MAX\(0,MIN\(MIN\((ROUNDDOWN\(.+\*13/1000,0\)),({tax}\d+)\),10000000-{tax}{row}\)\)", str(cells[line][0])
    )
    if not match:
        found.append(f"{key}: 카드공제 수식 {cells[line][0]!r}")
        return
    cells[line][0] = f"=MAX(0,MIN({match[1]},{match[2]}))"
    for r in (row - 1, row):
        for c in range(first, first + 3):
            cells.pop(f"{get_column_letter(c)}{r}", None)
    # 요약이 가장 긴 블록이면 인쇄 범위도 두 행 늘어난다.
    area, end = re.fullmatch(r"(.*?)(\d+)", sheet["print_area"]).groups()
    if int(end) == row:
        sheet["print_area"] = f"{area}{max(coordinate_from_string(k)[1] for k in cells)}"


for name in sorted(os.listdir(expected_dir)):
    key = name[:-5]
    want = json.load(open(os.path.join(expected_dir, name), encoding="utf-8"))
    got_meta_path = os.path.join(out, key + ".json")
    if not os.path.exists(got_meta_path):
        print(f"[없음] {key}")
        failures += 1
        continue
    got = json.load(open(got_meta_path, encoding="utf-8"))
    found = []
    if "error" in want or "error" in got:
        diff("error", want.get("error"), got.get("error"), found)
    else:
        model = workbook_model(os.path.join(out, key + ".xlsx"))
        for field in ("passed", "period", "periods"):
            diff(field, want[field], got[field], found)
        diff("sheets", want["workbook"]["sheets"], model["sheets"], found)
        for sheet in want["workbook"]["sheets"]:
            w, g = want["workbook"]["model"][sheet], model["model"].get(sheet, {})
            if not g:
                continue
            if sheet == "집계표":
                without_credit_limit(g, key, found)
            diff(f"{sheet}.cells", resolve_styles(w), resolve_styles(g), found)
            for part in ("merges", "widths", "heights", "freeze", "gridlines", "print_area", "page", "autofilter"):
                diff(f"{sheet}.{part}", w[part], g[part], found)
    if found:
        failures += 1
        print(f"[다름] {key}")
        for line in found:
            print("   ", line)
    else:
        print(f"[같음] {key}")

print(f"\n다른 사례 {failures}개")
sys.exit(1 if failures else 0)
