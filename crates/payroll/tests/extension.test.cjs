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
async function browser() {
  const sent = [], items = [];
  const tab = { id: 7, windowId: 1, title: "메인화면(2026) - 가상상사" };
  const port = { onMessage: event(), onDisconnect: event(), postMessage: (m) => sent.push(m) };
  const receive = event();
  const chrome = {
    runtime: { connectNative: () => port, getManifest: () => ({}), onMessage: event(), onInstalled: event(), onStartup: event() },
    tabs: {
      query: async () => [tab], update() {}, onRemoved: event(),
      async sendMessage(id, m) {
        if (m.type === "run") return { started: true };
        if (m.type === "ping") return { ok: true };
        receive.emit(m, {}, () => {});
      },
    },
    windows: { update() {} },
    alarms: { create() {}, onAlarm: event() },
    downloads: { onDeterminingFilename: event(), onChanged: event(), search: ({ id }, cb) => cb([items[id]]) },
  };
  vm.runInNewContext(script("background.js"), { chrome, navigator: { userAgent: "Chrome" }, URL, crypto });
  port.onMessage.emit({ type: "run", id: 1 });
  await new Promise(setImmediate);
  assert.equal(sent.at(-1).type, "started");
  function message(m) {
    let result;
    chrome.runtime.onMessage.emit(m, { tab }, (r) => { result = r; });
    return Promise.resolve(result);
  }
  const env = {
    chrome: { runtime: { id: "test", onMessage: receive, sendMessage: message } },
    window: { addEventListener() {} }, document: { hasFocus: () => true }, crypto, setTimeout, clearTimeout,
    PerformanceObserver: class { observe() {} },
  };
  // 닫힌 함수에 시험용 화면만 연결한다.
  vm.runInNewContext(script("content.js").replace(/\}\)\(\);\s*$/, `
    window.download = download;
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
    window.refuse = async (labels) => {
      const clicked = [];
      const box = { offsetParent: 1, parentElement: null };
      // 실제 창처럼 '복사'가 든 글이 질문 줄 앞에도 있다.
      const note = { offsetParent: 1, textContent: "1. 전월에 입력된 소득세등은 그대로 복사됩니다.", children: [], parentElement: box };
      const msg = { offsetParent: 1, textContent: "▪ 전월데이터를 복사하시겠습니까?", children: [], parentElement: box };
      const buttons = labels.map((t) => ({ offsetParent: 1, textContent: t, children: [], click() { clicked.push(t); if (t === "아니오") { msg.offsetParent = null; note.offsetParent = null; } } }));
      Object.assign(box, { textContent: note.textContent + msg.textContent + labels.join(""), children: [note, msg, ...buttons], querySelectorAll: (q) => (q === "button" ? buttons : []) });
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
  return {
    disconnect: () => port.onDisconnect.emit(),
    get: (name, trigger, suffix) => env.window.download(name, trigger, false, 80, suffix),
    month: env.window.month,
    refuse: env.window.refuse,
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
    await b.get("pay/{name}", () => b.offer("가상-" + suffix).complete(), suffix);
    files.push("pay/가상-" + suffix);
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
    assert.equal(b.offer("가상-202602.xlsx").filename, undefined);
    b.offer("가상-202601.xlsx").complete();
  }, "202601.xlsx");
  assert.deepEqual(await b.finish(), ["pay/가상-202601.xlsx"]);
});

test("월 구분 목록은 세 번 모두 비었을 때만 자료 없음이다", async () => {
  const b = await browser();
  assert.equal(await b.month(["empty", "empty", "empty"]), "none");
  assert.equal(await b.month(["nomatch", "nomatch", "empty"]), "check");
  assert.equal(await b.month(["empty", "empty", "nomatch"]), "check");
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
