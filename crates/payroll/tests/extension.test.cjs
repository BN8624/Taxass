// 가짜 크롬 이벤트로 위하고 확장의 재시도·파일 선택·누락 표시를 확인한다.
const test = require("node:test");
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const vm = require("node:vm");
const script = (name) => readFileSync(join(__dirname, "../extension", name), "utf8");
const event = () => ({ addListener(fn) { this.emit = fn; } });
const site = "blob:https://smarta.wehagot.com/test";

// 두 스크립트 사이의 메시지와 다운로드 이벤트만 흉내 낸다. 실제 파일이나 사이트는 쓰지 않는다.
const scoped = {
  type: "runScoped", id: 2, company: "가상상사", year: 2026, tabId: 7,
  kinds: ["monthly", "exits", "daily"], months: Array.from({ length: 12 }, (_, n) => n + 1),
};
async function browser(manual = false) {
  const sent = [], items = [];
  const tab = { id: 7, windowId: 1, title: "메인화면(2026) - 가상상사" };
  const port = { onMessage: event(), onDisconnect: event(), postMessage: (m) => sent.push(m) };
  const receive = event();
  const tabs = [tab], activated = [], runs = [];
  let nonce = null;
  const chrome = {
    runtime: { connectNative: () => port, getManifest: () => ({}), onMessage: event(), onInstalled: event(), onStartup: event() },
    tabs: {
      query: async () => tabs, update: (id) => activated.push(id), onRemoved: event(), onUpdated: event(),
      async sendMessage(id, m) {
        if (m.type === "runScoped" && !manual) { runs.push(m); return { started: true }; }
        let reply;
        receive.emit(m, {}, (r) => { reply = r; });
        if (m.type === "probe") nonce = reply?.nonce;
        if (m.type === "runScoped" && reply?.started) runs.push(m);
        return reply;
      },
    },
    windows: { update() {} },
    alarms: { create() {}, onAlarm: event() },
    downloads: { onDeterminingFilename: event(), onChanged: event(), search: ({ id }, cb) => cb([items[id]]) },
  };
  vm.runInNewContext(script("background.js"), { chrome, navigator: { userAgent: "Chrome" }, URL, crypto });
  async function send(msg) {
    port.onMessage.emit(msg);
    await new Promise(setImmediate);
    return sent.at(-1);
  }
  function message(m) {
    let result;
    chrome.runtime.onMessage.emit({ ...m, nonce: m.nonce ?? nonce }, { tab }, (r) => { result = r; });
    return Promise.resolve(result);
  }
  const env = {
    chrome: { runtime: { id: "test", onMessage: receive, sendMessage: message } },
    window: { addEventListener(type, callback) { this[type] = callback; } },
    document: { title: tab.title, hasFocus: () => true, getElementById: () => null },
    location: new URL("https://smarta.wehagot.com/"), crypto, setTimeout, clearTimeout,
    PerformanceObserver: class { observe() {} },
    KeyboardEvent: class { constructor(type, init) { Object.assign(this, init, { type }); } },
  };
  // 닫힌 함수에 시험용 화면만 연결한다.
  vm.runInNewContext(script("content.js").replace(/\}\)\(\);\s*$/, `
    window.download = download;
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
    window.grid = (canvas) => {
      quiet = async () => {};
      isEmpty = (grid) => grid.empty;
      return filledGrid(() => canvas, async () => {});
    };
    window.month = async (states) => {
      typeIn = settle = dismiss = async () => {};
      choose = async () => states.shift();
      const value = { offsetParent: 1, textContent: "2026.01", getBoundingClientRect: () => ({left:0,top:0}) };
      document.querySelectorAll = () => [value, {...value,textContent:""}];
      return loadMonth("01");
    };
    // 위하고 화면 전체를 감싼 상자: 숨긴 메뉴 글('근로소득 이동, 복사, 삭제')과 숨긴 안내창 질문('…실행하시겠습니까?')이
    // textContent로는 한 글로 이어진다(2026-12-20 중앙의원 4월). 숨긴 복사 질문이 든 경우도 함께 본다.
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
    return { ...items[id], complete: () => chrome.downloads.onChanged.emit({ id, state: { current: "complete" } }) };
  }
  if (!manual) {
    assert.equal((await send({ type: "probe", id: 1 })).type, "site");
    assert.equal((await send(scoped)).type, "started");
  }
  return {
    tabs, activated, runs, sent, send, message, env,
    reload: async () => {
      chrome.tabs.onUpdated.emit(tab.id, { status: "loading" });
      chrome.tabs.onUpdated.emit(tab.id, { status: "complete" });
      await new Promise(setImmediate);
    },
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

test("앱 연결이 끊기면 대기 중인 파일의 경로를 해제하고 즉시 실패한다", async () => {
  const b = await browser();
  await assert.rejects(b.get("daily.xlsx", () => {
    b.disconnect();
    assert.equal(b.offer("other.xlsx").filename, undefined);
  }), /연결/);
});

test("정상 실행은 급여대장 12개월과 나머지 5종을 한 번씩 전달한다", async () => {
  const b = await browser();
  const files = [];
  for (let month = 1; month <= 12; month++) {
    const suffix = "2026" + String(month).padStart(2, "0") + ".xlsx";
    await b.get("pay/{name}", () => b.offer("가상상사-" + suffix).complete(), suffix);
    files.push("pay/가상상사-" + suffix);
  }
  for (const kind of ["일용직", "중도퇴사자", "사업소득", "기타소득", "퇴직소득"]) {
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

test("월 구분 목록은 세 번 모두 비었을 때만 자료 없음이다", async () => {
  const b = await browser();
  assert.equal(await b.month(["empty", "empty", "empty"]), "none");
  assert.equal(await b.month(["nomatch", "nomatch", "empty"]), "check");
  assert.equal(await b.month(["empty", "empty", "nomatch"]), "check");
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
    assert.deepEqual({ ...site }, { id: 1, type: "site", company: "가상상사", year: 2026, tabId: 7 });
    assert.equal(b.activated.length, 0);
    assert.equal(b.offer("a.xlsx").filename, undefined);
    await change(b);
    assert.equal((await b.send(scoped)).type, "refused");
    assert.deepEqual(b.runs, []);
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

test("급여대장은 앱이 허용한 귀속월만, 연간 5종은 각각 한 번, 빈 표는 별도 응답", async () => {
  for (const months of [[7, 10, 12], [6, 7, 8, 9, 10, 11], []]) {
    const b = await browser(true);
    const { fetched, entered } = b.env.window.scenario();
    const annual = ["daily", "exits", "business", "other", "retirement"];
    await b.send({ type: "probe", id: 1 });
    const result = await b.send({ ...scoped, months, kinds: ["monthly", ...annual] });
    assert.equal(result.type, "done");
    assert.equal(result.id, scoped.id);
    assert.deepEqual([...result.emptyKinds], annual);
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
