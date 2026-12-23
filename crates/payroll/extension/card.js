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
      const r = await inTab(tab.id, pageSession, [msg.base]);
      return r.loggedIn ? { type: "session", tabId: tab.id, memberId: r.memberId, groups: r.groups } : { type: "not_logged_in" };
    }
    if (msg.type === "fetch") {
      const url = new URL(msg.url, msg.base).href;
      if (!url.startsWith(msg.base + "/")) throw new Error("사이트 밖 주소는 받지 않습니다");
      const r = await inTab(tab.id, pageFetch, [url, msg.headers || {}]);
      return { type: "fetched", tabId: tab.id, status: r.status, contentType: r.contentType, body: r.body };
    }
    throw new Error("알 수 없는 요청: " + msg.type);
  }

  // ── 아래 두 함수는 사이트 탭 안에서 실행된다 (바깥 변수를 쓸 수 없음) ──

  // 로그인돼 있으면 회원 아이디와 가맹점그룹을 돌려준다.
  async function pageSession(base) {
    const headers = { AJAX: "true", Accept: "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest" };
    let groups = null;
    try {
      const r = await fetch(base + "/page/api/commonCode/merGrpCode", { headers, cache: "no-store", credentials: "include" });
      if (!r.ok) return { loggedIn: false };
      const j = JSON.parse(await r.text());
      if (Array.isArray(j)) groups = j;
    } catch (e) {
      groups = null;
    }
    if (!groups) return { loggedIn: false };
    let memberId = null;
    try {
      const r = await fetch(base + "/page/purchase/term", { cache: "no-store", credentials: "include" });
      if (!r.ok) return { loggedIn: false };
      const m = (await r.text()).match(/회원ID'\]\s*=\s*"([^"]*)"/);
      memberId = m ? m[1] : null;
    } catch (e) {
      memberId = null;
    }
    return { loggedIn: true, memberId, groups };
  }

  // 요청 하나를 보내고 응답 본문을 base64로 돌려준다.
  async function pageFetch(url, headers) {
    try {
      const r = await fetch(url, { headers, credentials: "include", cache: "no-store" });
      const bytes = new Uint8Array(await r.arrayBuffer());
      let bin = "";
      for (let i = 0; i < bytes.length; i += 0x8000) {
        bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
      }
      return { status: r.status, contentType: r.headers.get("content-type") || "", body: btoa(bin) };
    } catch (e) {
      return { error: "요청 실패: " + String((e && e.message) || e) };
    }
  }
})();
