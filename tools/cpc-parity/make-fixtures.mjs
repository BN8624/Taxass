// 비교용 가짜 매출 원장 엑셀을 만든다. 실제 업체·거래처 자료는 쓰지 않는다.
// 사용법: node make-fixtures.mjs <출력 폴더>
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const XLSX = require('xlsx');

const outDir = process.argv[2];
if (!outDir) throw new Error('출력 폴더를 지정하세요.');
fs.mkdirSync(outDir, { recursive: true });

// 결정적 난수(LCG)
let seed = 20241202;
const rnd = () => {
  seed = (Math.imul(seed, 1103515245) + 12345) | 0;
  return (seed >>> 0) / 4294967296;
};
const pick = (arr) => arr[Math.floor(rnd() * arr.length)];
const pad = (n) => String(n).padStart(2, '0');
const daysIn = (y, m) => new Date(y, m, 0).getDate();
const header = ['구분', '전표일자', '거래처', '품명', '공급가액', '부가세', '합계'];
const parties = ['거래처A', '거래처B', '거래처C', '(주)가상상사', '테스트상회'];

function ledgerRows({ year, months, perDay = [0, 3], dateFn, amountFn, extra = () => [] }) {
  const rows = [];
  for (const m of months) {
    for (let d = 1; d <= daysIn(year, m); d += 1) {
      const n = perDay[0] + Math.floor(rnd() * (perDay[1] - perDay[0] + 1));
      for (let k = 0; k < n; k += 1) {
        const total = Math.round((5000 + rnd() * 400000) / 10) * 10;
        const supply = Math.round(total / 1.1);
        rows.push(['매출', dateFn(year, m, d), pick(parties), '상품', supply, total - supply, amountFn(total)]);
      }
    }
  }
  return rows.concat(extra());
}

function write(name, aoa, { dates = false } = {}) {
  const ws = XLSX.utils.aoa_to_sheet(aoa, dates ? { cellDates: true, dateNF: 'yyyy-mm-dd' } : {});
  const wb = XLSX.utils.book_new();
  XLSX.utils.book_append_sheet(wb, ws, '매입매출장');
  XLSX.writeFile(wb, path.join(outDir, name), { bookType: 'xlsx' });
}

// 1) 날짜 셀(엑셀 날짜 서식) + 숫자 금액, 1년치
write('date-cells.xlsx', [header, ...ledgerRows({
  year: 2024,
  months: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
  dateFn: (y, m, d) => new Date(Date.UTC(y, m - 1, d)),
  amountFn: (t) => t,
})], { dates: true });

// 2) 텍스트 날짜 여러 형식 + 텍스트 금액(쉼표·통화·괄호 음수) + 해석 불가 행
write('text-mixed.xlsx', [header, ...ledgerRows({
  year: 2024,
  months: [1, 2, 3, 4, 5, 6],
  dateFn: (y, m, d) => pick([
    `${y}.${pad(m)}.${pad(d)}`,
    `${y}-${m}-${d}`,
    `${y}년 ${m}월 ${d}일`,
    `${String(y).slice(2)}.${pad(m)}.${pad(d)}`,
    `${y}${pad(m)}${pad(d)}`,
  ]),
  amountFn: (t) => pick([`${t.toLocaleString('en-US')}`, `₩${t.toLocaleString('en-US')}`, `${t}원`, t]),
  extra: () => [
    ['매출', '날짜아님', '거래처A', '상품', 0, 0, '1,000'],
    ['매출', '2024.02.30', '거래처B', '상품', 0, 0, 1000],
    ['매출', '2024.03.15', '거래처C', '상품', 0, 0, '(5,000)'],
    ['매출', '2024.03.16', '거래처C', '상품', 0, 0, '금액오류'],
    ['매출', '', '', '', '', '', ''],
  ],
})]);

// 3) 일/월/연 텍스트 날짜(첫 숫자가 12를 넘는 행 포함), 하반기
write('dmy-text.xlsx', [header, ...ledgerRows({
  year: 2024,
  months: [7, 8, 9, 10, 11, 12],
  dateFn: (y, m, d) => `${d}/${m}/${y}`,
  amountFn: (t) => t,
})]);

// 4) 오타 연도가 섞인 원장
write('typo-year.xlsx', [header, ...ledgerRows({
  year: 2024,
  months: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
  perDay: [0, 2],
  dateFn: (y, m, d) => `${y}-${pad(m)}-${pad(d)}`,
  amountFn: (t) => t,
  extra: () => [
    ['매출', '2023-12-31', '거래처A', '상품', 0, 0, 50000],
    ['매출', '2204-05-05', '거래처B', '상품', 0, 0, 70000],
  ],
})]);

// 5) 상반기 자료만 있는 원장(하반기 요청 시 오류)
write('first-half-only.xlsx', [header, ...ledgerRows({
  year: 2024,
  months: [1, 2, 3, 4, 5, 6],
  dateFn: (y, m, d) => `${y}.${pad(m)}.${pad(d)}`,
  amountFn: (t) => t,
})]);

// 6) 날짜 제외율이 20%를 넘는 원장
{
  const rows = ledgerRows({
    year: 2024,
    months: [3],
    perDay: [1, 1],
    dateFn: (y, m, d) => `${y}.${pad(m)}.${pad(d)}`,
    amountFn: (t) => t,
  });
  for (let i = 0; i < 12; i += 1) rows.push(['매출', `잘못된날짜${i}`, '거래처A', '상품', 0, 0, 1000]);
  write('bad-dates.xlsx', [header, ...rows]);
}

// 7) 열 이름이 다른 원장(일자/금액), 빈 머리글 열 포함
write('alt-headers.xlsx', [['번호', '거래일자', null, '공급가', '금액'], ...ledgerRows({
  year: 2025,
  months: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
  perDay: [0, 1],
  dateFn: (y, m, d) => `${y}/${pad(m)}/${pad(d)}`,
  amountFn: (t) => t,
}).map((r, i) => [i + 1, r[1], '', r[4], r[6]])]);

console.log('fixtures written to', outDir);
