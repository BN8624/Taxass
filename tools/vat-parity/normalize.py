"""결과 엑셀을 비교하기 쉬운 JSON 모양으로 풀어 쓴다(값·수식·자료형·서식·병합·열 너비·행 높이·틀 고정·인쇄 설정·자동 필터).

병합으로 가려진 셀(병합 범위의 왼쪽 위가 아닌 셀)은 보지 않는다. 숫자는 실수로, 날짜는 ISO 문자열로 맞춘다.
"""

import datetime as dt
import json
import sys

import openpyxl
from openpyxl.cell.cell import MergedCell


def color(c):
    if c is None or c.type != "rgb" or c.rgb is None:
        return None
    return str(c.rgb)[-6:].upper()


def side(s):
    if s is None or s.style is None:
        return None
    return [s.style, color(s.color)]


def cell_model(cell):
    v = cell.value
    t = cell.data_type
    if isinstance(v, bool):
        val = v
    elif isinstance(v, (int, float)):
        val = float(v)
    elif isinstance(v, (dt.datetime, dt.date)):
        val = v.isoformat()
        t = "d"
    elif v is None or v == "":
        val = None
        t = "empty"
    else:
        val = str(v)
    f = cell.font
    a = cell.alignment
    fill = cell.fill
    b = cell.border
    return {
        "v": val,
        "t": t,
        "fmt": cell.number_format,
        "font": [f.name, float(f.sz) if f.sz else 11.0, bool(f.b), color(f.color)],  # 크기 없음은 엑셀 기본 11
        "fill": color(fill.fgColor) if fill is not None and fill.fill_type == "solid" else None,
        "align": [a.horizontal, a.vertical, bool(a.wrap_text)],
        "border": [side(b.left), side(b.right), side(b.top), side(b.bottom)],
    }


def sheet_model(ws):
    """셀은 [값, 자료형, 서식 번호]로 줄이고 서식은 styles 목록에 한 번만 적는다."""
    cells = {}
    styles = []
    index = {}
    for row in ws.iter_rows():
        for cell in row:
            if isinstance(cell, MergedCell):
                continue
            m = cell_model(cell)
            default = m["v"] is None and m["fill"] is None and m["border"] == [None, None, None, None] and not m["font"][2]
            if default and m["fmt"] == "General" and m["align"] == [None, None, False]:
                continue
            style = json.dumps([m["fmt"], m["font"], m["fill"], m["align"], m["border"]], ensure_ascii=False)
            if style not in index:
                index[style] = len(styles)
                styles.append(json.loads(style))
            cells[cell.coordinate] = [m["v"], m["t"], index[style]]
    # 같은 너비의 이웃 열을 한 범위로 쓰는 프로그램도 있어 열마다 풀어 적는다.
    widths = {}
    for k, d in ws.column_dimensions.items():
        if d.width is None or not d.customWidth:
            continue
        lo = d.min or openpyxl.utils.column_index_from_string(k)
        hi = d.max or lo
        for idx in range(lo, hi + 1):
            widths[openpyxl.utils.get_column_letter(idx)] = round(float(d.width), 4)
    heights = {str(k): float(d.height) for k, d in ws.row_dimensions.items() if d.height is not None}
    ps = ws.page_setup
    pm = ws.page_margins
    return {
        "cells": cells,
        "styles": styles,
        "merges": sorted(str(r) for r in ws.merged_cells.ranges),
        "widths": widths,
        "heights": heights,
        "freeze": ws.freeze_panes,
        "gridlines": bool(ws.sheet_view.showGridLines) if ws.sheet_view.showGridLines is not None else True,
        "print_area": ws.print_area.replace("'", "").replace("$", "") if ws.print_area else None,
        "page": {
            "orientation": ps.orientation or "portrait",  # 빈 값은 엑셀 기본(세로)
            "paper": str(ps.paperSize) if ps.paperSize is not None else None,
            # 빠진 값은 엑셀 기본값 1로 본다.
            "fitToWidth": str(ps.fitToWidth) if ps.fitToWidth is not None else "1",
            "fitToHeight": str(ps.fitToHeight) if ps.fitToHeight is not None else "1",
            "fitToPage": bool(ws.sheet_properties.pageSetUpPr.fitToPage) if ws.sheet_properties.pageSetUpPr else False,
            "margins": [pm.left, pm.right, pm.top, pm.bottom, pm.header, pm.footer],
        },
        "autofilter": ws.auto_filter.ref,
    }


def workbook_model(path):
    wb = openpyxl.load_workbook(path)
    return {"sheets": wb.sheetnames, "model": {ws.title: sheet_model(ws) for ws in wb.worksheets}}


if __name__ == "__main__":
    json.dump(workbook_model(sys.argv[1]), sys.stdout, ensure_ascii=False, indent=1)
