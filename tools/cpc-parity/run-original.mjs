// 원본 건별_v5.0.html의 runProc를 그대로 꺼내 Node에서 실행하고, 결과 행과 로그를 기대값으로 저장한다.
// 사용법: TZ=UTC node run-original.mjs <건별_v5.0.html> <cases.json> <입력 폴더> <기대값.json>
// TZ=UTC로 실행한다. Node는 한국 시간대에서 1899년 기준 날짜 셀을 전날 23:59:08로 읽는데(브라우저는 정상),
// 이 차이는 원본 도구를 브라우저에서 쓸 때는 생기지 않으므로 기대값에 넣지 않는다.
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const XLSX = require('xlsx');
const [htmlPath, casesPath, inputDir, outPath] = process.argv.slice(2);
const html = fs.readFileSync(htmlPath, 'utf8');
const cases = JSON.parse(fs.readFileSync(casesPath, 'utf8'));

// 원본 스크립트에서 필요한 부분을 그대로 잘라 낸다.
// - 계산 함수: `const randGen`부터 `function App()` 직전까지(파일 최상위)
// - getNum: App 안의 한 줄 정의
// - runProc: App 안에서 `const runProc = async () => {`부터 들여쓰기 2칸의 `};`까지
function slice(from, to) {
  const s = html.indexOf(from);
  if (s < 0) throw new Error(`찾을 수 없음: ${from}`);
  const e = html.indexOf(to, s);
  if (e < 0) throw new Error(`끝을 찾을 수 없음: ${to}`);
  return html.slice(s, e);
}
const helpers = [
  slice('const randGen = ', 'function App()'),
  slice('const getNum = ', '\n'),
  slice('const runProc = async () => {', '\n  };\n') + '\n  };',
].join('\n');

const results = [];
for (const c of cases) {
  const bytes = fs.readFileSync(path.join(inputDir, c.file));
  const logs = [];
  const alerts = [];
  let written = null;
  const state = {
    file: c.noFile ? null : { name: c.fileName, bytes },
    isTax: c.isTax ?? true,
    taxCode: c.taxCode ?? '14',
    tab: c.tab ?? 'term',
    v1A: c.v1A ?? '', v1B: c.v1B ?? '', v2A: c.v2A ?? '', v2B: c.v2B ?? '',
    g1P: !!c.g1P, g1A: !!c.g1A, g2P: !!c.g2P, g2A: !!c.g2A,
    mAmts: c.mAmts ?? Array(12).fill(''),
    u250: !!c.u250,
    unit: c.unit ?? 1000,
    minA: c.minA ?? '', maxA: c.maxA ?? '',
    item: c.item ?? '건축자재',
    bAcc: c.bAcc ?? '401', oAcc: c.oAcc ?? '101',
  };
  const sandbox = {
    ...state,
    console,
    Promise,
    XLSX: {
      ...XLSX,
      writeFile: (wb, name) => { written = { wb, name }; },
    },
    setTimeout,
    queueMicrotask,
    setIsProc: () => {},
    setLogs: (v) => { if (Array.isArray(v)) logs.length = 0; },
    log: (msg) => logs.push(msg),
    alert: (msg) => alerts.push(msg),
    cRef: { current: false },
    FileReader: class {
      readAsArrayBuffer(f) {
        const buf = f.bytes.buffer.slice(f.bytes.byteOffset, f.bytes.byteOffset + f.bytes.byteLength);
        queueMicrotask(() => this.onload({ target: { result: buf } }));
      }
    },
  };
  vm.createContext(sandbox);
  vm.runInContext(`${helpers}\nthis.__run = runProc;`, sandbox);
  await sandbox.__run();

  let rows = null;
  let outName = null;
  if (written) {
    const ws = written.wb.Sheets[written.wb.SheetNames[0]];
    const aoa = XLSX.utils.sheet_to_json(ws, { header: 1, raw: true, defval: null });
    rows = aoa.slice(1);
    outName = written.name;
  }
  results.push({ name: c.name, logs, alerts, rows, outName });
  console.log(`${c.name}: ${rows ? rows.length + '행' : '결과 없음'} / 로그 ${logs.length}줄`);
}

fs.writeFileSync(outPath, JSON.stringify(results, null, 1) + '\n');
console.log('기대값 저장:', outPath);
