// 위하고 급여 확장의 배경 스크립트: Taxass 급여 화면과 이어져 위하고 메인화면 탭에 받기를 시키고, 받은 엑셀을 업체·연도 폴더에 저장해 앱에 알린다.
// 로그인·설정은 건드리지 않는다. 앱이 부탁할 때만 위하고 탭을 움직인다.
const HOST = "com.taxass.payroll";
const SITE = "https://smarta.wehagot.com/*";
let port = null;
// 지금 받는 일: 위하고 탭과 받은 파일(전체 경로)
let job = null;

// 화면이 곧 받을 파일의 저장 경로(다운로드 폴더 기준). 먼저 알린 순서대로 짝짓는다.
const pending = [];
// 받는 중인 파일: 다운로드 번호 → 알린 탭
const active = new Map();
const FRESH_MS = 60000;

function browserName() {
  const ua = navigator.userAgent;
  if (ua.includes("Edg/")) return "Edge";
  if (ua.includes("Whale/")) return "Whale";
  return "Chrome";
}

// ---------- 앱(Taxass.exe)과 잇기 ----------
// 앱이 꺼져 있으면 앱 쪽 연결 도우미가 앱이 켜질 때까지 기다린다.
function connect() {
  if (port) return;
  try {
    port = chrome.runtime.connectNative(HOST);
  } catch (e) {
    port = null;
    return;
  }
  port.onMessage.addListener((msg) => {
    if (msg.type !== "run") return send({ id: msg.id, type: "refused", message: "알 수 없는 요청: " + msg.type });
    startRun(msg).then(
      (reply) => send({ id: msg.id, ...reply }),
      (e) => send({ id: msg.id, type: "refused", message: String((e && e.message) || e) }),
    );
  });
  port.onDisconnect.addListener(() => {
    void chrome.runtime.lastError;
    port = null;
  });
  send({ type: "hello", browser: browserName(), version: chrome.runtime.getManifest().version });
}

function send(msg) {
  if (!port) return;
  try {
    port.postMessage(msg);
  } catch (e) {
    port = null;
  }
}

// 연결이 끊겼으면 30초마다 다시 잇는다.
chrome.alarms.create("reconnect", { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener(connect);
chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(connect);
connect();

// ---------- 받기 시작 ----------
async function startRun(msg) {
  if (job) return { type: "refused", message: "이미 받는 중입니다." };
  const tabs = await chrome.tabs.query({ url: SITE });
  const mains = tabs
    .filter((t) => (t.title || "").startsWith("메인화면"))
    .sort((a, b) => (b.lastAccessed || 0) - (a.lastAccessed || 0));
  if (!mains.length) {
    const message = tabs.length
      ? "위하고 탭을 업체 메인화면으로 돌려 둔 뒤 다시 눌러 주세요."
      : "크롬에 위하고 T 업체 화면이 없습니다. 받을 업체·연도를 열어 메인화면에 둔 뒤 다시 눌러 주세요.";
    return { type: "refused", message };
  }
  const tab = mains[0];
  await bringToFront(tab);
  await ensureContent(tab.id);
  let r = null;
  try {
    r = await chrome.tabs.sendMessage(tab.id, { type: "run", prior: !!msg.prior });
  } catch (e) {
    r = null;
  }
  if (!r || !r.started) {
    return { type: "refused", message: (r && r.error) || "위하고 탭이 답하지 않습니다. 탭을 새로 고친 뒤 다시 눌러 주세요." };
  }
  job = { tabId: tab.id, files: [] };
  return { type: "started" };
}

// 위하고 입력 칸은 크롬 창이 맨 앞에 있어야 글자를 받는다(창이 뒤에 있으면 칸에 커서가 들어가지 않음).
async function bringToFront(tab) {
  await chrome.tabs.update(tab.id, { active: true });
  await chrome.windows.update(tab.windowId, { focused: true });
}

// 확장을 설치하기 전부터 열려 있던 탭에는 내용 스크립트가 없으므로 넣어 준다.
async function ensureContent(tabId) {
  try {
    const r = await chrome.tabs.sendMessage(tabId, { type: "ping" });
    if (r && r.ok) return;
  } catch (e) {
    // 답이 없으면 아래에서 넣는다.
  }
  await chrome.scripting.executeScript({ target: { tabId }, files: ["content.js"] });
}

chrome.tabs.onRemoved.addListener((tabId) => {
  if (job && job.tabId === tabId) {
    job = null;
    send({ type: "failed", message: "받는 중에 위하고 탭이 닫혔습니다." });
  }
});

// ---------- 위하고 탭(content.js)이 알리는 것 ----------
chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  const tabId = sender.tab && sender.tab.id;
  if (msg.type === "expect" && tabId !== undefined) {
    pending.push({ tabId, path: msg.path, at: Date.now() });
    reply({ ok: true });
  } else if (msg.type === "forget" && tabId !== undefined) {
    // 받기가 일어나지 않은 경로는 버린다(다음 파일이 그 이름을 가져가지 않게).
    for (let i = pending.length - 1; i >= 0; i--) if (pending[i].tabId === tabId) pending.splice(i, 1);
    reply({ ok: true });
  } else if (msg.type === "focus" && sender.tab) {
    bringToFront(sender.tab).then(
      () => reply({ ok: true }),
      () => reply({ ok: false }),
    );
    return true;
  } else if (msg.type === "status" || msg.type === "log") {
    send({ type: msg.type, text: msg.text, bad: !!msg.bad });
  } else if (msg.type === "finished") {
    const files = job && job.tabId === tabId ? job.files : [];
    job = null;
    send({ type: "done", files, todo: msg.todo || [] });
  }
});

// ---------- 받은 파일 이름·위치 ----------
function fromWehago(item) {
  const url = item.finalUrl || item.url || "";
  return url.startsWith("blob:") || url.startsWith("data:") || /wehago/.test(url) || /wehago/.test(item.referrer || "");
}

chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
  while (pending.length && Date.now() - pending[0].at > FRESH_MS) pending.shift();
  if (!pending.length || !fromWehago(item)) {
    suggest();
    return;
  }
  const p = pending.shift();
  const original = (item.filename || "").split(/[\\/]/).pop();
  const filename = p.path.replace("{name}", original);
  active.set(item.id, p.tabId);
  suggest({ filename, conflictAction: "overwrite" });
});

chrome.downloads.onChanged.addListener((delta) => {
  const tabId = active.get(delta.id);
  if (tabId === undefined || !delta.state) return;
  if (delta.state.current === "complete") {
    active.delete(delta.id);
    chrome.downloads.search({ id: delta.id }, (items) => {
      const it = items && items[0];
      const file = it ? it.filename : "";
      if (file && job && job.tabId === tabId && !job.files.includes(file)) job.files.push(file);
      chrome.tabs.sendMessage(tabId, { type: "downloaded", file, size: it ? it.fileSize : 0 });
    });
  } else if (delta.state.current === "interrupted") {
    active.delete(delta.id);
    chrome.tabs.sendMessage(tabId, { type: "downloaded", error: "파일 받기가 중간에 끊겼습니다." });
  }
});
