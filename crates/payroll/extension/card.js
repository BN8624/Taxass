// Taxass 도우미의 카드매출 부분: Taxass(카드매출)와 이어져, 사용자가 로그인해 둔 cardsales.or.kr 탭 안에서 조회·엑셀 요청을 대신 보낸다
// 로그인 화면과 비밀번호는 건드리지 않는다. 앱이 부탁할 때만 사이트 탭에서 요청을 보낸다.
// background.js가 importScripts로 부른다. 급여 부분과 이름이 섞이지 않게 함수 하나로 감싼다.
(() => {
  const HOST = "com.card_sales.bridge";
  let port = null;
  // 처리 중인 카드매출 요청 수. 급여 쪽 확장 다시 불러오기가 이 값이 0일 때까지 기다린다.
  let busy = 0;
  globalThis.taxassCardBusy = () => busy > 0;

  function browserName() {
    const ua = navigator.userAgent;
    if (ua.includes("Edg/")) return "Edge";
    if (ua.includes("Whale/")) return "Whale";
    return "Chrome";
  }

  // 앱(Taxass.exe)과 연결한다. 앱이 꺼져 있으면 앱 쪽 연결 도우미가 앱이 켜질 때까지 기다린다.
  function connect() {
    if (port) return;
    try {
      port = chrome.runtime.connectNative(HOST);
    } catch (e) {
      port = null;
      return;
    }
    const connected = port;
    connected.onMessage.addListener((msg) => {
      busy++;
      handle(msg)
        .then(
          (reply) => send(connected, { id: msg.id, ...reply }),
          (e) => send(connected, { id: msg.id, type: "error", message: String((e && e.message) || e) }),
        )
        .finally(() => busy--);
    });
    connected.onDisconnect.addListener(() => {
      void chrome.runtime.lastError;
      if (port === connected) port = null;
    });
    // part: 연결 도우미가 이 인사말을 보고 카드매출 파이프에 붙는다(급여 부분과 같은 확장이라 ID로는 못 가린다).
    send(connected, { type: "hello", part: "card", browser: browserName(), version: chrome.runtime.getManifest().version });
  }

  function send(connected, msg) {
    if (port !== connected) return;
    try {
      connected.postMessage(msg);
    } catch (e) {
      port = null;
    }
  }

  // 연결이 끊겼으면 30초마다 다시 잇는다(급여 쪽 알람과 이름을 나눈다).
  chrome.alarms.create("card-reconnect", { periodInMinutes: 0.5 });
  chrome.alarms.onAlarm.addListener((a) => {
    if (a.name === "card-reconnect") connect();
  });
  chrome.runtime.onStartup.addListener(connect);
  chrome.runtime.onInstalled.addListener(connect);
  connect();

  async function siteTab(base, tabId) {
    const tabs = await chrome.tabs.query({ url: base + "/*" });
    if (tabId !== undefined) return tabs.find(tab => tab.id === tabId) || null;
    tabs.sort((a, b) => (b.lastAccessed || 0) - (a.lastAccessed || 0));
    return tabs[0] || null;
  }

  // 재워 둔 탭은 사용자가 탭을 누른 것처럼 한 번 다시 불러온다. 로그인은 쿠키에 남아 있다.
  async function wake(tab) {
    if (!taxassAsleep(tab)) return;
    await chrome.tabs.reload(tab.id);
    for (let n = 0; n < 30; n++) {
      await new Promise((resolve) => setTimeout(resolve, 500));
      if ((await chrome.tabs.get(tab.id)).status === "complete") return;
    }
    throw new Error("쉬고 있던 카드매출 탭이 다시 열리지 않았습니다. 카드매출 탭을 눌러 화면을 확인한 뒤 다시 시도해 주세요.");
  }

  async function inTab(tabId, func, args) {
    const [res] = await chrome.scripting.executeScript({ target: { tabId }, func, args }).catch((e) => {
      console.error("카드매출 탭을 읽지 못했습니다", e);
      throw new Error("카드매출 탭을 읽을 수 없습니다. 카드매출 탭을 새로고침해 화면이 정상으로 보이면 다시 시도해 주세요.");
    });
    const r = res && res.result;
    if (!r) throw new Error("사이트 탭에서 실행하지 못했습니다");
    if (r.error) throw new Error(r.error);
    return r;
  }

  async function handle(msg) {
    const tab = await siteTab(msg.base, msg.tabId);
    if (!tab) {
      await taxassNeedAccess([msg.base + "/*"], "카드매출");
      return { type: "no_tab" };
    }
    await wake(tab);
    if (msg.type === "session") {
      const r = await inTab(tab.id, pageRequest, [msg.base, null, null, msg.gapMs || 0]);
      return r.loggedIn ? { type: "session", tabId: tab.id, memberId: r.memberId, groups: r.groups } : { type: "not_logged_in" };
    }
    if (msg.type === "fetch") {
      const url = new URL(msg.url, msg.base).href;
      if (!url.startsWith(msg.base + "/")) throw new Error("사이트 밖 주소는 받지 않습니다");
      const r = await inTab(tab.id, pageRequest, [msg.base, url, msg.headers || {}]);
      return { type: "fetched", tabId: tab.id, status: r.status, contentType: r.contentType, body: r.body };
    }
    throw new Error("알 수 없는 요청: " + msg.type);
  }

  async function pageRequest(base, url, headers, gapMs) {
    let stage;
    function fail(reason) {
      throw new Error(new Date().toLocaleString("ko-KR") + " · " + stage + " · " + reason + " · 수집 중단 (자동 재시도 없음)");
    }
    async function request(step, target, extra) {
      stage = step;
      const r = await fetch(target, {headers: extra, cache: "no-store", credentials: "include"})
        .catch(() => fail("연결 실패 · 서버 응답을 확인할 수 없습니다"));
      if (r.status !== 200) {
        const reason = {401:"인증 필요", 403:"접근 거부", 429:"요청 횟수 제한"}[r.status]
          || (r.status >= 500 ? "서버 오류" : "예상하지 못한 응답");
        const wait = r.headers.get("retry-after");
        const delay = /^\d{1,10}$/.test(wait) ? " · 서버 안내 " + wait + "초 후" :
          wait && Number.isFinite(Date.parse(wait)) ? " · 서버 안내 " + new Date(wait).toLocaleString("ko-KR") + " 이후" : "";
        fail("HTTP " + r.status + " · " + reason + delay);
      }
      return r;
    }
    // 요청한 기간의 조회 결과 화면인지(site.rs parse_term_page와 같은 표지). 정상 화면에도 보이지 않는 제한 문구·비밀번호 칸이
    // 들어 있을 수 있어, 이 화면이면 문구로 막지 않는다. 자료가 맞는지는 parse_term_page가 다시 본다.
    function isTermResult(text, target) {
      const start = (/[?&]q\.searchStrDate=(\d{4}-\d{2}-\d{2})/.exec(target) || [])[1];
      const shown = (text.match(/<input\b[^>]*>/gi) || []).find((tag) => /\sid\s*=\s*["']?oldSearchStrDate\b/i.test(tag));
      const value = shown && (/\svalue\s*=\s*["']?([\d-]+)/i.exec(shown) || [])[1];
      return !!start && value === start && /<form\b[^>]*\sid\s*=\s*["']?searchForm\b/i.test(text)
        && /<tbody\b[^>]*\sid\s*=\s*["']?tbodyMain\b/i.test(text);
    }
    function inspect(text) {
      const limited = /access denied|too many requests|(?:접속|접근|요청)(?:이|을|이 일시적으로)?\s*(?:차단|거부|제한)/i.exec(text);
      if (limited) fail("HTTP 200 · 응답에 접근 제한 문구(" + limited[0].replace(/\s+/g, " ") + ")가 있습니다");
      if (/type\s*=\s*["']?password\b/i.test(text)) fail("HTTP 200 · 로그인 화면이 반환되었습니다");
      return text;
    }
    try {
      if (!url) {
        const ajax = { AJAX: "true", Accept: "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest" };
        const r = await request("로그인 확인", base + "/page/api/commonCode/merGrpCode", ajax);
        const body = await r.text();
        let groups;
        try { groups = JSON.parse(body); } catch {
          inspect(body);
          fail("HTTP 200 · 로그인 상태를 확인할 수 없는 응답입니다");
        }
        if (!Array.isArray(groups)) return {loggedIn: false};
        await new Promise((resolve) => setTimeout(resolve, gapMs));
        const page = await request("회원 확인", base + "/page/purchase/term", {});
        const text = await page.text();
        const m = text.match(/회원ID'\]\s*=\s*"([^"]*)"/);
        if (!m?.[1]) {
          inspect(text);
          fail("HTTP 200 · 회원 ID를 확인할 수 없습니다");
        }
        return {loggedIn: true, memberId: m[1], groups};
      }
      const detail = url.includes("/termDetailExcel");
      const r = await request(detail ? "상세 엑셀" : "기간 조회", url, headers);
      const contentType = r.headers.get("content-type") || "";
      const bytes = new Uint8Array(await r.arrayBuffer());
      if (detail && /text\/html/i.test(contentType)) {
        inspect(new TextDecoder().decode(bytes));
        fail("HTTP 200 · 엑셀 대신 웹페이지가 반환되었습니다");
      }
      if (!detail && /html|text\/plain/i.test(contentType)) {
        const text = new TextDecoder().decode(bytes);
        if (!isTermResult(text, url)) inspect(text);
      }
      let bin = "";
      for (let i = 0; i < bytes.length; i += 0x8000) {
        bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
      }
      return {status: r.status, contentType, body: btoa(bin)};
    } catch (e) {
      return {error: e.message};
    }
  }
})();
