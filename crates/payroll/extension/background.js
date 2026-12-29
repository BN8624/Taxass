// Taxass 도우미의 배경 스크립트(급여 부분): Taxass 급여 화면과 이어져 위하고 메인화면 탭에 받기를 시키고, 받은 엑셀을 업체·연도 폴더에 저장해 앱에 알린다.
// 로그인·설정은 건드리지 않는다. 앱이 부탁할 때만 위하고 탭을 움직인다. 카드매출 부분은 card.js에 따로 있다.
if (typeof importScripts === "function") importScripts("access.js");
try {
  if (typeof importScripts === "function") importScripts("card.js");
} catch (e) {
  console.error("카드매출 부분을 읽지 못했습니다", e);
}
const HOST = "com.taxass.payroll";
// 같은 위하고 T가 계정에 따라 두 주소로 열린다. manifest.json의 두 목록, content.js의 HOSTS와 같아야 한다.
const SITES = ["https://smarta.wehagot.com/*", "https://smarta.wehago.com/*"];
const ORIGINS = SITES.map((site) => new URL(site).origin);
let port = null;
// 지금 받는 일: 위하고 탭과 받은 파일(전체 경로)
let job = null;
// 확인한 탭은 같은 연결에서 다음 요청 한 번에만 유효하다. 새로고침되면 문서 안의 확인 번호도 사라진다.
let prepared = null;
let pending = null;
const SITE_CHANGED = "위하고 업체·연도 또는 탭이 바뀌었습니다. 메인화면에서 다시 확인해 주세요.";
const MAIN_TITLE = /^메인화면\((\d{4})\)\s*-\s*(.+)$/;
// 부가세 매입매출장은 화면을 옮기지 않고 서버에서만 받으므로 회계 메인화면('메인화면(24기) - 업체')도 받는다.
// 이때 연도는 제목이 아니라 내용 스크립트가 주소의 기수 기간에서 읽어 알려 준다.
const VAT_TITLE = /^메인화면\((?:\d{4}|\d+기)\)\s*-\s*(.+)$/;
const REQUESTS = ["probe", "runScoped", "probeVat", "runVat", "probeLedger", "runLedger", "probeTax", "runTax", "runPayReturns", "runVatReturns"];
const KINDS = ["monthly", "exits", "daily", "business", "other", "retirement", "interest"];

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
  const owner = port;
  owner.onMessage.addListener((msg) => {
    if (owner !== port) return;
    if (msg.type === "cancel") {
      if (pending?.id === msg.id) pending = null;
      if (prepared?.id === msg.id) prepared = null;
      if (job?.id === msg.id) {
        failJob(msg.reason === "user" ? "Taxass에서 받기를 멈췄습니다." : "위하고 응답 시간이 지나 중단했습니다. 다시 확인해 주세요.");
      }
      return;
    }
    if (msg.type === "fileSaved") return void (handing?.token === msg.token && handed(msg.file));
    if (msg.type === "reload") return reloadWhenIdle();
    if (msg.type === "diagnose") {
      return void diagnose().then((found) => { if (owner === port) send({ type: "diagnosis", round: msg.round, ...found }); },
        (e) => console.error("진단하지 못했습니다", e));
    }
    if (msg.type === "look") {
      return void openScreen().then((found) => { if (owner === port) send({ type: "screen", ...found }); },
        (e) => console.error("열린 화면을 읽지 못했습니다", e));
    }
    if (job || pending) return send({ id: msg.id, type: "refused", message: "이미 위하고 요청을 처리 중입니다." });
    if (!REQUESTS.includes(msg.type)) {
      return send({ id: msg.id, type: "refused", message: "Taxass를 업데이트한 뒤 위하고 업체를 다시 확인해 주세요." });
    }
    pending = msg;
    const previous = prepared;
    prepared = null;
    prepare(msg, previous).then(
      (reply) => {
        if (pending !== msg) return;
        pending = null;
        if (reply) send({ id: msg.id, ...reply });
      },
      (e) => {
        if (pending !== msg) return;
        pending = null;
        if (job?.id === msg.id) return failJob("위하고 탭과의 연결이 끊겼습니다. 다시 확인해 주세요.");
        send({ id: msg.id, type: "refused", message: String((e && e.message) || e), elsewhere: e?.elsewhere });
      },
    );
  });
  owner.onDisconnect.addListener(() => {
    if (owner === port) disconnect();
    void chrome.runtime.lastError;
  });
  // part: 연결 도우미가 이 인사말을 보고 급여 파이프에 붙는다(카드매출 부분과 같은 확장이라 ID로는 못 가린다).
  send({ type: "hello", part: "payroll", browser: browserName(), version: chrome.runtime.getManifest().version });
}

// Taxass가 새 확장 파일을 폴더에 풀고 버전이 다르면 보낸다. 압축해제 확장은 다시 불러오면 폴더를 새로 읽는다.
// 급여·카드매출을 받는 중이면 끝날 때까지 기다린다. 열린 위하고 탭의 예전 내용 스크립트는 다음 확인(ensureContent) 때 바뀐다.
function reloadWhenIdle() {
  const cardBusy = typeof globalThis.taxassCardBusy === "function" && globalThis.taxassCardBusy();
  if (job || pending || cardBusy) return void setTimeout(reloadWhenIdle, 5000);
  chrome.runtime.reload();
}

function send(msg) {
  if (!port) return;
  try {
    port.postMessage(msg);
  } catch (e) {
    disconnect();
  }
}

function disconnect() {
  port = pending = prepared = null;
  if (job) failJob("Taxass 연결이 끊겼습니다. 연결 후 다시 받아 주세요.");
}

// 앱에 넘긴 엑셀 하나의 답을 내용 스크립트에 전한다. file이 없으면 앱이 저장하지 못한 것이다.
let handing = null;
function handed(file) {
  const { id, reply, timer } = handing;
  handing = null;
  clearTimeout(timer);
  const ok = !!file && job?.id === id;
  if (ok && !job.files.includes(file)) job.files.push(file);
  reply({ ok, file: ok ? file : undefined });
}
// 급여대장은 요청한 귀속월의 파일만 받는다. 귀속월 0은 전년도 12월이다. [EXT-D03]
const wrongMonth = (suffix) => suffix && (!job.kinds.includes("monthly") ||
  !job.months.some((m) => suffix === (m ? String(job.target) + String(m).padStart(2, "0") : job.target - 1 + "12") + ".xlsx"));

function failJob(message) {
  const { id, tabId, nonce, request, saved = [] } = job;
  if (handing) handed(null);
  job = null; // 진행 중이었던 다운로드 예약과 부분 파일 목록도 함께 버린다.
  // 이번에 이 확장이 받은 것만 번호로 지운다. 이미 옮겨졌거나 지워졌으면 그대로 둔다. [EXT-D09]
  for (const file of saved) chrome.downloads.removeFile(file).catch(() => {});
  if (request?.id !== undefined && !saved.includes(request.id)) chrome.downloads.cancel(request.id).catch(() => {});
  chrome.tabs.sendMessage(tabId, { type: "stop", nonce, message }).catch(() => {});
  send({ id, type: "failed", message });
}

chrome.alarms.create("reconnect", { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener(connect);
chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(connect);
connect();

// ---------- 읽기 전용 확인 → 마감되지 않은 월만 받기 ----------
function sameSite(a, b) {
  return a && b && a.tabId === b.tabId && a.company === b.company && a.year === b.year;
}

function identity(tabId, title) {
  const match = MAIN_TITLE.exec(title);
  if (match && match[2].trim()) return { tabId, company: match[2].trim(), year: Number(match[1]) };
}

function vatIdentity(tabId, title) {
  const match = VAT_TITLE.exec(title);
  if (match && match[1].trim()) return { tabId, company: match[1].trim(), year: null };
}

// 확인한 업체(급여는 제목의 연도까지, 부가세는 업체만)가 이 탭 제목과 여전히 같은지.
function stillSite(site, tabId, title) {
  const now = site.vat ? vatIdentity(tabId, title) : identity(tabId, title);
  return !!now && now.tabId === site.tabId && now.company === site.company && (site.vat || now.year === site.year);
}

// 이름이 같은 다른 업체로 바뀐 것은 제목으로 알 수 없어 주소의 업체코드로 가린다. 메뉴 화면의 주소에는 cno로 적힌다.
function otherCompany(site, url) {
  const hash = new URLSearchParams((url || "").split("#")[1]?.split("?")[1] || "");
  const code = hash.get("cNum") || hash.get("cno");
  return !!site.companyCode && !!code && code !== site.companyCode;
}

function validScope({ kinds, months, prior }) {
  return Array.isArray(kinds) && kinds.every((k) => KINDS.includes(k)) && new Set(kinds).size === kinds.length &&
    Array.isArray(months) && months.every((m) => Number.isInteger(m) && m >= (prior ? 0 : 1) && m <= 12) &&
    new Set(months).size === months.length && kinds.some((k) => k !== "monthly" || months.length);
}

function mainTabs(tabs) {
  const mains = tabs.filter((t) => (t.title || "").startsWith("메인화면"));
  const payroll = mains.filter((t) => MAIN_TITLE.test(t.title));
  const accounting = mains.filter((t) => VAT_TITLE.test(t.title) && !MAIN_TITLE.test(t.title));
  if (payroll.length && accounting.length && payroll.length + accounting.length === mains.length) {
    return { payroll, accounting };
  }
  return { mains };
}

async function describeMains(tabs, describe) {
  const groups = mainTabs(tabs);
  if (groups.mains) return describe(groups.mains, tabs);
  const [payroll, accounting] = await Promise.all([describe(groups.payroll), describe(groups.accounting)]);
  return { payroll, accounting };
}

// 쓰는 주소의 탭이 이미 보이면 다른 주소의 권한이 꺼져 있어도 막힌 것이 아니다.
async function canSee(origins, tabs) {
  return tabs.length > 0 || chrome.permissions.contains({ origins });
}

// Taxass의 연결 진단. 받는 일과 확인 번호를 건드리지 않고 탭만 센다.
// 결과를 사용자가 메신저로 보내므로 업체명이 든 제목·주소는 보내지 않고 개수와 화면 종류만 보낸다.
async function diagnose() {
  const look = async (origins) => {
    const tabs = await chrome.tabs.query({ url: origins });
    return { access: await canSee(origins, tabs), tabs };
  };
  // 재워 둔 탭과, 오류 화면처럼 안을 읽을 수 없는 탭. 불러오는 중인 탭은 답이 늦으므로 세지 않는다.
  const health = async (tabs) => {
    const readable = (tab) => Promise.race([
      chrome.scripting.executeScript({ target: { tabId: tab.id }, func: () => true }).then(() => true, () => false),
      new Promise((resolve) => setTimeout(resolve, 1000, true)),
    ]);
    const awake = tabs.filter((tab) => !taxassAsleep(tab));
    const results = await Promise.all(awake.map(readable));
    return { asleep: tabs.length - awake.length, unreadable: results.filter((ok) => !ok).length };
  };
  const wehago = await look(SITES), card = await look(["https://www.cardsales.or.kr/*"]);
  const describe = async (mains, relevant = mains) => {
    const title = mains.length === 1 ? mains[0].title : "";
    const screen = MAIN_TITLE.test(title) ? "year" : VAT_TITLE.test(title) ? "term" : null;
    const status = await health(relevant);
    return { access: wehago.access, tabs: wehago.tabs.length, mains: mains.length, screen, ...status };
  };
  return {
    // 화면에 보이는 수와 다르면 도우미가 다른 브라우저·프로필에 붙은 것이다. tabs 권한이 없어도 개수는 나온다.
    windows: (await chrome.windows.getAll()).length, allTabs: (await chrome.tabs.query({})).length,
    wehago: await describeMains(wehago.tabs, describe),
    card: { access: card.access, tabs: card.tabs.length, ...(await health(card.tabs)) },
  };
}

// Taxass 화면에 지금 열린 업체를 보여 주려고 몇 초마다 묻는다. 탭 제목·주소만 읽고 위하고에는 아무것도 보내지 않는다.
// 업체명이 들어 있으므로 사용자가 복사해 보내는 연결 진단(diagnose)과 섞지 않는다.
async function openScreen() {
  const tabs = await chrome.tabs.query({ url: SITES });
  const access = await canSee(SITES, tabs);
  return describeMains(tabs, (mains) => screenInfo(access, tabs.length, mains));
}

function screenInfo(access, tabs, mains) {
  const found = { access, tabs, mains: mains.length, asleep: false, company: "", year: null, gisu: null, companyCode: "" };
  if (mains.length !== 1) return found;
  const [tab] = mains;
  found.asleep = taxassAsleep(tab);
  found.company = vatIdentity(tab.id, tab.title)?.company || "";
  found.year = identity(tab.id, tab.title)?.year ?? null;
  const hash = new URLSearchParams((tab.url || "").split("#")[1]?.split("?")[1] || "");
  const gisu = Number(/^메인화면\((\d+)기\)/.exec(tab.title)?.[1] || hash.get("taxAccounts"));
  if (Number.isInteger(gisu) && gisu > 0) found.gisu = gisu;
  found.companyCode = hash.get("cNum") || "";
  return found;
}

async function prepare(msg, previous) {
  const ledger = msg.type === "probeLedger" || msg.type === "runLedger";
  const tax = msg.type === "probeTax" || msg.type === "runTax";
  const vat = ledger || tax || msg.type === "probeVat" || msg.type === "runVat" || msg.type === "runVatReturns";
  const returns = msg.type === "runPayReturns" || msg.type === "runVatReturns";
  if (msg.type === "runScoped" || msg.type === "runPayReturns") {
    if (!sameSite(previous, msg) || previous.vat) throw Error(SITE_CHANGED);
    if (!returns && !validScope(msg)) throw Error("받을 자료와 급여 귀속월을 다시 선택해 주세요.");
  }
  if (vat && msg.type.startsWith("run") && (!sameSite(previous, msg) || !previous.vat || previous.ledger !== ledger || previous.tax !== tax)) throw Error(SITE_CHANGED);
  const tabs = await chrome.tabs.query({ url: SITES });
  const groups = mainTabs(tabs);
  const mains = groups.mains ?? (vat ? groups.accounting : groups.payroll);
  if (!tabs.length) await taxassNeedAccess(SITES, "위하고");
  if (!mains.length) {
    // elsewhere: 앱이 이 답을 보면 도우미가 연결된 다른 브라우저에 같은 확인을 부탁한다.
    throw Object.assign(Error(tabs.length
      ? "위하고 탭을 업체 메인화면으로 돌려 둔 뒤 다시 눌러 주세요."
      : "크롬에 위하고 T 업체 화면이 없습니다. 받을 업체·연도를 열어 메인화면에 둔 뒤 다시 눌러 주세요."), { elsewhere: "tab" });
  }
  if (mains.length > 1) {
    const kind = groups.mains ? "위하고" : vat ? "회계" : "인사";
    throw Error(`${kind} 메인화면이 여러 개입니다. 받을 ${kind} 메인화면 하나만 남겨 주세요.`);
  }
  const tab = mains[0];
  if (taxassAsleep(tab)) throw Error("크롬이 메모리를 아끼려고 위하고 탭을 재워 두었습니다. 위하고 탭을 한 번 눌러 메인화면이 다시 보이면 다시 확인해 주세요.");
  const site = vat ? vatIdentity(tab.id, tab.title) : identity(tab.id, tab.title);
  if (!site && !vat && vatIdentity(tab.id, tab.title)) {
    throw Error("지금 열린 화면은 회계입니다. 급여는 위하고에서 인사 메인화면을 열어야 받습니다.");
  }
  if (!site || tab.status === "loading") throw Error("위하고 업체와 연도가 표시되면 다시 확인해 주세요.");
  if (pending !== msg) return;
  if (tax && groups.payroll?.length === 1) {
    // 이름이 같은 다른 업체의 원장을 급여 장부에 붙이지 않는다.
    const code = (t) => new URLSearchParams((t.url || "").split("#")[1]?.split("?")[1] || "").get("cNum");
    if (code(groups.payroll[0]) !== code(tab)) throw Error("위하고의 인사 화면과 회계 화면에 열린 업체가 다릅니다.");
  }
  if (msg.type.startsWith("probe")) {
    await ensureContent(tab.id);
    if (pending !== msg) return;
    const answer = await chrome.tabs.sendMessage(tab.id, ledger ? msg : { type: msg.type });
    if (pending !== msg) return;
    if (answer?.error) throw Error(answer.error);
    if (!answer?.nonce || answer.company !== site.company || (!vat && answer.year !== site.year) ||
        !Number.isInteger(answer.year)) {
      throw Error(SITE_CHANGED);
    }
    const found = { ...site, year: answer.year, companyCode: answer.companyCode || "" };
    prepared = { ...found, nonce: answer.nonce, id: msg.id, vat, ledger, tax };
    if (ledger) return { type: "ledgerAccounts", ...found, gisu: answer.gisu, from: answer.from, to: answer.to, accounts: answer.accounts };
    return { type: "site", ...found };
  }

  if (vat ? !stillSite(previous, tab.id, tab.title) : !sameSite(site, msg)) throw Error(SITE_CHANGED);
  // 확인 단계에서는 탭 활성화도 하지 않는다. 실제 요청 시에도 창은 앞으로 가져오지 않는다.
  await chrome.tabs.update(tab.id, { active: true });
  if (pending !== msg) return;
  const current = { ...previous, id: msg.id, returns, target: msg.target ?? msg.year, months: vat || returns ? [] : msg.months, kinds: returns ? ["returns"] : vat ? [ledger ? "ledger" : tax ? "tax" : "vat"] : msg.kinds, files: [], request: null, direct: msg.direct === true };
  job = current;
  const reply = await chrome.tabs.sendMessage(tab.id, { ...msg, nonce: current.nonce });
  if (job !== current) return;
  if (!reply?.started) {
    job = null;
    throw Error(reply?.error || SITE_CHANGED);
  }
  return { type: "started" };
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
  if (prepared?.tabId === tabId) prepared = null;
  if (job?.tabId === tabId) failJob("받는 중에 위하고 탭이 닫혔습니다.");
});

chrome.tabs.onUpdated.addListener((tabId, change) => {
  const reload = change.status === "loading";
  if (prepared?.tabId === tabId && (reload || (change.title && !stillSite(prepared, tabId, change.title)) || otherCompany(prepared, change.url))) {
    prepared = null;
  }
  if (job?.tabId !== tabId) return;
  if ((change.title?.startsWith("메인화면") && !stillSite(job, tabId, change.title)) || otherCompany(job, change.url)) {
    failJob(SITE_CHANGED);
  } else if (change.status === "complete") {
    // 같은 문서 안에서 메뉴를 바꿔도 탭 상태가 바뀔 수 있다. 실제 문서가 바뀌었는지 확인한다.
    const current = job;
    chrome.tabs.sendMessage(tabId, { type: "ping" }).catch(() => null).then((reply) => {
      if (job === current && reply?.nonce !== current.nonce) {
        failJob("위하고 화면이 새로고침되었습니다. 다시 받아 주세요.");
      }
    });
  }
});

// ---------- 위하고 탭(content.js)이 알리는 것 ----------
chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  const tabId = sender.tab && sender.tab.id;
  if (!job || job.tabId !== tabId || job.nonce !== msg.nonce) {
    reply({ ok: false });
    return;
  }
  if (msg.type === "expect") {
    // 위하고는 한 번에 한 파일만 받는다. 예약은 이번 받기에만 속한다.
    if (job.request || handing || wrongMonth(msg.suffix)) {
      reply({ ok: false });
      failJob("선택한 급여 귀속월과 일치하지 않아 중단했습니다.");
      return;
    }
    job.request = { token: msg.token, path: msg.path, suffix: msg.suffix, at: Date.now() };
    reply({ ok: true });
  } else if (msg.type === "file") {
    if (!job.direct || job.request || handing || wrongMonth(msg.suffix)) return void reply({ ok: false });
    const token = crypto.randomUUID();
    handing = { id: job.id, token, reply, timer: setTimeout(() => { if (handing?.token === token) handed(null); }, 20000) };
    send({ id: job.id, type: "file", token, path: msg.path, data: msg.data });
    return true; // 앱의 답을 받은 뒤 reply한다.
  } else if (msg.type === "progress") {
    send({ id: job.id, type: "progress", kind: msg.kind, month: msg.month, state: msg.state });
  } else if (msg.type === "taxBook") {
    if (!job.tax) return void reply({ ok: false });
    job.booked = true;
    send({ id: job.id, type: "taxBook", from: msg.from, to: msg.to, gisu: msg.gisu, start: msg.start, verified: msg.verified === true, opening: msg.opening, lines: msg.lines });
    reply({ ok: true });
  } else if (msg.type === "returns") {
    if (!job.returns) return void reply({ ok: false });
    job.booked = true;
    send({ id: job.id, type: "returns", kind: job.vat ? "vat" : "pay", returns: msg.returns });
    reply({ ok: true });
  } else if (msg.type === "forget") {
    const request = job.request;
    if (request && request.token === msg.token) {
      if (msg.accept && request.file && !job.files.includes(request.file)) job.files.push(request.file);
      job.request = null;
    }
    reply({ ok: true });
  } else if (msg.type === "status" || msg.type === "log") {
    if ((job.ledger || job.tax || job.returns) && msg.type === "log" && msg.bad) job.error = msg.text;
    send({ id: job.id, type: msg.type, text: msg.text, bad: !!msg.bad });
  } else if (msg.type === "finished") {
    if (job.ledger && (msg.todo?.length || job.files.length !== 2)) {
      return failJob(job.error || "계정별 원장과 거래처별 초기이월을 모두 받지 못했습니다. 위하고 탭의 기록을 확인하세요.");
    }
    if (job.tax && (msg.todo?.length || !job.booked)) return failJob(job.error || "원장을 받지 못했습니다.");
    if (job.returns && (msg.todo?.length || !job.booked)) return failJob(job.error || "신고서를 가져오지 못했습니다.");
    const { id, files } = job;
    job = null;
    send({ id, type: "done", files, todo: msg.todo || [], empty: msg.empty || [], results: msg.results || {}, notes: msg.notes || [], trial: msg.trial, range: msg.range });
  } else if (msg.type === "leaving") {
    failJob("위하고 화면이 닫히거나 새로고침되었습니다. 다시 받아 주세요.");
  } else if (msg.type === "siteChanged") {
    failJob(SITE_CHANGED);
  }
});

// ---------- 받은 파일 이름·위치 ----------
function fromWehago(item) {
  try {
    const url = new URL(item.finalUrl || item.url);
    // blob은 생성한 사이트를 확인한다. data 파일은 출처가 따로 확인될 때만 받는다.
    if (url.protocol === "blob:") return ORIGINS.includes(url.origin);
    if (url.protocol === "data:") return ORIGINS.includes(new URL(item.referrer).origin);
    return url.protocol === "https:" && /(^|\.)wehagot?\.com$/.test(url.hostname);
  } catch {
    return false;
  }
}

chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
  const request = job?.request;
  const original = (item.filename || "").split(/[\\/]/).pop();
  if (job?.ledger && original !== request?.path.split("/").pop()) return suggest();
  if (!request || request.id !== undefined || Date.now() - request.at > 60000 ||
      !fromWehago(item) || !/\.xlsx$/i.test(original) || (request.suffix && !original.endsWith(request.suffix))) {
    suggest();
    return;
  }
  // 같은 사이트의 다른 업체에서 동시에 받은 같은 달 급여대장이 예약을 가로채지 않게 한다.
  const company = job.company.replace(/[\\/:*?"<>|]/g, "_");
  if (request.suffix && original !== company + "-" + request.suffix) {
    suggest();
    return;
  }
  request.id = item.id;
  request.filename = request.path.replace("{name}", () => original);
  suggest({ filename: request.filename, conflictAction: "overwrite" });
});

chrome.downloads.onChanged.addListener((delta) => {
  const request = job?.request;
  if (!request || request.id !== delta.id || !delta.state) return;
  function notify(result) {
    if (job?.request !== request) return;
    chrome.tabs.sendMessage(job.tabId, { type: "downloaded", token: request.token, ...result }).catch(() => {});
  }
  if (delta.state.current === "complete") {
    (job.saved ??= []).push(delta.id);
    chrome.downloads.search({ id: delta.id }, (items) => {
      const it = items?.[0];
      const path = it?.filename?.replaceAll("\\", "/");
      if (!path || (path !== request.filename && !path.endsWith("/" + request.filename)) || !(it.fileSize > 0)) {
        notify({ error: "받은 파일의 경로나 크기를 확인하지 못했습니다." });
        return;
      }
      request.file = it.filename;
      notify({ file: it.filename, size: it.fileSize });
    });
  } else if (delta.state.current === "interrupted") {
    notify({ error: "파일 받기가 중간에 끊겼습니다." });
  }
});
