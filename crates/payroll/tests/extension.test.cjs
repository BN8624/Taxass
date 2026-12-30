// 가짜 크롬 이벤트로 위하고 확장의 재시도·파일 선택·누락 표시를 확인한다.
const test = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const vm = require("node:vm");
const script = (name) => readFileSync(join(__dirname, "../extension", name), "utf8");
const event = () => ({ addListener(fn) { this.emit = fn; } });
const site = "blob:https://smarta.wehagot.com/test";

// 사이트 접근 권한과 허용 화면 탭만 흉내 낸다.
function allowScreen(chrome, access) {
  chrome.permissions = { contains: async ({ origins }) => { access.asked.push(...origins); return access.granted; } };
  chrome.runtime.getURL = (path) => "chrome-extension://test/" + path;
  chrome.runtime.getContexts = async () => []; // 막 연 탭은 실제 크롬에서도 아직 안 나온다.
  const update = chrome.tabs.update;
  chrome.tabs.update = async (id, change) => (id === 99 ? { id, windowId: 1 } : update?.(id, change));
  chrome.tabs.create = async ({ url }) => { access.opened.push(url); return { id: 99, windowId: 1 }; };
  chrome.windows ??= { update() {} };
}

// 두 스크립트 사이의 메시지와 다운로드 이벤트만 흉내 낸다. 실제 파일이나 사이트는 쓰지 않는다.
const scoped = {
  type: "runScoped", id: 2, company: "가상상사", year: 2026, tabId: 7,
  kinds: ["monthly", "exits", "daily"], months: Array.from({ length: 12 }, (_, n) => n + 1),
};
async function browser(manual = false, start = scoped) {
  const sent = [], items = [];
  const tab = { id: 7, windowId: 1, title: `메인화면(${start.year}) - 가상상사` };
  let onTerminal;
  const terminal = new Promise((resolve) => { onTerminal = resolve; });
  const port = { onMessage: event(), onDisconnect: event(), postMessage(m) {
    sent.push(m);
    if (m.type === "done" || m.type === "failed") onTerminal(m);
  } };
  const receive = event();
  const tabs = [tab], activated = [], runs = [], reloads = [];
  let nonce = null;
  const chrome = {
    runtime: {
      connectNative: () => port, getManifest: () => ({}), onMessage: event(), onInstalled: event(), onStartup: event(),
      reload: () => reloads.push(Date.now()),
    },
    tabs: {
      query: async ({ url }) => (url ? tabs.filter((t) => !t.url || [url].flat().some((p) => t.url.startsWith(p.slice(0, -1)))) : [...tabs, { id: 50 }, { id: 51 }]), update: (id) => activated.push(id), onRemoved: event(), onUpdated: event(),
      async sendMessage(id, m) {
        if (m.type === "runScoped" && !manual) { runs.push(m); return { started: true }; }
        let reply;
        reply = await new Promise((resolve) => {
          if (receive.emit(m, {}, resolve) !== true) resolve();
        });
        if (m.type.startsWith("probe")) nonce = reply?.nonce;
        if (m.type === "runScoped" && reply?.started) runs.push(m);
        return reply;
      },
    },
    scripting: { executeScript: async ({ target }) => {
      if (tabs.find((t) => t.id === target.tabId)?.broken) throw Error("Frame with ID 0 is showing error page");
      return [{ result: true }];
    } },
    windows: { update() {}, getAll: async () => [{ id: 1 }, { id: 2 }] },
    alarms: { create() {}, onAlarm: event() },
    downloads: { onDeterminingFilename: event(), onChanged: event(), search: ({ id }, cb) => cb([items[id]]),
      removeFile: async (id) => { items[id].removed = true; }, cancel: async (id) => { items[id].cancelled = true; } },
  };
  const background = { chrome, navigator: { userAgent: "Chrome" }, URL, URLSearchParams, crypto, setTimeout, clearTimeout };
  const access = { granted: true, opened: [], asked: [] };
  allowScreen(chrome, access);
  vm.runInNewContext(script("access.js") + script("background.js"), background);
  async function send(msg) {
    port.onMessage.emit(msg);
    await new Promise(setImmediate);
    return sent.at(-1);
  }
  function message(m) {
    return new Promise((resolve) => {
      if (chrome.runtime.onMessage.emit({ ...m, nonce: m.nonce ?? nonce }, { tab }, resolve) !== true) resolve();
    });
  }
  const env = {
    chrome: { runtime: { id: "test", onMessage: receive, sendMessage: message } },
    window: { addEventListener(type, callback) { this[type] = callback; } },
    document: { title: tab.title, hasFocus: () => true, getElementById: () => null },
    location: new URL("https://smarta.wehagot.com/"), crypto, setTimeout, clearTimeout,
    TextEncoder, URL, URLSearchParams, Blob, AbortSignal, btoa,
    PerformanceObserver: class { constructor(fn) { this.emit = fn; } observe() { env.resource = (entry) => this.emit({ getEntries: () => [entry] }); } },
    KeyboardEvent: class { constructor(type, init) { Object.assign(this, init, { type }); } },
  };
  // 닫힌 함수에 시험용 화면만 연결한다.
  vm.runInNewContext(script("content.js").replace(/\}\)\(\);\s*$/, `
    window.download = download;
    window.arriveAtPayroll = () => {
      menu = goMain = async () => {};
      makePanel = () => ({ status() {}, log() {}, done() {} });
    };
    window.vat = { ledger: (rows, env) => ledgerGrid(rows, env), totals: (rows) => ledgerTotals(rows), splits: (rows, ledger) => compoundSplits(rows, ledger), quiet: () => { makePanel = () => ({ log() {}, status() {}, done() {} }); } };
    window.direct = {
      scope: (s) => { scope = s; },
      monthly: (ctx) => monthly(ctx),
      xlsx: (head, rows) => xlsx(payrollGrid(head, rows)),
      screen: (fn) => { monthlyScreen = fn; },
      ApiError,
      yearly: { daily, exits, business, other, retirement, interest },
      otherScreen, interestScreen,
      screens: (fn) => {
        dailyScreen = (c) => fn("일용직", c);
        exitsScreen = (c) => fn("중도퇴사자", c);
        businessScreen = (c) => fn("사업소득", c);
        otherScreen = (c) => fn("기타소득", c);
        retirementScreen = (c) => fn("퇴직소득", c);
        interestScreen = (c) => fn("이자배당소득", c);
      },
    };
    window.answers = (byKind) => {
      menu = goMain = async () => {};
      makePanel = () => ({ log() {}, status() {} });
      for (const step of STEPS) if (step[2] in byKind) step[1] = async (ctx) => { const a = byKind[step[2]]; return typeof a === "function" ? a(ctx) : a; };
    };
    window.scenario = () => {
      const fetched = [], entered = [];
      let mm;
      makePanel = () => ({ log() {}, status() {} });
      menu = async (_, menu) => entered.push(menu);
      goMain = async () => {};
      loadMonth = async (m) => { mm = m; return "ok"; };
      filledGrid = async () => ({});
      download = async (p, trigger, dialog, timeout, suffix) => { fetched.push(suffix); };
      document.querySelectorAll = () => [{ offsetParent: 1, textContent: "2026." + mm, getBoundingClientRect: () => ({ left: 0, top: 0 }) }];
      for (const step of STEPS) {
        if (step[2] !== "monthly") step[1] = async () => { entered.push(step[2]); return NONE; };
      }
      return { fetched, entered };
    };
    window.residenceScenario = async (screen, blank, ctx, stuck) => {
      const got = [], steps = [];
      let residence = "1.거주";
      menu = async (_, name) => { steps.push(name); };
      fullYear = typeIn = dismiss = async () => {};
      document.querySelectorAll = () => ["1.지급", "2024.01", "2024.12", residence, "전체"].map((textContent, left) =>
        ({ offsetParent: 1, textContent, getBoundingClientRect: () => ({ left, top: 0 }) }));
      choose = async (control, match) => { if (!stuck && control.textContent === residence && match("2.비거주")) residence = "2.비거주"; };
      queryOrFail = async () => { steps.push("조회 " + residence); };
      annualGrid = async (_, find, path) => { steps.push(path); return blank.includes(residence.slice(0, 2)) ? null : {}; };
      exportGrid = async (g, dy, path) => { got.push(path); };
      return { result: await window.direct[screen](ctx), got, steps };
    };
    window.grid = (canvas) => {
      quiet = async () => {};
      isEmpty = (grid) => grid.empty;
      return filledGrid(() => canvas, async () => true);
    };
    window.month = async (states, onQuery = () => {}) => {
      typeIn = async () => onQuery();
      settle = dismiss = async () => {};
      choose = async () => states.shift();
      const value = { offsetParent: 1, textContent: "2026.01", getBoundingClientRect: () => ({left:0,top:0}) };
      document.querySelectorAll = () => [value, {...value,textContent:""}];
      return loadMonth("01");
    };
    // 숨긴 메뉴와 안내창 질문도 상자의 textContent에 들어간다.
    window.cover = async (hiddenCopy) => {
      const hidden = (text) => ({ offsetParent: null, textContent: text, innerText: text, children: [] });
      const menu = hidden("근로소득 이동, 복사, 삭제");
      const notice = hidden("급여자료를 저장 후 [지급일자]를 실행하시겠습니까?");
      const copy = hidden(hiddenCopy ? "▪ 전월데이터를 복사하시겠습니까?" : "");
      const grid = { offsetParent: 1, textContent: "급여자료입력 2026.04 2. 급여+상여", innerText: "급여자료입력 2026.04 2. 급여+상여", children: [] };
      const page = {
        offsetParent: 1,
        textContent: menu.textContent + "x".repeat(1170) + grid.textContent + notice.textContent + copy.textContent,
        innerText: grid.innerText,
        children: [menu, { offsetParent: 1, textContent: grid.textContent + notice.textContent + copy.textContent, innerText: grid.innerText, children: [grid, notice, copy] }],
        parentElement: null,
        querySelectorAll: () => [],
      };
      document.querySelectorAll = (q) => (q === "*" ? [page, ...page.children, grid, notice, copy] : []);
      const found = !!copyPrompt();
      try {
        return { found, result: await refuseCopy(0), stopped };
      } catch (e) {
        return { found, error: e.message, stopped };
      }
    };
    // 복사 창이 아닌 '예/아니오' 확인 창이 떠 있을 때 키를 보내는지 본다. 엔터가 그 창의 '예'를 누르면 위하고에 자료가 저장된다.
    window.press = (question, labels) => {
      const sent = [];
      const field = { offsetParent: 1, textContent: "", children: [], dispatchEvent: (e) => sent.push(e.key) };
      const box = { offsetParent: 1, parentElement: null };
      const msg = { offsetParent: 1, textContent: question, innerText: question, children: [], parentElement: box };
      const buttons = labels.map((t) => ({ offsetParent: 1, textContent: t, innerText: t, children: [], parentElement: box }));
      Object.assign(box, { textContent: question + labels.join(""), innerText: question + labels.join(""), children: [msg, ...buttons], querySelectorAll: (q) => (q === "button" ? buttons : []) });
      document.querySelectorAll = (q) => (q === "button" ? buttons : q === "*" ? [box, msg, ...buttons, field] : []);
      try {
        key(field, "Enter");
        return { sent, stopped };
      } catch (e) {
        return { sent, stopped, error: e.message };
      }
    };
    window.refuse = async (labels) => {
      const clicked = [];
      const box = { offsetParent: 1, parentElement: null };
      // 실제 창처럼 '복사'가 든 글이 질문 줄 앞에도 있다.
      const note = { offsetParent: 1, textContent: "1. 전월에 입력된 소득세등은 그대로 복사됩니다.", children: [], parentElement: box };
      const msg = { offsetParent: 1, textContent: "▪ 전월데이터를 복사하시겠습니까?", children: [], parentElement: box };
      const buttons = labels.map((t) => ({ offsetParent: 1, textContent: t, children: [], click() { clicked.push(t); if (t === "아니오") { msg.offsetParent = null; note.offsetParent = null; } } }));
      Object.assign(box, { textContent: note.textContent + msg.textContent + labels.join(""), children: [note, msg, ...buttons], querySelectorAll: (q) => (q === "button" ? buttons : []) });
      // 브라우저의 innerText처럼 숨은 자식의 글은 빼고 돌려준다.
      Object.defineProperty(box, "innerText", { get: () => box.children.filter((c) => c.offsetParent).map((c) => c.textContent).join("") });
      document.querySelectorAll = (q) => (q === "*" ? [box, note, msg, ...buttons] : []);
      try {
        return { result: await refuseCopy(50), clicked, stopped };
      } catch (e) {
        // 멈춘 뒤 다음 동작이 알리는 이유(받기 단계가 끝날 때 이 문구로 멈춤을 알린다).
        let next = "";
        try { front(); } catch (f) { next = f.message; }
        return { error: e.message, clicked, stopped, next };
      }
    };
  })();`), env);
  function offer(filename, url = site, fileSize = 10) {
    const id = items.length;
    chrome.downloads.onDeterminingFilename.emit({ id, url, filename }, (s) => items.push({ ...s, fileSize }));
    return { ...items[id], left: () => items[id], complete: () => chrome.downloads.onChanged.emit({ id, state: { current: "complete" } }) };
  }
  if (!manual) {
    assert.equal((await send({ type: "probe", id: 1 })).type, "site");
    assert.equal((await send(start)).type, "started");
  }
  return {
    access, tabs, activated, runs, sent, send, message, env, reloads, background, terminal,
    reload: async () => {
      chrome.tabs.onUpdated.emit(tab.id, { status: "loading" });
      chrome.tabs.onUpdated.emit(tab.id, { status: "complete" });
      await new Promise(setImmediate);
    },
    move: (url) => chrome.tabs.onUpdated.emit(tab.id, { url }),
    disconnect: () => port.onDisconnect.emit(),
    get: (name, trigger, suffix) => env.window.download(name, trigger, false, 80, suffix),
    month: env.window.month,
    refuse: env.window.refuse,
    cover: env.window.cover,
    press: env.window.press,
    grid: env.window.grid,
    offer,
    async finish() {
      await message({ type: "finished", todo: [] });
      return Array.from(sent.at(-1).files);
    },
  };
}

test("엑셀변환 실패 뒤 재시도해도 다음 종류의 파일을 덮어쓰지 않는다", async () => {
  const b = await browser();
  await assert.rejects(b.get("daily.xlsx", () => { throw Error("메뉴 없음"); }), /메뉴 없음/);
  for (const path of ["daily.xlsx", "exits.xlsx"]) {
    assert.equal(await b.get(path, () => b.offer("export.xlsx").complete()), path);
  }
  assert.deepEqual(await b.finish(), ["daily.xlsx", "exits.xlsx"]);
});

test("위하고 탭이 안 보일 때 권한이 꺼져 있으면 허용 화면을 한 번만 열고, 켜져 있으면 탭 안내를 한다", async () => {
  const b = await browser(true);
  b.tabs.length = 0;
  const none = await b.send({ type: "probe", id: 1 });
  assert.match(none.message, /업체 화면이 없습니다/);
  assert.equal(none.elsewhere, "tab");
  assert.deepEqual(b.access.opened, []);
  b.access.granted = false;
  for (const [id, type] of [[2, "probe"], [3, "probeVat"]]) {
    const denied = await b.send({ type, id });
    assert.equal(denied.type, "refused");
    assert.match(denied.message, /위하고 사이트 접근 권한이 꺼져/);
    assert.equal(denied.elsewhere, "access");
  }
  assert.deepEqual(b.access.opened, ["chrome-extension://test/access.html"]);
});

test("연결 진단은 받는 중에도 권한·탭 개수·화면 종류만 답하고 업체명은 보내지 않는다", async () => {
  const b = await browser();
  const ask = async (round) => {
    await b.send({ type: "diagnose", round });
    for (let n = 0; n < 50 && b.sent.at(-1).round !== round; n++) await new Promise(setImmediate);
    return JSON.parse(JSON.stringify(b.sent.at(-1)));
  };
  const fine = { asleep: 0, unreadable: 0 };
  assert.deepEqual(await ask(3), {
    type: "diagnosis", round: 3, windows: 2, allTabs: 3,
    wehago: { access: true, tabs: 1, mains: 1, screen: "year", ...fine }, card: { access: true, tabs: 1, ...fine },
  });
  assert.equal(b.sent.some((m) => m.type === "failed"), false);
  assert.deepEqual(b.access.opened, []);
  b.tabs[0].title = "메인화면(24기) - 가상상사";
  assert.equal((await ask(4)).wehago.screen, "term");
  b.tabs[0].title = "메인화면";
  assert.equal((await ask(5)).wehago.screen, null);
  b.tabs[0].title = "급여자료입력";
  assert.equal((await ask(6)).wehago.mains, 0);
  b.tabs[0].broken = true;
  assert.equal((await ask(8)).card.unreadable, 1, "탭이 있어도 읽을 수 없으면 알린다");
  b.tabs[0].discarded = true;
  const { asleep, unreadable } = (await ask(9)).card;
  assert.deepEqual([asleep, unreadable], [1, 0]);
  b.access.granted = false;
  b.tabs.length = 0;
  const none = await ask(7);
  assert.deepEqual(none.wehago, { access: false, tabs: 0, mains: 0, screen: null, ...fine });
  assert.deepEqual([none.windows, none.allTabs], [2, 2], "사이트 탭을 못 봐도 전체 개수는 보낸다");
  assert.deepEqual(b.access.opened, [], "진단만으로는 허용 화면을 열지 않는다");
});

test("열린 화면 물음에는 탭 제목·주소만 읽어 업체·연도·기수를 답하고 받기를 건드리지 않는다", async () => {
  const b = await browser();
  const look = async () => {
    const count = () => b.sent.filter((m) => m.type === "screen").length;
    const before = count();
    await b.send({ type: "look" });
    for (let n = 0; n < 50 && count() === before; n++) await new Promise(setImmediate);
    return JSON.parse(JSON.stringify(b.sent.findLast((m) => m.type === "screen")));
  };
  const base = { type: "screen", access: true, tabs: 1, mains: 1, asleep: false, company: "가상상사", year: null, gisu: null, companyCode: "" };
  assert.deepEqual(await look(), { ...base, year: 2026 });
  b.tabs[0].title = "메인화면(16기) - 가상상사";
  b.tabs[0].url = "https://smarta.wehagot.com/#/main?cNum=0000000&taxNum=1&taxAccounts=16";
  assert.deepEqual(await look(), { ...base, gisu: 16, companyCode: "0000000" });
  b.tabs[0].title = "급여자료입력";
  assert.deepEqual(await look(), { ...base, mains: 0, company: "" });
  assert.equal(b.sent.some((m) => m.type === "failed"), false);
});

const HOSTS = ["https://smarta.wehagot.com", "https://smarta.wehago.com"];
test("확장 선언과 두 스크립트가 같은 위하고 주소를 쓴다", () => {
  const manifest = JSON.parse(script("manifest.json"));
  const sites = HOSTS.map((h) => h + "/*");
  assert.deepEqual(manifest.host_permissions, [...sites, "https://www.cardsales.or.kr/*"]);
  assert.deepEqual(manifest.content_scripts[0].matches, sites);
  assert.ok(script("background.js").includes(`const SITES = ${JSON.stringify(sites).replace(",", ", ")};`));
  assert.ok(script("content.js").includes(`const HOSTS = ${JSON.stringify(HOSTS).replace(",", ", ")};`));
});

for (const host of HOSTS) {
  test(`위하고 T가 ${host}로 열려도 업체를 찾고 받는다`, async () => {
    const pay = await browser(true);
    server(pay, normal({}));
    const hr = pay.env.location.href.replace(HOSTS[0], host);
    pay.env.location = new URL(hr);
    pay.tabs[0].url = hr;
    pay.access.granted = false;
    const screen = await pay.send({ type: "look" });
    assert.deepEqual([screen.access, screen.tabs, screen.company, screen.gisu], [true, 1, "가상상사", 45], "보이는 탭이 있으면 다른 주소의 권한은 막지 않는다");
    assert.equal((await pay.send({ type: "probe", id: 1 })).type, "site");
    pay.env.window.answers({ daily: undefined });
    await pay.send({ ...scoped, kinds: ["daily"], months: [] });
    assert.equal(pay.runs.length, 1, "화면 스크립트가 받기를 시작한다");

    const vat = await vatBrowser();
    const s = vatServer(vat);
    vat.env.location = new URL(vat.env.location.href.replace(HOSTS[0], host));
    vat.tabs[0].url = vat.env.location.href;
    assert.equal((await vat.send({ type: "probeVat", id: 1 })).year, 2026);
    assert.equal((await vat.send(VAT_RUN)).type, "started");
    assert.equal((await settled(vat)).files.length, 1);
    assert.ok(s.calls.every((c) => c.u.origin === "https://api.wehago.com"));

    const files = await browser();
    await files.get("daily.xlsx", () => files.offer("export.xlsx", `blob:${host}/test`).complete());
    assert.deepEqual(await files.finish(), ["daily.xlsx"]);
  });
}

test("위하고와 비슷한 다른 주소의 탭은 위하고로 보지 않는다", async () => {
  const b = await browser(true);
  for (const url of ["https://www.wehago.com/#/main", "https://smarta.wehago.com.example/", "http://smarta.wehago.com/"]) {
    b.tabs[0].url = url;
    assert.equal((await b.send({ type: "probe", id: 1 })).elsewhere, "tab", url);
  }
});

test("인사와 회계를 함께 열면 업체 표시와 진단은 업무별 탭만 확인한다", async () => {
  const b = await browser(true);
  b.tabs.unshift({ id: 9, title: "메인화면(15기) - 가상회계", discarded: true });
  const screen = await b.send({ type: "look" });
  assert.equal(screen.payroll.company, "가상상사");
  assert.equal(screen.payroll.year, 2026);
  assert.equal(screen.accounting.company, "가상회계");
  assert.equal(screen.accounting.gisu, 15);
  const answer = await b.send({ type: "diagnose", round: 1 });
  assert.equal(answer.wehago.payroll.screen, "year");
  assert.equal(answer.wehago.payroll.asleep, 0);
  assert.equal(answer.wehago.accounting.screen, "term");
  assert.equal(answer.wehago.accounting.asleep, 1);
  assert.doesNotMatch(JSON.stringify(answer), /가상/);
});

test("인사와 회계를 함께 열면 급여는 인사만 고르고 같은 종류의 중복은 막는다", async () => {
  const b = await browser(true);
  b.tabs.unshift({ id: 9, title: "메인화면(15기) - 가상상사" });
  b.env.window.answers({ daily: { state: "got", text: "받음" } });
  assert.equal((await b.send({ type: "probe", id: 1 })).tabId, 7);
  b.tabs.reverse();
  await b.send({ ...scoped, kinds: ["daily"], months: [] });
  assert.equal((await settled(b)).results.daily, "got");
  assert.deepEqual(b.activated, [7]);
  for (const [type, title] of [["probe", "2026"], ["probeVat", "15기"], ["probeLedger", "15기"]]) {
    const d = await browser(true);
    d.tabs.push({ id: 8, title: "메인화면(15기) - 가상상사" }, { id: 9, title: `메인화면(${title}) - 가상다른` });
    assert.match((await d.send({ type, id: 1 })).message, /여러 개/);
    assert.deepEqual(d.activated, []);
  }
});

test("인사와 회계를 함께 열고 확인한 회계 탭이 바뀌면 같은 업체라도 받지 않는다", async () => {
  const b = await vatBrowser();
  const server = vatServer(b);
  b.tabs.push({ id: 9, title: "메인화면(2026) - 가상상사" });
  assert.equal((await b.send({ type: "probeVat", id: 1 })).tabId, 7);
  b.tabs[0].id = 10;
  assert.equal((await b.send(VAT_RUN)).type, "refused");
  assert.deepEqual(b.activated, []);
  assert.deepEqual(server.calls, []);
});

test("앱 연결이 끊기면 대기 중인 파일의 경로를 해제하고 즉시 실패한다", async () => {
  const b = await browser();
  await assert.rejects(b.get("daily.xlsx", () => {
    b.disconnect();
    assert.equal(b.offer("other.xlsx").filename, undefined);
  }), /연결/);
});

test("정상 실행은 급여대장 12개월과 나머지 6종을 한 번씩 전달한다", async () => {
  const b = await browser();
  const files = [];
  for (let month = 1; month <= 12; month++) {
    const suffix = "2026" + String(month).padStart(2, "0") + ".xlsx";
    await b.get("pay/{name}", () => b.offer("가상상사-" + suffix).complete(), suffix);
    files.push("pay/가상상사-" + suffix);
  }
  for (const kind of ["일용직", "중도퇴사자", "사업소득", "기타소득", "퇴직소득", "이자배당소득"]) {
    const path = "pay/가상-" + kind + "-2026.xlsx";
    await b.get(path, () => b.offer("export.xlsx").complete());
    files.push(path);
  }
  assert.deepEqual(await b.finish(), files);
});

test("다른 사이트의 파일과 위하고의 엑셀 외 파일은 그대로 둔다", async () => {
  const b = await browser();
  await b.get("daily.xlsx", () => {
    for (const url of ["blob:https://other.example/test", "data:text/plain,test", "https://wehago.com.example/x"]) {
      assert.equal(b.offer("other.xlsx", url).filename, undefined);
    }
    assert.equal(b.offer("other.pdf").filename, undefined);
    b.offer("export.xlsx").complete();
  });
  assert.deepEqual(await b.finish(), ["daily.xlsx"]);
});

test("이전 요청의 늦은 완료와 빈 파일은 목록에 넣지 않는다", async () => {
  const b = await browser();
  let late;
  await assert.rejects(b.get("daily.xlsx", () => { late = b.offer("export.xlsx"); }));
  await assert.rejects(b.get("empty.xlsx", () => b.offer("empty.xlsx", site, 0).complete()));
  assert.equal(await b.get("exits.xlsx", () => {
    late.complete();
    b.offer("export.xlsx").complete();
  }), "exits.xlsx");
  assert.deepEqual(await b.finish(), ["exits.xlsx"]);
});

test("다른 달의 급여대장을 이번 달 경로에 저장하거나 완료 목록에 넣지 않는다", async () => {
  const b = await browser();
  await b.get("pay/{name}", () => {
    assert.equal(b.offer("가상상사-202602.xlsx").filename, undefined);
    assert.equal(b.offer("다른회사-202601.xlsx").filename, undefined);
    b.offer("가상상사-202601.xlsx").complete();
  }, "202601.xlsx");
  assert.deepEqual(await b.finish(), ["pay/가상상사-202601.xlsx"]);
});

test("월 구분 목록: 세 번 빈 목록과 그 달 지급 조회의 정상 응답이 둘 다 있어야 자료 없음", async () => {
  const b = await browser();
  let now = 100;
  b.env.Date = class extends Date { static now() { return now; } };
  b.env.performance = { now: () => now };
  b.env.setTimeout = (fn,ms) => { now += ms; return setImmediate(fn); };
  const queried = (ym) => () => b.env.resource({ name: "https://api.wehago.com/smarta/swsa0101/func/pay_right/?ym_rvrs=" + ym, startTime: now, responseStatus: 200 });
  assert.equal(await b.month(["empty", "empty", "empty"]), "check");
  assert.equal(await b.month(["empty", "empty", "empty"], queried("202512")), "check");
  assert.equal(await b.month(["empty", "empty", "empty"], queried("202601")), "none");
  assert.equal(await b.month(["nomatch", "nomatch", "empty"], queried("202601")), "check");
  assert.equal(await b.month(["empty", "empty", "nomatch"], queried("202601")), "check");
});

test("예/아니오 확인 창이 떠 있으면 키를 보내지 않고 멈추며 그 창의 글을 알린다", async () => {
  const b = await browser();
  const r = b.press("급여자료를 저장 후 [지급일자]를 실행하시겠습니까?", ["예(Y)", "아니오(N)"]);
  assert.deepEqual([...r.sent], []);
  assert.equal(r.stopped, true);
  assert.match(r.error, /확인 창/);
  assert.match(r.error, /저장 후 \[지급일자\]를 실행하시겠습니까/);
  // 확인 창이 없으면 키는 그대로 간다.
  const c = await browser();
  const ok = c.press("", []);
  assert.deepEqual([...ok.sent], ["Enter", "Enter", "Enter"]);
  assert.equal(ok.stopped, false);
});

test("화면 전체 상자의 숨은 글이 이어져도 복사 창으로 보지 않는다", async () => {
  for (const hiddenCopy of [false, true]) {
    const b = await browser();
    const r = await b.cover(hiddenCopy);
    assert.equal(r.found, false, `숨은 복사 질문 ${hiddenCopy}`);
    assert.equal(r.result, false);
    assert.equal(r.stopped, false);
  }
});

test("복사할지 묻는 창은 예를 누르지 않고 닫으며, 닫을 단추가 없으면 멈춘다", async () => {
  const b = await browser();
  const ok = await b.refuse(["복사후 재계산", "아니오", "예(enter)"]);
  assert.equal(ok.result, true);
  assert.deepEqual([...ok.clicked], ["아니오"]);
  const c = await browser();
  const stuck = await c.refuse(["복사후 재계산", "예(enter)"]);
  assert.match(stuck.error, /멈췄습니다/);
  assert.equal(stuck.clicked.length, 0);
  assert.equal(stuck.stopped, true);
  // 연결이 끊긴 것이 아니므로 '연결이 끊겼습니다'가 아니라 직접 '아니오'를 누르라고 알린다.
  assert.match(stuck.next, /복사를 묻는 창.*직접 '아니오'/);
  assert.doesNotMatch(stuck.next, /연결이 끊겼/);
});

test("조회 표를 못 찾은 경우와 빈 표를 구분한다", async () => {
  const b = await browser();
  assert.equal(await b.grid({ empty: true }), null);
  await assert.rejects(b.grid(null), /표/);
});

test("확인만으로는 창 이동이나 다운로드가 없고, 업체·기수·탭이 바뀌면 받지 않는다", async () => {
  for (const change of [
    (b) => { b.tabs[0].title = "메인화면(2026) - 다른회사"; },
    (b) => { b.tabs[0].title = "메인화면(2025) - 가상상사"; },
    (b) => { b.tabs[0].id = 9; },
    (b) => { b.tabs[0].title = "급여자료입력"; },
    (b) => { b.tabs.push({ ...b.tabs[0], id: 10 }); },
    (b) => { b.env.document.title = "메인화면(2026) - 다른회사"; },
    (b) => { b.env.location.hash = "other"; },
    (b) => b.env.window.pagehide(),
    (b) => b.reload(),
  ]) {
    const b = await browser(true);
    const site = await b.send({ type: "probe", id: 1 });
    assert.deepEqual({ ...site }, { id: 1, type: "site", company: "가상상사", companyCode: "", year: 2026, tabId: 7 });
    assert.equal(b.activated.length, 0);
    assert.equal(b.offer("a.xlsx").filename, undefined);
    await change(b);
    assert.equal((await b.send(scoped)).type, "refused");
    assert.deepEqual(b.runs, []);
  }
});

test("이름이 같은 다른 업체로 바뀌면 업체코드로 알아채고 멈춘다", async () => {
  const at = (query) => "https://smarta.wehagot.com/#/smarta/humanresource" + query;
  for (const [query, stops] of [["?cNum=7000002", true], ["/SWTA0101?sao&cno=7000002", true], ["/SWTA0101?sao&cno=7000001", false], ["", false]]) {
    for (const running of [false, true]) {
      const b = await browser(true);
      b.env.location = new URL(at("?wehagoT&cNum=7000001"));
      b.env.window.answers({ exits: () => new Promise(() => {}) });
      const site = await b.send({ type: "probe", id: 1 });
      assert.equal(site.companyCode, "7000001");
      if (running) assert.equal((await b.send({ ...scoped, kinds: ["exits"], months: [] })).type, "started");
      b.move(at(query));
      if (running) assert.equal(b.sent.some((m) => m.type === "failed"), stops, query);
      else assert.equal((await b.send(scoped)).type === "refused", stops, query);
      b.disconnect();
    }
  }
});

test("확인 번호 없이 받기·구버전 명령·잘못된 월로는 한 달도 받지 않는다", async () => {
  const b = await browser(true);
  assert.equal((await b.send(scoped)).type, "refused");
  assert.equal((await b.send({ type: "run", id: 3 })).type, "refused");
  for (const months of [undefined, [], [0], [13], [7, 7], [3.5], ["5"]]) {
    await b.send({ type: "probe", id: 1 });
    assert.equal((await b.send({ ...scoped, kinds: ["monthly"], months })).type, "refused");
  }
  assert.equal(b.runs.length, 0);
  assert.equal(b.activated.length, 0);
});

test("급여대장은 앱이 허용한 귀속월만, 연간 6종은 각각 한 번, 빈 표는 별도 응답", async () => {
  for (const months of [[7, 10, 12], [6, 7, 8, 9, 10, 11], []]) {
    const b = await browser(true);
    const { fetched, entered } = b.env.window.scenario();
    const annual = ["daily", "exits", "business", "other", "retirement", "interest"];
    await b.send({ type: "probe", id: 1 });
    const result = await b.send({ ...scoped, months, kinds: ["monthly", ...annual] });
    assert.equal(result.type, "done");
    assert.equal(result.id, scoped.id);
    assert.deepEqual({ ...result.results }, { ...(months.length && { monthly: "got" }), ...Object.fromEntries(annual.map((k) => [k, "none"])) });
    assert.deepEqual([...entered], months.length ? ["급여자료입력", ...annual] : annual);
    assert.deepEqual([...fetched], months.map((m) => "2026" + String(m).padStart(2, "0") + ".xlsx"));
    assert.equal((await b.send(scoped)).type, "refused", "두 번 받으려면 업체를 다시 확인한다");
  }
});

test("받는 도중 새로고침·다른 문서의 완료 메시지는 파일 목록을 앱에 보내지 않는다", async () => {
  const b = await browser();
  await b.message({ type: "finished", nonce: "이전 문서" });
  assert.equal(b.sent.at(-1).type, "started");
  await b.reload();
  await b.message({ type: "finished" });
  assert.equal(b.sent.at(-1).type, "failed");
  assert.equal(b.sent.at(-1).id, scoped.id);
  assert.equal(b.offer("가상-202601.xlsx").filename, undefined);
});

test("앱 대기 시간 초과 후 늦은 답으로는 예약을 되살리지 않는다", async () => {
  const b = await browser();
  await b.send({ type: "cancel", id: 1 });
  assert.equal(b.sent.at(-1).type, "started", "예전 확인 요청의 취소는 현재 받기에 영향 없음");
  assert.equal((await b.send({ type: "cancel", id: 2 })).type, "failed");
  await b.message({ type: "finished" });
  assert.equal(b.sent.at(-1).type, "failed");
  assert.equal((await b.send({ type: "probe", id: 3 })).type, "site");
  await b.send({ type: "cancel", id: 3 });
  assert.equal((await b.send({ ...scoped, id: 4 })).type, "refused");
});

test("Taxass의 멈추기는 받던 일을 그만두게 하고 멈춘 이유를 알린다", async () => {
  const b = await browser();
  const stopped = [];
  b.env.chrome.runtime.onMessage.emit = ((emit) => (m, s, r) => { if (m.type === "stop") stopped.push(m.message); return emit(m, s, r); })(b.env.chrome.runtime.onMessage.emit);
  const failed = await b.send({ type: "cancel", id: scoped.id, reason: "user" });
  assert.equal(failed.type, "failed");
  assert.equal(failed.message, "Taxass에서 받기를 멈췄습니다.");
  assert.deepEqual(stopped, ["Taxass에서 받기를 멈췄습니다."]);
  assert.equal(b.offer("가상-202601.xlsx").filename, undefined, "멈춘 뒤 받는 파일은 예약하지 않는다");
});

test("받다가 멈추면 이번에 받은 파일만 다운로드 폴더에서 지우고, 끝까지 받으면 앱에 맡긴다", async () => {
  for (const cancel of [true, false]) {
    const b = await browser();
    const other = b.offer("손으로 받은 것.pdf", "https://example.com/a.pdf");
    await b.message({ type: "expect", token: "a", path: "Taxass 급여자료/가상 2026/{name}", suffix: "202601.xlsx" });
    const first = b.offer("가상상사-202601.xlsx");
    first.complete();
    await b.message({ type: "forget", token: "a", accept: true });
    if (cancel) {
      await b.message({ type: "expect", token: "b", path: "Taxass 급여자료/가상 2026/{name}", suffix: "202602.xlsx" });
      const second = b.offer("가상상사-202602.xlsx");
      assert.equal((await b.send({ type: "cancel", id: scoped.id, reason: "user" })).type, "failed");
      assert.deepEqual([first.left().removed, second.left().cancelled], [true, true]);
    } else {
      await b.message({ type: "finished" });
      assert.equal(b.sent.at(-1).type, "done");
      assert.equal(first.left().removed, undefined);
    }
    assert.deepEqual([other.left().removed, other.left().cancelled], [undefined, undefined]);
  }
});

test("앱이 바로 받겠다고 하면 엑셀 내용을 앱에 넘기고, 못 넘긴 것만 다운로드로 받는다", async () => {
  const month = (m) => [`2026${m}25`];
  for (const mode of ["direct", "refused", "old app", "stopped"]) {
    const b = await browser(false, { ...scoped, months: [1, 2], direct: mode === "old app" ? undefined : true });
    const { saved } = server(b, normal({ "202601": month("01"), "202602": month("02") }));
    b.env.window.direct.scope(b.runs.at(-1));
    const asked = [], progress = [];
    const push = b.sent.push.bind(b.sent);
    b.sent.push = (m) => {
      const n = push(m);
      if (m.type === "progress") progress.push([m.month, m.state]);
      if (m.type === "file") {
        asked.push(m);
        if (mode === "stopped") setImmediate(() => b.send({ type: "cancel", id: scoped.id, reason: "user" }));
        else setImmediate(() => b.send({ type: "fileSaved", token: m.token, file: mode === "direct" ? "C:/L/" + m.path : null }));
      }
      return n;
    };
    const ctx = { year: "2026", company: "가상상사", folder: "Taxass 급여자료/가상상사 2026", months: [1, 2], empty: [], status() {}, log() {},
      progress: (kind, m, state) => b.message({ type: "progress", kind, month: m, state }) };
    if (mode === "stopped") {
      await assert.rejects(b.env.window.direct.monthly(ctx), /Taxass에서 받기를 멈췄습니다/);
      assert.deepEqual([asked.length, saved.length, b.sent.at(-1).type], [1, 0, "failed"]);
      continue;
    }
    assert.match((await b.env.window.direct.monthly(ctx)).text, /서버에서 2개월 받음/);
    assert.deepEqual(progress, [[1, "now"], [1, "got"], [2, "now"], [2, "got"]]);
    assert.equal(asked.length, mode === "old app" ? 0 : 2);
    assert.equal(saved.length, mode === "direct" ? 0 : 2);
    await b.message({ type: "finished" });
    const { files } = b.sent.findLast((m) => m.type === "done");
    assert.equal(files.length, 2);
    if (mode === "direct") {
      assert.equal(files[0], "C:/L/Taxass 급여자료/가상상사 2026/가상상사-202601.xlsx");
      assert.equal(Buffer.from(asked[0].data, "base64").subarray(0, 2).toString(), "PK");
    }
  }
});

// ---------- 위하고 서버에서 바로 받기 ----------
// 가짜 위하고 서버: 받은 요청을 적어 두고 경로별 답을 돌려준다. 실제 사이트에는 닿지 않는다.
const HEAD = [
  ["0", 1, "001", "사원코드"], ["0", 2, "002", "사원명"], ["0", 3, "003", "부서"], ["0", 4, "004", "직급"], ["0", 5, "005", "직종"],
  ["1", 1, "101", "기본급"], ["1", 2, "102", "상여"], ["1", 3, "204", "식 대"], ["1", 4, "208", "자가운전보조비"], ["1", 5, "997", "지급액계"],
  ["2", 1, "501", "국민연금"], ["2", 2, "901", "소득세"], ["2", 3, "902", "지방소득세"], ["2", 4, "903", "연말정산소득세"],
  ["2", 5, "904", "연말정산지방소득세"], ["2", 6, "998", "공제액계"], ["3", 999, "999", "차인지급액"],
].map(([type, keys, code, nm_code]) => ({ type, keys, code, nm_code }));
// fixtures/full/가상상사-202412.xlsx와 같은 가짜 사원·금액
const DECEMBER = [
  ["101", "가상일", 3200000, 0, 200000, 200000, 3600000, 144000, 85000, 8500, 0, 0, 237500, 3362500],
  ["104", "가상사", 2800000, 0, 200000, 0, 3000000, 126000, -50000, -5000, 0, 0, 71000, 2929000],
  ["105", "가상오", 2400000, 0, 100000, 0, 2500000, 108000, 45000, 4500, 0, 0, 157500, 2342500],
  ["106", "가상육", 2900000, 0, 200000, 0, 3100000, 130500, 70000, 7000, 0, 0, 207500, 2892500],
  ["107", "가상칠", 2200000, 0, 0, 0, 2200000, 99000, 35000, 3500, 0, 0, 137500, 2062500],
].map(([code, name, ...money]) => ({
  "001": code, "002": name, "003": null, "004": null, "005": null,
  ...Object.fromEntries(HEAD.slice(5).map((h, i) => [h.code, money[i]])),
}));
// 쿠키의 선택 업체는 다른 탭 때문에 세무사무소 자신(900)을 가리킨다. 업체 키는 이 탭의 위하고 요청 주소에서만 읽어야 한다.
const COOKIES = "cell_company_no=900; h_selected_company_code=office; h_portal_id=tester; h_selected_company_no=900; wehago_s=salt-1; AUTH_A_TOKEN=token-1";
const PAGE_REQUESTS = [
  "https://api.wehago.com/smarta/common/condition/?cno=7000001&ccode=biz0001&user_id=tester&gisu=45&ym_insa=2026&cno_taxnum=900",
  "https://api.wehago.com/smarta/common/condition/?cno=7000001&ccode=biz0001&user_id=tester&gisu=&ym_insa=2019&cno_taxnum=900",
  "https://achilles.wehago.com/achilles/lpevent?cno=900&ccode=office",
];
function server(b, answer) {
  const calls = [];
  b.env.performance = { getEntriesByType: () => PAGE_REQUESTS.map((name) => ({ name })) };
  b.env.document.cookie = COOKIES;
  b.env.location = new URL("https://smarta.wehagot.com/#/smarta/humanresource?wehagoT&cNum=7000001&taxNum=900&taxAccounts=45&taxDate=2026010120261231");
  b.env.fetch = async (url, init) => {
    const u = new URL(url);
    const form = new URLSearchParams(init.method === "POST" ? init.body : u.search);
    calls.push({ u, init, form, path: u.pathname.replace("/smarta/swsa0101/", "") });
    const body = answer(calls.at(-1));
    if (body instanceof Error) throw body;
    if (typeof body === "number") return { ok: false, status: body };
    return { ok: true, status: 200, json: async () => body };
  };
  const saved = [];
  b.env.document.createElement = () => ({ click() { saved.push(this.download); b.offer(this.download).complete(); } });
  return { calls, saved };
}
const normal = (dates) => ({ path, form }) => {
  if (path === "func/pay_right/") return (dates[form.get("ym_rvrs")] ?? ["20261225"]).map((dt_pay) => ({ dt_pay }));
  if (path === "saempinfo/") return DECEMBER.map((r) => ({ cd_emp: r["001"] }));
  if (path === "excel/export_header/") return HEAD;
  if (path === "excel/export/") return DECEMBER;
};
const job = (months) => ({ year: "2026", company: "가상상사", months, folder: "Taxass 급여자료/가상상사 2026", status() {}, log() {}, empty: [] });
// 저장만 하는(압축 없는) xlsx에서 시트 XML을 꺼낸다.
const sheetXml = (bytes) => { const t = Buffer.from(bytes).toString("utf8"); return t.slice(t.indexOf("<worksheet"), t.indexOf("</worksheet>")); };

test("서버에서 바로 받으면 위하고와 같은 서명으로 탭의 업체만 묻고, 달마다 급여대장 엑셀을 저장한다", async () => {
  const b = await browser();
  const { calls, saved } = server(b, normal({ "202602": [], "202603": ["20260325", "20260331"] }));
  const ctx = job([1, 2, 3]);
  const { state, text } = await b.env.window.direct.monthly(ctx);
  assert.equal(state, "check");
  assert.match(text, /^서버에서 1개월 받음, 자료 없음 2월, 확인 필요 3월/);
  assert.deepEqual(Array.from(ctx.empty), [2]);
  assert.deepEqual(saved, ["가상상사-202601.xlsx"]);
  assert.deepEqual(calls.map((c) => c.path), ["func/pay_right/", "saempinfo/", "excel/export_header/", "excel/export/", ...Array(3).fill("func/pay_right/")]);
  assert.deepEqual(calls.filter((c) => c.form.get("ym_rvrs") === "202602").map((c) => c.form.get("oldview")), ["0", "1"], "빈 달만 과거데이터로 다시 묻는다");
  const { createHash, createHmac } = require("node:crypto");
  for (const { u, init, form } of calls) {
    const h = init.headers;
    const key = createHash("sha256").update("salt-1" + h.timestamp).digest("base64");
    assert.equal(h["wehago-sign"], createHmac("sha256", key).update(u.pathname + u.search + h.timestamp + h["transaction-id"]).digest("base64"));
    assert.equal(h.Authorization, "Bearer token-1");
    assert.equal(h.cno, "7000001");
    assert.equal(init.credentials, "include");
    for (const [k, v] of Object.entries({ cno: "7000001", ccode: "biz0001", user_id: "tester", gisu: "45", ym_insa: "2026", cno_taxnum: "900", wehago_s: "salt-1", timestamp: h.timestamp })) {
      assert.equal(form.get(k), v, k);
    }
  }
  assert.equal(calls[3].form.get("cd_emps"), "101,104,105,106,107");
  assert.equal(calls[3].form.get("dt_pay"), "20261225");
  assert.deepEqual(await b.finish(), ["Taxass 급여자료/가상상사 2026/가상상사-202601.xlsx"]);
});

test("익월지급이면 전년도 12월 급여대장도 전년도 인사연도로 받고, 못 받아도 올해 자료는 남긴다", async () => {
  const start = { ...scoped, prior: true, kinds: ["monthly"], months: [0, 1] };
  const run = async (answer, months = [0, 1]) => {
    const b = await browser(false, start);
    b.env.window.direct.screen(async () => assert.fail("전년도 12월은 화면으로 받지 않는다"));
    const s = server(b, answer);
    const ctx = job(months);
    const { state, text } = await b.env.window.direct.monthly(ctx);
    return { ...s, state, text, empty: [...ctx.empty] };
  };
  const paid = { "202512": ["20260110"] };
  const ok = await run(normal(paid));
  assert.equal(ok.state, "got");
  assert.deepEqual(ok.saved, ["가상상사-202601.xlsx", "가상상사-202512.xlsx"]);
  assert.deepEqual(ok.calls.map((c) => c.form.get("ym_rvrs") + "/" + c.form.get("ym_insa")),
    [...Array(4).fill("202601/2026"), ...Array(4).fill("202512/2025")]);

  const none = await run(normal({ "202512": [] }));
  assert.deepEqual([none.state, none.empty, none.saved], ["got", [0], ["가상상사-202601.xlsx"]]);
  assert.deepEqual(none.calls.slice(4).map((c) => c.form.get("ym_insa") + "/" + c.form.get("oldview")), ["2025/0", "2026/0", "2025/1"]);
  const past = await run((c) => (c.form.get("ym_rvrs") === "202512" && c.form.get("oldview") === "0" ? [] : normal(paid)(c)));
  assert.deepEqual([past.state, past.empty, past.saved], ["got", [], ["가상상사-202601.xlsx", "가상상사-202512.xlsx"]], "과거데이터로 옮긴 전년도");
  const zeros = DECEMBER.map((r) => ({ ...r, ...Object.fromEntries(HEAD.slice(5).map((h) => [h.code, 0])) }));
  const zero = await run((c) => (c.path === "excel/export/" && c.form.get("ym_rvrs") === "202512" ? zeros : normal(paid)(c)));
  assert.deepEqual([zero.state, zero.empty, zero.saved], ["got", [0], ["가상상사-202601.xlsx"]], "금액이 모두 0이면 받은 것으로 보지 않는다");
  const open = await run((c) => (c.form.get("ym_rvrs") === "202512" && c.form.get("ym_insa") === "2025" ? [] : normal(paid)(c)));
  assert.deepEqual([open.state, open.empty, open.saved], ["got", [], ["가상상사-202601.xlsx", "가상상사-202512.xlsx"]]);
  for (const answer of [
    (c) => (c.form.get("ym_rvrs") === "202512" ? 400 : normal({})(c)),
    normal({ "202512": ["20261225"] }), // 연도를 무시한 답
  ]) {
    const bad = await run(answer);
    assert.deepEqual([bad.state, bad.empty, bad.saved], ["check", [], ["가상상사-202601.xlsx"]]);
    assert.match(bad.text, /전년도 12월 확인 필요/);
  }
  const only = await run(normal(paid), [0]);
  assert.deepEqual([only.state, only.saved], ["got", ["가상상사-202512.xlsx"]]);
});

test("서버 급여: 필수 합계 누락·사원 교체·중복·공란은 파일 대신 확인 필요, 0원·순서 변경은 허용", async () => {
  const rowsWith = (fn) => DECEMBER.map((r,i) => fn({...r}, i));
  const variants = [
    [() => rowsWith((r,i) => { if (!i) delete r["997"]; return r; }), false],
    [() => rowsWith((r,i) => !i ? {...r, "997": null} : r), false],
    [() => rowsWith((r,i) => !i ? {...r, "001":"902"} : r), false],
    [() => rowsWith((r,i) => !i ? {...r, "001":"104"} : r), false],
    [() => rowsWith((r,i) => !i ? {...r, "001":""} : r), false],
    [() => [...DECEMBER].reverse(), true],
    [() => rowsWith((r,i) => !i ? {...r,...Object.fromEntries(HEAD.slice(5).map(h=>[h.code, 0]))} : r), true],
  ];
  for (const [rows, valid] of variants) {
    const b = await browser();
    const s = server(b, c => c.path === "excel/export/" ? rows() : normal({})(c));
    const { state, text } = await b.env.window.direct.monthly(job([12]));
    assert.equal(state, valid ? "got" : "check");
    assert.equal(s.saved.length, valid ? 1 : 0);
    assert.equal(text.includes("확인 필요 12월"), !valid);
  }
});

test("2월의 명시적 빈 응답 뒤 3월만 서버가 실패하면 이미 받은 1월과 빈 2월은 재조회하지 않는다", async () => {
  const b = await browser();
  const ctx = job([1,2,3,4]);
  const s = server(b, c => c.form.get("ym_rvrs") === "202603" ? 400 : normal({"202602":[]})(c));
  let retried;
  b.env.window.direct.screen(async c => { retried = [...c.months]; c.empty = [4]; return { state: "check", text: "확인 필요 3월" }; });
  const summary = await b.env.window.direct.monthly(ctx);
  assert.deepEqual(s.saved, ["가상상사-202601.xlsx"]);
  assert.deepEqual(retried, [3,4]);
  assert.deepEqual([...ctx.empty], [2,4]);
  assert.equal(summary.state, "check");
  assert.match(summary.text, /^서버에서 1개월 받음.*; 확인 필요 3월$/);
});

test("받은 결과는 문구가 아니라 상태로 판단하고, 모르는 상태는 확인할 것으로 알린다", async () => {
  const run = async (answer) => {
    const b = await browser(true);
    b.env.window.answers({ daily: answer });
    await b.send({ type: "probe", id: 1 });
    await b.send({ ...scoped, kinds: ["daily"], months: [] });
    const done = await settled(b);
    const marks = b.sent.filter((m) => m.type === "progress" && m.kind === "daily").map((m) => m.state);
    return [done.results.daily, done.todo.length, marks.at(-1)];
  };
  for (const text of ["받음", "확인 필요", "자료 없음(다시 조회해도 없음)", ""]) {
    assert.deepEqual(await run({ state: "got", text }), ["got", 0, "got"], text);
    assert.deepEqual(await run({ state: "none", text }), ["none", 0, "none"], text);
    assert.deepEqual(await run({ state: "check", text }), ["check", 1, "check"], text);
  }
  for (const answer of [{ state: "partial", text: "받음" }, { text: "받음" }, "받음", undefined, null]) {
    assert.deepEqual(await run(answer), ["check", 1, "check"], JSON.stringify(answer));
  }
});

test("화면의 빈 퇴직소득 표: 이번 조회의 해당 응답 없이 자료 없음으로 확정하지 않는다", async () => {
  for (const kind of ["none", "other", "http-error", "unknown-status", "previous", "wrong-period", "ok"]) {
    const b = await browser(true);
    b.env.window.arriveAtPayroll();
    let now = 100, clicks = 0;
    const box = (textContent,left,top,width,height) => ({textContent,children:[],offsetParent:1,getBoundingClientRect:()=>({left,top,right:left+width,bottom:top+height,width,height})});
    const empty = box("데이터가 없습니다.",10,120,100,20), grid = box("",0,95,400,300);
    const conds = [box("2026.01",0,5,65,20),box("2026.12",90,5,65,20)];
    const btn = {...box("조회",0,20,40,20), click() {
      clicks++;
      if (kind !== "none") b.env.resource({
        name: "https://api.wehago.com/smarta/" + (kind === "other" ? "common/condition/" : "swre0103/retire/") + (kind === "wrong-period" ? "?dt_payfrom=202501" : ""),
        responseStatus: kind === "http-error" ? 500 : kind === "unknown-status" ? 0 : 200, startTime: kind === "previous" ? 1 : now,
      });
    }};
    b.env.performance = {now:()=>now,getEntriesByType:()=>[]};
    b.env.document.querySelectorAll = q => q==="button"?[btn]:q==="*"?[empty,btn]:q==="canvas"?[grid]:q===".LS_saoinput .fakeinput"?conds:[];
    b.env.Date = class extends Date { static now(){return now;} };
    b.env.setTimeout = (fn,ms)=>{now+=ms;return setImmediate(fn);};
    b.env.clearTimeout = clearImmediate;
    await b.send({type:"probe",id:1});
    await b.send({...scoped,kinds:["retirement"],months:[]});
    const done = await settled(b);
    assert.ok(clicks >= 2);
    assert.deepEqual({ ...done.results }, { retirement: kind === "ok" ? "none" : "failed" }, kind);
    assert.deepEqual([...done.todo], kind === "ok" ? [] : ["퇴직소득"], kind);
  }
});

test("서버 급여대장 엑셀은 1·2행 머리글, 사원 행, 맨 아래 합계로 위하고 파일과 같은 칸에 쓴다", async () => {
  const b = await browser();
  const xml = sheetXml(b.env.window.direct.xlsx(HEAD, DECEMBER));
  const cell = (at) => (xml.match(new RegExp(`<c r="${at}"[^>]*>(?:<v>([^<]*)</v>|<is><t>([^<]*)</t></is>)</c>`)) || []).slice(1).find((v) => v !== undefined);
  assert.deepEqual(["A1", "B1", "F1", "G1", "K1", "Q1", "F2", "J2", "L2", "P2", "Q2"].map(cell),
    ["사원코드", "사원명", "수당", undefined, "공제", "차인지급액", "기본급", "지급액계", "소득세", "공제액계", undefined]);
  assert.deepEqual(["A3", "B3", "C3", "F3", "L4", "Q7"].map(cell), ["101", "가상일", undefined, "3200000", "-50000", "2062500"]);
  assert.deepEqual(["A8", "B8", "F8", "J8", "L8", "Q8"].map(cell), ["합계", undefined, "13500000", "14400000", "185000", "13589000"]);
  assert.throws(() => b.env.window.direct.xlsx(HEAD.filter((h) => h.code !== "997"), DECEMBER), /머리글/);
  assert.throws(() => b.env.window.direct.xlsx(HEAD, [{ ...DECEMBER[0], 101: 10.5 }]), /원 단위/);
});

test("서버 급여대장 엑셀은 Rust 시험이 읽는 고정 파일과 바이트까지 같다", async () => {
  const b = await browser();
  const bytes = b.env.window.direct.xlsx(HEAD, DECEMBER);
  const fixture = readFileSync(join(__dirname, "direct", "가상상사-202412.xlsx"));
  assert.ok(Buffer.from(bytes).equals(fixture), "content.js의 엑셀 모양이 바뀌면 이 파일도 다시 만들고 parity 시험을 확인하세요");
});

test("서버 길이 막히거나 이 탭의 업체 정보가 맞지 않으면 화면으로 받는다", async () => {
  for (const broken of ["status", "company"]) {
    const b = await browser();
    const { saved } = server(b, broken === "status" ? () => 401 : normal({}));
    if (broken === "company") b.env.performance = { getEntriesByType: () => PAGE_REQUESTS.slice(1).map((name) => ({ name })) };
    const logs = [];
    b.env.window.direct.screen(async () => "화면으로 12개월 받음");
    const ctx = { ...job([1, 2]), log: (t) => logs.push(t) };
    assert.equal(await b.env.window.direct.monthly(ctx), "화면으로 12개월 받음");
    assert.match(logs[0], broken === "status" ? /서버에서 바로 받지 못해 화면으로 받습니다: 위하고 서버가 받지 않았습니다\(401/ : /업체 정보를 읽지 못했습니다/);
    assert.deepEqual(saved, []);
  }
});

test("급여 탭 주소의 기수가 옛 값이면 화면이 그 연도로 가장 나중에 물은 기수로 받는다", async () => {
  const b = await browser();
  const { calls, saved } = server(b, normal({}));
  const asked = (gisu, cno = "7000001", year = "2026") => ({ name: PAGE_REQUESTS[0].replace("gisu=45", "gisu=" + gisu).replace("cno=7000001", "cno=" + cno).replace("ym_insa=2026", "ym_insa=" + year) });
  b.env.performance = { getEntriesByType: () => [asked(43), asked(44), asked(47, "7000001", "2025"), asked(46, "7000002"), asked("")] };
  assert.match((await b.env.window.direct.monthly(job([1]))).text, /^서버에서 1개월 받음$/);
  assert.deepEqual(saved, ["가상상사-202601.xlsx"]);
  assert.deepEqual([...new Set(calls.map((c) => c.form.get("gisu")))], ["44"]);
});

test("서버에서 받는 중 멈추면 다음 요청을 보내지 않고 화면으로도 넘어가지 않는다", async () => {
  const b = await browser();
  let screen = false;
  b.env.window.direct.screen(async () => { screen = true; return ""; });
  const { calls } = server(b, (c) => {
    if (c.path === "saempinfo/") b.env.chrome.runtime.onMessage.emit({ type: "stop", message: "Taxass에서 받기를 멈췄습니다." }, {}, () => {});
    return normal({})(c);
  });
  await assert.rejects(b.env.window.direct.monthly(job([1, 2])), /멈췄습니다/);
  assert.deepEqual(calls.map((c) => c.path), ["func/pay_right/", "saempinfo/"]);
  assert.equal(screen, false);
});

test("서버 연결 오류·5xx는 새 서명으로 다시 보내고, 거절(4xx)은 다시 보내지 않는다", async () => {
  const b = await browser();
  let failures = 2;
  const { calls, saved } = server(b, (c) => (c.path === "saempinfo/" && failures-- > 0 ? (failures ? new TypeError("Failed to fetch") : 503) : normal({})(c)));
  assert.match((await b.env.window.direct.monthly(job([1]))).text, /^서버에서 1개월 받음$/);
  assert.deepEqual(saved, ["가상상사-202601.xlsx"]);
  const tries = calls.filter((c) => c.path === "saempinfo/").map((c) => c.init.headers["transaction-id"]);
  assert.equal(new Set(tries).size, 3, "다시 보낼 때마다 거래번호·서명을 새로 만든다");

  const again = await browser();
  const refused = server(again, () => 401);
  again.env.window.direct.screen(async () => "화면");
  assert.equal(await again.env.window.direct.monthly({ ...job([1]), log() {} }), "화면");
  assert.equal(refused.calls.length, 1);
});

// ---------- 나머지 자료(일용직·중도퇴사자·사업소득·기타소득·퇴직소득·이자배당소득) 서버에서 받기 ----------
// 가짜 위하고 답(가상상사 2024, fixtures/full과 같은 가짜 사람·금액). 받은 엑셀은 direct/ 고정 파일과 바이트까지 같아야 하고,
// parity.rs가 그 파일들을 Taxass로 읽어 화면에서 받은 파일과 같은 집계가 되는지 본다.
const ANSWERS = JSON.parse(readFileSync(join(__dirname, "direct", "가상상사-서버응답.json"), "utf8"));
const INTEREST = "/smarta/swet0113/inter/tab01";
const YEARLY = [["daily", "일용직"], ["exits", "중도퇴사자"], ["business", "사업소득"], ["other", "기타소득"], ["retirement", "퇴직소득"], ["interest", "이자배당소득"]];
const OTHER = "/smarta/swet0107/other/tab01";
const NOTHING = { data: [], footer: [] };
// 기타소득·이자배당소득은 거주(0)·비거주(1)를 따로 묻는다. 고정 자료의 기타소득은 거주자뿐이다.
const yearlyAnswer = ({ u, form }) => u.pathname === INTEREST ? ANSWERS[INTEREST][form.get("yn_resident")]
  : u.pathname === OTHER && form.get("yn_resident") === "1" ? NOTHING : ANSWERS[u.pathname];
const year2024 = (extra = {}) => ({ ...job([]), year: "2024", folder: "Taxass 급여자료/가상상사 2024", ...extra });
const browser2024 = () => browser(false, { ...scoped, year: 2024, kinds: YEARLY.map(([key]) => key) });
function yearlyServer(b, answer = yearlyAnswer) {
  const s = server(b, answer);
  const seen = PAGE_REQUESTS.map((name) => ({ name: name.replace("ym_insa=2026", "ym_insa=2024") }));
  b.env.performance = { getEntriesByType: () => seen };
  s.bytes = {};
  b.env.document.createElement = () => ({
    click() { s.saved.push(this.download); s.bytes[this.download] = this.blob; b.offer(this.download).complete(); },
    set href(v) { this.blob = v; },
  });
  b.env.URL = Object.assign(class extends URL {}, { createObjectURL: (blob) => blob, revokeObjectURL() {} });
  return s;
}

test("나머지 여섯 자료도 서버에서 받아 위하고 화면 엑셀과 같은 칸으로 저장한다", async () => {
  const b = await browser2024();
  const s = yearlyServer(b);
  const screens = [];
  b.env.window.direct.screens(async (kind) => { screens.push(kind); return "화면"; });
  for (const [key, kind] of YEARLY) {
    assert.deepEqual({ ...await b.env.window.direct.yearly[key](year2024()) }, { state: "got", text: "서버에서 받음" }, kind);
  }
  assert.deepEqual(screens, []);
  assert.deepEqual(s.saved, YEARLY.map(([, kind]) => `가상상사-${kind}-2024.xlsx`));
  assert.deepEqual(s.calls.map((c) => [c.u.pathname, c.init.method]), [
    ["/smarta/swsa0113/payment/", "GET"], ["/smarta/swym0102/", "GET"], ["/smarta/swbu0103/tab1/", "POST"],
    [OTHER, "POST"], [OTHER, "POST"], ["/smarta/swre0103/retire/", "POST"],
    [INTEREST, "POST"], [INTEREST, "POST"],
  ]);
  const f = s.calls.map((c) => c.form);
  assert.deepEqual([f[0].get("dm_fndbegin"), f[0].get("dm_fndend"), f[0].get("str_2")], ["202401", "202412", "20250131"]);
  assert.deepEqual([f[1].get("dt_from"), f[1].get("dt_to"), f[1].get("ty_gubn")], ["202401", "202412", "0"]);
  assert.deepEqual([f[2].get("dt_from"), f[2].get("dt_to"), f[3].get("dt_from"), f[3].get("dt_to")], ["202401", "202412", "202401", "202412"]);
  assert.deepEqual([f[5].get("dt_payfrom"), f[5].get("dt_payto")], ["202401", "202412"]);
  for (const both of [f.slice(3, 5), f.slice(6)]) {
    assert.deepEqual(both.map((x) => ["yn_resident", "dt_from", "dt_to", "ty_gijun", "cd_etemps"].map((k) => x.get(k))),
      [["0", "202401", "202412", "1", "all"], ["1", "202401", "202412", "1", "all"]]);
  }
  for (const c of s.calls) assert.equal(c.form.get("ym_insa"), "2024");
  for (const [, kind] of YEARLY) {
    const name = `가상상사-${kind}-2024.xlsx`;
    const bytes = Buffer.from(await s.bytes[name].arrayBuffer());
    assert.ok(bytes.equals(readFileSync(join(__dirname, "direct", name))), `${name}: 엑셀 모양이 바뀌면 고정 파일을 다시 만들고 parity 시험을 확인하세요`);
  }
});

test("서버 자료 엑셀은 위하고처럼 글자는 글자 칸, 금액은 숫자 칸, 합계는 쉼표 글자로 쓴다", async () => {
  const b = await browser2024();
  const s = yearlyServer(b);
  for (const [key] of YEARLY) await b.env.window.direct.yearly[key](year2024());
  const sheet = async (kind) => sheetXml(Buffer.from(await s.bytes[`가상상사-${kind}-2024.xlsx`].arrayBuffer()));
  const cell = (xml, at) => {
    const m = xml.match(new RegExp(`<c r="${at}"( t="inlineStr")?[^>]*>(?:<v>([^<]*)</v>|<is><t[^>]*>([^<]*)</t></is>)</c>`));
    return m ? (m[1] ? "글자:" : "숫자:") + (m[2] ?? m[3]) : undefined;
  };
  const daily = await sheet("일용직");
  assert.deepEqual(["A2", "F2", "K2", "A3", "D3", "D4", "E3", "F3", "H3", "I3", "M3", "A25"].map((a) => cell(daily, a)),
    [undefined, "글자:21.근무월", "글자:26.소득세", "숫자:1", "글자:800101-1000001", "글자:810202-2******", "글자:01", "글자:01", "글자:28", "숫자:300000", "글자:O", undefined]);
  const exits = await sheet("중도퇴사자");
  assert.deepEqual(["A1", "B1", "B2", "B3", "A4", "B4", "B6", "C4", "AD4", "A7", "B7", "C7"].map((a) => cell(exits, a)),
    ["글자:No", "글자:사원코드", "글자:사원명", "글자:정산년월", "숫자:1", "글자:104", "글자:2024-12", "숫자:1000000", "숫자:-10000", "숫자:2", undefined, "숫자:3000000"]);
  // 맨 아래 합계·인원은 사원코드가 있는 다섯 명만 센다.
  assert.deepEqual(["A22", "B22", "C22", "B24", "AD22"].map((a) => cell(exits, a)), ["글자: ", "글자:총  계", "글자:5,000,000", "글자:5명", "글자:-50,000"]);
  const business = await sheet("사업소득");
  assert.deepEqual(["B1", "C1", "B2", "C2", "E2", "F2", "H2", "R2", "C7", "D7", "G7", "J7", "P7", "C8", "G8"].map((a) => cell(business, a)),
    ["글자:주민(외국인)등록번호", undefined, "글자:내", "글자:750505-*******", "글자:2024-02", "글자:2024-02-21", "글자:3.000%", undefined,
      "글자:연간소득계", "글자:(소득자: 3명  건수: 5)", "글자:12,500,000", "글자:375,000", undefined, "글자:소액징수계", undefined]);
  const other = await sheet("기타소득");
  assert.deepEqual(["I1", "J1", "N1", "O1", "P1", "J2", "P2", "C3", "D7", "G7", "N7", "P7"].map((a) => cell(other, a)),
    ["글자:소득금액", "글자:세율(%)", "글자:차인지급액", "글자:소액", "글자:거주구분", "숫자:20", "글자:거주", "글자:760606-2******", "글자:(소득자 : 3 (건수 : 5))", "글자:12,500,000", "글자:11,400,000", undefined]);
  const retirement = await sheet("퇴직소득");
  assert.deepEqual(["A1", "C1", "D1", "A2", "B2", "C2", "F2", "B6", "I6", "K6"].map((a) => cell(retirement, a)),
    ["글자:구분", "글자:Code", "글자:사원명", "글자:근로", "글자:퇴직", "글자:102", "글자:2024-05", "글자:순인원(총인원):4명(4명)", "글자:3,800,000", "글자:3,000"]);
  // 거주 6줄 뒤에 비거주 1줄. 합계는 두 답을 더하고, 소득/법인세 합계는 소득세와 법인세를 더한 값이다.
  const interest = await sheet("이자배당소득");
  assert.deepEqual(["H1", "J1", "L1", "N1", "O1", "P1", "C2", "N2", "O5", "O7", "N8", "C9", "D9", "H9", "J9", "K9", "L9", "P9", "P10"].map((a) => cell(interest, a)),
    ["글자:지급총액", "글자:소득/법인세", "글자:농특세", "글자:거주구분", "글자:사업자등록번호", "글자:법인세", "글자:800101-*******", "글자:거주", undefined, "글자:1238100001", "글자:비거주",
      "글자:연간소득계", "글자:(소득자 : 5 (건수 : 6)) / (소득자 : 1 (건수 : 1))", "글자:7,800,000", "글자:1,195,000", "글자:119,500", "글자:3,600", "숫자:420000", undefined]);
});

test("서버 자료가 없으면 화면을 옮기거나 파일을 만들지 않고 자료 없음으로 끝낸다", async () => {
  const b = await browser2024();
  const empty = { "/smarta/swsa0113/payment/": { grp3: [] }, "/smarta/swsa0108/submission/": { grp3: [] }, "/smarta/swym0102/": [], "/smarta/swbu0103/tab1/": { tab1_up: [], tab1_down: [] },
    [OTHER]: NOTHING, "/smarta/swre0103/retire/": { grp1: [], grp2: [], grp3: false }, [INTEREST]: NOTHING };
  const s = yearlyServer(b, ({ u }) => empty[u.pathname]);
  const screens = [];
  b.env.window.direct.screens(async (kind) => { screens.push(kind); return { state: "got", text: "화면에서 받음" }; });
  const got = [];
  for (const [key] of YEARLY) got.push((await b.env.window.direct.yearly[key](year2024())).state);
  assert.deepEqual(got, Array(6).fill("none"));
  assert.deepEqual(screens, []);
  assert.deepEqual(s.saved, []);
});

test("일괄입력을 쓰지 않는 업체의 일용직은 일용근로소득지급명세 자료를 서버에서 받는다", async () => {
  const b = await browser2024();
  const daily = ANSWERS["/smarta/swsa0113/payment/"];
  const s = yearlyServer(b, ({ u }) => (u.pathname === "/smarta/swsa0113/payment/" ? { grp3: [] } : u.pathname === "/smarta/swsa0108/submission/" ? daily : undefined));
  const screens = [];
  b.env.window.direct.screens(async (kind) => { screens.push(kind); return "화면"; });
  assert.deepEqual({ ...await b.env.window.direct.yearly.daily(year2024()) }, { state: "got", text: "서버에서 받음" });
  assert.deepEqual(screens, []);
  assert.deepEqual(s.calls.map((c) => [c.u.pathname, c.form.get("form")]), [["/smarta/swsa0113/payment/", "SWSA0113"], ["/smarta/swsa0108/submission/", "SWSA0108"]]);
  const f = s.calls[1].form;
  assert.deepEqual(["dm_fndbegin", "dm_fndend", "str_1", "str_2"].map((k) => f.get(k)), ["202401", "202412", "4", "20250131"]);
  const bytes = Buffer.from(await s.bytes["가상상사-일용직-2024.xlsx"].arrayBuffer());
  assert.ok(bytes.equals(readFileSync(join(__dirname, "direct", "가상상사-일용직-2024.xlsx"))), "두 표는 같은 엑셀 모양으로 쓴다");
});

test("급여 귀속월에 맞추는 업체는 전년도 12월 일용직도 서버에서 받고, 못 받아도 올해 자료는 남긴다", async () => {
  const PAYMENT = "/smarta/swsa0113/payment/";
  const [line] = ANSWERS[PAYMENT].grp3;
  const december = { ...line, ym_pay: "202312", ym_rvrs: "12" };
  const run = async (answer, extra = { priorDaily: true }) => {
    const b = await browser2024();
    const s = yearlyServer(b, (c) => c.form.get("dm_fndbegin") === "202401" ? yearlyAnswer(c) : answer(c));
    b.env.window.direct.screens(async () => assert.fail("전년도 12월은 화면으로 받지 않는다"));
    const { state, prior, text } = await b.env.window.direct.yearly.daily(year2024(extra));
    return { state, prior, text, saved: s.saved, asked: s.calls.slice(1).map((c) => c.form) };
  };
  const YEAR = "가상상사-일용직-2024.xlsx", LAST = "가상상사-일용직-2023.xlsx";
  const ok = await run(() => ({ grp3: [december] }));
  assert.deepEqual([ok.state, ok.prior, ok.saved], ["got", "got", [YEAR, LAST]]);
  assert.deepEqual(["dm_fndbegin", "dm_fndend", "str_2", "ym_insa"].map((k) => ok.asked[0].get(k)), ["202312", "202312", "20240131", "2023"]);
  const open = await run((c) => ({ grp3: c.form.get("ym_insa") === "2024" ? [december] : [] }));
  assert.deepEqual([open.prior, open.saved], ["got", [YEAR, LAST]]);
  for (const rows of [[], [{ ...december, am_duty: 0, am_incomtax: 0, am_resitax: 0 }], [{ ...december, am_duty: "0", am_taxfree: null, am_incomtax: null, am_resitax: "" }]]) {
    const none = await run(() => ({ grp3: rows }));
    assert.deepEqual([none.state, none.prior, none.saved], ["got", "none", [YEAR]]);
  }
  const { am_duty, ...missing } = december;
  const unread = [missing, ...[null, "", " ", "모름"].map((v) => ({ ...december, am_duty: v })), { ...december, am_duty: 0, am_taxfree: undefined },
    { ...december, am_duty: 0, am_incomtax: 110, am_resitax: 0 }, { ...december, am_duty: 0, am_incomtax: 0, am_resitax: 110 }];
  for (const answer of [() => 400, () => ({ grp3: [line] }), ...unread.map((row) => () => ({ grp3: [row] }))]) {
    const bad = await run(answer);
    assert.deepEqual([bad.state, bad.prior, bad.saved], ["got", "check", [YEAR]], "못 받거나 다른 달이 오면 확인 필요");
  }
  const plain = await run(() => assert.fail("고르지 않은 업체는 묻지 않는다"), {});
  assert.deepEqual([plain.prior, plain.saved, plain.asked.length], [undefined, [YEAR], 0]);
});

test("위하고 화면이 2026년이어도 고른 2024년을 서버에서 받고, 막히면 화면을 움직이지 않는다", async () => {
  const start = { ...scoped, target: 2024, kinds: ["monthly", ...YEARLY.map(([key]) => key)], months: [0, 1], prior: true };
  const other = () => ({ ...year2024(), shown: "2026", months: [0, 1] });
  const run = async (answer) => {
    const b = await browser(false, start);
    const s = yearlyServer(b, answer);
    b.env.performance = { getEntriesByType: () => PAGE_REQUESTS.map((name) => ({ name })) };
    b.env.window.direct.screen(async () => assert.fail("화면은 2026년이다"));
    b.env.window.direct.screens(async () => assert.fail("화면은 2026년이다"));
    return { s, direct: b.env.window.direct };
  };
  const pay = normal({ "202401": ["20240125"], "202312": ["20231225"] });
  // 과거데이터로 옮긴 연도처럼 oldview=0에는 빈 답을 준다.
  const blank = ({ u }) => u.pathname.endsWith("/tab1/") ? { tab1_up: [], tab1_down: [] } : u.pathname.endsWith("/retire/") ? { grp1: [] }
    : u.pathname.endsWith("/tab01") ? NOTHING : u.pathname.includes("/swsa01") && !u.pathname.includes("/swsa0101/") ? { grp3: [] } : [];
  for (const old of [false, true]) {
    const { s, direct } = await run((c) => (old && c.form.get("oldview") === "0" && c.u.pathname !== "/smarta/swym0102/" ? blank(c) : c.u.pathname.includes("/swsa0101/") ? pay(c) : yearlyAnswer(c)));
    assert.equal((await direct.monthly(other())).state, "got");
    for (const [key, kind] of YEARLY) assert.equal((await direct.yearly[key](other())).state, "got", kind);
    assert.deepEqual(s.saved, ["가상상사-202401.xlsx", "가상상사-202312.xlsx", ...YEARLY.map(([, kind]) => `가상상사-${kind}-2024.xlsx`)]);
    assert.ok(s.calls.every((c) => c.form.get("ym_insa") === (c.form.get("ym_rvrs") === "202312" && !(old && c.form.get("ym_insa") === "2024") ? "2023" : "2024")));
    assert.ok(s.calls.every((c) => c.form.get("ccode") === "biz0001" && c.form.get("gisu") === "45"));
  }
  const empty = await run(blank);
  for (const [key, kind] of YEARLY) assert.equal((await empty.direct.yearly[key](other())).state, "none", kind);
  const refused = await run(() => 401);
  const why = /위하고를 2024년으로 바꾼 뒤 다시 받아 주세요/;
  await assert.rejects(refused.direct.monthly({ ...other(), months: [1] }), why);
  for (const [key] of YEARLY) await assert.rejects(refused.direct.yearly[key](other()), why);
  for (const key of ["business", "other", "daily"]) await assert.rejects(empty.direct.yearly[key]({ ...other(), year: "2020" }), /위하고를 2020년으로/);
});

test("받을 연도를 따로 정하면 화면 연도로 업체를 확인하고 그 연도의 파일만 받는다", async () => {
  for (const [target, year] of [[undefined, "2026"], [2024, "2024"]]) {
    const b = await browser(true);
    let seen;
    b.env.window.answers({ exits: (ctx) => { seen = ctx; return { state: "got", text: "받음" }; } });
    await b.send({ type: "probe", id: 1 });
    await b.send({ ...scoped, target, kinds: ["exits"], months: [] });
    await settled(b);
    assert.deepEqual([seen.year, seen.shown, seen.folder], [year, "2026", `Taxass 급여자료/가상상사 ${year}`]);
  }
  const b = await browser(true);
  await b.send({ type: "probe", id: 1 });
  assert.equal((await b.send({ ...scoped, target: "작년", kinds: ["exits"], months: [] })).type, "refused");
});

test("전년도 12월 일용직 결과는 올해 일용직과 따로 앱에 알린다", async () => {
  for (const prior of ["got", "none", "check"]) {
    const b = await browser(true);
    b.env.window.answers({ daily: { state: "got", text: "받음", prior } });
    await b.send({ type: "probe", id: 1 });
    await b.send({ ...scoped, prior: true, priorDaily: true, kinds: ["daily"], months: [] });
    const done = await settled(b);
    assert.deepEqual({ ...done.results }, { daily: "got", dailyPrior: prior });
    assert.deepEqual([...done.todo], prior === "check" ? ["전년도 12월 일용직"] : []);
  }
});

test("2021년 일용직은 일괄입력 자료가 없으면 지급명세 쪽을 묻지 않고 화면으로 받는다", async () => {
  const b = await browser(false, { ...scoped, year: 2021, kinds: ["daily"] });
  const s = yearlyServer(b, () => ({ grp3: [] }));
  b.env.performance = { getEntriesByType: () => PAGE_REQUESTS.map((name) => ({ name: name.replace("ym_insa=2026", "ym_insa=2021") })) };
  b.env.window.direct.screens(async (kind) => kind);
  const ctx = { ...job([]), year: "2021", folder: "Taxass 급여자료/가상상사 2021" };
  assert.equal(await b.env.window.direct.yearly.daily(ctx), "일용직");
  assert.deepEqual(s.calls.map((c) => c.u.pathname + c.form.get("oldview")), ["/smarta/swsa0113/payment/0", "/smarta/swsa0113/payment/1"]);
});

test("서버가 막히면 그 자료만 화면으로 받고, 2021년 전 사업·기타소득은 처음부터 화면으로 받는다", async () => {
  const b = await browser2024();
  const s = yearlyServer(b, ({ u }) => (u.pathname === "/smarta/swym0102/" ? 401 : u.pathname === "/smarta/swre0103/retire/" ? { grp1: "x" } : ANSWERS[u.pathname]));
  const screens = [];
  b.env.window.direct.screens(async (kind) => { screens.push(kind); return "화면에서 받음"; });
  const logs = [];
  const ctx = year2024({ log: (t) => logs.push(t) });
  assert.equal(await b.env.window.direct.yearly.exits(ctx), "화면에서 받음");
  assert.equal(await b.env.window.direct.yearly.retirement(ctx), "화면에서 받음");
  assert.deepEqual({ ...await b.env.window.direct.yearly.business(ctx) }, { state: "got", text: "서버에서 받음" });
  assert.match(logs[0], /^중도퇴사자: 서버에서 바로 받지 못해 화면으로 받습니다: 위하고 서버가 받지 않았습니다\(401/);
  assert.match(logs[1], /^퇴직소득: .*퇴직소득 목록/);
  assert.deepEqual(screens, ["중도퇴사자", "퇴직소득"]);

  const old = await browser2024();
  const t = yearlyServer(old);
  old.env.window.direct.screens(async (kind) => kind);
  const before = year2024({ year: "2020" });
  assert.equal(await old.env.window.direct.yearly.business(before), "사업소득");
  assert.equal(await old.env.window.direct.yearly.other(before), "기타소득");
  assert.deepEqual(t.calls, []);
});

test("이자배당소득: 비거주자만 있어도 받고, 비거주 조회가 막히면 거주자만으로 끝내지 않는다", async () => {
  const only = await browser2024();
  const s = yearlyServer(only, ({ form }) => (form.get("yn_resident") === "1" ? ANSWERS[INTEREST][1] : { data: [], footer: [] }));
  assert.deepEqual({ ...await only.env.window.direct.yearly.interest(year2024()) }, { state: "got", text: "서버에서 받음" });
  const xml = sheetXml(Buffer.from(await s.bytes["가상상사-이자배당소득-2024.xlsx"].arrayBuffer()));
  assert.ok(xml.includes("VIRTUAL PERSON") && xml.includes("비거주") && !xml.includes("배당갑"));

  const b = await browser2024();
  const t = yearlyServer(b, ({ form }) => (form.get("yn_resident") === "1" ? 403 : ANSWERS[INTEREST][0]));
  b.env.window.direct.screens(async (kind) => kind + " 화면");
  assert.equal(await b.env.window.direct.yearly.interest(year2024()), "이자배당소득 화면");
  assert.deepEqual(t.saved, []);
});

test("기타소득: 거주만·비거주만·둘 다 받고, 비거주 조회가 막히면 거주자만으로 끝내지 않는다", async () => {
  const home = ANSWERS[OTHER];
  const abroad = { data: [{ ...home.data[0], nm_krname: "VIRTUAL PERSON", yn_for: "1", no_social: "8505057000005", cd_income: "62", income_string: "[62] 가상 소득", am_pay: 800000, am_cost: 0, am_soduk: 800000, am_income: 160000, am_inhabit: 16000, am_chain: 624000 }],
    footer: [{ p_str_gubun: "(소득자 : 1 (건수 : 1))", p_sum_pay: 800000, p_sum_cost: 0, p_sum_soduk: 800000, p_sum_income: 160000, p_sum_inhabit: 16000, p_sum_farm: 0, p_sum_chain: 624000 }] };
  const receive = async (answers) => {
    const b = await browser2024();
    const s = yearlyServer(b, ({ form }) => answers[form.get("yn_resident")]);
    b.env.window.direct.screens(async (kind) => kind + " 화면");
    const result = await b.env.window.direct.yearly.other(year2024());
    const blob = s.bytes["가상상사-기타소득-2024.xlsx"];
    const xml = blob && sheetXml(Buffer.from(await blob.arrayBuffer()));
    const cell = (at) => xml.match(new RegExp(`<c r="${at}"[^>]*>(?:<v>([^<]*)</v>|<is><t[^>]*>([^<]*)</t></is>)</c>`))?.slice(1).find((v) => v !== undefined);
    return { result, cell, saved: s.saved };
  };
  const only = await receive([home, NOTHING]);
  assert.deepEqual(["P2", "P6", "C7", "G7", "K7", "L7"].map(only.cell), ["거주", "거주", "연간소득계", "12,500,000", "1,000,000", "100,000"]);
  const foreign = await receive([NOTHING, abroad]);
  assert.equal(foreign.result.state, "got");
  // 위하고처럼 비거주자의 62 소득에는 예술인·특고인 열을 만들지 않는다.
  assert.deepEqual(["A2", "M1", "N1", "P2", "C3", "D3", "G3", "K3", "L3"].map(foreign.cell),
    ["VIRTUAL PERSON", "농특세", "차인지급액", "비거주", "연간소득계", "(소득자 : 1 (건수 : 1))", "800,000", "160,000", "16,000"]);
  const both = await receive([home, abroad]);
  assert.deepEqual(["P6", "A7", "P7", "C8", "D8", "G8", "K8", "L8", "N8"].map(both.cell),
    ["거주", "VIRTUAL PERSON", "비거주", "연간소득계", "(소득자 : 3 (건수 : 5)) / (소득자 : 1 (건수 : 1))", "13,300,000", "1,160,000", "116,000", "12,024,000"]);
  assert.equal((await receive([NOTHING, NOTHING])).result.state, "none");
  for (const answers of [[home, 403], [403, abroad], [home, { data: abroad.data }]]) {
    const { result, saved } = await receive(answers);
    assert.equal(result, "기타소득 화면");
    assert.deepEqual(saved, []);
  }

  // 법인세가 소득세 합계에 들어 있든 따로 오든 상세와 같아야 하고, 어느 쪽으로도 안 맞으면 고치지 않고 앱이 막게 둔다.
  const company = (income, corp) => ({ data: home.data, footer: [{ ...home.footer[0], p_sum_income: income, p_sum_corp: corp }, ...home.footer.slice(1)] });
  for (const [income, corp, shown] of [[1000000, 160000, "1,000,000"], [840000, 160000, "1,000,000"], [840000, 150000, "840,000"], [840000, undefined, "840,000"]]) {
    assert.equal((await receive([company(income, corp), NOTHING])).cell("K7"), shown, `${income} ${corp}`);
  }
});

test("기타·이자배당소득: 목록은 비었는데 합계에 건수나 금액이 있으면 나머지만으로 끝내지 않고 화면으로도 넘기지 않는다", async () => {
  const zero = { p_str_gubun: "(소득자 : 0 (건수 : 0))", p_sum_pay: 0, p_sum_income: null };
  for (const [key, path, home] of [["other", OTHER, ANSWERS[OTHER]], ["interest", INTEREST, ANSWERS[INTEREST][0]]]) {
    const receive = async (answers) => {
      const b = await browser2024();
      const s = yearlyServer(b, ({ u, form }) => (assert.equal(u.pathname, path), answers[form.get("yn_resident")]));
      b.env.window.direct.screens(async () => assert.fail("화면도 빈 표를 건너뛴다"));
      return { s, done: b.env.window.direct.yearly[key](year2024()) };
    };
    for (const lost of [{ p_str_gubun: "(소득자 : 1 (건수 : 1))", p_sum_pay: 1234567 }, { p_sum_pay: "1234567" }, { p_str_gubun: "(소득자 : 10 (건수 : 10))" }]) {
      for (const answers of [[home, { data: [], footer: [lost] }], [{ data: [], footer: [lost] }, NOTHING]]) {
        const { s, done } = await receive(answers);
        await assert.rejects(done, /목록은 비었는데 합계에/);
        assert.deepEqual(s.saved, []);
      }
    }
    for (const footer of [[], [zero, zero], null, undefined]) {
      assert.equal((await (await receive([home, { data: [], footer }])).done).state, "got");
      assert.equal((await (await receive([{ data: [], footer }, { data: [], footer }])).done).state, "none");
    }
  }
});

test("사업·퇴직소득: 목록은 비었는데 합계에 건수·인원·금액이 있으면 자료 없음으로 보지 않는다", async () => {
  const zeroCount = { nm_ctrld: "(소득자: 0명  건수: 0)" };
  const cases = [
    ["business", (foot) => ({ tab1_up: [], tab1_down: foot }), [[{ nm_ctrld: "(소득자: 1명  건수: 1)" }], [{ am_pay: 1234567 }, zeroCount], [{ nm_ctrld: "(소득자: 10명  건수: 10)" }]], [zeroCount, zeroCount]],
    ["retirement", (foot) => ({ grp1: [], grp2: foot }), [[{ footer: "순인원(총인원):1명(1명)" }], [{ footer: "순인원(총인원):20명(20명)" }]], [{ footer: "순인원(총인원):0명(0명)" }]],
  ];
  for (const [key, answer, lost, empty] of cases) {
    const receive = async (foot) => {
      const b = await browser2024();
      const s = yearlyServer(b, () => answer(foot));
      b.env.window.direct.screens(async () => assert.fail("화면도 빈 표를 자료 없음으로 본다"));
      return { s, done: b.env.window.direct.yearly[key](year2024()) };
    };
    for (const foot of lost) await assert.rejects((await receive(foot)).done, /목록은 비었는데 합계에/);
    for (const foot of [empty, [], [{}], null, undefined]) {
      const { s, done } = await receive(foot);
      assert.equal((await done).state, "none");
      assert.deepEqual(s.saved, []);
    }
  }
});

test("기타·이자배당소득 화면 방식은 거주와 비거주를 따로 조회해 이름이 다른 파일로 받는다", async () => {
  for (const [screen, kind, path] of [["otherScreen", "기타소득", OTHER], ["interestScreen", "이자배당소득", INTEREST]]) {
    for (const [blank, files] of [[[], [kind, `${kind}(비거주)`]], [["2."], [kind]], [["1."], [`${kind}(비거주)`]], [["1.", "2."], []]]) {
      const b = await browser2024();
      const { got, result, steps } = await b.env.window.residenceScenario(screen, [...blank], year2024());
      assert.deepEqual([...got], files.map((name) => `Taxass 급여자료/가상상사 2024/가상상사-${name}-2024.xlsx`));
      assert.equal(result.state, files.length ? "got" : "none");
      assert.deepEqual([...steps], [`${kind}조회`, "조회 1.거주", path, "조회 2.비거주", path]);
    }
    const stuck = await browser2024();
    await assert.rejects(stuck.env.window.residenceScenario(screen, [], year2024(), true), /구분을 '2\.비거주'로 바꾸지 못했습니다/);
  }
});

test("중도퇴사자는 익월지급이면 다음 해 1월까지 묻고, 12개월 모두 급여가 없으면 묻지 않는다", async () => {
  const b = await browser2024();
  const s = yearlyServer(b);
  await b.env.window.direct.yearly.exits(year2024({ deferred: true }));
  assert.equal(s.calls[0].form.get("dt_to"), "202501");
  assert.deepEqual({ ...await b.env.window.direct.yearly.exits(year2024({ empty: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12] })) }, { state: "none", text: "급여가 없어 받지 않음" });
  assert.equal(s.calls.length, 1);
});

test("전년도 연말정산현황은 계속근무자로 전년도부터 올해 2월까지 묻고, 못 받아도 중도퇴사자는 남긴다", async () => {
  const [person] = ANSWERS["/smarta/swym0102/"];
  const run = async (answer, extra = { settlement: true }) => {
    const b = await browser2024();
    const s = yearlyServer(b, (c) => c.form.get("ty_gubn") === "0" ? yearlyAnswer(c) : answer(c));
    b.env.window.direct.screens(async () => assert.fail("전년도 연말정산은 화면으로 받지 않는다"));
    const { state, settlement } = await b.env.window.direct.yearly.exits(year2024(extra));
    return { state, settlement, saved: s.saved, asked: s.calls.slice(1).map((c) => c.form) };
  };
  const YEAR = "가상상사-중도퇴사자-2024.xlsx", LAST = "가상상사-연말정산-2023.xlsx";
  const settledIn = (ym_settle) => [{ ...person, am_totpay: 100, ym_settle }, { cd_emp: "", nm_krname: "", ym_settle: "", am_totpay: 100 }];
  const ok = await run(() => settledIn("202402"));
  assert.deepEqual([ok.state, ok.settlement, ok.saved], ["got", "got", [YEAR, LAST]]);
  assert.deepEqual(["ty_gubn", "dt_from", "dt_to", "ym_insa"].map((k) => ok.asked[0].get(k)), ["1", "202301", "202402", "2023"]);
  const none = await run(() => []);
  assert.deepEqual([none.state, none.settlement, none.saved], ["got", "none", [YEAR]]);
  assert.equal((await run(() => settledIn("202312"))).settlement, "got");
  for (const answer of [() => 400, ...["202202", "202403", "202502", "202313", "", null].map((ym) => () => settledIn(ym))]) {
    const bad = await run(answer);
    assert.deepEqual([bad.state, bad.settlement, bad.saved], ["got", "check", [YEAR]]);
  }
  const plain = await run(() => assert.fail("요청하지 않으면 묻지 않는다"), {});
  assert.deepEqual([plain.settlement, plain.asked.length], [undefined, 0]);
});

test("올해 급여가 한 달도 없어도 전년도 연말정산현황은 묻는다", async () => {
  const [person] = ANSWERS["/smarta/swym0102/"];
  for (const [rows, want, files] of [[[], "none", []], [[{ ...person, ym_settle: "202402", am_totpay: 100 }], "got", ["가상상사-연말정산-2023.xlsx"]]]) {
    const b = await browser2024();
    const s = yearlyServer(b, () => rows);
    const empty = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    const { state, settlement } = await b.env.window.direct.yearly.exits(year2024({ empty, settlement: true }));
    assert.deepEqual([state, settlement, s.saved], ["none", want, files]);
    assert.deepEqual(s.calls.map((c) => c.form.get("ty_gubn")), ["1"], "중도퇴사자는 묻지 않는다");
  }
});

test("전년도 연말정산 결과는 중도퇴사자와 따로 앱에 알린다", async () => {
  for (const settlement of ["got", "none", "check"]) {
    const b = await browser(true);
    b.env.window.answers({ exits: { state: "got", text: "받음", settlement } });
    await b.send({ type: "probe", id: 1 });
    await b.send({ ...scoped, settlement: true, kinds: ["exits"], months: [] });
    const done = await settled(b);
    assert.deepEqual({ ...done.results }, { exits: "got", settlement });
    assert.deepEqual([...done.todo], settlement === "check" ? ["전년도 연말정산현황"] : []);
  }
});

// ---------- Taxass가 푼 새 확장 파일로 바꾸기 ----------
test("Taxass가 다시 불러오라고 하면 쉬는 중엔 바로, 받는 중엔 끝난 뒤 확장을 다시 불러온다", async () => {
  const idle = await browser(true);
  idle.send({ type: "reload" });
  assert.equal(idle.reloads.length, 1);
  assert.equal(idle.sent.filter((m) => m.type === "refused").length, 0, "알 수 없는 요청으로 거절하지 않는다");

  const busy = await browser();
  await busy.send({ type: "reload" });
  assert.equal(busy.reloads.length, 0, "받는 중에는 다시 불러오지 않는다");
  await busy.message({ type: "finished", todo: [] });
  await new Promise((r) => setTimeout(r, 5200));
  assert.equal(busy.reloads.length, 1);
});

test("카드매출 요청을 처리하는 동안에는 확장을 다시 불러오지 않는다", async () => {
  const card = { busy: true };
  const b = await browser(true);
  b.background.taxassCardBusy = () => card.busy;
  b.send({ type: "reload" });
  assert.equal(b.reloads.length, 0);
  card.busy = false;
  await new Promise((r) => setTimeout(r, 5200));
  assert.equal(b.reloads.length, 1);
});

// ---------- 부가세 매입매출장 ----------
// 가짜 회사의 회계 매입매출장 서버 답. 합계 줄(ty_col)은 엑셀에 쓰지 않는다.
const LEDGER_ROWS = [
  { ty_mth: 1, da_date: "20260105", no_acct: 50001, cd_trade: "00101", nm_trade: "가상상회", no_bisocial: "1234567890", nm_good: "물품 ", mn_mnam: 100000, mn_vat: 10000, mn_sum: 110000, da_singo: null, cd_elckind: "1", jeonjasend15_yn: "0", nm_mth2: "11.과세", ty_bungae: 3, cd_acctit: "40100", nm_acctit: "상품매출", cd_dept: null, nm_dept: null, cd_emp: null, nm_krname: null, cd_field: null, nm_field: null, cd_project: null, nm_project: null, cd_ctrade: null, nm_ctrade: null, id_sa: null, ty_col: null },
  { ty_mth: 2, da_date: "20260110", no_acct: 50002, nm_trade: "가상주유소", no_bisocial: "9001011234567", nm_good: "주유", mn_mnam: 50000, mn_vat: 5000, mn_sum: 55000, cd_elckind: null, nm_mth2: "57.카과", ty_bungae: 4, cd_acctit: "82200", nm_acctit: "차량유지비", cd_dept: "001001", nm_dept: "관리부", cd_ctrade: "0000099600", nm_ctrade: "가상카드", id_sa: "123456789", ty_col: null },
  { ty_mth: 2, da_date: "20260150", nm_trade: "[ 월 계 ]", nm_good: "2건", mn_mnam: 50000, mn_vat: 5000, mn_sum: 55000, ty_col: 1 },
  { ty_mth: 2, da_date: "20260111", no_acct: 50003, nm_trade: "가상식당", no_bisocial: "          ", nm_good: "식대", mn_mnam: 0, mn_vat: 0, mn_sum: 0, cd_elckind: "2", jeonjasend15_yn: "1", nm_mth2: "51.과세", ty_bungae: 1, cd_acctit: "81100", nm_acctit: "복리후생비", ty_col: null },
  { ty_mth: 1, da_date: "20260150", nm_trade: "[ 월 계 ]", nm_good: "1건", mn_mnam: 100000, mn_vat: 10000, mn_sum: 110000, ty_col: 1 },
  { ty_mth: 1, da_date: "20260160", nm_trade: "[ 누 계 ]", nm_good: "9건", mn_mnam: 1, mn_vat: 1, mn_sum: 2, ty_col: 2 },
];
const LEDGER_ENV = [{ choice: "0", cd_env: 1 }, { choice: "4", cd_env: 1003 }, { choice: "6", cd_env: 1006 }, { choice: "1", cd_env: 7 }];
function vatServer(b, answer = ({ u }) => (u.pathname === "/smarta/sabc0101/environ/common/" ? LEDGER_ENV : u.pathname === "/smarta/sabk0116/tab_search/" ? { result: LEDGER_ROWS, jijum: [], cd_nm_list: {} } : 404)) {
  const s = server(b, answer);
  b.env.location = new URL("https://smarta.wehagot.com/#/smarta/account?wehagoT&cNum=7000001&taxNum=900&taxAccounts=45&taxDate=2026010120261231");
  s.bytes = {};
  b.env.document.createElement = () => ({
    click() { s.saved.push(this.download); s.bytes[this.download] = this.blob; b.offer(this.download).complete(); },
    set href(v) { this.blob = v; },
  });
  b.env.URL = Object.assign(class extends URL {}, { createObjectURL: (blob) => blob, revokeObjectURL() {} });
  b.env.window.vat.quiet();
  return s;
}
const VAT_RUN = { type: "runVat", id: 2, company: "가상상사", year: 2026, tabId: 7 };
async function vatBrowser() {
  const b = await browser(true);
  b.tabs[0].title = b.env.document.title = "메인화면(45기) - 가상상사";
  return b;
}
async function settled(b) {
  // 실제 완료 응답을 기다린다. 503 재시도의 1초+2초 대기를 중간 status로 오인하지 않는다.
  let timer;
  try {
    return await Promise.race([
      b.terminal,
      new Promise((_, reject) => { timer = setTimeout(() => reject(Error("완료 응답 없음")), 15000); }),
    ]);
  } finally { clearTimeout(timer); }
}

test("부가세: 회계 메인화면에서 기수 전체 매입매출장을 서버에서 받아 엑셀 하나로 저장한다", async () => {
  const b = await vatBrowser();
  b.tabs.unshift({ id: 9, title: "메인화면(2026) - 가상인사" });
  const s = vatServer(b);
  const site = await b.send({ type: "probeVat", id: 1 });
  assert.deepEqual({ ...site }, { id: 1, type: "site", company: "가상상사", companyCode: "7000001", year: 2026, tabId: 7 }, "연도는 제목의 기수가 아니라 주소의 기수 기간에서 읽는다");
  assert.equal(b.activated.length, 0);
  assert.equal((await b.send(VAT_RUN)).type, "started");
  const done = await settled(b);
  assert.equal(done.type, "done");
  assert.deepEqual(Array.from(done.files), ["Taxass 부가세자료/가상상사 2026/가상상사-매입매출장-2026.xlsx"]);
  assert.deepEqual(Array.from(done.todo), []);
  assert.deepEqual(s.calls.map((c) => [c.u.pathname, c.init.method]), [["/smarta/sabc0101/environ/common/", "GET"], ["/smarta/sabk0116/tab_search/", "POST"]]);
  const f = s.calls[1].form;
  assert.deepEqual(["from_slip_date", "dm_fndbegin", "dm_fndend", "gisu", "ym_insa", "cno"].map((k) => f.get(k)), ["20260101", "20260101", "20261231", "45", "2026", "7000001"]);
  const bytes = Buffer.from(await s.bytes["가상상사-매입매출장-2026.xlsx"].arrayBuffer());
  assert.ok(bytes.equals(readFileSync(join(__dirname, "direct", "가상상사-매입매출장-2026.xlsx"))), "엑셀 모양이 바뀌면 고정 파일을 다시 만들고 vat 시험을 확인하세요");
});

test("부가세: 연도만 표시하는 인사 탭의 주소 기수로 받지 않는다", async () => {
  const b = await vatBrowser();
  const s = vatServer(b);
  b.tabs[0].title = b.env.document.title = "메인화면(2026) - 가상상사";
  b.env.location.hash = b.env.location.hash.replace("45", "44").replace("2026010120261231", "2025010120251231");
  assert.equal((await b.send({ type: "probeVat", id: 1 })).type, "refused");
  assert.deepEqual(s.saved, []);
});

test("부가세: 공급가액·세액·합계 누락 또는 불일치가 있으면 파일을 넘기지 않는다", async () => {
  for (const patch of [{mn_mnam:undefined}, {mn_vat:null}, {mn_sum:""}, {mn_sum:109999}]) {
    const b = await vatBrowser();
    const s = vatServer(b, ({u}) => u.pathname.includes("/environ/") ? LEDGER_ENV : {result: [{...LEDGER_ROWS[0], ...patch}]});
    await b.send({type:"probeVat", id:1});
    assert.equal((await b.send(VAT_RUN)).type, "started");
    const done = await settled(b);
    assert.deepEqual(Array.from(done.files ?? []), []);
    assert.ok(done.type === "failed" || done.todo.length);
    assert.deepEqual(s.saved, []);
  }
  const b = await vatBrowser();
  const neg = {...LEDGER_ROWS[0], mn_mnam:-100000, mn_vat:-10000, mn_sum:-110000};
  const g = b.env.window.vat.ledger([neg, LEDGER_ROWS[3]], LEDGER_ENV);
  assert.deepEqual(Array.from(g[1]).slice(6,9), [-100000,-10000,-110000]);
  assert.deepEqual(Array.from(g[2]).slice(6,9), [0,0,0]);
});

test("부가세 매입매출장 엑셀은 위하고 엑셀변환과 같은 열·표시값으로 쓰고 합계 줄은 뺀다", async () => {
  const b = await vatBrowser();
  const grid = b.env.window.vat.ledger(LEDGER_ROWS, LEDGER_ENV);
  assert.equal(grid.length, 4);
  assert.equal(grid[0].length, 27);
  assert.deepEqual(Array.from(grid[0]).slice(10, 16), ["전자세금", "11일\n이내", "매입/매출\n유형", "분개유형", "Code", "계정과목"]);
  assert.deepEqual(Array.from(grid[1]).slice(0, 16), ["매출", "2026-01-05", "50001", "가상상회", "123-45-67890", "물품 ", 100000, 10000, 110000, "", "전자입력", "여", "11.과세", "혼합", "401", "상품매출"]);
  assert.deepEqual(Array.from(grid[2]).slice(13, 27), ["카드", "822", "차량유지비", "1001", "관리부", "", "", "", "", "", "", "099600", "가상카드", "123456789"]);
  assert.equal(grid[2][4], "900101-1234567");
  assert.deepEqual(Array.from(grid[3]).slice(4, 14), ["          ", "식대", 0, 0, 0, "", "역발행", "부", "51.과세", "현금"]);
  const five = b.env.window.vat.ledger(LEDGER_ROWS.slice(0, 1), [{ choice: "1", cd_env: 1 }, { choice: "자동", cd_env: 1006 }]);
  assert.equal(five[1][14], "40100", "세목을 쓰는 회사는 계정코드 다섯 자리");
  const kept = b.env.window.vat.ledger([{ ...LEDGER_ROWS[1], cd_ctrade: "0000099600" }], [{ choice: "자동", cd_env: 1006 }]);
  assert.equal(kept[1][24], "099600", "자릿수 설정이 숫자가 아니면 위하고 기본 여섯 자리");
});

test("부가세: 받은 거래의 건수·금액을 위하고 월계와 구분·월별로 맞춰 본다", async () => {
  const b = await vatBrowser();
  const totals = (rows) => b.env.window.vat.totals(rows);
  const change = (i, patch) => LEDGER_ROWS.map((r, n) => (n === i ? { ...r, ...patch } : r));
  const same = totals(LEDGER_ROWS);
  assert.equal(same.ok, true, same.text);
  assert.match(same.text, /모두 같습니다/);
  const lost = totals(LEDGER_ROWS.filter((_, n) => n !== 3));
  assert.equal(lost.ok, false, "금액이 0인 거래가 빠져도 건수로 안다");
  assert.match(lost.text, /2026-01 매입/);
  assert.doesNotMatch(lost.text, /매출/);
  const sale = totals(change(0, { mn_mnam: 90000, mn_sum: 100000 }));
  assert.equal(sale.ok, false);
  assert.match(sale.text, /2026-01 매출/);
  const month = totals([...LEDGER_ROWS, { ...LEDGER_ROWS[2], da_date: "20260250" }]);
  assert.match(month.text, /2026-02 매입/, "거래가 통째로 빠진 달");
  for (const rows of [LEDGER_ROWS.filter((r) => r.ty_col == null), change(2, { nm_good: "" }), change(2, { mn_vat: null }),
    change(2, { ty_mth: null }), [...LEDGER_ROWS, LEDGER_ROWS[2]], change(0, { ty_mth: 3 })]) {
    const r = totals(rows);
    assert.equal(r.ok, false);
    assert.equal(r.state, "unchecked");
    assert.match(r.text, /대조하지 못했습니다/);
  }
  assert.equal(totals([]).ok, true);
});

test("부가세: 월계와 다르면 파일은 넘기되 빨간 기록으로 알린다", async () => {
  for (const [rows, bad, text] of [[LEDGER_ROWS, false, /모두 같습니다/], [LEDGER_ROWS.filter((_, n) => n !== 3), true, /2026-01 매입/]]) {
    const b = await vatBrowser();
    vatServer(b, ({ u }) => (u.pathname.includes("/environ/") ? LEDGER_ENV : { result: rows }));
    await b.send({ type: "probeVat", id: 1 });
    assert.equal((await b.send(VAT_RUN)).type, "started");
    const done = await settled(b);
    assert.equal(done.files.length, 1);
    assert.deepEqual(Array.from(done.todo), []);
    const line = b.sent.find((m) => m.type === "log" && /월계/.test(m.text));
    assert.ok(line, "월계 대조 결과가 앱 기록에 없다");
    assert.equal(!!line.bad, bad);
    assert.match(line.text, text);
    assert.equal(done.trial.state, bad ? "differs" : "match");
    assert.ok(done.trial.accounts > 0);
  }
});

const COMPOUND = { ty_mth: 2, da_date: "20260112", no_acct: 50004, cd_trade: "00102", nm_trade: "가상자재", nm_good: "자재", mn_mnam: 1000, mn_vat: 100, mn_sum: 1100, nm_mth2: "51.과세", ty_bungae: 3, cd_acctit: "", nm_acctit: "복수거래분개", ty_col: null };
const entry = (cd_acctit, nm_acctit, debit, more = {}) => ({ cd_acctit, nm_acctit, da_date: "20260112", no_acct: "50004", cd_trade: "000102", nm_trade: "가상자재", nm_remark: "자재", mn_bungae1: debit, mn_bungae2: 0, no_exter2: 88, ...more });
const MATERIAL = entry("15300", "원재료", 800), FREIGHT = entry("82400", "운반비", 200);
const PAYABLE = entry("25100", "외상매입금", 0, { mn_bungae2: 1100 }), VAT_PAID = entry("13500", "부가세대급금", 100);

test("부가세 복수거래: 같은 번호의 분개에서 합이 공급가액과 정확히 같을 때만 계정별로 나눈다", async () => {
  const b = await vatBrowser();
  const run = (rows, journal) => { const r = b.env.window.vat.splits(rows, journal); return [r.solved, ...r.splits.values()]; };
  const divided = "원재료(153) 800\n운반비(824) 200";
  const byHand = (code, name, debit) => entry(code, name, debit, { no_exter2: 0, nm_remark: "양배추" });
  assert.deepEqual(run([COMPOUND], [VAT_PAID, MATERIAL, FREIGHT, PAYABLE]), [1, divided], "상대 계정과 부가세는 뺀다");
  assert.deepEqual(run([COMPOUND], [MATERIAL, FREIGHT, byHand("15600", "원재료(도급)", 497)]), [1, divided], "매입매출장에 없는 손입력 줄은 뺀다");
  assert.deepEqual(run([COMPOUND], [MATERIAL, byHand("82400", "운반비", 200)]), [1, divided], "손입력 줄까지 더해야 맞으면 더한다");
  assert.deepEqual(run([COMPOUND], [MATERIAL, byHand("82400", "운반비", 200), byHand("51100", "복리후생비", 497)]), [1, divided], "맞는 묶음이 하나뿐이면 쓴다");
  assert.equal(run([COMPOUND], [MATERIAL, byHand("82400", "운반비", 200), byHand("51100", "복리후생비", 200)])[0], 0, "맞는 묶음이 둘이면 고르지 않는다");
  assert.deepEqual(run([COMPOUND], [{ ...MATERIAL, nm_remark: "의제매입세액 원재료차감(부가)", mn_bungae1: 1000 }]), [1, "원재료(153) 1000"], "적요가 달라도 번호로 찾는다");
  const back = { ...COMPOUND, mn_mnam: -1000, mn_vat: -100, mn_sum: -1100 };
  assert.deepEqual(run([back], [entry("15300", "원재료", 0, { mn_bungae2: 800 }), entry("82400", "운반비", -200), entry("10800", "외상매출금", 1100)]), [1, "원재료(153) -800\n운반비(824) -200"]);
  assert.match(run([COMPOUND], [MATERIAL])[1], /^확인 필요: .*후보 원재료\(153\) 800$/);
  const twin = { no_acct: "50005" };
  assert.deepEqual(run([COMPOUND, { ...COMPOUND, no_acct: 50005 }], [MATERIAL, FREIGHT, { ...MATERIAL, ...twin }, { ...FREIGHT, ...twin }]), [2, divided, divided], "똑같은 전표 둘도 번호로 가른다");
  for (const other of [{ da_date: "20260113" }, twin]) {
    assert.deepEqual(run([COMPOUND], [MATERIAL, FREIGHT].map((l) => ({ ...l, ...other }))), [0, "확인 필요: 분개장에서 전표를 찾지 못했습니다."]);
  }
});

test("부가세 복수거래: 있는 날짜만 분개장을 한 번씩 받고, 막혀도 매입매출장은 넘긴다", async () => {
  const later = { ...COMPOUND, da_date: "20260113", no_acct: 50001 };
  for (const [compound, answer, dates, text, bad] of [
    [[], 403, [], null, false],
    [[COMPOUND], { data: [MATERIAL, FREIGHT, PAYABLE], tot: 1 }, ["20260112"], /원재료\(153\) 800\s+운반비\(824\) 200/, false],
    [[COMPOUND, { ...COMPOUND, no_acct: 50009 }, later], { data: [MATERIAL, FREIGHT], tot: 1 }, ["20260112", "20260113"], /확인 필요: 분개장에서 전표를 찾지 못했습니다/, true],
    [[COMPOUND], 403, ["20260112"], /확인 필요: 분개장을 받지 못했습니다/, true],
    [[COMPOUND], {}, ["20260112"], /확인 필요: 분개장을 받지 못했습니다/, true],
  ]) {
    const b = await vatBrowser();
    const s = vatServer(b, ({ u }) => ({
      "/smarta/sabc0101/environ/common/": LEDGER_ENV,
      "/smarta/sabk0116/tab_search/": { result: [...LEDGER_ROWS, ...compound] },
      "/smarta/sabk0113/": answer,
    })[u.pathname] ?? 404);
    await b.send({ type: "probeVat", id: 1 });
    assert.equal((await b.send(VAT_RUN)).type, "started");
    const done = await settled(b);
    assert.equal(done.files.length, 1);
    assert.deepEqual(Array.from(done.todo), []);
    const asked = s.calls.filter((c) => c.u.pathname === "/smarta/sabk0113/").map((c) => [c.form.get("start_date"), c.form.get("end_date")]);
    assert.deepEqual(asked, dates.map((d) => [d, d]));
    const line = b.sent.find((m) => m.type === "log" && /복수거래/.test(m.text));
    assert.equal(!!line, compound.length > 0);
    if (!line) continue;
    const file = Buffer.from(await s.bytes["가상상사-매입매출장-2026.xlsx"].arrayBuffer());
    assert.match(sheetXml(file), text);
    assert.equal(!!line.bad, bad);
    if (!bad) assert.ok(file.equals(readFileSync(join(__dirname, "direct", "가상상사-매입매출장-복수거래.xlsx"))));
  }
});

test("부가세 받기는 부가세 확인 뒤에만, 급여 받기는 급여 확인 뒤에만 시작한다", async () => {
  const b = await vatBrowser();
  vatServer(b);
  assert.equal((await b.send(VAT_RUN)).type, "refused", "확인 없이 받지 않는다");
  assert.equal((await b.send({ type: "probe", id: 1 })).type, "refused", "급여는 연도가 보이는 인사 메인화면에서만");
  await b.send({ type: "probeVat", id: 3 });
  assert.equal((await b.send({ ...scoped, id: 4 })).type, "refused", "부가세 확인으로 급여를 받지 않는다");
  await b.send({ type: "probeVat", id: 5 });
  b.tabs[0].title = b.env.document.title = "메인화면(45기) - 다른회사";
  assert.equal((await b.send({ ...VAT_RUN, id: 6 })).type, "refused", "업체가 바뀌면 받지 않는다");
  const p = await browser(true);
  await p.send({ type: "probe", id: 1 });
  assert.equal((await p.send(VAT_RUN)).type, "refused", "급여 확인으로 부가세를 받지 않는다");
});

test("부가세 매입매출장을 받다 서버가 막히면 파일 없이 끝나고 Taxass에 알린다", async () => {
  const b = await vatBrowser();
  vatServer(b, () => 403);
  await b.send({ type: "probeVat", id: 1 });
  assert.equal((await b.send(VAT_RUN)).type, "started");
  const done = await settled(b);
  assert.equal(done.type, "done");
  assert.deepEqual(Array.from(done.files), []);
  assert.deepEqual(Array.from(done.todo), ["전체"]);
});

test("9월말 법인은 기수 시작 연도 1월 1일부터 기수 끝까지 받고, 인사 연도가 달라도 이 탭의 업체 정보를 쓴다", async () => {
  const b = await browser(true);
  b.tabs[0].title = b.env.document.title = "메인화면(16기) - 가상상사";
  const s = vatServer(b, pastVat({}));
  b.env.location = new URL("https://smarta.wehagot.com/#/smarta/account?wehagoT&cNum=7000001&taxNum=900&taxAccounts=16&taxDate=2026100120270930");
  b.env.performance = { getEntriesByType: () => [{ name: "https://api.wehago.com/smarta/common/condition/?cno=7000001&ccode=biz0001&user_id=tester&gisu=16&ym_insa=2024&cno_taxnum=900" }] };
  assert.equal((await b.send({ type: "probeVat", id: 1 })).year, 2026);
  assert.equal((await b.send(VAT_RUN)).type, "started");
  const done = await settled(b);
  assert.deepEqual(Array.from(done.files), ["Taxass 부가세자료/가상상사 2026/가상상사-매입매출장-2026.xlsx"]);
  for (const c of s.calls) assert.deepEqual([c.form.get("gisu"), c.form.get("ym_insa")], [c.form.get("oldview") === "1" ? c.form.get("gisu") : "16", "2024"]);
  assert.deepEqual(s.calls.filter((c) => c.form.get("oldview") === "1").map((c) => ["gisu", "dm_fndbegin", "dm_fndend"].map((k) => c.form.get(k))),
    [["16", "20261001", "20270930"]], "거래가 있는 기수는 과거데이터로 다시 묻지 않는다");
  const f = s.calls[1].form;
  assert.deepEqual(["from_slip_date", "dm_fndbegin", "dm_fndend"].map((k) => f.get(k)), ["20260101", "20260101", "20270930"]);
});

// 과거데이터 기수(past)는 oldview=1과 그 기수로 물어야 온다.
const pastVat = (past, now = LEDGER_ROWS) => ({ u, form }) => {
  const old = form.get("oldview") === "1";
  if (u.pathname === "/smarta/sabc0101/environ/common/") return LEDGER_ENV;
  if (u.pathname === "/smarta/sabk0116/tab_search/") return { result: old ? past[form.get("gisu")] ?? [] : now };
  return u.pathname === "/smarta/sabk0113/" ? { data: old ? PAST_JOURNAL : [] } : 404;
};
const PAST_JOURNAL = [["2024", 30000], ["2025", 30000]].map(([y, mn_bungae1]) => ({ da_date: y + "1105", no_acct: 9, cd_acctit: "82200", nm_acctit: "차량유지비", mn_bungae1, mn_bungae2: 0, no_exter2: 1 }));
const pastRows = (y) => [
  { ty_mth: 2, da_date: y + "1105", no_acct: 9, nm_trade: "가상과거", nm_good: "복수", mn_mnam: 30000, mn_vat: 3000, mn_sum: 33000, cd_acctit: "", nm_acctit: "복수거래" },
  { ty_mth: 2, da_date: y + "1150", nm_trade: "[ 월 계 ]", nm_good: "1건", mn_mnam: 30000, mn_vat: 3000, mn_sum: 33000, ty_col: 1 },
];
const VAT_FILE = "Taxass 부가세자료/가상상사 2025/가상상사-매입매출장-2025.xlsx";
async function pastFetch(past, now) {
  const b = await vatBrowser();
  const s = vatServer(b, pastVat(past, now));
  b.env.location.hash = b.env.location.hash.replace("2026010120261231", "2025100120260930");
  await b.send({ type: "probeVat", id: 1 });
  await b.send({ ...VAT_RUN, year: 2025 });
  const done = await settled(b);
  return { b, s, done, sheet: s.bytes[VAT_FILE.split("/").pop()] };
}

test("부가세: 처음 받은 거래도 요청한 날짜 밖이면 월계가 맞아도 파일을 넘기지 않는다", async () => {
  const stray = (y) => LEDGER_ROWS.map((r) => ({ ...r, da_date: r.da_date.replace("2026", y) }));
  for (const [rows, count] of [[[...LEDGER_ROWS, ...stray("2027")], 0], [stray("2025"), 0], [LEDGER_ROWS, 1]]) {
    const b = await vatBrowser();
    const s = vatServer(b, ({ u, form }) => u.pathname.includes("/environ/") ? LEDGER_ENV : u.pathname.endsWith("/tab_search/") ? { result: form.get("oldview") === "1" ? [] : rows } : 404);
    await b.send({ type: "probeVat", id: 1 });
    await b.send(VAT_RUN);
    await settled(b);
    assert.equal(s.saved.length, count);
  }
});

test("부가세: 과거데이터로 옮긴 기수의 거래와 분개장도 받아 날짜순으로 합친다", async () => {
  const { s, done, sheet } = await pastFetch({ 44: pastRows("2024").map((r) => ({ ...r, da_date: r.da_date.replace("202411", "202501") })) });
  assert.equal(done.type, "done");
  assert.deepEqual({ ...done.trial }, { state: "match", accounts: 3 });
  assert.deepEqual({ ...done.range }, { from: "20250101", to: "20260930" }, "실제로 물은 기간");
  const asked = s.calls.filter((c) => c.u.pathname.endsWith("tab_search/")).map((c) => ["oldview", "gisu", "dm_fndbegin", "dm_fndend"].map((k) => c.form.get(k)));
  assert.deepEqual(asked, [["0", "45", "20250101", "20260930"], ["1", "44", "20250101", "20250930"]]);
  const journal = s.calls.filter((c) => c.u.pathname === "/smarta/sabk0113/");
  assert.deepEqual(journal.map((c) => ["oldview", "gisu", "start_date"].map((k) => c.form.get(k))), [["1", "44", "20250105"]]);
  const xml = sheetXml(Buffer.from(await sheet.arrayBuffer()));
  assert.ok(xml.indexOf("가상과거") > 0 && xml.indexOf("가상과거") < xml.indexOf("가상상회"));
});

test("부가세: 과거데이터 기수의 합계 줄은 날짜가 기간 밖이거나 비어도 거래로 보지 않는다", async () => {
  const rows = pastRows("2024").map((r) => ({ ...r, da_date: r.da_date.replace("202411", "202501") }));
  const total = { ty_mth: 2, nm_trade: "[ 분기계 ]", nm_good: "1건", mn_mnam: 30000, mn_vat: 3000, mn_sum: 33000, ty_col: 3 };
  const plain = await pastFetch({ 44: rows });
  for (const da_date of ["20251270", "50", ""]) {
    const { done, s, sheet } = await pastFetch({ 44: [...rows, { ...total, da_date }] });
    assert.deepEqual([done.type, s.saved.length], ["done", 1], da_date);
    assert.equal(sheetXml(Buffer.from(await sheet.arrayBuffer())), sheetXml(Buffer.from(await plain.sheet.arrayBuffer())));
  }
  const stray = await pastFetch({ 44: [...rows, { ...rows[0], da_date: "20251205" }] });
  assert.equal(stray.s.saved.length, 0, "거래 줄은 그대로 막는다");
});

test("부가세: 0건짜리 합계 줄만 있는 기수는 과거데이터를 묻고, 받은 달의 그 줄만 뺀다", async () => {
  const past = pastRows("2024").map((r) => ({ ...r, da_date: r.da_date.replace("202411", "202501") }));
  const zero = (nm_trade, change = {}) => ({ ty_mth: 2, da_date: "20250150", nm_trade, nm_good: "0건", mn_mnam: 0, mn_vat: 0, mn_sum: 0, ty_col: 1, ...change });
  const run = async (sub, old = { 44: past }) => {
    const { s, done } = await pastFetch(old, [sub, ...LEDGER_ROWS]);
    return { asked: s.calls.some((c) => c.form.get("oldview") === "1"), state: done.trial?.state, saved: s.saved.length };
  };
  for (const name of ["[ 월 계 ]", "[ 누 계 ]", "[ 분기계 ]"]) {
    assert.deepEqual(await run(zero(name)), { asked: true, state: "match", saved: 1 }, name);
    assert.deepEqual(await run(zero(name), {}), { asked: true, state: "match", saved: 1 }, name + " 무거래");
  }
  for (const change of [{ mn_vat: null }, { nm_good: "" }, { mn_sum: 100 }, { nm_good: "1건" }]) {
    assert.equal((await run(zero("[ 월 계 ]", change))).state, "unchecked", "0이라고 적힌 줄만 뺀다");
  }
  assert.equal((await run(zero("[ 월 계 ]", { nm_good: "1건", mn_sum: 100 }), {})).state, "differs", "과거에도 없으면 다른 것이 남는다");
  const b = await vatBrowser();
  const s = vatServer(b, ({ u, form }) => u.pathname.includes("/environ/") ? LEDGER_ENV : u.pathname.endsWith("/tab_search/") && form.get("oldview") === "0" ? { result: [zero("[ 월 계 ]"), ...LEDGER_ROWS] } : 404);
  b.env.location.hash = b.env.location.hash.replace("2026010120261231", "2025100120260930");
  await b.send({ type: "probeVat", id: 1 });
  await b.send({ ...VAT_RUN, year: 2025 });
  const failed = await settled(b);
  assert.deepEqual([failed.files.length, Array.from(failed.todo), s.saved.length], [0, ["전체"], 0], "과거 조회 실패는 무거래가 아니다");
});

test("부가세: 지금 열린 기수까지 과거데이터여도 받고, 다른 기간의 거래가 오면 멈춘다", async () => {
  const { done, sheet } = await pastFetch({ 45: pastRows("2025") }, []);
  assert.equal(done.type, "done");
  assert.match(sheetXml(Buffer.from(await sheet.arrayBuffer())), /가상과거.*차량유지비/);
  const wrong = await pastFetch({ 44: pastRows("2023") });
  assert.deepEqual([wrong.done.files.length, Array.from(wrong.done.todo), wrong.s.saved.length], [0, ["전체"], 0]);
});

const ACCOUNT_LIST = "/smarta/sabm0109/bsflist_01/";
const ALL_ACCOUNTS = "/smarta/sabk0107/acctit_list/";
const ACCOUNT_PRINT = "/smarta/sabk0107/print/";
const OPENING_PRINT = "/smarta/sabm0109/print_01/";
const TRIAL = "/smarta/sacl0104/account/";
// bsflist_01은 배열, acctit_list는 {data}를 반환한다.
const ACCOUNTS = [
  { cd_acctit: "10800", nm_acctit: "외상매출금", mn_amt: 5000, tot: 5000, cd_bjoh: 0 },
  { cd_acctit: "25300", nm_acctit: "미지급금", mn_amt: "3000", tot: "3000", cd_bjoh: "0" },
  { cd_acctit: "11200", nm_acctit: "미수금", mn_amt: 50, tot: 50, cd_bjoh: 0 },
];
const UNFIT = [
  { cd_acctit: "29300", nm_acctit: "장기차입금", mn_amt: 9000, tot: 9000, cd_bjoh: 15 },
  { cd_acctit: "20200", nm_acctit: "건물", mn_amt: 8000, tot: null, cd_bjoh: 0 },
  { cd_acctit: "10100", nm_acctit: "현금", mn_amt: 700, tot: null, cd_bjoh: 0 },
];
const PICK = { ...VAT_RUN, type: "runLedger", gisu: 45, codes: ["10800", "25300"] };
const dot = (d) => `${d.slice(0, 4)}.${d.slice(4, 6)}.${d.slice(6)}`;
function ledgerServer(b, from, to, change = () => {}, old = false) {
  const entry = (i, date, remark, debit, credit, balance) => ({
    ...ACCOUNTS[i], da_date_all: date, da_date: date && date.slice(4, 6) + "-" + date.slice(6),
    nm_remark: remark, mn_bungae_cha: debit, mn_bungae_dae: credit, mn_balance: balance,
    cd_trade: date ? "000007" : "", nm_trade: date ? "가상&상회" : "",
  });
  const data = {
    [ACCOUNT_LIST]: [...ACCOUNTS.slice(0, 2), ...UNFIT],
    [ALL_ACCOUNTS]: { data: [...ACCOUNTS, ...UNFIT].map(({cd_acctit, nm_acctit}, i) => ({cnt: i + 1, nm_acctit, ty_crdr: 1, cd_acctit: i === 2 ? cd_acctit.slice(0, 3) : cd_acctit})) },
    [ACCOUNT_PRINT]: {
      parameter: { "@@CO_NM": "회사명:가상상사", "@@DA_DATE": `${dot(from)} ~ ${dot(to)}` },
      tables: { DataTable: [
        entry(0, "", "전기이월", 5000, 0, 5000),
        entry(0, from, "매출", 700, 0, 5700),
        entry(0, "", "[ 월 계 ]", 700, 0, 5700),
        entry(0, to, "입금", 0, 200, 5500),
        entry(0, "", "[누계]", 700, 200, 5500),
        entry(1, "", "전기이월", 0, 3000, 3000),
        entry(1, to, "구입", 0, 400, 3400),
      ] },
    },
    // 시산표의 gubun 1·2는 분류, 3은 계정이다.
    [TRIAL]: { main_sum: {}, bigclass_rows: [], main_rows: [
      { gubun: 1, nm_name: "유 동 자 산", cd_acctit: "", llp: 9, rrp: 0 },
      { gubun: 3, nm_name: "외 상 매 출 금", cd_acctit: "10800", llp: 5500, rrp: 0, l_prc: 5700, r_prc: 200 },
      { gubun: 3, nm_name: "미 지 급 금", cd_acctit: "25300", llp: 0, rrp: 3400, l_prc: 0, r_prc: 3400 },
    ] },
    [OPENING_PRINT]: {
      parameter: { "@@NM_COMP": "가상상사", "@@YYYY": `년도 : ${from.slice(0, 4)}년`, ty_aum: 1 },
      tables: { aaa: ACCOUNTS.slice(0, 2).map((a) => ({ ...a, cd_refer: "000007", nm_trade: "가상&상회", mn_bsftype: a.mn_amt })) },
    },
  };
  change(data);
  const empty = { [ACCOUNT_LIST]: [], [ALL_ACCOUNTS]: { data: [] } };
  const s = vatServer(b, ({ u, form }) => (form.get("oldview") === (old ? "1" : "0") ? data : empty)[u.pathname] ?? 404);
  b.env.location.hash = b.env.location.hash.replace("2026010120261231", from + to);
  return s;
}
async function ledgerProbe(b, changes = {}) {
  await b.send({ type: "probeLedger", id: 1, company: "가상상사", gisu: 45, ...changes });
  for (let i = 0; i < 200 && b.sent.at(-1)?.id !== 1; i++) await new Promise((r) => setTimeout(r, 2));
  return b.sent.at(-1);
}

test("거래처원장: 과거데이터로 옮긴 기수는 목록부터 원장까지 과거데이터로 받는다", async () => {
  const b = await vatBrowser();
  const s = ledgerServer(b, "20260101", "20261231", () => {}, true);
  assert.equal((await ledgerProbe(b)).accounts.length, 6);
  assert.equal((await b.send(PICK)).type, "started");
  const done = await settled(b);
  assert.deepEqual([done.type, done.files.length, done.trial.state], ["done", 2, "match"]);
  assert.deepEqual(s.calls.map((c) => c.form.get("oldview")), ["0", "0", "1", "1", "1", "1", "1"]);
});

for (const [from, to] of [["20260101", "20261231"], ["20261001", "20270930"]]) {
  test("거래처원장: 두 계정의 기수 전체를 조회 전용으로 한 번씩 받는다 " + from, async () => {
    const b = await vatBrowser();
    if (from === "20261001") b.tabs.unshift({ id: 9, title: "메인화면(2026) - 가상상사" });
    const s = ledgerServer(b, from, to);
    const found = await ledgerProbe(b);
    assert.equal(found.type, "ledgerAccounts");
    assert.deepEqual([found.from, found.to, found.company], [from, to, "가상상사"]);
    assert.deepEqual(Array.from(found.accounts, (a) => a.code), ["10100", "10800", "11200", "20200", "25300", "29300"]);
    assert.deepEqual(Array.from(found.accounts, (a) => a.amount), [0, 5000, 0, 0, 3000, 9000]);
    assert.deepEqual(Array.from(found.accounts, (a) => a.selectable), [false, true, true, true, true, false], "이월이 일부만 있어도 고를 수 있다");
    assert.match(found.accounts[5].note, /어음·차입금/);
    assert.match(found.accounts[0].note, /현금/);
    assert.equal(found.gisu, 45);
    assert.equal(s.calls.length, 2);
    assert.equal((await b.send(PICK)).type, "started");
    const done = await settled(b);
    assert.equal(done.type, "done");
    assert.equal(done.files.length, 2);
    assert.deepEqual(s.calls.map(c => [c.u.pathname, c.init.method]), [[ACCOUNT_LIST, "GET"], [ALL_ACCOUNTS, "POST"], [ACCOUNT_PRINT, "POST"], [OPENING_PRINT, "POST"], [TRIAL, "GET"]]);
    assert.deepEqual({ ...done.trial }, { state: "match", accounts: 2 });
    assert.equal(done.notes.length, 1);
    for (const { form, init } of s.calls) {
      assert.equal(form.get("gisu"), "45");
      assert.equal(form.get("cno"), "7000001");
      assert.ok(init.headers["wehago-sign"]);
    }
    const [list, all, ledger, opening, trial] = s.calls;
    for (const [k, v] of Object.entries({ div: "1", ac_start_date: from, search_date: to })) assert.equal(trial.form.get(k), v, k);
    assert.equal(list.form.get("ty_year"), "0");
    assert.equal(all.form.get("cd_acctits"), "");
    assert.equal(ledger.form.get("cd_acctits"), "10800,25300");
    assert.equal(opening.form.get("cd_acctits"), "10800,25300");
    for (const call of [all, ledger]) for (const [k, v] of Object.entries({ start_slip_date: from, end_slip_date: to, from_search_date: from, to_search_date: to,
      gb_code: "0", gb_semok: "0", gubn_balance: "0", balance_color: "0", require_return: "1", sort: "1",
      mn_gubun: "0", mn_start: "0", mn_end: "9999999999999999" })) assert.equal(call.form.get(k), v, k);
    assert.equal(ledger.form.get("cd_details"), "");
    assert.equal(ledger.form.get("gubn_mon"), "1");
    assert.equal(ledger.form.get("gubn_total"), "1");
    for (const [k, v] of Object.entries({ sDate: from, eDate: to, p_vat_sDate: from, p_vat_eDate: to, ty_year: "0", gubun: "1" }))
      assert.equal(opening.form.get(k), v, k);
    const [a, o] = await Promise.all(s.saved.map(async (name) => Buffer.from(await s.bytes[name].arrayBuffer())));
    assert.match(sheetXml(a), /계정과목.*108.*매출.*입금.*계정과목.*253.*구입/);
    assert.match(sheetXml(a), /가상&amp;상회/);
    assert.doesNotMatch(sheetXml(a), /1999/);
    assert.match(sheetXml(a), /조회기간 : 2026-\d\d-01 ~ 202[67]-\d\d-\d\d/);
    assert.match(sheetXml(o), /000007.*10800.*5000.*25300.*3000/);
    for (const file of [a, o]) {
      assert.match(sheetXml(file), /업체코드 : 7000001/);
      assert.match(sheetXml(file), /기수 : 45/);
      assert.match(sheetXml(file), /회계기간 : 2026-\d\d-01 ~ 202[67]-\d\d-\d\d/);
    }
    if (from === "20261001") assert.match(sheetXml(a), /2027-09-30/);
    const suffix = from === "20260101" ? "" : "-9월말";
    assert.ok(a.equals(readFileSync(join(__dirname, "direct", `가상상사-계정별원장${suffix}.xlsx`))));
    assert.ok(o.equals(readFileSync(join(__dirname, "direct", `가상상사-초기이월${suffix}.xlsx`))));
  });
}

test("거래처원장: 9월말 법인의 초기이월은 인쇄 원본에 적힌 종료 연도를 보존한다", async () => {
  const b = await vatBrowser();
  const s = ledgerServer(b, "20261001", "20270930", data => { data[OPENING_PRINT].parameter["@@YYYY"] = "년도 : 2027년"; });
  await ledgerProbe(b);
  assert.equal((await b.send(PICK)).type, "started");
  assert.equal((await settled(b)).type, "done");
  const o = Buffer.from(await s.bytes[s.saved[1]].arrayBuffer());
  assert.match(sheetXml(o), /년도 : 2027/);
});

test("거래처원장: 미확인 계정·중복 선택·기수 변경·다른 작업의 확인으로 인쇄하지 않는다", async () => {
  for (const codes of [[], ["108"], ["99900"], ["10800", "10800"], ["29300"], ["10800", "29300"], ["10100"], PICK.codes]) {
    const b = await vatBrowser();
    const s = ledgerServer(b, "20260101", "20261231");
    await ledgerProbe(b);
    if (codes === PICK.codes) b.env.location.hash += "&changed=1";
    assert.equal((await b.send({ ...PICK, codes })).type, "refused");
    assert.equal(s.calls.length, 2);
  }
  const b = await vatBrowser();
  const s = ledgerServer(b, "20260101", "20261231");
  await b.send({ type: "probeVat", id: 1 });
  assert.equal((await b.send(PICK)).type, "refused");
  await ledgerProbe(b);
  assert.equal((await b.send(VAT_RUN)).type, "refused");
  assert.equal(s.calls.length, 2);
});

test("거래처원장: 누락·다른 업체·잘못된 금액·서버 실패면 파일 쌍을 넘기지 않는다", async () => {
  for (const change of [
    d => d[ACCOUNT_PRINT].tables.DataTable.splice(-2),
    d => d[OPENING_PRINT].tables.aaa = [],
    d => delete d[OPENING_PRINT].tables.aaa,
    d => d[OPENING_PRINT].parameter["@@NM_COMP"] = "다른가상상사",
    d => d[ACCOUNT_PRINT].parameter["@@CO_NM"] = "회사명:다른가상상사",
    d => d[OPENING_PRINT].parameter["@@YYYY"] = "년도 : 1999년",
    d => d[ACCOUNT_PRINT].tables.DataTable[1].mn_bungae_cha = 1.25,
    d => d[OPENING_PRINT] = 503,
    d => d[ACCOUNT_PRINT].parameter["@@DA_DATE"] = "2026.01.01 ~ 2026.10.31",
  ]) {
    const b = await vatBrowser();
    const s = ledgerServer(b, "20260101", "20261231", change);
    await ledgerProbe(b);
    await b.send(PICK);
    const done = await settled(b);
    assert.ok(done.type === "failed" || (done.type === "done" && done.todo.length));
    assert.equal(s.saved.length, 0);
    const retried = s.calls.filter((c) => c.u.pathname === OPENING_PRINT).length;
    assert.ok(retried === 1 || retried === 3, "인쇄 조회 실패는 세 번까지 다시 묻는다");
    assert.equal(s.calls.filter((c) => c.u.pathname !== TRIAL).length, 3 + retried);
  }
});

test("거래처원장: 합계잔액시산표와 잔액이 다르거나 받지 못하면 파일은 넘기고 경고를 붙인다", async () => {
  for (const [change, note] of [
    [d => d[TRIAL].main_rows[2].rrp = 3000, /다른 계정이 있습니다.*미지급금/],
    [d => d[TRIAL].main_rows.splice(1, 1), /시산표.*없.*외상매출금/],
    [d => d[TRIAL] = 503, /합계잔액시산표를 받지 못해/],
  ]) {
    const b = await vatBrowser();
    const s = ledgerServer(b, "20260101", "20261231", change);
    await ledgerProbe(b);
    await b.send(PICK);
    const done = await settled(b);
    assert.equal(done.type, "done");
    assert.equal(done.files.length, 2);
    assert.equal(done.notes.length, 1);
    assert.match(done.notes[0], note);
    assert.equal(s.saved.length, 2);
  }
});

test("거래처원장: Taxass에서 정한 업체와 기수가 다르면 목록도 조회하지 않는다", async () => {
  for (const changed of [{ company: "가상다른업체" }, { gisu: 46 }]) {
    const b = await vatBrowser();
    const s = ledgerServer(b, "20260101", "20261231");
    assert.equal((await ledgerProbe(b, changed)).type, "refused");
    assert.equal(s.calls.length, 0);
  }
  const b = await vatBrowser();
  const s = ledgerServer(b, "20260101", "20261231");
  await ledgerProbe(b);
  assert.equal((await b.send({ ...PICK, gisu: 44 })).type, "refused");
  assert.equal(s.calls.length, 2);
});

for (const [shape, empty] of [["비어도", t => t.aaa = []], ["표째 없어도", t => delete t.aaa]]) test(`거래처원장: 기중에 생긴 계정만 고르면 거래처별 이월이 ${shape} 된다`, async () => {
  const b = await vatBrowser();
  const s = ledgerServer(b, "20261001", "20270930", d => {
    d[ACCOUNT_LIST] = [];
    d[ACCOUNT_PRINT].tables.DataTable = [{...d[ACCOUNT_PRINT].tables.DataTable[1], ...ACCOUNTS[2], mn_balance: 700, nm_remark: "[월계]"}];
    empty(d[OPENING_PRINT].tables);
  });
  const found = await ledgerProbe(b);
  assert.equal(found.accounts.every(a => a.amount === 0), true);
  await b.send({ ...PICK, codes: ["11200"] });
  assert.equal((await settled(b)).files.length, 2);
  assert.equal(s.calls[2].form.get("cd_acctits"), "11200");
  assert.equal(s.calls[3].form.get("cd_acctits"), "11200");
  assert.match(sheetXml(Buffer.from(await s.bytes[s.saved[0]].arrayBuffer())), /2026-10-01.*\[월계\].*000007.*700/);
});

// 위하고 화면의 숨은 칸. 기수 메뉴가 제목과 함께 바꾸고 주소는 그대로 둔다.
function selectedPeriod(b, gisu, dates) {
  const values = { h_selected_gisu: gisu, h_selected_company_date: dates };
  b.env.document.getElementById = (id) => (id in values ? { value: values[id] } : null);
}
test("기수를 화면에서 바꾸면 주소가 옛 기수여도 화면의 기수와 회계기간으로 받는다", async () => {
  const change = (b) => {
    selectedPeriod(b, "45", "2026100120270930");
    b.env.location.hash = b.env.location.hash.replace(/taxAccounts=45&taxDate=\d{16}/, "taxAccounts=44&taxDate=2025100120260930");
  };
  let b = await vatBrowser();
  let s = ledgerServer(b, "20261001", "20270930");
  change(b);
  const found = await ledgerProbe(b);
  assert.deepEqual([found.gisu, found.from, found.to], [45, "20261001", "20270930"]);
  assert.ok(s.calls.length && s.calls.every((c) => c.form.get("gisu") === "45"));
  b = await vatBrowser();
  s = taxServer(b, ["20261001", "20270930"], {});
  change(b);
  assert.equal((await b.send({ type: "probeTax", id: 1 })).year, 2026);
  await b.send(TAX_RUN);
  assert.equal((await settled(b)).type, "done");
  assert.equal(b.sent.find((m) => m.type === "taxBook").start, "20261001");
  assert.deepEqual([...new Set(s.calls.map((c) => c.form.get("gisu")))], ["43", "44", "45"]);
  b = await vatBrowser();
  vatServer(b);
  change(b);
  assert.equal((await b.send({ type: "probeVat", id: 1 })).year, 2026);
});
test("화면 칸이 옛 기수이거나 주소와 같은 기수인데 기간이 다르면 받지 않는다", async () => {
  for (const [gisu, dates, address] of [["44", "2025100120260930", 44], ["45", "2025100120260930", 45], ["45", "", 44]]) {
    for (const type of ["probeTax", "probeVat"]) {
      const b = await vatBrowser();
      const s = vatServer(b);
      selectedPeriod(b, gisu, dates);
      b.env.location.hash = b.env.location.hash.replace("taxAccounts=45", "taxAccounts=" + address);
      const answer = await b.send({ type, id: 1 });
      assert.match(answer.message, /기수를 바꾸신 것 같습니다/, `${type} ${gisu} ${dates}`);
      assert.equal(s.calls.length, 0);
    }
  }
});
test("거래처원장·부가세: 주소의 기수와 제목의 기수가 다르면 조회하지 않고 다시 열라고 한다", async () => {
  for (const type of ["probeLedger", "probeVat"]) {
    const b = await vatBrowser();
    const s = ledgerServer(b, "20261001", "20270930");
    b.env.location.hash = b.env.location.hash.replace("taxAccounts=45", "taxAccounts=46");
    const answer = type === "probeVat" ? await b.send({ type, id: 1 }) : await ledgerProbe(b);
    assert.equal(answer.type, "refused");
    assert.match(answer.message, /기수를 바꾸신 것 같습니다/);
    assert.equal(s.calls.length, 0);
  }
});

test("거래처원장: 반대편 기말잔액은 일치가 아니며 0원 시산표 줄과 누락도 구분한다", async () => {
  for (const [variant, note, state] of [["opposite", /다른 계정.*외상매출금/, "differs"], ["missing", /시산표.*없.*외상매출금/, "unchecked"], ["zero", /모두 같습니다/, "match"]]) {
    const b = await vatBrowser();
    ledgerServer(b, "20260101", "20261231", d => {
      const r = d[TRIAL].main_rows[1];
      r.llp = 0;
      if (variant === "opposite") r.rrp = 4500;
      else {
        const last = d[ACCOUNT_PRINT].tables.DataTable[3];
        last.mn_bungae_dae = 5700; last.mn_balance = 0;
        if (variant === "missing") d[TRIAL].main_rows.splice(1, 1);
      }
    });
    await ledgerProbe(b); await b.send(PICK);
    const done = await settled(b);
    assert.equal(done.files.length, 2);
    assert.match(done.notes.join(" "), note);
    assert.equal(done.trial.state, state);
  }
});

test("거래처원장: 계정선택의 이월과 인쇄 이월이 바뀌면 재조회, 목록 출처와 관계없이 현금은 제외", async () => {
  const b = await vatBrowser();
  const s = ledgerServer(b, "20260101", "20261231", d => {
    d[ACCOUNT_LIST] = d[ACCOUNT_LIST].filter(r => r.cd_acctit !== "10100");
    d[OPENING_PRINT].tables.aaa[0].mn_bsftype = 4000;
  });
  const found = await ledgerProbe(b);
  assert.equal(found.accounts.find(a => a.code === "10100").selectable, false);
  await b.send(PICK); const done = await settled(b);
  assert.equal(s.saved.length, 0); assert.equal(done.type,"failed"); assert.match(done.message, /이월.*다시/);
});

test("거래처원장: 같은 상호·기수라도 지정된 위하고 업체코드가 다르면 조회하지 않는다", async () => {
  const b = await vatBrowser();
  const s = ledgerServer(b, "20260101", "20261231");
  assert.equal((await ledgerProbe(b, { companyCode: "7000002" })).type, "refused");
  assert.equal(s.calls.length, 0);
  const valid = await vatBrowser();
  ledgerServer(valid, "20260101", "20261231");
  assert.equal((await ledgerProbe(valid, { companyCode: "7000001" })).companyCode, "7000001");
});

// 실제 조회 화면은 결과와 함께 보이지 않는 안내 문구(스크립트)와 비밀번호 칸을 담을 수 있다.
const CARD_TERM = "/page/purchase/term?q.merGrpId=G&q.searchStrDate=2026-07-01&q.searchEndDate=2026-07-31";
const cardTermPage = (start = "2026-07-01", rows = "<tr><td>조회된 결과가 없습니다.</td></tr>") =>
  `<script>var m = "비정상적인 접근이 제한되었습니다";</script><div hidden><input type="password"></div>
  <form method="get" id="searchForm"><input type="hidden" id="oldSearchStrDate" value="${start}"/><table><tbody id="tbodyMain">${rows}</tbody></table></form>`;

test("카드매출은 시작 시 접속하지 않고 로그인·조회 거부 시 원인을 표시하고 멈춘다", async () => {
  let answer, calls = 0, reply;
  const waits = [];
  const port = {onMessage:event(), onDisconnect:event(), postMessage:m => answer?.(m)};
  const chrome = {
    runtime:{connectNative:()=>port,getManifest:()=>({}),onStartup:event(),onInstalled:event()},
    tabs:{query:async()=>[{id:7}]},
    alarms:{create(){},onAlarm:event()},
    scripting:{async executeScript({func,args}) {
      const fetch = async () => { calls++; return reply(); };
      return [{result:await vm.runInNewContext('('+func.toString()+')(...args)', {args,fetch,TextDecoder,btoa,setTimeout:(go,ms)=>{waits.push(ms);go();}})}];
    }}
  };
  vm.runInNewContext(script("access.js")+script("card.js"),{chrome,navigator:{userAgent:"Chrome"},URL});
  chrome.alarms.onAlarm.emit({name:"card-reconnect"});
  assert.equal(calls,0);
  for (const [type,status,text,reason] of [
    ["session",429,"private",/로그인 확인.*429.*요청 횟수 제한.*60초/],
    ["session",403,"private",/403.*접근 거부/],
    ["session",503,"private",/503.*서버 오류/],
    ["fetch",200,"Access Denied private",/기간 조회.*200.*제한 문구\(Access Denied\)/],
    ["fetch",200,"private 요청이 차단 되었습니다",/제한 문구\(요청이 차단\)/],
    ["fetch",200,'<input type="password">',/로그인 화면/],
    ["fetch",200,cardTermPage("2026-06-01"),/제한 문구\(접근이 제한\)/],
    ["fetch",200,cardTermPage().replace("tbodyMain","other"),/제한 문구/],
    ["fetch",200,cardTermPage().replace("searchForm","other"),/제한 문구/],
  ]) {
    calls = 0;
    reply = () => new Response(text,{status,headers:{"retry-after":"60","content-type":"text/html"}});
    const res = await new Promise(resolve => {answer=resolve;port.onMessage.emit({id:1,type,base:"https://example.invalid",url:CARD_TERM});});
    assert.equal(res.type,"error");
    assert.match(res.message,reason);
    assert.doesNotMatch(res.message,/private/);
    assert.equal(calls,1);
  }
  reply = () => new Response(cardTermPage(),{status:200,headers:{"content-type":"text/html;charset=UTF-8"}});
  const good = await new Promise(resolve => {answer=resolve;port.onMessage.emit({id:1,type:"fetch",base:"https://example.invalid",url:CARD_TERM});});
  assert.equal(good.type,"fetched",good.message);
  calls = 0;
  reply = () => new Response(calls === 1 ? '[{"code":"G","codeName":"G"}]' : `회원ID']="A"`,{status:200});
  const seen = await new Promise(resolve => {answer=resolve;port.onMessage.emit({id:1,type:"session",base:"https://example.invalid",gapMs:3000});});
  assert.equal(seen.memberId,"A",seen.message);
  assert.deepEqual([calls,waits],[2,[3000]],"계정 확인의 두 요청 사이에 앱이 정한 만큼 쉰다");
  assert.equal(Buffer.from(good.body,"base64").toString("utf8"),cardTermPage());
});

test("카드매출: 받기를 시작한 탭만 사용하고 닫혔으면 다른 탭을 쓰지 않는다", async () => {
  let tabs = [{ id: 3, lastAccessed: 4 }, { id: 8, lastAccessed: 2 }];
  const calls = [], network = [];
  let answer;
  const port = { onMessage: event(), onDisconnect: event(), postMessage: (m) => answer?.(m) };
  const base = "https://example.invalid";
  const chrome = {
    runtime: { connectNative: () => port, getManifest: () => ({}), onStartup: event(), onInstalled: event() },
    tabs: { query: async () => tabs },
    alarms: { create() {}, onAlarm: event() },
    scripting: { async executeScript({ target, func, args }) {
      calls.push(target.tabId);
      const fetch = async (url, {cache}) => {
        network.push([new URL(url).pathname, cache]);
        if (url.endsWith("merGrpCode")) return new Response(JSON.stringify([{code:"G",codeName:"G"}]));
        if (url.endsWith("/term")) return new Response("회원ID']= \"A\"");
        return new Response("x");
      };
      const result = await vm.runInNewContext(`(${func.toString()})(...args)`, {fetch, args, btoa, TextDecoder, setTimeout});
      return [{result}];
    } },
  };
  const access = { granted: true, opened: [], asked: [] };
  allowScreen(chrome, access);
  vm.runInNewContext(script("access.js") + script("card.js"), { chrome, navigator: {userAgent: "Chrome"}, URL, console });
  const send = (m) => new Promise((resolve) => { answer = resolve; port.onMessage.emit({...m, id: 1, base}); });
  const first = await send({type:"session"});
  assert.equal(first.tabId, 3);
  assert.equal(first.memberId, "A");
  tabs[1].lastAccessed = 12;
  const res = await send({type:"fetch", tabId:first.tabId, url:"/file"});
  assert.equal(res.tabId, 3);
  assert.equal(calls.at(-1), 3);
  tabs = tabs.filter(tab => tab.id !== first.tabId);
  assert.equal((await send({type:"session", tabId:first.tabId})).type, "no_tab");
  assert.equal((await send({type:"fetch", tabId:first.tabId, url:"/file"})).type, "no_tab");
  assert.deepEqual(access.opened, []);
  tabs = [];
  access.granted = false;
  const denied = await send({type:"session"});
  assert.equal(denied.type, "error");
  assert.match(denied.message, /카드매출 사이트 접근 권한이 꺼져/);
  assert.equal(access.asked.at(-1), base + "/*");
  assert.deepEqual(access.opened, ["chrome-extension://test/access.html"]);
  assert.deepEqual(calls,[3,3]);
  assert.deepEqual(network,[["/page/api/commonCode/merGrpCode","no-store"],["/page/purchase/term","no-store"],["/file","no-store"]]);
});

test("카드매출: 재워 둔 탭은 한 번 다시 불러온 뒤 읽고, 읽을 수 없는 탭은 할 일을 알린다", async () => {
  const base = "https://example.invalid";
  const tab = { id: 7, discarded: true, status: "unloaded" };
  const reloads = [];
  let answer, broken = false;
  const port = { onMessage: event(), onDisconnect: event(), postMessage: (m) => answer?.(m) };
  const chrome = {
    runtime: { connectNative: () => port, getManifest: () => ({}), onStartup: event(), onInstalled: event() },
    alarms: { create() {}, onAlarm: event() },
    tabs: {
      query: async () => [tab], get: async () => tab,
      reload: async (id) => { reloads.push(id); tab.discarded = false; tab.status = "complete"; },
    },
    scripting: { executeScript: async () => {
      if (tab.discarded || broken) throw Error("Cannot access contents of the page.");
      return [{ result: { loggedIn: true, memberId: "A", groups: [] } }];
    } },
  };
  const quiet = { error() {} };
  vm.runInNewContext(script("access.js") + script("card.js"), { chrome, navigator: { userAgent: "Chrome" }, URL, console: quiet, setTimeout: (fn) => setImmediate(fn) });
  const ask = () => new Promise((resolve) => { answer = resolve; port.onMessage.emit({ id: 1, type: "session", base }); });
  assert.equal((await ask()).type, "session");
  assert.equal((await ask()).type, "session");
  assert.deepEqual(reloads, [7], "깨어 있는 탭은 다시 불러오지 않는다");
  broken = true;
  const failed = await ask();
  assert.equal(failed.type, "error");
  assert.match(failed.message, /새로고침/);
  assert.doesNotMatch(failed.message, /Cannot access/);
});

test("카드매출: 끊긴 연결의 응답을 새 연결에 전하지 않는다", async () => {
  const channels = [];
  let release;
  const deferred = new Promise(resolve => { release = resolve; });
  const base = "https://example.invalid";
  const chrome = {
    runtime: {connectNative() {
      const p = {messages: [], onMessage:event(), onDisconnect:event(), postMessage(m) { this.messages.push(m); }};
      channels.push(p); return p;
    },getManifest:()=>({}),onStartup:event(),onInstalled:event()},
    alarms:{create(){},onAlarm:event()}, tabs:{query:async()=>[{id:7}]},
    scripting:{executeScript:async()=>deferred}
  };
  vm.runInNewContext(script("access.js") + script("card.js"), {chrome,navigator:{userAgent:"Chrome"},URL});
  const old = channels[0];
  old.onMessage.emit({type:"session", id:1, base});
  await new Promise(setImmediate);
  old.onDisconnect.emit();
  chrome.alarms.onAlarm.emit({name:"card-reconnect"});
  release([{result:{loggedIn:true,memberId:"A",groups:[]}}]);
  await new Promise(setImmediate);
  assert.deepEqual(old.messages.map(m=>m.type), ["hello"]);
  assert.deepEqual(channels[1].messages.map(m=>m.type), ["hello"]);
});

test("카드매출: 에고라이트도 같은 작업공간·탭의 조회 전후 계정을 확인한다", async () => {
  const source = readFileSync(join(__dirname, "../../cardsales/src/ego_job.js"), "utf8")
    .replace('import fs from "node:fs";','');
  const base = "https://example.invalid";
  const pin = {page:{spaceId:1, label:"p1"}, identity:{member:"A",group:"G"}};
  async function run(change) {
    let completed = false, downloads = 0;
    const emitted = [], writes = [], order = [];
    const page = {label:change==="tab"?"p2":"p1", url:async()=>base, info:async()=>({}), async fetch(path) {
      order.push(path.endsWith("merGrpCode")?"group":path.endsWith("/term")?"member":"data");
      if (path.endsWith("merGrpCode")) return {status:200,body:JSON.stringify([{code:change==="group"?"H":"G",codeName:"G"}])};
      if (path.endsWith("/term")) return {status:200,body:completed && change==="missing" ? "" : `<script>"요청이 제한"</script>회원ID']="A"`};
      downloads++;
      return {status:200,headers:{}};
    }};
    const task={spaceId:1,pages:async()=>[page],finish:async()=>{}};
    const script = source.replace("__JOB__",JSON.stringify({space:"card_sales", base, pin:change==="probe"?null:pin, verify:change!=="unverified", gapMs:3000, requests:change==="probe"?[]:[{url:CARD_TERM},{url:CARD_TERM}].slice(0,change==="unverified"?2:1)}));
    const fs={readFileSync:()=>change==="denied"?"Access Denied":change==="old"?cardTermPage("2026-06-01"):cardTermPage(),appendFileSync(_,line){
      const m=JSON.parse(line); emitted.push(m); if(m.type==="fetched") completed=true;
    }};
    const run=vm.runInNewContext(`(async()=>{${script}})()`,{fs,URL,setTimeout:(go,ms)=>{order.push(ms);go();},listTaskSpaces:async()=>[{id:1,name:"card_sales"}],taskSpace:async()=>task});
    try { await run; } catch(e) { writes.push(e.message); }
    return {finished:emitted.some(m=>m.type==="done"),downloads,error:writes[0],order};
  }
  assert.deepEqual(await run("ok"),{finished:true,downloads:1,error:undefined,order:[3000,"data",3000,"group",3000,"member"]});
  assert.deepEqual(await run("unverified"),{finished:true,downloads:2,error:undefined,order:[3000,"data",3000,"data"]});
  assert.deepEqual(await run("probe"),{finished:true,downloads:0,error:undefined,order:["group",3000,"member"]});
  assert.match((await run("denied")).error,/제한 문구\(Access Denied\)/);
  assert.match((await run("old")).error,/제한 문구\(접근이 제한\)/);
  for(const [change,count] of [["tab",0],["group",1],["missing",1]]) {
    const result=await run(change);
    assert.equal(result.finished,false);
    assert.equal(result.downloads,count);
    assert.match(result.error,/확인|달라/);
  }
});

const TAX_RUN = { ...VAT_RUN, type: "runTax", calendar: 2026 };
// 실제 위하고처럼 이월은 물은 기수의 것이고, 과거데이터 기수(old)는 oldview=1로 물어야 온다.
const TAX_BOOKS = {
  44: { carry: 500, lines: [["12000", "20250131", "중도퇴사자갑근세환급액", 300, 0]] },
  45: { carry: 800, lines: [["25400", "20260131", "1월분 갑근세예수", 0, 1000], ["12000", "20260110", "갑근세대체", 0, 800]] },
};
function taxServer(b, open, books = TAX_BOOKS, change = () => {}) {
  const row = (cd_acctit, date, nm_remark, debit, credit, mn_balance = 0) => ({
    cd_acctit, nm_acctit: books[45]?.names?.[cd_acctit] ?? cd_acctit, da_date_all: date, da_date: date, nm_remark, cd_trade: "",
    mn_bungae_cha: debit, mn_bungae_dae: credit, mn_balance,
  });
  const s = vatServer(b, ({ u, form }) => {
    const at = (k) => form?.get(k) ?? u.searchParams.get(k);
    const book = books[at("gisu")];
    const held = book && at("oldview") === (book.old ? "1" : "0");
    if (u.pathname === ACCOUNT_PRINT) {
      const data = {
        parameter: { "@@CO_NM": "회사명:가상상사", "@@DA_DATE": `${dot(at("start_slip_date"))} ~ ${dot(at("end_slip_date"))}` },
        tables: held ? { DataTable: [
          row("12000", "", "전 기 이 월", book.carry, 0, book.carry), ...book.lines.map((l) => row(...l)), row("25400", "", "[ 월 계 ]", 0, 1000),
        ] } : {},
      };
      change(data, at("gisu"));
      return data;
    }
    if (u.pathname !== TRIAL) return 404;
    const sum = (code) => (held ? book.lines : []).filter((l) => l[0] === code).reduce((n, l) => n + l[3] - l[4], 0);
    const net = { 12000: (held ? book.carry : 0) + sum("12000"), 25400: sum("25400") + (book?.off || 0) };
    return { main_rows: Object.entries(net).map(([cd_acctit, v]) => ({ gubun: 3, cd_acctit, llp: Math.max(v, 0), rrp: Math.max(-v, 0) })) };
  });
  b.env.location.hash = b.env.location.hash.replace("2026010120261231", open.join(""));
  return s;
}
async function taxBook(open, books, change) {
  const b = await vatBrowser();
  const s = taxServer(b, open, books, change);
  const { year } = await b.send({ type: "probeTax", id: 1 });
  assert.equal((await b.send({ ...TAX_RUN, year })).type, "started");
  const done = await settled(b);
  const book = b.sent.find((m) => m.type === "taxBook");
  return { done, s, book: book && JSON.parse(JSON.stringify(book)) };
}
const YEAR_2026 = ["20260101", "20261231"];

for (const [name, open, asked, terms] of [
  ["12월 법인", YEAR_2026, ["20250101", "20261231"], [["44", "20250101", "20251231"], ["45", "20260101", "20261231"]]],
  ["9월말 법인", ["20261001", "20270930"], ["20241001", "20261231"],
    [["43", "20241001", "20250930"], ["44", "20251001", "20260930"], ["45", "20261001", "20261231"]]],
  ["9월말 법인의 앞 기수", ["20251001", "20260930"], ["20241001", "20261231"],
    [["44", "20241001", "20250930"], ["45", "20251001", "20260930"], ["46", "20261001", "20261231"]]],
  ["2월말 법인", ["20260301", "20270228"], ["20240301", "20261231"],
    [["43", "20240301", "20250228"], ["44", "20250301", "20260228"], ["45", "20260301", "20261231"]]],
]) {
  test("급여 원장: 전년도 1월 1일이 든 기수부터 기수마다 조회만 한다 " + name, async () => {
    const books = Object.fromEntries(terms.map(([g, from], i) => [g, { carry: 10 * (i + 1), lines: [["12000", from, `${g}기`, 1, 0]] }]));
    const { done, s, book } = await taxBook(open, books);
    assert.equal(done.type, "done");
    assert.deepEqual(Array.from(done.files), []);
    assert.deepEqual(book, {
      id: 2, type: "taxBook", from: asked[0], to: asked[1], gisu: 45, start: open[0], verified: true, opening: 10,
      lines: terms.map(([g, from]) => ["12000", from, `${g}기`, 1, 0]),
    });
    const prints = s.calls.filter((c) => c.u.pathname === ACCOUNT_PRINT);
    assert.deepEqual(prints.map((c) => ["gisu", "start_slip_date", "end_slip_date"].map((k) => c.form.get(k))), terms);
    assert.ok(prints.every((c) => c.form.get("cd_acctits") === "25400,13400,13700,12000" && c.form.get("oldview") === "0"));
    const trials = s.calls.filter((c) => c.u.pathname === TRIAL);
    assert.deepEqual(trials.map((c) => ["gisu", "ac_start_date", "search_date"].map((k) => c.u.searchParams.get(k))), terms);
    assert.equal(s.calls.length, prints.length + trials.length);
    assert.equal(s.saved.length, 0, "원장은 파일로 남기지 않는다");
  });
}

test("급여 원장: 위하고가 과거데이터로 옮긴 기수도 받고, 시산표도 과거데이터와 맞춘다", async () => {
  const { s, book } = await taxBook(YEAR_2026, { ...TAX_BOOKS, 44: { ...TAX_BOOKS[44], old: true } });
  assert.deepEqual([book.opening, book.verified, book.lines.length], [500, true, 3]);
  assert.deepEqual(book.lines[0], ["12000", "20250131", "중도퇴사자갑근세환급액", 300, 0]);
  assert.deepEqual(s.calls.map((c) => (c.form ?? c.u.searchParams).get("oldview")), ["0", "1", "1", "0", "0"]);
});

test("급여 원장: 가지급금은 134와 137 가운데 계정과목명이 가지급금인 것만 넣는다", async () => {
  const refund = (code) => [code, "20260228", "연말정산 갑근세환급액", 700, 0];
  const lines = [refund("13400"), refund("13700")];
  for (const [names, kept] of [
    [{ 13400: "가지급금", 13700: "주임종단기채권" }, ["13400"]],
    [{ 13400: "선급금", 13700: "가지급금" }, ["13700"]],
  ]) {
    const { book } = await taxBook(YEAR_2026, { 45: { carry: 0, lines, names } });
    assert.deepEqual(book.lines, kept.map(refund));
  }
});

test("급여 원장: 자료가 어디에도 없는 앞 기수는 건너뛰고 자료가 있는 첫 기수의 이월을 쓴다", async () => {
  const { book } = await taxBook(YEAR_2026, { 45: TAX_BOOKS[45] });
  assert.deepEqual([book.opening, book.verified, book.lines.length], [800, true, 2]);
});

test("급여 원장: 전표가 없거나 시산표와 다르면 그대로 알리고, 다른 업체·기간이면 넘기지 않는다", async () => {
  let { done, book } = await taxBook(YEAR_2026, {});
  assert.deepEqual([done.type, book.lines.length, book.verified, book.opening], ["done", 0, true, 0]);
  for (const g of [44, 45]) {
    ({ done, book } = await taxBook(YEAR_2026, { ...TAX_BOOKS, [g]: { ...TAX_BOOKS[g], off: -1, lines: [...TAX_BOOKS[g].lines, ["25400", `${g + 1981}0201`, "예수", 0, 5]] } }));
    assert.deepEqual([done.type, book.lines.length, book.verified], ["done", 4, false], `${g}기`);
  }
  for (const g of ["44", "45"]) {
    for (const bad of [
      (d) => { d.parameter["@@CO_NM"] = "회사명:가상다른"; },
      (d) => { d.parameter["@@DA_DATE"] = "2020.01.01 ~ 2020.12.31"; },
      (d) => { d.tables.DataTable[0].cd_acctit = "10100"; },
      (d) => { d.tables.DataTable[1].da_date_all = "20240101"; },
    ]) {
      ({ done, book } = await taxBook(YEAR_2026, TAX_BOOKS, (d, gisu) => gisu === g && bad(d)));
      assert.deepEqual([done.type, book], ["failed", undefined], `${g}기 ${bad}`);
    }
  }
});

test("급여 원장: 인사 화면과 회계 화면의 업체 코드가 다르면 받지 않는다", async () => {
  const b = await vatBrowser();
  taxServer(b, YEAR_2026);
  b.tabs[0].url = "https://smarta.wehagot.com/#/smarta/account?wehagoT&cNum=7000001";
  b.tabs.unshift({ id: 9, title: "메인화면(2026) - 가상상사", url: "https://smarta.wehagot.com/#/smarta/human?wehagoT&cNum=7000002" });
  const refused = await b.send({ type: "probeTax", id: 1 });
  assert.match(refused.error || refused.text || JSON.stringify(refused), /다릅니다/);
  b.tabs[0].url = b.tabs[0].url.replace("7000002", "7000001");
  assert.equal((await b.send({ type: "probeTax", id: 1 })).type, "site");
});

// ---------- 신고서 대조용 신고서 조회 [PAY-D25] ----------
const listed = (from, to, report = "0", count = null, tax = 30) => ({
  ym_rvrsfrom: from, ym_rvrsto: to, ym_payfrom: from, ym_payto: to, fg_report: report, cnt_chasu: count, am_totincom: 1000, am_incomrtntax: tax,
});
const line = (cd_srctax, mod_gu, am_incomrtntax) => ({ cd_srctax, mod_gu, num_incompay: 2, am_totincom: 1000, am_incomrtntax });
async function payReturns(lists, change = (g) => g) {
  const b = await browser(true);
  const s = server(b, ({ u, form }) => {
    if (u.pathname.endsWith("/com/tyrpt/")) return { ty_report: "1" };
    if (u.pathname.endsWith("/sglist/")) return lists[form.get("ym_insa") + "/" + form.get("oldview")] ?? [];
    if (u.pathname !== "/smarta/swta0101/") return 404;
    const now = Number(form.get("fg_report")) % 2 ? [line("A01", 1, 30), line("A01", 0, 40), line("A99", 1, 30), line("A99", 0, 40)] : [line("A01", 0, 30), line("A99", 0, 30)];
    return { header: {}, grp1: change(now) };
  });
  b.env.window.vat.quiet();
  await b.send({ type: "probe", id: 1 });
  await b.send({ type: "runPayReturns", id: 2, company: "가상상사", year: 2026, tabId: 7, calendar: 2025 });
  const done = await settled(b);
  const found = b.sent.find((m) => m.type === "returns");
  return { s, done, returns: found && JSON.parse(JSON.stringify(found.returns)) };
}

test("급여 신고서: 장부 연도의 저장된 신고서만 조회하고 수정신고는 정정값을 준다", async () => {
  const { s, done, returns } = await payReturns({
    "2025/1": [listed("202501", "202506"), listed("202501", "202506", "1", "1", 40)],
    "2026/0": [listed("202601", "202606")],
  });
  assert.equal(done.type, "done");
  assert.deepEqual(returns, [
    { earned: "202501", paid: "202506", half: true, report: 0, count: 1, rows: [["A01", 2, 1000, 30], ["A99", 2, 1000, 30]] },
    { earned: "202501", paid: "202506", half: true, report: 1, count: 1, rows: [["A01", 2, 1000, 40], ["A99", 2, 1000, 40]] },
  ]);
  assert.ok(s.calls.every((c) => c.init.method === "GET"), "저장·마감·삭제 주소와 같으므로 조회만 한다");
  const sheets = s.calls.filter((c) => c.u.pathname === "/smarta/swta0101/");
  assert.deepEqual(sheets.map((c) => ["ym_insa", "oldview", "fg_report"].map((k) => c.form.get(k))), [["2025", "1", "0"], ["2025", "1", "1"]]);
  assert.equal(s.saved.length, 0);
});

test("급여 신고서: 저장된 신고서가 없으면 빈 목록이고 새로 계산한 값을 묻지 않는다", async () => {
  const { s, done, returns } = await payReturns({});
  assert.deepEqual([done.type, returns], ["done", []]);
  assert.ok(s.calls.every((c) => c.u.pathname !== "/smarta/swta0101/"));
});

test("급여 신고서: 매월신고는 귀속 연도로 고르고, 본표 총합계가 목록과 다르면 넘기지 않는다", async () => {
  const december = { ...listed("202512", "202512"), ym_payfrom: "202601", ym_payto: "202601" };
  const { returns } = await payReturns({ "2026/0": [december, listed("202601", "202601")] });
  assert.deepEqual(returns.map((r) => [r.earned, r.paid, r.half]), [["202512", "202601", false]]);
  const wrong = await payReturns({ "2025/0": [listed("202501", "202506")] }, (g) => g.map((r) => ({ ...r, am_totincom: 1 })));
  assert.equal(wrong.done.type, "failed");
  assert.match(wrong.done.message, /총합계가 목록과 다릅니다/);
  assert.equal(wrong.returns, undefined);
});

test("급여 신고서: 현재 목록에 다른 해 신고서만 있으면 과거 목록에서 찾는다", async () => {
  const december = { ...listed("202512", "202512"), ym_payfrom: "202601", ym_payto: "202601" };
  const asked = ({ s }) => s.calls.filter((c) => c.u.pathname.endsWith("/sglist/")).map((c) => c.form.get("ym_insa") + "/" + c.form.get("oldview"));
  const old = await payReturns({ "2025/0": [listed("202501", "202501")], "2026/0": [listed("202601", "202601")], "2026/1": [december] });
  assert.deepEqual(old.returns.map((r) => r.earned), ["202501", "202512"]);
  assert.deepEqual(asked(old), ["2025/0", "2026/0", "2026/1"]);
  const now = await payReturns({ "2025/0": [listed("202501", "202501")], "2026/0": [december] });
  assert.deepEqual(asked(now), ["2025/0", "2026/0"], "찾았으면 과거 목록을 묻지 않는다");
});

test("급여 신고서: 총합계 금액이 없거나 같은 코드가 두 번이면 넘기지 않고, 0원과 상세 빈칸은 받는다", async () => {
  const drop = (r, k) => Object.fromEntries(Object.entries(r).filter(([x]) => x !== k));
  const a99 = (change) => (g) => g.map((r) => (r.cd_srctax === "A99" ? change(r) : r));
  const zero = { am_totincom: 0, am_incomrtntax: 0 };
  const one = listed("202501", "202506");
  for (const k of ["am_totincom", "am_incomrtntax"]) {
    const row = drop({ ...one, ...zero }, k);
    const { done, returns } = await payReturns({ "2025/0": [row] }, (g) => g.map((r) => drop({ ...r, ...zero }, k)));
    assert.match(done.message, /총합계 금액을 확인할 수 없습니다/);
    assert.equal(returns, undefined);
    for (const empty of [null, "", " "]) {
      const spots = [[{ ...one, ...zero, [k]: empty }, zero], [{ ...one, ...zero }, { ...zero, [k]: empty }]];
      for (const [row, total] of spots) {
        const blank = await payReturns({ "2025/0": [row] }, (g) => a99((r) => ({ ...r, ...total }))(g));
        assert.match(blank.done.message, /총합계 금액을 확인할 수 없습니다/);
        assert.equal(blank.returns, undefined);
      }
    }
  }
  const none = await payReturns({ "2025/0": [{ ...one, ...zero }] }, (g) => g.map((r) => ({ ...r, ...zero })));
  assert.deepEqual(none.returns[0].rows, [["A01", 2, 0, 0], ["A99", 2, 0, 0]]);
  const detail = await payReturns({ "2025/0": [one] }, (g) => [...g, { cd_srctax: "A02", mod_gu: 0, num_incompay: null }]);
  assert.deepEqual(detail.returns[0].rows[2], ["A02", 0, 0, 0]);
  const twice = await payReturns({ "2025/0": [one] }, (g) => [line("A01", 0, 5), ...g]);
  assert.match(twice.done.message, /A01 줄이 두 번/);
  assert.equal(twice.returns, undefined);
});

test("급여 신고서: 같은 귀속월을 두 달에 걸쳐 지급한 매월신고는 반기로 보지 않는다", async () => {
  const february = listed("202502", "202502");
  const { returns } = await payReturns({ "2025/0": [february, { ...february, ym_payto: "202503" }] });
  assert.deepEqual(returns.map((r) => [r.earned, r.paid, r.half]), [["202502", "202502", false], ["202502", "202503", false]]);
  const half = { ...listed("202501", "202501"), ym_payto: "202506" };
  assert.deepEqual((await payReturns({ "2025/0": [half] })).returns.map((r) => r.half), [true]);
});

test("월별 익월지급은 전년도 12월 급여 없이 중도퇴사자만 다음 해 1월까지 묻는다", async () => {
  for (const nextMonth of [true, false]) {
    const b = await browser(true);
    let seen;
    b.env.window.answers({ exits: (ctx) => { seen = ctx; return { state: "got", text: "받음" }; } });
    await b.send({ type: "probe", id: 1 });
    await b.send({ ...scoped, nextMonth, kinds: ["exits"], months: [] });
    await settled(b);
    assert.deepEqual([seen.deferred, seen.months.length], [nextMonth, 0]);
  }
});

async function vatReturns(filed, change = {}, again) {
  const b = await vatBrowser();
  const s = vatServer(b, ({ u, form }) => {
    const type = form.get("ty_rpt");
    const hit = filed[[form.get("gisu"), form.get("oldview"), form.get("no_count")].join("/")];
    if (u.pathname.endsWith("/vatrpt_exists/")) return hit ? [{ ty_rpt: type }] : [];
    if (!u.pathname.endsWith("/vatrpt/")) return 404;
    const row = { ty_rpt: type, no_count: Number(form.get("no_count")), da_fndbegin: "20260100", da_fndend: "20260300", ...change };
    return {
      div_1: [{ ...row, no_cell: 3004, str_save: hit }, { ...row, no_cell: 3006, str_save: "" }, ...(again ? [{ ...row, no_cell: 3004, str_save: again }] : [])],
      div_100_101_102_103: [{ no_div: 106, no_cell: 1001, str_save: "4" }, { no_div: 100, no_cell: 1001, str_save: hit === "700" ? "4" : "1" }],
    };
  });
  await b.send({ type: "probeVat", id: 1 });
  await b.send({ ...VAT_RUN, type: "runVatReturns", from: "20260101", to: "20260331" });
  const done = await settled(b);
  const found = b.sent.find((m) => m.type === "returns");
  return { s, done, returns: found && JSON.parse(JSON.stringify(found.returns)) };
}

test("부가세 신고서: 정기와 수정 차수를 모두 조회만 한다", async () => {
  const { s, done, returns } = await vatReturns({ "45/0/0": "500", "45/0/1": "600", "45/0/2": "700" });
  assert.equal(done.type, "done");
  assert.deepEqual(returns, [
    { count: 0, late: false, cells: { 3004: "500", 3006: "" } },
    { count: 1, late: false, cells: { 3004: "600", 3006: "" } },
    { count: 2, late: true, cells: { 3004: "700", 3006: "" } },
  ]);
  assert.ok(s.calls.every((c) => c.init.method === "GET"));
  assert.deepEqual([...new Set(s.calls.map((c) => c.form.get("da_fndbegin") + c.form.get("da_fndend")))], ["202601202603"]);
});

test("부가세 신고서: 과거데이터로 옮긴 기수는 그쪽에서 찾고, 없으면 빈 목록, 기간이 다르면 넘기지 않는다", async () => {
  const past = await vatReturns({ "45/1/0": "500" });
  assert.deepEqual(past.returns.map((r) => r.count), [0]);
  assert.deepEqual((await vatReturns({})).returns, []);
  for (const change of [{ da_fndend: "20260600" }, { da_fndbegin: "20260108" }, { da_fndend: "20260325" }, { da_fndbegin: "" }]) {
    const wrong = await vatReturns({ "45/0/0": "500" }, change);
    assert.deepEqual([wrong.done.type, wrong.returns], ["failed", undefined]);
  }
  const exact = await vatReturns({ "45/0/0": "500" }, { da_fndbegin: "20260101", da_fndend: "20260331" });
  assert.equal(exact.returns.length, 1);
});

test("부가세 신고서: 같은 칸에 다른 값이 오면 넘기지 않고, 같은 값이면 그대로 쓴다", async () => {
  const same = await vatReturns({ "45/0/0": "500" }, {}, "500");
  assert.deepEqual(same.returns[0].cells, { 3004: "500", 3006: "" });
  const other = await vatReturns({ "45/0/0": "500" }, {}, "900");
  assert.deepEqual([other.done.type, other.returns], ["failed", undefined]);
  assert.match(other.done.message, /같은 칸\(3004\)/);
});
