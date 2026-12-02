#!/usr/bin/env bash
# 원본 Payroll(C#)을 Mono로 빌드해 각 묶음을 처리하고, 결과를 기대값으로 저장한다.
# 사용법: ./run_original.sh <Payroll 저장소 경로> <자료 폴더>
#   성공한 묶음: <묶음>/expected.xlsx, 오류로 멈춘 묶음: <묶음>/expected-error.txt
# 필요: mono-devel (mcs, mono)
set -euo pipefail
src="$1"
data="$2"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mcs -nologo -target:exe -codepage:utf8 -out:"$work/Payroll.exe" \
  -resource:"$src/assets/template.xlsx",Template.xlsx \
  -r:System.Xml.Linq -r:System.IO.Compression -r:System.IO.Compression.FileSystem \
  -r:System.Windows.Forms -r:System.Drawing \
  "$src"/src/*.cs
export LANG=C.UTF-8 LC_ALL=C.UTF-8
for dir in "$data"/*/; do
  dir="${dir%/}"
  rm -f "$dir/expected.xlsx" "$dir/expected-error.txt"
  mapfile -t inputs < <(find "$dir" -maxdepth 1 -name '*.xlsx' ! -name 'expected.xlsx' | sort)
  if (cd "$dir" && mono "$work/Payroll.exe" --generate "${inputs[@]}" "$dir/expected.xlsx" 2> "$work/err.txt"); then
    echo "$(basename "$dir"): 결과 생성"
  else
    tr -d '\r' < "$work/err.txt" | sed -e '$a\' > "$dir/expected-error.txt"
    rm -f "$dir/expected.xlsx"
    echo "$(basename "$dir"): 오류 - $(cat "$dir/expected-error.txt")"
  fi
done
