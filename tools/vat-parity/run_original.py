"""원본 tally(파이썬)로 각 사례를 처리해 결과 엑셀을 만들고 JSON 기대값으로 저장한다.

사용법: python3 run_original.py <tally 저장소> <자료 폴더>
  자료 폴더의 cases.json을 읽어 사례마다 expected/<사례>.json 을 쓴다.
  결과가 나오면 {"workbook": normalize 결과, "passed": 검산 통과, "period": 과세기간},
  오류로 멈추면 {"error": 오류 문구}.
"""

import json
import os
import sys
import tempfile

sys.path.insert(0, sys.argv[1])
from tally import CompanySettings, parse_workbook, process_transactions, export_workbook  # noqa: E402

from normalize import workbook_model  # noqa: E402

data = sys.argv[2]
cases = json.load(open(os.path.join(data, "cases.json"), encoding="utf-8"))
out_dir = os.path.join(data, "expected")
os.makedirs(out_dir, exist_ok=True)
for name in os.listdir(out_dir):
    os.remove(os.path.join(out_dir, name))

for case in cases:
    settings = CompanySettings.from_dict(case["company"])
    for period_label in case["periods"]:
        key = case["name"] + ("" if period_label is None else "@" + period_label.replace(" ", "_"))
        try:
            source = parse_workbook(os.path.join(data, case["ledger"]))
            result = process_transactions(source, settings)
            if period_label is not None:
                period = next((p for p in result.periods if p.label == period_label), None)
                if period is None:
                    raise ValueError(f"과세기간 선택지에 없음: {period_label}")
                result = process_transactions(source, settings, period)
            with tempfile.TemporaryDirectory() as tmp:
                path = os.path.join(tmp, "out.xlsx")
                export_workbook(result, path)
                record = {
                    "workbook": workbook_model(path),
                    "passed": result.validation_passed,
                    "period": result.period.label if result.period else None,
                    "periods": [p.label for p in result.periods],
                }
            print(f"{key}: {'검산 완료' if result.validation_passed else '검산 실패'}")
        except Exception as exc:  # 원본이 멈추는 경우도 기대값이다
            record = {"error": str(exc.args[0]) if isinstance(exc, KeyError) and exc.args else str(exc)}
            print(f"{key}: 오류 - {record['error'][:80]}")
        with open(os.path.join(out_dir, key + ".json"), "w", encoding="utf-8") as f:
            json.dump(record, f, ensure_ascii=False, separators=(",", ":"), sort_keys=True)
