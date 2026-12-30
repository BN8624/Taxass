// 위하고 T 업체 메인화면에서 급여 화면들을 대신 조작해 Taxass 급여 집계에 쓸 엑셀 7가지를 받는 내용 스크립트.
// Taxass 급여 화면의 '위하고에서 받기'가 배경 스크립트를 거쳐 시작시키고, 진행은 이 탭의 작은 창과 Taxass 화면에 함께 보인다.
(() => {
  const EXT = typeof chrome !== "undefined" && !!(chrome.runtime && chrome.runtime.id);
  // 같은 탭에 두 번 붙지 않는다. 확장을 다시 불러와 끊긴(답할 수 없는) 예전 것은 새것으로 바꾼다.
  const prev = window.__taxassPayroll;
  if (prev && prev()) return;
  const rt = EXT ? chrome.runtime : null;
  window.__taxassPayroll = () => !EXT || !!(rt && rt.id);
  const G_WAGE = "근로소득관리 / 연말정산관리";
  const G_RETIRE = "인사관리 / 퇴직소득관리";
  const G_BIZ = "사업소득관리 / 기타(이자 / 배당)소득관리";
  const SEARCH_BAR_BOTTOM = 220;
  let stopped = false;
  let confirmed = null;
  let scope = null;
  const CHANGED = "위하고 업체·연도 또는 화면이 바뀌었습니다. 다시 확인해 주세요.";
  const tell = (msg) => chrome.runtime.sendMessage({ ...msg, nonce: scope?.nonce });
  const DISCONNECTED = "Taxass 연결이 끊겼습니다. 연결 후 다시 받아 주세요.";
  // 멈춘 이유. 연결이 끊긴 것이 아니라 일부러 멈춘 때(복사 창을 못 닫음)는 그 이유를 그대로 알린다.
  let stopReason = DISCONNECTED;
  function halt(reason) {
    stopped = true;
    stopReason = reason;
    throw new Error(reason);
  }

  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const vis = (e) => !!(e && e.offsetParent);
  const flat = (s) => s.replace(/\s/g, "");
  const leafText = (t) =>
    [...document.querySelectorAll("*")].filter(
      (e) => vis(e) && e.textContent.trim() === t && ![...e.children].some((c) => c.textContent.trim() === t),
    );
  const has = (t) =>
    [...document.querySelectorAll("*")].find(
      (e) => vis(e) && e.textContent.includes(t) && ![...e.children].some((c) => c.textContent.includes(t)),
    );
  // 조건이 맞을 때까지 기다린다(처음 한 번은 바로 본다).
  async function waitFor(fn, ms = 15000, step = 200) {
    const end = Date.now() + ms;
    for (;;) {
      front();
      const v = fn();
      if (v) return v;
      if (Date.now() >= end) return null;
      await sleep(step);
    }
  }
  // 위하고가 다른 달 자료를 복사할지 묻는 창(그 달 급여가 없을 때 뜬다)
  const COPY_OPEN = "자료 복사를 묻는 창이 떠 있어 키를 보내지 않았습니다.";
  // 숨긴 메뉴와 안내창 질문도 textContent에 이어 붙는다.
  const COPY_QUESTION = /복사\s*하시겠|복사\s*할까/;
  const shown = (e) => e.innerText ?? e.textContent;
  const asks = (e) => COPY_QUESTION.test(e.textContent) && COPY_QUESTION.test(shown(e));
  function copyPrompt() {
    return [...document.querySelectorAll("*")].find(
      (e) => vis(e) && asks(e) && ![...e.children].some((c) => vis(c) && asks(c)),
    );
  }
  // 위하고 확인 창에서는 엔터가 저장을 승인할 수 있다.
  const YES = /^(예|네)(\(|$)/;
  const NO = /^(아니오|아니요)(\(|$)/;
  function askBox() {
    const label = (b) => (vis(b) ? b.textContent.trim() : "");
    for (const yes of [...document.querySelectorAll("button")].filter((b) => YES.test(label(b)))) {
      for (let box = yes.parentElement; box; box = box.parentElement) {
        const buttons = box.querySelectorAll ? [...box.querySelectorAll("button")] : [];
        if (!buttons.some((b) => NO.test(label(b)))) continue;
        let text = shown(box);
        for (const b of buttons) text = text.replace(b.textContent, " ");
        return text.replace(/\s+/g, " ").trim().slice(0, 120) || "(글 없음)";
      }
    }
    return null;
  }
  // 키 하나가 그 창의 '예'를 눌러 위하고에 자료가 생기지 않도록, 그 창이 떠 있으면 어떤 키도 보내지 않는다.
  function key(el, k, extra = {}) {
    front();
    if (copyPrompt()) throw new Error(COPY_OPEN);
    const ask = askBox();
    if (ask) halt(`위하고 확인 창이 떠 있어 키를 보내지 않고 멈췄습니다: "${ask}" 위하고에서 직접 확인해 주세요.`);
    const code = k === "Enter" ? 13 : k.toUpperCase().charCodeAt(0);
    const name = /^\d$/.test(k) ? "Digit" + k : k.length === 1 ? "Key" + k.toUpperCase() : k;
    for (const t of ["keydown", "keypress", "keyup"])
      el.dispatchEvent(new KeyboardEvent(t, { key: k, code: name, keyCode: code, which: code, bubbles: true, cancelable: true, ...extra }));
  }
  function mouse(el, x, y, button, types) {
    front();
    const opt = { bubbles: true, cancelable: true, clientX: x, clientY: y, button, buttons: button === 2 ? 2 : 1, view: window };
    for (const t of types)
      el.dispatchEvent(t.startsWith("pointer") ? new PointerEvent(t, { ...opt, pointerType: "mouse" }) : new MouseEvent(t, opt));
  }
  // 조회 조건 줄의 입력 칸(왼쪽부터)
  const controls = () =>
    [...document.querySelectorAll(".LS_saoinput .fakeinput[tabindex], .LS_saoinput .fake_inputbox[tabindex]")]
      .filter((e) => vis(e) && e.getBoundingClientRect().top < SEARCH_BAR_BOTTOM)
      .sort((a, b) => a.getBoundingClientRect().left - b.getBoundingClientRect().left);
  // 조회 조건 줄에 보이는 값(왼쪽부터)
  const fields = () =>
    [...document.querySelectorAll(".LS_saoinput .fakeinput")]
      .filter((e) => vis(e) && e.getBoundingClientRect().top < SEARCH_BAR_BOTTOM)
      .sort((a, b) => a.getBoundingClientRect().left - b.getBoundingClientRect().left)
      .map((e) => flat(e.textContent));
  // 위하고 서버 요청 수. 브라우저의 요청 기록은 250개에서 차므로 기록 대신 관찰자로 센다.
  let apiSeen = 0;
  // 서버에서 바로 받을 때 업체 키를 읽으려고 최근 요청 주소도 남긴다(브라우저 기록이 차도 새 요청은 여기 남는다).
  const recentRequests = [];
  new PerformanceObserver((list) => {
    for (const e of list.getEntries()) {
      if (!e.name.includes("api.wehago.com/smarta")) continue;
      apiSeen++;
      recentRequests.push(e);
      if (recentRequests.length > 50) recentRequests.shift();
    }
  }).observe({ type: "resource" });
  const apiCount = () => apiSeen;
  // 다른 화면의 조회, 클릭 전에 시작한 요청, 4xx/5xx와 상태 비공개(0)는 빈 표의 근거가 아니다.
  // 조건이 URL에 있는 GET은 그 값도 대조한다. POST의 기간은 화면 조건으로 확인한다.
  const requestClock = () => globalThis.performance?.now?.() ?? Infinity;
  function successfulQuery(start, path, params = {}, requiredParam = null) {
    const entry = recentRequests.findLast((e) => {
      if (!(e.startTime >= start)) return false;
      const u = new URL(e.name);
      return u.origin === "https://api.wehago.com" && u.pathname === path &&
        (!requiredParam || u.searchParams.has(requiredParam)) &&
        Object.entries(params).every(([k, v]) => !u.searchParams.has(k) || u.searchParams.get(k) === v);
    });
    return !!entry && entry.responseStatus >= 200 && entry.responseStatus < 300;
  }
  // 위하고 서버 요청이 ms 동안 더 끝나지 않을 때까지 기다린다.
  // 요청은 끝나야 세어지므로 이것만으로 다 불러왔다고 보지 않고, 화면 값으로 한 번 더 확인한다.
  async function quiet(ms = 700, limit = 30000) {
    let n = apiCount();
    let still = 0;
    const end = Date.now() + limit;
    while (Date.now() < end && still < ms) {
      await sleep(100);
      const m = apiCount();
      if (m === n) still += 100;
      else {
        n = m;
        still = 0;
      }
    }
    await sleep(300);
  }
  // 요청이 시작되기를 기다렸다가 잠잠해질 때까지 기다린다.
  async function settle(before, ms = 700) {
    await waitFor(() => apiCount() > before, 5000);
    await quiet(ms);
  }
  // 확장 없이 시험할 때만 쓴다: window.__taxassFault 목록에 이름을 넣으면 그 자리에서 한 번 일부러 어긋난다.
  function fault(name) {
    const f = !EXT && window.__taxassFault;
    if (!Array.isArray(f) || !f.includes(name)) return false;
    f.splice(f.indexOf(name), 1);
    return true;
  }
  const button = (t) => [...document.querySelectorAll("button")].find((b) => vis(b) && b.textContent.trim() === t);
  async function dialogOk(text, ms) {
    const e = await waitFor(() => has(text), ms);
    if (!e) return false;
    let box = e;
    while (box && !(box.querySelectorAll && [...box.querySelectorAll("button")].some((b) => vis(b) && b.textContent.trim() === "확인")))
      box = box.parentElement;
    if (!box) return false;
    [...box.querySelectorAll("button")].find((b) => vis(b) && b.textContent.trim() === "확인").click();
    await sleep(400);
    return true;
  }
  // 그 달 급여가 없으면 위하고가 다른 달 자료를 복사할지 묻는다. '예'를 누르면 위하고에 자료가 생기므로
  // 절대 누르지 않고 '아니오/취소'로 닫는다. 닫을 단추를 못 찾으면 아무 키도 더 보내지 않게 받기 전체를 멈춘다.
  async function refuseCopy(ms) {
    const e = await waitFor(copyPrompt, ms);
    if (!e) return false;
    const label = (b) => (vis(b) ? b.textContent.trim() : "");
    // 누르는 것은 '아니오'뿐이다. '예(enter)'·'복사후 재계산'은 절대 누르지 않는다.
    const no = (b) => ["아니오", "아니요", "취소", "닫기"].includes(label(b));
    const yes = (b) => /^(예|네|확인)/.test(label(b));
    let box = e;
    while (box && !(box.querySelectorAll && [...box.querySelectorAll("button")].some(no) && [...box.querySelectorAll("button")].some(yes)))
      box = box.parentElement;
    if (!box) halt("자료 복사를 묻는 창을 닫지 못해 멈췄습니다. 위하고에서 직접 '아니오'를 눌러 주세요.");
    [...box.querySelectorAll("button")].find(no).click();
    await sleep(400);
    if (copyPrompt()) halt("자료 복사를 묻는 창이 닫히지 않아 멈췄습니다. 위하고에서 직접 '아니오'를 눌러 주세요.");
    return true;
  }
  // 조회조건 누락 창을 닫는다(칸을 채우는 중에 위하고가 저절로 조회할 때 뜬다). 닫은 수를 돌려준다.
  async function dismiss(ms = 600) {
    let n = 0;
    while (await dialogOk("누락된 부분", ms)) n++;
    return n;
  }
  // 자료가 없는 화면에서 위하고가 띄우는 알림. 닫지 않으면 화면을 옮겨도 남아 다음 자료의 표를 덮는다.
  async function clearNoData() {
    while (await dialogOk("조회할 데이터가 존재하지 않습니다", 100));
  }
  async function query(path, params) {
    front();
    const b = button("조회");
    if (!b) throw new Error("조회 단추를 찾지 못했습니다.");
    const n = apiCount();
    const start = requestClock();
    b.click();
    await settle(n);
    return !!path && successfulQuery(start, path, params);
  }
  // 메뉴를 이동하는 동안에도 제목에 표시된 업체·기수가 달라지면 더 진행하지 않는다.
  function front() {
    if (stopped) throw new Error(stopReason);
    if (!scope) return;
    const title = document.title;
    const fixedTab = scope.ledger || scope.vatTab;
    if (fixedTab && (location.href !== fixedTab.href || title !== fixedTab.title)) halt(CHANGED);
    const main = (scope.vat ? VAT_TITLE : MAIN_TITLE).exec(title);
    if (title.startsWith("메인화면")) {
      if (!main || (!scope.vat && +main[1] !== scope.year) || main[2].trim() !== scope.company) halt(CHANGED);
    } else {
      const info = /^[^(]*?(?:\((\d{4})\))?\s*-\s*(.+)$/.exec(title);
      if (info && ((info[1] && +info[1] !== scope.year) || info[2].trim() !== scope.company)) halt(CHANGED);
      if (title.startsWith("로그인")) halt(CHANGED);
    }
  }
  // 크롬 창이 뒤에 있으면 element.focus()가 포커스 이벤트를 일으키지 않는다.
  // 위하고 칸은 포커스 이벤트로 편집 상태가 되므로 그 이벤트를 직접 보낸다.
  function fakeFocus(e) {
    if (!e || document.hasFocus()) return;
    e.dispatchEvent(new FocusEvent("focus", { bubbles: false }));
    e.dispatchEvent(new FocusEvent("focusin", { bubbles: true }));
  }
  // 입력 칸을 눌러 글자를 넣고 엔터를 친다. 글자가 없으면 엔터만(소득자 칸의 '전체'). enter가 false면 엔터를 치지 않는다.
  async function typeIn(el, text, enter = true) {
    front();
    const prev = document.activeElement;
    if (!document.hasFocus() && prev && prev !== document.body && prev !== el) {
      prev.blur();
      prev.dispatchEvent(new FocusEvent("blur", { bubbles: false }));
      prev.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
    }
    el.focus();
    fakeFocus(el);
    el.click();
    await sleep(250);
    if (document.activeElement !== el) fakeFocus(document.activeElement);
    for (const ch of text) {
      key(document.activeElement, ch);
      await sleep(80);
    }
    if (!enter) return;
    key(document.activeElement, "Enter");
    await sleep(500);
  }
  // 목록 상자를 열어 조건에 맞는 항목을 누른다.
  // 돌려주는 값: "ok"(골랐음), "nomatch"(항목은 있는데 맞는 것이 없음), "empty"(목록이 비었음)
  const optionNodes = () => [...document.querySelectorAll("a > div, li")].filter(vis);
  async function choose(control, match) {
    front();
    const wrap = control.closest(".LS_saoinput");
    const opener = wrap.querySelector("button") || control;
    const r = opener.getBoundingClientRect();
    const before = new Set(optionNodes());
    mouse(opener, r.left + 3, r.top + 3, 0, ["mousedown", "mouseup", "click"]);
    const bottom = wrap.getBoundingClientRect().bottom - 2;
    const fresh = () => optionNodes().filter((e) => !before.has(e) && e.getBoundingClientRect().top >= bottom);
    const item = await waitFor(() => fresh().find((e) => match(flat(e.textContent))), 3000);
    if (!item) {
      const any = fresh().length;
      mouse(opener, r.left + 3, r.top + 3, 0, ["mousedown", "mouseup", "click"]);
      await sleep(300);
      return any ? "nomatch" : "empty";
    }
    mouse(item, 0, 0, 0, ["mousedown", "mouseup"]);
    item.click();
    await sleep(600);
    return "ok";
  }
  const grids = () => [...document.querySelectorAll("canvas")].filter((c) => vis(c) && c.getBoundingClientRect().height > 40);
  // 제목 글자 바로 아래의 표(제목이 없으면 맨 위 표)
  function gridBelow(label) {
    const l = label ? has(label) : null;
    const top = l ? l.getBoundingClientRect().bottom - 2 : 0;
    return grids()
      .filter((c) => c.getBoundingClientRect().top >= top)
      .sort((a, b) => a.getBoundingClientRect().top - b.getBoundingClientRect().top)[0];
  }
  const leftGrid = () => grids().sort((a, b) => a.getBoundingClientRect().left - b.getBoundingClientRect().left)[0];
  function isEmpty(canvas) {
    const r = canvas.getBoundingClientRect();
    return [...leafText("데이터가 없습니다."), ...leafText("데이터가 없습니다")].some((e) => {
      const q = e.getBoundingClientRect();
      return q.left >= r.left - 5 && q.right <= r.right + 5 && q.top >= r.top - 5 && q.bottom <= r.bottom + 5;
    });
  }
  async function pointAt(canvas, dx, dy) {
    await clearNoData();
    canvas.scrollIntoView({ block: "center" });
    await sleep(400);
    const r = canvas.getBoundingClientRect();
    const x = r.left + (dx ?? Math.min(r.width / 2, 400));
    const y = Math.min(r.top + dy, r.bottom - 5);
    const tgt = document.elementFromPoint(x, y);
    if (!tgt) throw new Error("표 위치를 찾지 못했습니다.");
    // 알림창이 표를 덮으면 클릭이 표가 아닌 창에 전달된다.
    const box = tgt.closest("._isDialog");
    if (box) throw new Error(`표 위를 위하고 알림창이 덮고 있습니다(${flat(box.textContent).slice(0, 30)}).`);
    return { tgt, x, y };
  }

  // ---------- 메뉴 옮겨 다니기 ----------
  const isMain = () => document.title.startsWith("메인화면");
  let mainHref = "";
  // 위하고 메뉴의 javascript:void(0) 링크는 CSP에 막히지만 화면 이동은 클릭 핸들러가 맡는다.
  function follow(a) {
    if ((a.getAttribute("href") || "").startsWith("javascript:")) a.addEventListener("click", (e) => e.preventDefault(), { once: true });
    a.click();
  }
  async function menu(group, name) {
    front();
    if (scope && !isMain()) halt(CHANGED);
    const find = () => [...document.querySelectorAll("a")].find((a) => vis(a) && a.textContent.trim() === name);
    let a = find();
    if (!a) {
      const g = [...document.querySelectorAll("a")].find((x) => vis(x) && x.textContent.trim() === group);
      if (!g) throw new Error(`메뉴 묶음을 찾지 못했습니다(${group}).`);
      follow(g);
      a = await waitFor(find, 5000);
    }
    if (!a) throw new Error(`메뉴를 찾지 못했습니다(${name}).`);
    const n = apiCount();
    follow(a);
    if (!(await waitFor(() => document.title.startsWith(flat(name)), 15000))) throw new Error(`${name} 화면이 열리지 않았습니다.`);
    await settle(n);
  }
  async function goMain() {
    front();
    await clearNoData();
    for (let i = 0; i < 3 && !isMain(); i++) {
      if (document.activeElement) document.activeElement.blur();
      history.back();
      await waitFor(isMain, 4000);
    }
    if (!isMain()) {
      location.href = mainHref;
      await waitFor(isMain, 10000);
    }
    if (!isMain()) throw new Error("메인화면으로 돌아오지 못했습니다.");
    await sleep(800);
    front();
    if (scope && !isMain()) halt(CHANGED);
  }

  let waiter = null;
  // 저장 경로를 배경 스크립트에 먼저 알리고, 내려받기를 일으킨 뒤 다 받을 때까지 기다린다.
  // 확장 없이 시험할 때는 저장된 파일을 알 수 없으므로 경로를 그대로 돌려준다.
  async function download(path, trigger, doneDialog, timeout = 60000, suffix = "") {
    front();
    if (!EXT) {
      await trigger();
      if (doneDialog) {
        if (!(await dialogOk("엑셀 내려받기가 완료", 30000))) throw new Error("엑셀 받기 완료 창이 뜨지 않았습니다.");
      } else await sleep(1000);
      return path;
    }
    const token = crypto.randomUUID();
    const done = new Promise((resolve) => (waiter = { token, resolve }));
    let accept = false;
    let timer;
    try {
      const ready = await tell({ type: "expect", token, path, suffix });
      if (!ready?.ok) halt(DISCONNECTED);
      front();
      await trigger();
      const limit = new Promise((resolve) => { timer = setTimeout(() => resolve(null), timeout); });
      const r = await Promise.race([done, limit]);
      if (!r) throw new Error("파일 받기를 기다리다 시간이 지났습니다.");
      if (r.error) throw new Error(r.error);
      if (!r.file || !(r.size > 0) || !r.file.endsWith(suffix)) throw new Error("받은 파일을 확인하지 못했습니다.");
      front();
      accept = true;
      return r.file;
    } finally {
      clearTimeout(timer);
      waiter = null;
      await tell({ type: "forget", token, accept });
      if (doneDialog && !stopped) await dialogOk("엑셀 내려받기가 완료", 5000);
    }
  }
  async function exportGrid(canvas, dy, path) {
    return download(
      path,
      async () => {
        const { tgt, x, y } = await pointAt(canvas, null, dy);
        mouse(tgt, x, y, 2, ["pointerdown", "mousedown", "pointerup", "mouseup", "contextmenu"]);
        const td = await waitFor(() => leafText("엑셀변환").find((e) => e.tagName === "TD"), 3000);
        if (!td) throw new Error("우클릭 메뉴에 엑셀변환이 없습니다.");
        td.parentElement.click();
      },
      true,
    );
  }
  // 연말정산·사업·기타·퇴직 화면은 엔터로 연간 기간을 채운다. 일용직 화면은 직접 입력해야 한다.
  async function fullYear(i, enterOnly = false) {
    const ok = () => {
      const f = fields();
      return scope ? f[i] === scope.year + ".01" && f[i + 1] === scope.year + ".12"
        : (f[i] || "").endsWith(".01") && (f[i + 1] || "").endsWith(".12");
    };
    if (ok()) return;
    for (const j of [i, i + 1]) {
      if (ok()) break;
      const c = controls()[j];
      if (!c) break;
      await typeIn(c, "");
      await dismiss();
    }
    if (ok() || enterOnly) {
      if (ok()) return;
      const f = fields();
      throw new Error(`기간을 1~12월로 넣지 못했습니다(${f[i] || "빈칸"} ~ ${f[i + 1] || "빈칸"}).`);
    }
    for (const [j, mm] of [
      [i, "01"],
      [i + 1, "12"],
    ]) {
      const c = controls()[j];
      if (!c) break;
      await typeIn(c, mm);
      await dismiss();
    }
    if (!ok()) {
      const f = fields();
      throw new Error(`기간을 1~12월로 넣지 못했습니다(${f[i] || "빈칸"} ~ ${f[i + 1] || "빈칸"}).`);
    }
  }
  async function nextJanuary(i, y) {
    const want = `${y}.01`;
    for (const text of [`${y}01`, `${y}.01`]) {
      if (fields()[i] === want) return;
      const c = controls()[i];
      if (!c) break;
      await typeIn(c, text);
      await dismiss();
    }
    if (fields()[i] !== want) throw new Error(`정산년월 끝을 ${want}로 넣지 못했습니다(${fields()[i] || "빈칸"}).`);
  }
  async function queryOrFail(path, params) {
    const replied = await query(path, params);
    if (await dismiss()) throw new Error("조회 조건이 빠졌다고 나옵니다.");
    return replied;
  }
  // 자료가 든 표를 찾는다. 비어 보이면 더 기다려 보고, 다시 조회해 본 뒤에야 비었다고 본다.
  async function filledGrid(find, again = queryOrFail, blank = isEmpty) {
    let replied = false;
    for (let t = 0; t < 3; t++) {
      if (t === 1) await quiet(2000);
      if (t === 2) {
        replied = await again();
        await quiet(2000);
      }
      const g = find();
      if (!g && t === 2) throw new Error("다시 조회해도 결과 표를 찾지 못했습니다.");
      if (g && !blank(g) && !fault("grid")) return g;
    }
    if (!replied) throw new Error("이번 조회의 정상 응답을 확인하지 못해 빈 표를 자료 없음으로 처리하지 않았습니다.");
    return null;
  }
  function annualGrid(ctx, find, path, index, end = ctx.year + "12") {
    const from = ctx.year + "01";
    return filledGrid(find, async () => {
      const params = {ym_insa: String(ctx.year), dt_from: from, dt_to: end, dm_fndbegin: from, dm_fndend: end,
        dt_payfrom: from, dt_payto: end};
      const answered = await queryOrFail(path, params);
      const f = fields();
      return answered && f[index]?.replace(".", "") === from && f[index + 1]?.replace(".", "") === end;
    });
  }
  // 받은 결과는 문구가 아니라 state로만 판단한다. got(받음)·none(자료 없음)이 아니면 모두 사람이 확인할 것이다.
  const result = (state, text) => ({ state, text });
  const settledState = (state) => state === "got" || state === "none";
  const NONE = result("none", "자료 없음(다시 조회해도 없음)");

  // 월 조회 뒤 구분이 비어 있으면 위하고가 아직 급여 자료를 다 불러오지 않았을 수 있다.
  async function loadMonth(mm) {
    const ready = () => {
      const f = fields();
      return f[0].endsWith("." + mm) && f[1].startsWith("2.") && /^\d{4}\.\d{2}\.\d{2}/.test(f[2] || "");
    };
    // 급여가 없는 업체는 복사 창 없이 구분 2, 지급일 빈칸, 빈 표를 보인다.
    const blank = () => {
      const f = fields();
      const g = leftGrid();
      return (f[0] || "").endsWith("." + mm) && (f[1] || "").startsWith("2.") && !/^\d{4}\.\d{2}\.\d{2}/.test(f[2] || "") && !!g && isEmpty(g);
    };
    // 덜 불러온 것과 구별하려고 요청이 잠잠해진 뒤 한 번 더 본다.
    let lookupStart;
    const monthReplied = () => {
      const ym = fields()[0]?.replace(".", "");
      return /^\d{6}$/.test(ym) && ym.endsWith(mm) && (!scope || ym.slice(0, 4) === String(scope.year)) &&
        successfulQuery(lookupStart, "/smarta/swsa0101/func/pay_right/", { ym_rvrs: ym }, "ym_rvrs");
    };
    const stillBlank = async () => {
      if (!blank()) return false;
      await quiet(1500);
      return !copyPrompt() && blank() && monthReplied();
    };
    let emptyCount = 0;
    for (let t = 0; t < 3; t++) {
      try {
        if (await refuseCopy(0)) return "none";
        lookupStart = requestClock();
        const r = await typeMonth(mm, ready);
        if (r) return r;
      } catch (e) {
        if (e.message !== COPY_OPEN) throw e;
        if (await refuseCopy(0)) return "none";
        continue;
      }
    }
    return emptyCount === 3 ? "none" : "check";

    async function typeMonth(mm, ready) {
      if (!fault(`month:${mm}`)) {
        // 사용자 방식: 월을 두 자리로 치면 구분 칸으로 넘어가고, 거기서 2를 치면 바로 조회된다.
        // 월 칸에 커서가 남아 있으면(한 자리처럼 받아들인 경우) 엔터로 넘긴다.
        const n = apiCount();
        const at = () => document.activeElement;
        const holds = (c) => !!c && !!at() && (c === at() || c.contains(at()));
        const month = controls()[0];
        await typeIn(month, mm, false);
        await sleep(150);
        if (await refuseCopy(0)) return "none";
        if (holds(month)) {
          key(at(), "Enter");
          await sleep(250);
          if (await refuseCopy(0)) return "none";
        }
        if (!holds(month) && holds(controls()[1])) {
          fakeFocus(at());
          key(at(), "2");
        } else if (at() && at() !== document.body) {
          key(at(), "Enter");
        }
        // 구분 2를 넣으면 그 달 표가 뜨거나, 급여가 없으면 복사할지 묻는 창이 뜬다. 먼저 오는 쪽을 본다.
        // 급여가 아예 없는 달은 둘 다 오지 않으므로, 요청이 0.8초 잠잠하고 화면이 비었으면 바로 확인으로 넘어간다.
        let lastCount = apiCount();
        let lastAt = Date.now();
        const seen = await waitFor(() => {
          if (copyPrompt()) return "copy";
          if (ready()) return "ready";
          const c = apiCount();
          if (c !== lastCount) {
            lastCount = c;
            lastAt = Date.now();
          }
          return c > n && Date.now() - lastAt > 800 && blank() ? "blank" : null;
        }, 4000, 100);
        if (seen === "copy") {
          await refuseCopy(0);
          return "none";
        }
        await settle(n);
        if (await refuseCopy(0)) return "none";
        if (seen !== "ready" && (await stillBlank())) return "none";
      }
      await dismiss(0);
      if (!fields()[0]?.endsWith("." + mm)) return null;
      // 구분 2로 바로 조회되지 않았을 때만 목록 상자에서 고르고 조회한다.
      if (!fields()[1].startsWith("2.")) {
        fallbacks++;
        const c = await choose(controls()[1], (x) => x.startsWith("2."));
        if (await refuseCopy(0)) return "none";
        if (c !== "ok") {
          if (c === "empty" && monthReplied()) emptyCount++;
          return null;
        }
        await queryOrFail();
        if (await waitFor(copyPrompt, 800, 100)) {
          await refuseCopy(0);
          return "none";
        }
      }
      if (await waitFor(ready, 3000)) {
        await quiet();
        return "ok";
      }
      if (await stillBlank()) return "none";
      return null;
    }
  }

  class ApiError extends Error {}
  const API = "https://api.wehago.com";
  const HOSTS = ["https://smarta.wehagot.com", "https://smarta.wehago.com"];
  const PAY = "/smarta/swsa0101/";
  const utf8 = new TextEncoder();
  function cookie(name) {
    const hit = String(document.cookie || "").split("; ").find((c) => c.startsWith(name + "="));
    if (!hit) return "";
    try {
      return decodeURIComponent(hit.slice(name.length + 1));
    } catch {
      return hit.slice(name.length + 1);
    }
  }
  const base64 = (buf) => btoa(String.fromCharCode(...new Uint8Array(buf)));
  // 주소의 기수는 탭을 열 때 값이라 화면에서 기수를 바꿔도 그대로다. 제목에 기수가 있으면 제목을 쓴다. [EXT-D13]
  const shownGisu = (title = document.title) => /^메인화면\((\d+)기\)/.exec(title)?.[1] || "";
  const STALE_PERIOD = "회계 탭을 연 뒤에 기수를 바꾸신 것 같습니다. 회계 메인화면 탭을 닫고 새로 연 다음, 다시 받아 주세요.";
  // 선택 업체 쿠키는 다른 탭의 업체로 바뀔 수 있다.
  // 회계 화면 ym_insa는 인사 쪽 마지막 연도라 기수와 다를 수 있다.
  const shownCode = () => new URLSearchParams(location.hash.split("?")[1] || "").get("cNum") || "";
  function companyKeys(year) {
    const hash = new URLSearchParams(location.hash.split("?")[1] || "");
    const [cno, tax, opened] = ["cNum", "taxNum", "taxAccounts"].map((k) => hash.get(k) || "");
    // 급여 탭 제목에는 연도만 있다. 그때는 주소의 옛 기수 대신 화면이 그 연도로 가장 나중에 물은 기수를 쓴다. [EXT-D13]
    const fixed = shownGisu() || (year === null ? opened : "");
    const past = typeof performance === "undefined" ? [] : performance.getEntriesByType("resource").map((e) => e.name);
    const seen = [...past, ...recentRequests.map((e) => e.name)]
      .filter((u) => u.startsWith(API + "/smarta/"))
      .map((u) => new URL(u).searchParams)
      .filter((p) => p.get("cno") === cno && p.get("cno_taxnum") === tax && (fixed ? p.get("gisu") === fixed : year !== null && !!p.get("gisu")) && (year === null ? !!p.get("ym_insa") : p.get("ym_insa") === String(year)))
      .filter((p) => p.get("ccode") && p.get("user_id"))
      .at(-1);
    if (!cno || !tax || !seen) throw new ApiError("이 탭의 업체 정보를 읽지 못했습니다");
    return {
      cno,
      ccode: seen.get("ccode"),
      user_id: seen.get("user_id"),
      gisu: seen.get("gisu"),
      ym_insa: year === null ? seen.get("ym_insa") : String(year),
      cno_taxnum: tax,
      oldview: "0",
      locale: "ko",
      menu_type: "0",
    };
  }
  // 업체 키는 화면에 열린 연도의 요청에서 찾고, 받을 연도는 인사연도(ym_insa)로만 바꾼다. [PAY-D31]
  const yearKeys = (ctx) => ({ ...companyKeys(ctx.shown ?? ctx.year), ym_insa: String(ctx.year) });
  // 과거데이터로 옮긴 연도는 oldview=0이면 오류 없이 빈 자료가 온다. 비었을 때만 oldview=1로 다시 묻는다(2026-12-28 확인).
  async function withPast(keys, ask, empty = (v) => !v.length) {
    const now = await ask(keys);
    return empty(now) ? ask({ ...keys, oldview: "1" }) : now;
  }
  // 화면 방식은 열린 연도만 다룬다. 다른 연도를 받는 중이면 화면으로 넘기지 않는다. [PAY-D31]
  const elsewhere = (ctx) => ctx.shown !== undefined && ctx.shown !== ctx.year;
  const noScreen = (ctx, why) => new Error(`서버에서 바로 받지 못했습니다(${why}). 위하고를 ${ctx.year}년으로 바꾼 뒤 다시 받아 주세요.`);
  async function wehago(keys, path, params, post = false, attempts = 3) {
    for (let attempt = 1; ; attempt++) {
      front();
      const ws = cookie("wehago_s");
      const token = cookie("AUTH_A_TOKEN");
      if (!ws || !token) throw new ApiError("위하고 로그인 정보를 읽지 못했습니다");
      const ts = String(Math.floor(Date.now() / 1000));
      const tid = [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, "0")).join("");
      const form = new URLSearchParams({ ...params, timestamp: ts, ...keys, wehago_s: ws }).toString();
      const url = new URL(API + path);
      if (!post) url.search = form;
      const key = base64(await crypto.subtle.digest("SHA-256", utf8.encode(ws + ts)));
      const hmac = await crypto.subtle.importKey("raw", utf8.encode(key), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
      const sign = base64(await crypto.subtle.sign("HMAC", hmac, utf8.encode(url.pathname + url.search + ts + tid)));
      let res = null;
      try {
        res = await fetch(url, {
          method: post ? "POST" : "GET",
          credentials: "include",
          body: post ? form : undefined,
          signal: AbortSignal.timeout(30000),
          headers: {
            "Content-Type": "application/x-www-form-urlencoded",
            Authorization: "Bearer " + token,
            "client-id": "smarta",
            "transaction-id": tid,
            "wehago-sign": sign,
            timestamp: ts,
            cno: keys.cno,
          },
        });
      } catch {
        res = null;
      }
      front();
      if (res && res.status < 500) {
        if (!res.ok) throw new ApiError(`위하고 서버가 받지 않았습니다(${res.status} ${path})`);
        try {
          return await res.json();
        } catch {
          throw new ApiError(`위하고 서버 답을 읽지 못했습니다(${path})`);
        }
      }
      if (attempt === attempts) {
        throw new ApiError(res ? `위하고 서버가 받지 않았습니다(${res.status} ${path})` : `위하고 서버에 닿지 못했습니다(${path})`);
      }
      await sleep(1000 * attempt);
    }
  }

  // Ctrl+G 급여대장은 수당·공제별 두 줄 머리글과 마지막 합계 행을 쓴다.
  function payrollGrid(head, rows) {
    const cols = [...head].sort((a, b) => Number(a.type) - Number(b.type) || Number(a.keys) - Number(b.keys));
    const kind = (h) => String(h.type);
    const named = (code) => cols.some((h) => h.code === code);
    if (!cols.length || kind(cols[0]) !== "0" || !named("001") || !named("997") || !named("999")) {
      throw new ApiError("급여대장 머리글이 예전과 다릅니다");
    }
    const top = cols.map((h, i) =>
      kind(h) === "0" || kind(h) === "3" ? h.nm_code : i && kind(cols[i - 1]) === kind(h) ? "" : kind(h) === "1" ? "수당" : "공제");
    const sub = cols.map((h) => (kind(h) === "1" || kind(h) === "2" ? h.nm_code : ""));
    const money = (v) => {
      const n = v == null || v === "" ? 0 : Number(v);
      if (!Number.isInteger(n)) throw new ApiError("급여대장 금액이 원 단위 숫자가 아닙니다");
      return n;
    };
    const body = rows.map((r) => cols.map((h) => (kind(h) === "0" ? String(r[h.code] ?? "") : money(r[h.code]))));
    const total = cols.map((h, i) => (kind(h) === "0" ? (i ? "" : "합계") : body.reduce((s, r) => s + r[i], 0)));
    return [top, sub, ...body, total];
  }

  // 원천 자료 열은 위하고 화면의 SWSA0113 Tab1_bottom_grid, SWYM0102 Grid0, SWBU0103 Grid1, SWET0107 Grid1, SWRE0103 Grid, SWET0113 TestGrid 정의를 따른다.
  // 위하고 우클릭 엑셀의 합계 칸은 쉼표를 넣은 문자열이고 0은 빈칸이다.
  const amount = (v) => {
    const n = v == null || v === "" ? 0 : Number(v);
    if (!Number.isFinite(n)) throw new ApiError("금액이 숫자가 아닙니다");
    return n;
  };
  const words = (v) => (v == null ? "" : String(v));
  const footText = (v) => (amount(v) === 0 ? "" : amount(v).toLocaleString("en-US"));
  const footCell = (t) => (/^-?\d+$/.test(t) ? Number(t) : t);
  const yearMonth = (v) => (words(v).length >= 6 ? words(v).slice(0, 4) + "-" + words(v).slice(4, 6) : words(v));
  const yearMonthDay = (v) => (words(v).length === 8 ? `${words(v).slice(0, 4)}-${words(v).slice(4, 6)}-${words(v).slice(6)}` : words(v));
  const starred = (v) => (words(v).length === 13 ? words(v).slice(0, 6) + "-*******" : words(v));
  const nation = (v) => ({ 0: "내", 1: "외" })[words(v)] ?? words(v);
  const pad2 = (v) => (words(v).length === 1 ? "0" + words(v) : words(v));
  const INCOME_FOOT = ["연간소득계", "소액징수계", "소액제외계"];

  function dailyGrid(rows) {
    const top = ["No", "17.성명", "18.외국인여부", "19.주민등록번호", "20.지급월", "귀속", "", "", "24.총지급액(과세소득)", "25.비과세소득", "원천징수세액", "", "마감"];
    const sub = ["", "", "", "", "", "21.근무월", "22.근무일수", "23.최종근무일", "", "", "26.소득세", "27.지방소득세", ""];
    const body = rows.map((r, i) => [
      i + 1,
      words(r.nm_emp),
      words(r.fg_forg) === "1" ? "O" : " ",
      words(r.no_social).length === 13 ? words(r.no_social).slice(0, 6) + "-" + words(r.no_social).slice(6) : words(r.no_social),
      words(r.ym_pay).length === 6 ? words(r.ym_pay).slice(4) : words(r.ym_pay),
      pad2(r.ym_rvrs),
      words(r.ym_rvrsdd),
      pad2(r.last_duty_day),
      amount(r.am_duty),
      amount(r.am_taxfree),
      amount(r.am_incomtax),
      amount(r.am_resitax),
      ({ 0: "X", 1: "O", 2: "O" })[words(r.yn_close)] ?? words(r.yn_close),
    ]);
    return [top, sub, ...body];
  }

  // 한 사람이 세 줄이다: 열마다 [1줄, 2줄, 3줄] 값. 빈 이름은 위하고 표의 빈 자리다.
  const EXIT_COLUMNS = [
    [["now_am_pay", "급여총액(현)"], ["now_am_allow", "상여+인정상여"], ["now_am_stockbuy", "주식매수+우리사주+임원퇴직+직무발명(현)"]],
    [["payment_am_pay", "급여총액(종전+납세)"], ["payment_am_allow", "상여+인정상여(종전+납세)"], ["payment_am_stockbuy", "주식매수+우리사주+임원퇴직+직무발명(종전+납세)"]],
    [["now_tax_forglabor", "국외근로(현)"], ["now_am_prdtlabor", "생산직야간근로(현)"], ["payment_tax_exemption", "제출비과세(종전+납세)"]],
    [["payment_tax_forglabor", "국외근로(종전+납세)"], ["payment_am_prdtlabor", "생산직야간근로(종전+납세)"], ["payment_tax_nhfreeetc", "미제출비과세(종전+납세)"]],
    [["now_am_baby", "출산보육수당(현)"], ["now_am_foreign", "외국인근로자(현)"], ["", ""]],
    [["payment_am_baby", "출산보육수당(종전+납세)"], ["payment_am_foreign", "외국인근로자(종전+납세)"], ["", ""]],
    [["now_tax_exemption", "제출비과세(현)"], ["now_tax_nhfreeetc", "미제출비과세(현)"], ["", ""]],
    [["am_totpay", "총급여"], ["am_unempdedt", "근로소득공제"], ["am_unemp", "근로소득금액"]],
    [["am_mydedt", "본인공제"], ["am_wifededt", "배우자공제"], ["am_famdedt", "부양가족"]],
    [["am_oldfamdedt", "경로우대"], ["am_disaster", "장애인"], ["am_womandedt", "부녀자"]],
    [["", ""], ["am_childsdedt", "자녀세액공제"], ["mn_9_1_1", "장기집합투자증권저축"]],
    [["mn_1_1_1", "한부모"], ["public_deduction", "공적연금보험공제"], ["am_nationpen", "국민연금"]],
    [["mn_10_1_1", "연금계좌"], ["premium", "보험료"], ["mn_15_1_1", "의료비"]],
    [["mn_16_1_1", "교육비"], ["mn_housing", "주택차입원리금"], ["am_lgbarrpay", "주택차입이자"]],
    [["mn_26_1_1", "월세액"], ["mn_32_1_1", "기부금(이월금)"], ["sum_specdedt", "특별소득공제 계"]],
    [["am_spstanddedt", "표준세액공제"], ["am_calcincome", "차감소득금액"], ["am_inpendedt", "개인연금"]],
    [["am_uniondedt", "투자조합"], ["am_enprdedt", "소기업등 공제부금"], ["mn_14_1_1", "보장성보험"]],
    [["housing_saving", "주택마련저축"], ["", ""], ["am_carddedt", "신용카드"]],
    [["am_ouruniondedt", "우리사주조합 출연금"], ["am_etcdedt", "그밖의 소득공제계"], ["mn_2_1_1", "소득공제 종합한도 초과"]],
    [["am_standent", "종합소득 과세표준"], ["am_calctax", "산출세액"], ["am_incomtax", "세액감면"]],
    [["am_unempincom", "근로소득 세액공제"], ["am_uniontax", "납세조합"], ["am_housebor", "주택차입"]],
    [["mn_5", "기부금"], ["am_forgtax", "외국납부"], ["sum_tax", "세액공제"]],
    [["am_adopt", "출산 입양"], ["", ""], ["", ""]],
    [["am_deciincom", "결정소득세"], ["am_deciresi", "결정지방소득세"], ["am_decispec", "결정농특세"]],
    [["am_bfoincom", "종전소득세"], ["am_bforesi", "종전지방소득세"], ["am_bfospec", "종전농특세"]],
    [["am_curincom", "주현소득세"], ["am_curresi", "주현지방소득세"], ["am_curspec", "주현농특세"]],
    [["mn_22_1_1", "납부특례소득세"], ["mn_23_1_1", "납부특례지방소득세"], ["mn_24_1_1", "납부특례농특세"]],
    [["am_minusincom", "차감소득세"], ["am_minusresi", "차감지방소득세"], ["am_minusspec", "차감농특세"]],
  ];
  function exitsGrid(rows) {
    const head = [0, 1, 2].map((k) => [k ? "" : "No", ["사원코드", "사원명", "정산년월"][k], ...EXIT_COLUMNS.map((c) => c[k][1])]);
    const first = [(r) => words(r.cd_emp), (r) => words(r.nm_krname), (r) => yearMonth(r.ym_settle)];
    const body = rows.flatMap((r, i) => [0, 1, 2].map((k) => [k ? "" : i + 1, first[k](r), ...EXIT_COLUMNS.map((c) => (c[k][0] ? amount(r[c[k][0]]) : ""))]));
    // 위하고 표에서 사원코드가 빈 행은 개인별 소계다.
    const counted = rows.filter((r) => words(r.cd_emp) !== "");
    const foot = [0, 1, 2].map((k) => [
      k ? "" : " ",
      ["총  계", "", `${counted.length}명`][k],
      ...EXIT_COLUMNS.map((c) => (c[k][0] ? footCell(footText(counted.reduce((s, r) => s + amount(r[c[k][0]]), 0))) : "")),
    ]);
    return [...head, ...body, ...foot];
  }

  // 사업소득조회 첫 탭(2021년 이후 표). 소액·연말 칸과 세율 비우기는 위하고 조회 후처리와 같다.
  function businessGrid(up, down) {
    const top = ["소득자명", "주민(외국인)등록번호", "", "소득구분", "귀속년월", "지급년월일", "지급액", "세율(%)", "학자금상환액", "소득세", "지방소득세", "예술인경비", "고용보험료", "특고인경비", "고용보험료", "산재보험료", "차인지급액", "소액", "연말"];
    const money = ["am_iclpay", "am_income", "am_inhabit", "mn_1_2_1", "mn_2_2_1", "mn_1_2_2", "mn_2_2_2", "mn_3_2_2", "custom_am_total"];
    const body = up.map((r) => {
      const soyek = words(r.custom_yn_soyek);
      const year = words(r.yn_year);
      let marks = ["", ""];
      if (soyek === "0" && (year === "" || year === "0")) marks = ["O", "O"];
      else if ((soyek === "0" || soyek === "") && year === "1") marks = ["O", ""];
      else if (soyek === "1" && (year === "" || year === "0")) marks = ["", "O"];
      const sub = r.row_color !== undefined;
      return [
        words(r.nm_krname),
        nation(r.yn_for),
        starred(r.no_social),
        words(r.nm_ctrld),
        yearMonth(r.ym_rvrs),
        yearMonthDay(r.dt_pay),
        amount(r.am_pay),
        sub ? "" : words(r.rt_pay),
        ...money.map((k) => amount(r[k])),
        ...(sub ? ["", ""] : marks),
      ];
    });
    // 산재보험료만 위하고가 합계를 따로 주지 않아 표의 합(첫 합계 줄)을 쓴다.
    const injury = footText(up.reduce((s, r) => s + amount(r.mn_3_2_2), 0));
    const foot = INCOME_FOOT.map((label, k) => {
      const d = down[k] || {};
      const sum = (f) => footCell(footText(d[f]));
      return ["", "", label, d.nm_ctrld == null || d.nm_ctrld === 0 ? "" : words(d.nm_ctrld), "", "", sum("am_pay"), "", sum("am_iclpay"), sum("am_income"), sum("am_inhabit"), sum("mn_1_2_1"), sum("mn_2_2_1"), sum("mn_1_2_2"), sum("mn_2_2_2"), k ? "" : footCell(injury), sum("custom_am_total"), "", ""];
    });
    return [top, ...body, ...foot];
  }

  // 기타소득조회 첫 탭(2021년 이후 표). 거주·비거주를 따로 조회한 답([거주구분, 목록, 합계])을 한 표로 잇고 거주구분 열을 뒤에 붙인다.
  // 비과세소득(77 소득)·예술인(62·75)·특고인(62) 열은 위하고처럼 거주자에게 그 소득이 있을 때만 보인다.
  // 위하고 기타소득 화면의 세액 합계는 p_sum_income 하나다(이자배당 화면만 p_sum_corp를 더한다). 법인 소득자가 있는 답은 본 적이 없어,
  // p_sum_corp를 더해야만 상세 합계와 같아질 때만 더한다. 그 밖의 차이는 그대로 두어 앱의 연간소득계 검산이 막게 한다.
  function otherGrid(parts) {
    const has = (...codes) => parts.some(([residence, data]) => residence === "거주" && data.some((r) => codes.includes(words(r.cd_income))));
    const cols = [
      ["am_pay", "지급금액", "p_sum_pay"],
      ["am_cost", "필요경비", "p_sum_cost"],
      ...(has("77") ? [["mn_5", "비과세소득", "p_sum_mn_5"]] : []),
      ["am_soduk", "소득금액", "p_sum_soduk"],
      ["rt_tax", "세율(%)", ""],
      ["am_income", "소득/법인세", "p_sum_income"],
      ["am_inhabit", "지방소득세", "p_sum_inhabit"],
      ["am_farm", "농특세", "p_sum_farm"],
      ...(has("62", "75") ? [["mn_7", "예술인경비", "p_sum_mn_7"], ["mn_8", "고용보험료", "p_sum_mn_8"]] : []),
      ...(has("62") ? [["mn_9", "특고인경비", "p_sum_mn_9"], ["mn_10", "고용보험료", "p_sum_mn_10"], ["mn_11", "산재보험료", ""]] : []),
      ["am_chain", "차인지급액", "p_sum_chain"],
    ];
    const top = ["소득자명", "주민(사업자)등록번호", "", "소득구분", "귀속년월", "지급년월일", ...cols.map((c) => c[1]), "소액", "거주구분"];
    const body = parts.flatMap(([residence, data]) => data.map((r) => [
      words(r.nm_krname),
      nation(r.yn_for),
      starred(r.no_social),
      words(r.income_string),
      yearMonth(r.ym_rvrs),
      yearMonthDay(r.pay_string),
      ...cols.map((c) => amount(r[c[0]])),
      amount(r.am_income) === 0 && words(r.ord_scate) !== "1" ? "1" : "",
      residence,
    ]));
    const footers = parts.filter(([, data]) => data.length).map(([, data, footer]) => {
      const year = footer[0] || {};
      const detail = data.reduce((s, r) => s + amount(r.am_income), 0);
      const split = amount(year.p_sum_income) !== detail && amount(year.p_sum_income) + amount(year.p_sum_corp) === detail;
      return { footer, split };
    });
    const foot = INCOME_FOOT.map((label, k) => {
      const sum = (key) => footers.reduce((s, { footer, split }) => {
        const f = footer[k] || {};
        return s + amount(f[key]) + (key === "p_sum_income" && split ? amount(f.p_sum_corp) : 0);
      }, 0);
      const people = footers.map(({ footer }) => words(footer[k]?.p_str_gubun)).filter(Boolean).join(" / ");
      return ["", "", label, people, "", "", ...cols.map((c) => (c[2] ? footCell(footText(sum(c[2]))) : "")), "", ""];
    });
    return [top, ...body, ...foot];
  }

  // 이자배당소득조회 첫 탭. 거주·비거주를 따로 조회한 답([거주구분, 답])을 한 표로 잇고, 위하고 표에 없는 세 열을 뒤에 붙인다.
  // 거주구분·사업자등록번호·법인세(합계 줄만)로 앱이 비거주자와 법인을 가린다. 소득/법인세 합계는 p_sum_income + p_sum_corp다. [PAY-D18]
  function interestGrid(parts) {
    const cols = [
      ["am_pay", "지급총액", (f) => amount(f.p_sum_pay)],
      ["rt_tax", "세율(%)", null],
      ["am_income", "소득/법인세", (f) => amount(f.p_sum_income) + amount(f.p_sum_corp)],
      ["am_inhabit", "지방소득세", (f) => amount(f.p_sum_inhabit)],
      ["am_farm", "농특세", (f) => amount(f.p_sum_farm)],
      ["am_chain", "차인지급액", (f) => amount(f.p_sum_chain)],
    ];
    const top = ["소득자명", "주민(사업자)등록번호", "", "소득구분", "귀속년월", "지급년월일", "지급기간", ...cols.map((c) => c[1]), "거주구분", "사업자등록번호", "법인세"];
    const body = parts.flatMap(([residence, data]) => data.map((r) => [
      words(r.nm_krname),
      nation(r.yn_for),
      starred(r.no_social),
      words(r.income_string),
      yearMonth(r.ym_rvrs),
      yearMonthDay(r.pay_string),
      yearMonthDay(r.ym_jigup),
      ...cols.map((c) => amount(r[c[0]])),
      residence,
      words(r.no_biz).trim(),
      "",
    ]));
    const foot = INCOME_FOOT.map((label, k) => {
      const footers = parts.filter(([, data]) => data.length).map(([, , footer]) => footer[k] || {});
      const sum = (f) => footCell(footText(footers.reduce((s, x) => s + f(x), 0)));
      const corp = footers.every((f) => f.p_sum_corp != null) ? footers.reduce((s, f) => s + amount(f.p_sum_corp), 0) : "";
      return ["", "", label, footers.map((f) => words(f.p_str_gubun)).filter(Boolean).join(" / "), "", "", "", ...cols.map((c) => (c[2] ? sum(c[2]) : "")), "", "", k ? "" : corp];
    });
    return [top, ...body, ...foot];
  }

  // 퇴직금정산조회. 부서·현장·프로젝트 열은 위하고가 grp3=true를 줄 때만 보인다.
  function retirementGrid(rows, footer, places) {
    const extra = places === true ? [["nm_dept", "부서"], ["nm_field", "현장"], ["nm_project", "프로젝트"]] : [];
    const money = [["sum_repay", "퇴직금지급총액"], ["am_repay1", "퇴직금"], ["sum_income", "소득세"], ["sum_regi", "지방소득세"], ["sum_rededt", "공제총액"], ["sum_minus", "차인지급액"]];
    const top = ["구분", "", "Code", ...extra.map((c) => c[1]), "사원명", "산정기간", "귀속년월", "지급년월", ...money.map((c) => c[1])];
    const body = rows.map((r) => [
      ({ 0: "근로", 1: "일용", 2: "종교" })[words(r.ty_gb)] ?? words(r.ty_gb),
      words(r.fg_reti),
      words(r.cd_emp),
      ...extra.map((c) => words(r[c[0]])),
      words(r.nm_krname),
      words(r.dt_recalc),
      yearMonth(r.ym_rvrs),
      yearMonth(r.ym_pay),
      ...money.map((c) => amount(r[c[0]])),
    ]);
    const foot = ["", words(footer), "", ...extra.map(() => ""), "", "", "", "", ...money.map((c) => footCell(footText(rows.reduce((s, r) => s + amount(r[c[0]]), 0))))];
    return [top, ...body, foot];
  }

  // 회계 매입매출장(SABK0116) '전체' 탭을 우클릭 엑셀변환한 파일과 같은 열.
  // 월계·분기·반기 누계·합계 줄(ty_col이 있는 줄)은 부가세 집계가 어차피 건너뛰므로 쓰지 않고, 월계만 ledgerTotals가 대조에 쓴다.
  // 코드 열은 화면처럼 회사 환경설정 자릿수로 줄인다: 계정과목은 세목 사용(1번)이 0이면 앞 3자리·1이면 앞 5자리,
  // 부서(1003)·프로젝트(1004)·현장(1005)·거래처(1006)는 뒤 n자리. 설정값이 숫자가 아니면 위하고 기본 자릿수를 쓴다.
  const LEDGER_HEAD = ["구분", "전표일자", "번호", "거래처", "사업자(주민)번호", "품명", "공급가액", "부가세", "합계", "신고월", "전자세금", "11일\n이내", "매입/매출\n유형", "분개유형", "Code", "계정과목", "Code", "부서명", "Code", "사원명", "Code", "현장명", "Code", "프로젝트명", "Code", "카드사명", "카드번호"];
  const ELECTRONIC = { 0: " ", 1: "전자입력", 2: "역발행", 3: "전자발행", 4: "발행수정", 5: "전자수취", 6: "수취수정", 9: "전송실패", 11: "국세청성공" };
  const JOURNAL = { 0: "분개없음", 1: "현금", 2: "외상", 3: "혼합", 4: "카드", 5: "외상1", 6: "외상2", 7: "외상3" };
  // splits(거래 줄 → 글)가 있으면 맨 뒤에 '복수거래 계정' 열을 붙인다. Taxass vat::parse가 읽는다. [VAT-D04]
  function ledgerGrid(rows, env, splits = new Map()) {
    const choice = (code) => words((Array.isArray(env) ? env : []).find((e) => words(e.cd_env) === code)?.choice);
    const korean = /[ㄱ-ㅎ|ㅏ-ㅣ|가-힝]/;
    const tail = (code, fallback, v) => {
      const s = words(v);
      if (!/^[0-9]+$/.test(s)) return s;
      const c = choice(code);
      const n = korean.test(c) ? fallback : Number(c);
      return n ? s.slice(-n) : s;
    };
    const account = (v) => {
      const s = words(v);
      if (!/^[0-9]+$/.test(s)) return s;
      const c = choice("1");
      return korean.test(c) || c === "1" ? s.slice(0, 5) : c === "0" ? s.slice(0, 3) : s;
    };
    const business = (v) => {
      const s = words(v);
      if (!/^[0-9]+$/.test(s)) return s;
      if (s.length >= 13) return s.slice(0, 6) + "-" + s.slice(6, 13);
      return s.length === 10 ? `${s.slice(0, 3)}-${s.slice(3, 5)}-${s.slice(5)}` : s;
    };
    const label = (map, v) => map[words(v)] ?? words(v);
    const amounts = (r, row) => {
      const values = [["mn_mnam", "공급가액"], ["mn_vat", "부가세"], ["mn_sum", "합계"]].map(([key, label]) => {
        const v = r[key];
        if ((typeof v !== "number" && typeof v !== "string") ||
            !/^[+-]?\d+$/.test(String(v).trim()) || !Number.isSafeInteger(Number(v))) {
          throw new ApiError(`매입매출장 거래 ${row}행: ${label} 금액을 확인할 수 없습니다.`);
        }
        return Number(v);
      });
      if (values[0] + values[1] !== values[2]) throw new ApiError(`매입매출장 거래 ${row}행: 공급가액과 부가세가 합계와 다릅니다.`);
      return values;
    };
    const body = rows.filter((r) => r.ty_col == null).map((r, idx) => [
      label({ 0: " ", 1: "매출", 2: "매입" }, r.ty_mth),
      yearMonthDay(r.da_date),
      words(r.no_acct),
      words(r.nm_trade),
      business(r.no_bisocial),
      words(r.nm_good),
      ...amounts(r, idx + 1),
      words(r.da_singo),
      label(ELECTRONIC, r.cd_elckind),
      label({ 0: "여", 1: "부" }, r.jeonjasend15_yn),
      words(r.nm_mth2),
      label(JOURNAL, r.ty_bungae),
      account(r.cd_acctit),
      words(r.nm_acctit),
      tail("1003", 4, r.cd_dept),
      words(r.nm_dept),
      words(r.cd_emp),
      words(r.nm_krname),
      tail("1005", 5, r.cd_field),
      words(r.nm_field),
      tail("1004", 5, r.cd_project),
      words(r.nm_project),
      tail("1006", 6, r.cd_ctrade),
      words(r.nm_ctrade),
      words(r.id_sa),
    ]);
    if (!splits.size) return [LEDGER_HEAD, ...body];
    const details = rows.filter((r) => r.ty_col == null);
    return [[...LEDGER_HEAD, "복수거래 계정"], ...body.map((cells, i) => [...cells, splits.get(details[i]) ?? ""])];
  }

  const emptyTotal = (r) => r.ty_col != null && /^0+건$/.test(flat(words(r.nm_good))) &&
    ["mn_mnam", "mn_vat", "mn_sum"].every((f) => /^-?0+$/.test(words(r[f]).trim()));

  // 매입매출장 답의 월계 줄(ty_col 1, nm_trade "[ 월 계 ]", nm_good "N건", da_date 앞 6자리=월)을 받은 거래의 구분·월별
  // 건수·금액과 맞춰 본다. 누계 줄은 월계와 겹치므로 보지 않는다. 모양을 모르면 맞다고 하지 않는다. [VAT-D02]
  function ledgerTotals(rows) {
    const FIELDS = ["mn_mnam", "mn_vat", "mn_sum"];
    const unknown = (why) => ({ ok: false, state: "unchecked", months: 0, text: `위하고 월계와 대조하지 못했습니다(${why}). 위하고 매입매출장의 합계와 직접 비교하세요.` });
    const keyOf = (r) => {
      const month = words(r.da_date).slice(0, 6);
      return ["1", "2"].includes(words(r.ty_mth)) && /^\d{6}$/.test(month) ? words(r.ty_mth) + month : null;
    };
    const received = new Map();
    for (const r of rows.filter((r) => r.ty_col == null)) {
      const key = keyOf(r);
      if (!key) return unknown("구분이나 날짜를 읽지 못한 거래가 있습니다");
      const sum = received.get(key) ?? [0, 0, 0, 0];
      sum[0]++;
      FIELDS.forEach((f, i) => (sum[i + 1] += Number(r[f])));
      received.set(key, sum);
    }
    const months = rows.filter((r) => r.ty_col != null && flat(words(r.nm_trade)) === "[월계]");
    if (!months.length) return received.size ? unknown("월계 줄이 없습니다") : { ok: true, state: "match", months: 0, text: "거래와 월계가 모두 없습니다." };
    const expected = new Map();
    for (const r of months) {
      const key = keyOf(r);
      const count = /^([\d,]+)건$/.exec(flat(words(r.nm_good)));
      const money = FIELDS.map((f) => (/^-?\d+$/.test(words(r[f]).trim()) ? Number(r[f]) : NaN));
      if (!key || !count || !money.every(Number.isSafeInteger)) return unknown("월계 줄의 모양이 예전과 다릅니다");
      if (expected.has(key)) return unknown("같은 달의 월계 줄이 여러 개입니다");
      expected.set(key, [Number(count[1].replace(/,/g, "")), ...money]);
    }
    const none = [0, 0, 0, 0];
    const bad = [...new Set([...received.keys(), ...expected.keys()])].sort()
      .filter((k) => (received.get(k) ?? none).some((v, i) => v !== (expected.get(k) ?? none)[i]))
      .map((k) => `${k.slice(1, 5)}-${k.slice(5)} ${k[0] === "1" ? "매출" : "매입"}`);
    if (bad.length) {
      return { ok: false, state: "differs", months: expected.size, text: `위하고 월계와 받은 거래의 건수나 금액이 다릅니다: ${bad.join(", ")}. 빠진 거래가 없는지 위하고에서 확인하고 다시 받으세요.` };
    }
    return { ok: true, state: "match", months: expected.size, text: `위하고 월계와 받은 거래의 건수·금액이 모두 같습니다(매출·매입 월별 ${expected.size}개).` };
  }

  // 글자는 inlineStr, 금액은 숫자 칸으로 쓴 최소 xlsx(압축 없이 저장). 같은 표면 늘 같은 바이트가 나온다.
  const CRC = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc32 = (b) => {
    let c = 0xffffffff;
    for (const x of b) c = CRC[(c ^ x) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  function zip(files) {
    const parts = [];
    const dir = [];
    let at = 0;
    const le = (n, size) => Array.from({ length: size }, (_, i) => (n >>> (8 * i)) & 0xff);
    for (const [name, text] of files) {
      const n = utf8.encode(name);
      const data = utf8.encode(text);
      const crc = crc32(data);
      const common = [...le(20, 2), ...le(0x0800, 2), ...le(0, 2), ...le(0, 2), ...le(0x21, 2), ...le(crc, 4), ...le(data.length, 4), ...le(data.length, 4), ...le(n.length, 2), ...le(0, 2)];
      const local = Uint8Array.from([...le(0x04034b50, 4), ...common]);
      dir.push(Uint8Array.from([...le(0x02014b50, 4), ...le(20, 2), ...common, ...le(0, 2), ...le(0, 2), ...le(0, 2), ...le(0, 4), ...le(at, 4)]), n);
      parts.push(local, n, data);
      at += local.length + n.length + data.length;
    }
    const size = dir.reduce((s, d) => s + d.length, 0);
    const end = Uint8Array.from([...le(0x06054b50, 4), ...le(0, 4), ...le(files.length, 2), ...le(files.length, 2), ...le(size, 4), ...le(at, 4), ...le(0, 2)]);
    const out = new Uint8Array(at + size + end.length);
    let p = 0;
    for (const x of [...parts, ...dir, end]) {
      out.set(x, p);
      p += x.length;
    }
    return out;
  }
  const xmlText = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  const column = (i) => (i < 26 ? "" : column(Math.floor(i / 26) - 1)) + String.fromCharCode(65 + (i % 26));
  function xlsx(grid) {
    const head = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>';
    const main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const rows = grid.map((cells, r) => `<row r="${r + 1}">` + cells.map((v, c) => {
      const at = column(c) + (r + 1);
      if (typeof v === "number") return `<c r="${at}"><v>${v}</v></c>`;
      return v === "" ? "" : `<c r="${at}" t="inlineStr"><is><t>${xmlText(v)}</t></is></c>`;
    }).join("") + "</row>").join("");
    return zip([
      ["[Content_Types].xml", `${head}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>`],
      ["_rels/.rels", `${head}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="${rel}/officeDocument" Target="xl/workbook.xml"/></Relationships>`],
      ["xl/workbook.xml", `${head}<workbook xmlns="${main}" xmlns:r="${rel}"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>`],
      ["xl/_rels/workbook.xml.rels", `${head}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="${rel}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>`],
      ["xl/worksheets/sheet1.xml", `${head}<worksheet xmlns="${main}"><sheetData>${rows}</sheetData></worksheet>`],
    ]);
  }
  // 위하고가 엑셀을 내려받을 때처럼 이 사이트의 blob 주소로 받는다(배경 스크립트가 같은 방식으로 이름·폴더를 정한다).
  // 앱이 바로 받겠다고 했으면 내용을 넘기고 앱이 저장한 경로를 돌려준다. 못 넘기면 null이고 다운로드로 받는다. [EXT-D09]
  async function handOver(path, bytes, suffix) {
    if (!EXT || !scope?.direct || bytes.length > 40e6) return null;
    front();
    const parts = [];
    // 3의 배수로 끊어야 이어 붙인 base64가 한 덩어리와 같다.
    for (let i = 0; i < bytes.length; i += 24576) parts.push(btoa(String.fromCharCode(...bytes.subarray(i, i + 24576))));
    const r = await tell({ type: "file", path, suffix, data: parts.join("") }).catch(() => null);
    front();
    return r?.ok && r.file?.endsWith(suffix) ? r.file : null;
  }
  async function saveFile(path, bytes, name, suffix) {
    const handed = await handOver(path.replace("{name}", () => name), bytes, suffix);
    if (handed) return handed;
    const href = URL.createObjectURL(new Blob([bytes], { type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" }));
    try {
      return await download(path, async () => {
        const a = document.createElement("a");
        a.href = href;
        a.download = name;
        a.click();
      }, false, 30000, suffix);
    } finally {
      URL.revokeObjectURL(href);
    }
  }

  // 그 달의 '2. 급여+상여' 지급 건을 서버에서 읽어 위하고와 같은 급여대장 엑셀로 저장한다.
  // 지급 건이 없으면 자료 없음, 지급일이 여러 개면 화면에서 고르는 기준을 알 수 없어 확인 필요로 둔다.
  async function monthlyDirect(ctx, progress) {
    const own = yearKeys(ctx);
    const { got, none, check } = progress;
    const mark = (list, m, state) => { list.push(m); ctx.progress?.("monthly", m, state); };
    for (const m of ctx.months) {
      if (got.includes(m) || none.includes(m) || check.includes(m)) continue;
      const ym = payMonth(ctx.year, m);
      ctx.status(`월별 급여대장 ${m || "전년도 12"}월`);
      ctx.progress?.("monthly", m, "now");
      // 전년도 인사연도로 물어 비었으면 받는 연도로도, 끝으로 과거데이터로도 물어 본다. 모두 비어야 자료 없음이다. [EXT-D03]
      const asked = { ...own, ym_insa: ym.slice(0, 4) };
      let keys, pays;
      for (keys of [asked, ...(m ? [] : [own]), { ...asked, oldview: "1" }]) {
        pays = await wehago(keys, PAY + "func/pay_right/", { ym_rvrs: ym, fg_pay: "2" });
        if (!Array.isArray(pays) || pays.length) break;
      }
      if (!Array.isArray(pays)) throw new ApiError("지급 건 목록을 읽지 못했습니다");
      const dates = [...new Set(pays.map((p) => String(p.dt_pay ?? "")))];
      if (!pays.length) {
        mark(none, m, "none");
        continue;
      }
      // 전년도 12월분을 물었는데 올해 12월 이후 지급일이 오면 올해 12월 대장이 온 것이다.
      const wrongYear = !m && (dates[0] < ym + "01" || dates[0] >= ctx.year + "1201");
      if (dates.length !== 1 || !/^\d{8}$/.test(dates[0]) || wrongYear) {
        mark(check, m, "check");
        continue;
      }
      const pay = { ym_rvrs: ym, fg_pay: "2", dt_pay: dates[0] };
      const people = await wehago(keys, PAY + "saempinfo/", { ...pay, recalcFlag: "false", cd_emp_type: "1", mode: "0", sort: "1" }, true);
      const code = (v) => typeof v === "string" || Number.isSafeInteger(v) ? String(v).trim() : "";
      const codes = Array.isArray(people) ? people.map((p) => code(p?.cd_emp)) : [];
      const wanted = new Set(codes);
      if (!codes.length || wanted.has("") || wanted.size !== codes.length) {
        mark(check, m, "check");
        continue;
      }
      const ask = { ...pay, sort: "1", cd_emps: codes.join(",") };
      const head = await wehago(keys, PAY + "excel/export_header/", ask, true);
      const rows = await wehago(keys, PAY + "excel/export/", ask, true);
      if (!Array.isArray(head) || !Array.isArray(rows)) throw new ApiError("급여대장 자료를 읽지 못했습니다");
      const returned = new Set(rows.map((r) => code(r?.["001"])));
      const totals = ["997", "999", ...(head.some((h) => h.code === "998") ? ["998"] : [])];
      const hasTotal = (v) => (typeof v === "number" || (typeof v === "string" && v.trim() !== "")) && Number.isSafeInteger(Number(v));
      if (rows.length !== wanted.size || returned.size !== wanted.size || codes.some((c) => !returned.has(c)) ||
          rows.some((r) => totals.some((key) => !hasTotal(r?.[key])))) {
        mark(check, m, "check");
        continue;
      }
      // 전년도 12월은 금액이 모두 0인 명단만 올 수 있다. 받은 것으로 보면 결과 4행이 조용히 0이 된다. [EXT-D03]
      if (!m && rows.every((r) => totals.every((key) => Number(r[key]) === 0))) {
        mark(none, m, "none");
        continue;
      }
      const want = ym + ".xlsx";
      const bytes = xlsx(payrollGrid(head, rows));
      await saveFile(`${ctx.folder}/{name}`, bytes, `${ctx.company}-${want}`, want);
      mark(got, m, "got");
    }
    return monthlyDirectResult(progress);
  }
  // 귀속월 0은 전년도 12월이다(익월지급). [EXT-D03]
  const payMonth = (year, m) => (m ? year + String(m).padStart(2, "0") : Number(year) - 1 + "12");
  const monthlyState = ({got, none, check}) => check.length ? "check" : none.length && !got.length ? "none" : "got";
  function monthlyDirectResult({got, none, check}) {
    return result(monthlyState({got, none, check}),
      `서버에서 ${got.length}개월 받음` +
      (none.length ? `, 자료 없음 ${none.join("·")}월` : "") +
      (check.length ? `, 확인 필요 ${check.join("·")}월(지급일·사원 명단·필수 합계를 확인해 주세요)` : ""));
  }
  async function monthly(ctx) {
    if (!ctx.months.includes(0)) return monthsOfYear(ctx);
    ctx.monthlyProgress ??= { got: [], none: ctx.empty, check: [] };
    const year = { ...ctx, months: ctx.months.filter((m) => m) };
    const rest = year.months.length ? await monthsOfYear(year) : null;
    ctx.empty = year.empty;
    const prior = await priorDecember(ctx);
    if (!rest) return prior;
    const state = [rest.state, prior.state].find((s) => !settledState(s)) ?? (rest.state === prior.state ? rest.state : "got");
    return result(state, `${rest.text}; ${prior.text}`);
  }
  // 급여자료입력 화면은 메인화면의 연도만 다루므로 서버로만 받는다. 못 받아도 올해 자료는 그대로 쓴다. [EXT-D03]
  async function priorDecember(ctx) {
    const progress = { got: [], none: [], check: [] };
    try {
      await monthlyDirect({ ...ctx, months: [0] }, progress);
    } catch (e) {
      if (stopped) throw e;
      ctx.log(`전년도 12월 급여대장을 받지 못했습니다: ${e.message}`, true);
      progress.check.push(0);
      ctx.progress?.("monthly", 0, "check");
    }
    ctx.empty = [...ctx.empty, ...progress.none];
    const state = monthlyState(progress);
    return result(state, "전년도 12월 " + { got: "받음", none: "자료 없음", check: "확인 필요(전년도 기수에서 손으로 받아 주세요)" }[state]);
  }
  // 확인한 파일·빈 달은 유지하고, 서버가 막힌 달 이후만 화면으로 받는다.
  async function monthsOfYear(ctx) {
    const progress = ctx.monthlyProgress ??= { got: [], none: ctx.empty, check: [] };
    try {
      return await monthlyDirect(ctx, progress);
    } catch (e) {
      if (!(e instanceof ApiError) || stopped) throw e;
      if (elsewhere(ctx)) throw noScreen(ctx, e.message);
      ctx.log(`서버에서 바로 받지 못해 화면으로 받습니다: ${e.message}`, true);
      const months = ctx.months.filter((m) => !progress.got.includes(m) && !progress.none.includes(m) && !progress.check.includes(m));
      const pending = { ...ctx, months, empty: [] };
      const prior = months.length !== ctx.months.length ? monthlyDirectResult(progress) : null;
      const rest = await monthlyScreen(pending);
      ctx.empty = [...new Set([...progress.none, ...pending.empty])];
      if (!prior) return rest;
      const state = [prior.state, rest.state].find((s) => !settledState(s)) ?? (prior.state === rest.state ? rest.state : "got");
      return result(state, `${prior.text}; ${rest.text}`);
    }
  }

  // 연간 자료 하나를 서버에서 받아 저장한다. 비었으면 NONE을 돌려주고 파일은 만들지 않는다.
  async function saveYearly(ctx, kind, grid) {
    const name = `${ctx.company}-${kind}-${ctx.year}.xlsx`;
    // 끝맺음 검사(suffix)는 월별 급여대장 전용이라 배경 스크립트가 연월 파일로만 받아 준다. 연간 자료는 비워 둔다.
    await saveFile(`${ctx.folder}/${name}`, xlsx(grid), name, "");
    return result("got", "서버에서 받음");
  }
  const list = (v, what) => {
    if (!Array.isArray(v)) throw new ApiError(`${what}을(를) 읽지 못했습니다`);
    return v;
  };
  const yearRange = (ctx) => ({ dt_from: ctx.year + "01", dt_to: ctx.year + "12" });
  const INTEREST = "이자배당소득";
  const OTHER_API = "/smarta/swet0107/other/tab01";
  const INTEREST_API = "/smarta/swet0113/inter/tab01";
  const recentForm = (ctx, kind) => {
    if (Number(ctx.year) < 2021) throw new ApiError(`${ctx.year}년 ${kind} 표는 열 구성이 달라 화면으로 받습니다`);
  };

  // 일용직 지급명세서(제출집계표). 인사환경설정이 '일괄'인 업체는 일용직급여일괄입력(SWSA0113)에, 아닌 업체는
  // 일용근로소득지급명세(SWSA0108)의 '2. 조회'에 자료가 있다. 두 표는 열이 같다.
  // 설정값을 읽는 대신 일괄 쪽을 먼저 묻고 비었으면 지급명세 쪽을 묻는다. 2021년까지는 지급명세 화면의 조회 값(str_1)이
  // 확인되지 않아 서버로 묻지 않는다. 두 표가 모두 비면 자료 없음이고(viaServer), 오류이거나 2021년 이전이 비면 화면으로 받는다.
  async function dailyRows(keys, year, from, to) {
    const ask = async (path, form) => list((await wehago(keys, path, {
      ty_order: "1", emp_sort: "1", dm_fndbegin: year + from, dm_fndend: year + to,
      option_workday: "2", form, str_1: "4", str_2: Number(year) + 1 + "0131",
    }))?.grp3, "일용직 지급명세");
    const rows = await ask("/smarta/swsa0113/payment/", "SWSA0113");
    return rows.length || Number(year) <= 2021 ? rows : ask("/smarta/swsa0108/submission/", "SWSA0108");
  }
  async function dailyDirect(ctx) {
    const keys = yearKeys(ctx);
    ctx.status("일용직");
    const rows = await withPast(keys, (k) => dailyRows(k, ctx.year, "01", "12"));
    if (!rows.length) return null;
    return saveYearly(ctx, "일용직", dailyGrid(rows));
  }
  // 전년도 12월 일용직. 화면은 열린 연도만 다루므로 서버로만 받고, 못 받아도 올해 자료는 그대로 쓴다.
  // 급여대장처럼 전년도 인사연도로 물어 비었으면 열린 연도로도 묻는다. 0원뿐이면 자료 없음이다. [PAY-D19]
  async function priorDaily(ctx) {
    ctx.status("일용직 전년도 12월");
    const year = String(Number(ctx.year) - 1);
    try {
      const own = yearKeys(ctx);
      const last = { ...own, ym_insa: year };
      let rows = await dailyRows(last, year, "12", "12");
      if (!rows.length) rows = await dailyRows(own, year, "12", "12");
      if (!rows.length) rows = await dailyRows({ ...last, oldview: "1" }, year, "12", "12");
      if (!rows.length && Number(year) <= 2021) throw new ApiError("2021년 이전 지급명세는 확인하지 못합니다");
      if (rows.some((r) => words(r.ym_pay) !== year + "12")) throw new ApiError("전년도 12월이 아닌 자료가 왔습니다");
      // 금액이 빠지거나 못 읽은 줄, 지급액 없이 세금만 있는 줄은 0원으로 보지 않는다.
      const paid = rows.map((r) => {
        if (r.am_duty == null || !words(r.am_duty).trim() || r.am_taxfree === undefined) throw new ApiError("지급액이 빠진 자료가 왔습니다");
        return amount(r.am_duty) !== 0 || amount(r.am_taxfree) !== 0;
      });
      if (!paid.includes(true)) {
        if (rows.some((r) => amount(r.am_incomtax) !== 0 || amount(r.am_resitax) !== 0)) throw new ApiError("지급액은 0원인데 세금이 있는 자료가 왔습니다");
        return "none";
      }
      await saveYearly({ ...ctx, year }, "일용직", dailyGrid(rows));
      return "got";
    } catch (e) {
      if (stopped) throw e;
      ctx.log(`전년도 12월 일용직을 받지 못했습니다: ${e.message}`, true);
      return "check";
    }
  }

  // 연말정산현황 첫 탭. 익월지급이면 화면처럼 끝을 다음 해 1월로 넓힌다.
  async function exitsDirect(ctx) {
    const keys = yearKeys(ctx);
    ctx.status("중도퇴사자");
    const to = ctx.deferred ? Number(ctx.year) + 1 + "01" : ctx.year + "12";
    const rows = list(await wehago(keys, "/smarta/swym0102/", { ty_gubn: "0", dt_from: ctx.year + "01", dt_to: to }), "중도퇴사자 목록");
    if (!rows.length) return NONE;
    return saveYearly(ctx, "중도퇴사자", exitsGrid(rows));
  }

  // 전년도 연말정산현황(계속근무자). 올해 2월분 신고서의 연말정산이다. priorDaily처럼 못 받아도 올해 자료는 그대로 쓴다. [PAY-D21]
  async function settlement(ctx) {
    ctx.status("중도퇴사자 · 전년도 연말정산");
    const year = String(Number(ctx.year) - 1);
    try {
      const rows = list(await wehago({ ...yearKeys(ctx), ym_insa: year }, "/smarta/swym0102/", {
        ty_gubn: "1", dt_from: year + "01", dt_to: ctx.year + "02",
      }), "전년도 연말정산현황");
      if (rows.every((r) => !words(r.cd_emp) || !amount(r.am_totpay))) return "none";
      const asked = (r) => {
        const ym = words(r.ym_settle).slice(0, 6);
        return /^\d{4}(0[1-9]|1[0-2])$/.test(ym) && ym >= year + "01" && ym <= ctx.year + "02";
      };
      if (!rows.filter((r) => words(r.cd_emp)).every(asked)) throw new ApiError("정산년월이 비었거나 전년도 연말정산이 아닌 자료가 왔습니다");
      await saveYearly({ ...ctx, year }, "연말정산", exitsGrid(rows));
      return "got";
    } catch (e) {
      if (stopped) throw e;
      ctx.log(`전년도 연말정산현황을 받지 못했습니다: ${e.message}`, true);
      return "check";
    }
  }

  // 목록은 비었는데 합계에 건수·인원이나 금액이 있으면 빠진 자료다. 화면 방식도 빈 표를 자료 없음으로 보므로 넘기지 않고 멈춘다.
  function trulyEmpty(rows, foot, what) {
    const counted = (f) => /건수\s*:\s*[\d,]*[1-9]|[1-9][\d,]*\s*명/.test([f?.p_str_gubun, f?.nm_ctrld, f?.footer].map(words).join(" ")) ||
      Object.entries(f ?? {}).some(([k, v]) => /^(p_sum|am|mn|custom_am)_/.test(k) && amount(v) !== 0);
    if (rows.length || !Array.isArray(foot) || !foot.some(counted)) return;
    throw new Error(`${what} 목록은 비었는데 합계에 금액이나 건수가 있습니다. 위하고 화면에서 확인해 주세요.`);
  }
  async function businessDirect(ctx) {
    recentForm(ctx, "사업소득");
    ctx.status("사업소득");
    const r = await withPast(yearKeys(ctx), async (k) => {
      const v = await wehago(k, "/smarta/swbu0103/tab1/", {
        cd_buemp: "", ...yearRange(ctx), ty_gubun: "1", ty_yunmal: "0", yn_yun: "n", yn_so: "n", yn_notso: "n", ty_order: "1",
      }, true);
      trulyEmpty(list(v?.tab1_up, "사업소득 목록"), v.tab1_down, "사업소득");
      return v;
    }, (v) => !v.tab1_up.length);
    const up = r.tab1_up;
    if (!up.length) return NONE;
    return saveYearly(ctx, "사업소득", businessGrid(up, list(r.tab1_down, "사업소득 합계")));
  }

  // 기타소득·이자배당소득 첫 탭은 거주(0)·비거주(1)를 따로 답한다. 한쪽이라도 못 읽으면 전체를 화면 방식으로 넘긴다.
  async function bothResidences(ctx, path, kind) {
    ctx.status(kind);
    const none = (parts) => parts.every(([, data]) => !data.length);
    const parts = await withPast(yearKeys(ctx), async (keys) => {
      const parts = [];
      for (const [residence, code] of [["거주", "0"], ["비거주", "1"]]) {
        const r = await wehago(keys, path, {
          ty_gijun: "1", ...yearRange(ctx), yn_resident: code, cd_etemps: "all", jipgye01: "0", jipgye02: "0", jipgye03: "0", ty_order: "1",
        }, true);
        const data = list(r?.data, `${kind} ${residence} 목록`);
        trulyEmpty(data, r.footer, `${kind} ${residence}`);
        parts.push([residence, data, data.length ? list(r.footer, `${kind} ${residence} 합계`) : []]);
      }
      return parts;
    }, none);
    return none(parts) ? null : parts;
  }

  async function otherDirect(ctx) {
    recentForm(ctx, "기타소득");
    const parts = await bothResidences(ctx, OTHER_API, "기타소득");
    return parts ? saveYearly(ctx, "기타소득", otherGrid(parts)) : NONE;
  }

  async function interestDirect(ctx) {
    const parts = await bothResidences(ctx, INTEREST_API, INTEREST);
    return parts ? saveYearly(ctx, INTEREST, interestGrid(parts)) : NONE;
  }

  async function retirementDirect(ctx) {
    ctx.status("퇴직소득");
    const r = await withPast(yearKeys(ctx), async (k) => {
      const v = await wehago(k, "/smarta/swre0103/retire/", {
        dt_payfrom: ctx.year + "01", dt_payto: ctx.year + "12", fg_reti: "1", ty_gb: "3", isDetail: "false",
      }, true);
      trulyEmpty(list(v?.grp1, "퇴직소득 목록"), v.grp2, "퇴직소득");
      return v;
    }, (v) => !v.grp1.length);
    const rows = r.grp1;
    if (!rows.length) return NONE;
    return saveYearly(ctx, "퇴직소득", retirementGrid(rows, list(r.grp2, "퇴직소득 합계")[0]?.footer, r.grp3));
  }

  // 서버 길이 막히면(위하고가 요청 방식을 바꾼 경우 등) 그 자료만 화면으로 받는다.
  async function viaServer(ctx, label, direct, screen) {
    try {
      const done = await direct(ctx);
      if (done) return done;
      // direct가 null을 주는 것은 일용직뿐이고, 2022년부터는 두 표가 모두 오류 없이 비었다고 답한 뒤다.
      if (Number(ctx.year) > 2021) return NONE;
      if (!elsewhere(ctx)) return screen(ctx);
      throw noScreen(ctx, "2021년 이전 지급명세는 확인하지 못합니다");
    } catch (e) {
      if (!(e instanceof ApiError) || stopped) throw e;
      if (elsewhere(ctx)) throw noScreen(ctx, e.message);
      ctx.log(`${label}: 서버에서 바로 받지 못해 화면으로 받습니다: ${e.message}`, true);
      return screen(ctx);
    }
  }
  async function daily(ctx) {
    const done = await viaServer(ctx, "일용직", dailyDirect, dailyScreen);
    if (!ctx.priorDaily) return done;
    const prior = await priorDaily(ctx);
    return { ...done, prior, text: `${done.text}; 전년도 12월 ${{ got: "받음", none: "자료 없음", check: "확인 필요" }[prior]}` };
  }
  // 중도퇴사자는 급여가 있을 때만 필요하다(사용자). 12개월 모두 급여가 없으면 받지 않는다.
  // 전년도 연말정산은 올해 급여와 상관없으므로 그때도 묻는다. 묻지 않으면 앱이 받지 못한 것으로 안내한다. [PAY-D21]
  async function exits(ctx) {
    const done = ctx.empty.filter((m) => m).length === 12
      ? result("none", "급여가 없어 받지 않음")
      : await viaServer(ctx, "중도퇴사자", exitsDirect, exitsScreen);
    if (!ctx.settlement) return done;
    const year = await settlement(ctx);
    return { ...done, settlement: year, text: `${done.text}; 전년도 연말정산 ${{ got: "받음", none: "자료 없음", check: "확인 필요" }[year]}` };
  }
  function business(ctx) {
    return viaServer(ctx, "사업소득", businessDirect, businessScreen);
  }
  function other(ctx) {
    return viaServer(ctx, "기타소득", otherDirect, otherScreen);
  }
  function interest(ctx) {
    return viaServer(ctx, INTEREST, interestDirect, interestScreen);
  }
  function retirement(ctx) {
    return viaServer(ctx, "퇴직소득", retirementDirect, retirementScreen);
  }

  // 구분 2를 쳐서 바로 조회되지 않아 목록 상자로 고른 횟수(진행 기록에 남겨 방식이 먹히는지 본다)
  let fallbacks = 0;
  async function monthlyScreen(ctx) {
    fallbacks = 0;
    await menu(G_WAGE, "급여자료입력");
    const got = [];
    const none = [];
    const check = [];
    for (const m of ctx.months) {
      front();
      const mm = String(m).padStart(2, "0");
      ctx.status(`월별 급여대장 ${m}월`);
      ctx.progress?.("monthly", m, "now");
      let ok = false;
      let empty = false;
      // 받은 파일 이름 끝의 연월이 그 달과 다르면 그 달을 다시 불러와 한 번 더 받는다.
      for (let t = 0; t < 2 && !ok; t++) {
        const st = await loadMonth(mm);
        if (st === "none") {
          empty = t === 0 && fields()[0] === ctx.year + "." + mm;
          break;
        }
        if (st !== "ok") continue;
        try {
          if (!(await filledGrid(leftGrid))) continue;
          const want = ctx.year + mm + ".xlsx";
          if (fields()[0] !== ctx.year + "." + mm) continue;
          await download(`${ctx.folder}/{name}`, async () => key(document.activeElement || document.body, "g", { ctrlKey: true }), false, 30000, want);
          ok = true;
        } catch (e) {
          if (stopped) throw e;
        }
      }
      if (ok) got.push(m);
      else if (empty) none.push(m);
      else check.push(m);
      ctx.progress?.("monthly", m, ok ? "got" : empty ? "none" : "check");
    }
    // 급여가 없는 달(복사할지 묻는 창이 뜬 달)은 앱이 0으로 집계하도록 알린다.
    ctx.empty = none;
    return result(monthlyState({got, none, check}),
      (fallbacks ? `(구분 목록 상자 ${fallbacks}번) ` : "") +
      `${got.length}개월 받음` +
      (none.length ? `, 자료 없음 ${none.join("·")}월` : "") +
      (check.length ? `, 확인 필요 ${check.join("·")}월(손으로 받아 주세요)` : ""));
  }

  async function dailyScreen(ctx) {
    await menu(G_WAGE, "일용근로소득지급명세");
    let hint = "일용근로소득지급명세";
    if (await waitFor(() => has("'2. 일괄'"), 3000)) {
      // 인사 환경설정이 '일괄'인 업체: 안내 창의 확인은 인사환경설정 화면으로 옮기기만 하므로 바로 돌아 나온다.
      await dialogOk("'2. 일괄'", 1000);
      await waitFor(() => document.title.startsWith("인사환경설정"), 8000);
      await goMain();
      await menu(G_WAGE, "일용직 급여일괄입력");
      const tab = leafText("지급명세서(제출집계표)")[0];
      if (!tab) throw new Error("지급명세서(제출집계표) 탭을 찾지 못했습니다.");
      const n = apiCount();
      tab.click();
      await settle(n);
      await dismiss();
      hint = "일용직 급여일괄입력";
    }
    if (!fields()[0].startsWith("2.")) {
      if ((await choose(controls()[0], (t) => t.startsWith("2.") && t.includes("조회"))) !== "ok") throw new Error("구분을 '2. 조회'로 바꾸지 못했습니다.");
      await dismiss();
    }
    await fullYear(1);
    await queryOrFail();
    const g = await annualGrid(ctx, () => gridBelow("2.소득자 인적사항"),
      hint === "일용직 급여일괄입력" ? "/smarta/swsa0113/payment/" : "/smarta/swsa0108/submission/", 1);
    if (!g) return result("none", `${NONE.text}(${hint})`);
    await exportGrid(g, 60, `${ctx.folder}/${ctx.company}-일용직-${ctx.year}.xlsx`);
    return result("got", `받음(${hint})`);
  }

  async function exitsScreen(ctx) {
    // 사용자 방식: 연말정산현황(첫 탭 '중도퇴직자 연말정산현황') → 정산년월 칸에서 엔터, 엔터(1~12월이 채워지고
    // 저절로 조회된다) → 표 우클릭 엑셀변환. 한 사람이 세 줄(사원코드/사원명/정산년월)이고 정산년월이 퇴사월이다.
    await menu(G_WAGE, "연말정산현황");
    await fullYear(0, true);
    // 익월지급이면 정산년월이 귀속월 다음 달이라 12월 귀속 퇴사자는 다음 해 1월에 정산된다(사용자).
    // 앞 칸은 엔터로 둔 채 끝 칸에만 다음 해 1월을 넣고 다시 조회한다. 앱이 정산년월을 한 달 앞으로 옮겨 읽는다.
    if (ctx.deferred) {
      await nextJanuary(1, Number(ctx.year) + 1);
      await queryOrFail();
    }
    const g = await annualGrid(ctx, () => gridBelow(null), "/smarta/swym0102/", 0, ctx.deferred ? Number(ctx.year) + 1 + "01" : ctx.year + "12");
    if (!g) return NONE;
    // 머리글이 세 줄(약 80px)이라 그 아래 첫 사람 줄을 우클릭한다.
    await exportGrid(g, 100, `${ctx.folder}/${ctx.company}-중도퇴사자-${ctx.year}.xlsx`);
    return result("got", "받음");
  }

  async function businessScreen(ctx) {
    await menu(G_BIZ, "사업소득조회");
    await fullYear(1, true);
    await typeIn(controls()[4], "");
    await dismiss();
    await queryOrFail();
    const g = await annualGrid(ctx, () => gridBelow(null), "/smarta/swbu0103/tab1/", 1);
    if (!g) return NONE;
    await exportGrid(g, 40, `${ctx.folder}/${ctx.company}-사업소득-${ctx.year}.xlsx`);
    return result("got", "받음");
  }

  // 화면은 거주·비거주를 한 번에 보여 주지 않는다. 비거주 파일은 이름으로 가려 앱이 두 파일을 합친다.
  function otherScreen(ctx) {
    return residenceScreen(ctx, "기타소득조회", OTHER_API, "기타소득");
  }
  function interestScreen(ctx) {
    return residenceScreen(ctx, "이자배당소득조회", INTEREST_API, INTEREST);
  }
  async function residenceScreen(ctx, name, path, kind) {
    await menu(G_BIZ, name);
    await fullYear(1, true);
    const got = [];
    for (const [residence, code] of [["거주", "1."], ["비거주", "2."]]) {
      const shown = () => (fields()[3] || "").startsWith(code);
      if (!shown()) {
        await choose(controls()[3], (t) => t.startsWith(code));
        await dismiss();
      }
      if (!shown()) throw new Error(`구분을 '${code}${residence}'로 바꾸지 못했습니다.`);
      await typeIn(controls()[4], "");
      await dismiss();
      await queryOrFail();
      const g = await annualGrid(ctx, () => gridBelow(null), path, 1);
      if (!shown()) throw new Error("조회하는 동안 거주 구분이 바뀌었습니다.");
      if (!g) continue;
      const named = residence === "거주" ? kind : `${kind}(비거주)`;
      await exportGrid(g, 40, `${ctx.folder}/${ctx.company}-${named}-${ctx.year}.xlsx`);
      got.push(residence);
    }
    return got.length ? result("got", `받음(${got.join("·")})`) : NONE;
  }

  async function retirementScreen(ctx) {
    await menu(G_RETIRE, "퇴직금정산조회");
    await fullYear(0, true);
    await queryOrFail();
    const g = await annualGrid(ctx, () => gridBelow(null), "/smarta/swre0103/retire/", 0);
    if (!g) return NONE;
    await exportGrid(g, 40, `${ctx.folder}/${ctx.company}-퇴직소득-${ctx.year}.xlsx`);
    return result("got", "받음");
  }

  // [이름, 함수, 앱이 고르는 키]. 급여대장만 귀속월을 순회하고 나머지는 연간 한 번이다.
  const STEPS = [
    ["월별 급여대장", monthly, "monthly"],
    ["일용직", daily, "daily"],
    ["중도퇴사자", exits, "exits"],
    ["사업소득", business, "business"],
    ["기타소득", other, "other"],
    ["퇴직소득", retirement, "retirement"],
    [INTEREST, interest, "interest"],
  ];
  const chosenSteps = (kinds, months) =>
    STEPS.filter(([, , key]) => (!kinds || kinds.includes(key)) && (key !== "monthly" || months.length));

  const safe = (s) => s.replace(/[\\/:*?"<>|]/g, "_").trim();
  const MAIN_TITLE = /^메인화면\((\d{4})\)\s*-\s*(.+)$/;
  // 부가세는 화면을 옮기지 않으므로 회계 메인화면('메인화면(24기) - 업체')에서도 받는다.
  const VAT_TITLE = /^메인화면\((\d{4}|\d+기)\)\s*-\s*(.+)$/;
  let running = false;
  // 받기를 끝내면 손으로 확인할 자료 이름들을 돌려준다.
  async function run(ui) {
    const m = MAIN_TITLE.exec(document.title);
    if (!m) throw new Error("위하고 업체 메인화면에서 눌러 주세요.");
    // 월 생략 시 12개월 전체 수집은 확장이 없는 개발용 시험에서만 허용한다.
    const months = EXT ? scope.months : ui.months?.() ?? Array.from({ length: 12 }, (_, i) => i + 1);
    const steps = chosenSteps(ui.kinds?.(), months);
    if (!steps.length) throw new Error("받을 자료를 고르지 않았습니다.");
    running = true;
    stopped = false;
    stopReason = DISCONNECTED;
    mainHref = location.href;
    const ctx = { year: String(ui.target?.() ?? m[1]), shown: m[1], company: safe(m[2]), status: ui.status, log: ui.log, progress: ui.progress, months, empty: [], deferred: !!(ui.prior?.() || ui.nextMonth?.()), priorDaily: !!ui.priorDaily?.(), settlement: !!ui.settlement?.() };
    ctx.folder = `Taxass 급여자료/${ctx.company} ${ctx.year}`;
    ui.log(`${m[2].trim()} ${ctx.year}년 자료를 받습니다. 끝날 때까지 이 탭을 누르지 마세요.`);
    ui.log(`(크롬 창 ${document.hasFocus() ? "앞" : "뒤"} · 화면 ${document.visibilityState === "visible" ? "보임" : "가려짐"})`);
    const started = Date.now();
    const sec = (t) => `${Math.round((Date.now() - t) / 1000)}초`;
    const todo = [];
    // 자료 키 → got·none·check·failed. 앱은 이 값과 받은 파일로만 판단한다.
    const results = {};
    if (steps.length < STEPS.length) ui.log(`받을 자료: ${steps.map((s) => s[0]).join(", ")}`);
    try {
      steps: for (const [index, [label, fn, kind]] of steps.entries()) {
        const t = Date.now();
        if (kind !== "monthly") ui.progress?.(kind, 0, "now");
        // 실패하면 메인화면으로 돌아가 그 자료만 한 번 더 받는다.
        for (let attempt = 1; attempt <= 2; attempt++) {
          ui.status(attempt === 1 ? label : `${label} 다시`);
          let done;
          try {
            if (fault(`step:${label}`)) throw new Error("시험용 실패");
            done = await fn(ctx);
          } catch (e) {
            done = result("failed", `실패 - ${e.message}`);
          }
          if (stopped) throw new Error(stopReason);
          try {
            await goMain();
          } catch (e) {
            if (stopped) throw new Error(stopReason);
            ui.log(`멈춤 - ${e.message}`, true);
            for (const [name, , key] of steps.slice(index)) {
              todo.push(name);
              results[key] = "failed";
            }
            break steps;
          }
          const text = done?.text ?? "결과를 알 수 없습니다";
          const state = settledState(done?.state) || done?.state === "failed" ? done.state : "check";
          if (state === "failed" && attempt === 1) {
            ui.log(`${label}: ${text} → 한 번 더 합니다`);
            continue;
          }
          const bad = !settledState(state);
          results[kind] = state;
          if (done?.prior) results.dailyPrior = done.prior;
          if (done?.prior === "check") todo.push("전년도 12월 일용직");
          if (done?.settlement) results.settlement = done.settlement;
          if (done?.settlement === "check") todo.push("전년도 연말정산현황");
          if (kind !== "monthly") ui.progress?.(kind, 0, bad ? "check" : state);
          if (bad) todo.push(label);
          ui.log(`${label}: ${text} (${sec(t)})`, bad);
          break;
        }
      }
      ui.log(`모두 ${sec(started)} 걸림`);
      ui.log(todo.length ? `손으로 확인할 것: ${todo.join(", ")}` : `${steps.length}가지 모두 확인했습니다.`, todo.length > 0);
    } finally {
      running = false;
      ui.status("끝");
    }
    return { todo, empty: ctx.empty, results };
  }

  // ---------- 부가세: 회계 매입매출장 ----------
  // 업체 메인화면 주소의 taxDate는 기수 시작·끝 8자리씩이다. 인사·회계 메인화면 모두 같은 값을 가진다.
  // 부가세 과세기간은 달력 반기라 기수 시작 연도의 1월 1일부터 기수 끝까지 받는다. 9월말 법인 16기(2026-10~2027-09)면
  // 2026-01~2027-09. 매입매출장 서버는 기수(gisu)가 아니라 from_slip_date부터 묻기 때문에 한 번에 앞 기수까지 온다.
  // 주소의 기수는 탭을 열 때 값이다. 다른 탭에서 기수를 바꾸면 제목과 서버의 기수만 바뀐다.
  // 화면의 숨은 칸 h_selected_gisu·h_selected_company_date(시작8+끝8)는 기수 메뉴가 제목과 함께 바꾼다. [EXT-D13]
  // 제목의 기수와 같은 것만 쓰고, 칸과 주소가 같은 기수에 다른 기간을 말하면 쓰지 않는다.
  function fiscalRange(title = document.title) {
    const shown = shownGisu(title);
    const hash = new URLSearchParams(location.hash.split("?")[1] || "");
    const field = (id) => words(document.getElementById(id)?.value).trim();
    const found = [
      [field("h_selected_gisu"), field("h_selected_company_date")],
      [hash.get("taxAccounts"), hash.get("taxDate")],
    ].slice(shown ? 0 : 1)
      .filter(([gisu, dates]) => (!shown || gisu === shown) && /^\d{16}$/.test(dates || ""))
      .map(([, dates]) => dates);
    if (!found.length || new Set(found).size > 1) return null;
    const [from, to] = [found[0].slice(0, 8), found[0].slice(8)];
    return { from, to, year: from.slice(0, 4) };
  }
  // 위하고가 과거데이터로 옮긴 기수는 oldview=0이면 오류 없이 빈 자료가 오고 oldview=1과 그 gisu로 물어야 온다(2026-12-28 확인).
  // 어느 기수가 옮겨졌는지는 업체와 시기마다 달라, 기수마다 빈 자료일 때만 다시 묻는다. from~to에 걸친 기수를 기간만큼 잘라 준다.
  function fiscalTerms(range, gisu, from, to) {
    const start = range.from.slice(4);
    const terms = [];
    for (let y = Number(from.slice(0, 4)) - (from.slice(4) < start ? 1 : 0); `${y}${start}` <= to; y++) {
      const last = new Date(Date.UTC(y + 1, Number(start.slice(0, 2)) - 1, Number(start.slice(2)) - 1));
      const end = last.toISOString().slice(0, 10).replace(/-/g, "");
      const n = gisu - Number(range.from.slice(0, 4)) + y;
      if (n > 0) terms.push({ gisu: String(n), from: `${y}${start}` < from ? from : `${y}${start}`, to: end < to ? end : to });
    }
    return terms;
  }
  function taxRange() {
    // 인사 연도 제목은 주소에 남은 회계기수를 확인해 주지 않는다.
    if (!/^메인화면\(\d+기\)/.test(document.title)) return null;
    const range = fiscalRange();
    return range && { ...range, from: range.year + "0101", open: range };
  }

  // 매입의 비용·자산이 될 수 있는 계정: 재고자산 146~169, 투자·유형·무형자산 176~250, 원가·비용 451 이상.
  // 외상매입금·미지급금·부가세대급금 같은 상대 계정은 뺀다.
  const purchaseAccount = (code) => {
    const n = Number(code.slice(0, 3));
    return /^\d{5}$/.test(code) && ((n >= 146 && n <= 169) || (n >= 176 && n <= 250) || n >= 451);
  };
  const isCompound = (r) =>
    r.ty_col == null && words(r.ty_mth) === "2" && !words(r.cd_acctit).trim() && flat(words(r.nm_acctit)).startsWith("복수거래");

  // 복수거래 매입의 계정별 금액을 분개장에서 찾는다. 매입매출장의 전표일자·번호가 분개장의 da_date·no_acct와 같다(2026-12-22 실제 확인).
  // 한 전표에 매입매출장과 상관없는 줄을 손으로 더해 둔 일이 많다. 자동으로 만들어진 줄은 no_exter2가 0이 아니다.
  // 적요는 "의제매입세액 원재료차감"처럼 바뀌어 짝을 찾는 데 쓸 수 없다. 합이 공급가액과 정확히 같을 때만 쓴다. [VAT-D04]
  const voucher = (date, no) => `${words(date)}|${Number(no)}`;
  function compoundSplits(rows, journal) {
    const label = (l) => `${l.name}(${l.code.endsWith("00") ? l.code.slice(0, 3) : l.code}) ${l.amount}`;
    const byAccount = (picked) => {
      const accounts = new Map();
      for (const l of picked) accounts.set(l.code, { ...l, amount: (accounts.get(l.code)?.amount ?? 0) + l.amount });
      return [...accounts.values()].filter((l) => l.amount !== 0);
    };
    const sum = (picked) => picked.reduce((s, l) => s + l.amount, 0);
    let lines = [];
    for (const r of journal) {
      const code = accountCode(r);
      if (!purchaseAccount(code)) continue;
      const amount = ledgerWon(r.mn_bungae1 || 0) - ledgerWon(r.mn_bungae2 || 0);
      if (amount) lines.push({ code, key: voucher(r.da_date, r.no_acct), name: words(r.nm_acctit).trim(), made: Number(r.no_exter2 || 0) !== 0, amount });
    }
    // 합이 맞는 묶음이 계정별로 한 가지뿐일 때만 돌려준다.
    const onlyPart = (all, supply) => {
      if (all.length > 12) return [];
      const hits = new Map();
      for (let bits = 1; bits < 1 << all.length; bits++) {
        const picked = all.filter((_, n) => bits & (1 << n));
        if (sum(picked) === supply) hits.set(byAccount(picked).map(label).join("\n"), picked);
      }
      return hits.size === 1 ? [...hits.values()][0] : [];
    };
    const splits = new Map();
    let solved = 0;
    for (const r of rows.filter(isCompound)) {
      const all = lines.filter((l) => l.key === voucher(r.da_date, r.no_acct));
      const supply = Number(r.mn_mnam);
      const made = all.filter((l) => l.made);
      const picked = [made, all].find((p) => p.length && sum(p) === supply) ?? onlyPart(all, supply);
      const parts = byAccount(picked);
      if (parts.length && parts.every((l) => l.name)) {
        splits.set(r, parts.map(label).join("\n"));
        lines = lines.filter((l) => !picked.includes(l));
        solved++;
      } else {
        const near = byAccount(all).map(label);
        splits.set(r, near.length ? `확인 필요: 분개장 금액이 공급가액과 맞지 않습니다. 후보 ${near.join(", ")}` : "확인 필요: 분개장에서 전표를 찾지 못했습니다.");
      }
    }
    return { splits, solved };
  }

  async function compoundJournal(keysOf, compound) {
    const journal = [];
    for (const date of [...new Set(compound.map((r) => words(r.da_date)))]) {
      const r = await wehago(keysOf(date), "/smarta/sabk0113/", { start_date: date, end_date: date }, true);
      journal.push(...list(r?.data, "분개장"));
    }
    return journal;
  }

  async function ledgerDirect(ctx) {
    const keys = companyKeys(null);
    ctx.status("회사 환경설정");
    const env = list(await wehago(keys, "/smarta/sabc0101/environ/common/", {}), "회사 환경설정");
    ctx.status("매입매출장");
    const search = async (own, from, to) => {
      const r = await wehago(own, "/smarta/sabk0116/tab_search/", {
        from_slip_date: from, dm_fndbegin: from, dm_fndend: to, trade_gubun: "0", ty_mth: "0", ty_mth2: "0",
        mth1: "1", detail_mth: "1", cd_notdedct: "0", mn_gubun: "0", cd_trades: "", yn_sum: "1", yn_sum_mon: "1",
        yn_sum_qt: "1", yn_sum_half: "1", yn_sum_total: "1", ty_ye_sa: "0", ty_jeonjasend: "-1", ty_paper: "-1",
        orderby: "1", tab: "0",
      }, true);
      return list(r?.result, "매입매출장");
    };
    const within = (date, term) => date.slice(0, 6) >= term.from.slice(0, 6) && date.slice(0, 6) <= term.to.slice(0, 6);
    // 거래 줄은 요청한 날짜 안이어야 한다. 합계 줄은 날짜 자리에 50·60 같은 값이 오므로 보지 않는다.
    const inside = (found, from, to) => {
      const day = (r) => words(r.da_date).replace(/\D/g, "");
      if (!found.every((r) => r.ty_col != null || (day(r) >= from && day(r) <= to))) throw new ApiError("조회기간 밖의 거래가 있습니다.");
    };
    let rows = await search(keys, ctx.from, ctx.to);
    inside(rows, ctx.from, ctx.to);
    const past = [];
    for (const term of fiscalTerms(ctx.open, Number(keys.gisu), ctx.from, ctx.to)) {
      // 과거데이터로 옮긴 기수도 합계 줄은 올 수 있다. 거래 줄이 있을 때만 받은 것으로 본다. [VAT-D02]
      if (rows.some((r) => r.ty_col == null && within(words(r.da_date), term))) continue;
      ctx.status(`${term.gisu}기 과거 자료 확인`);
      const own = { ...keys, gisu: term.gisu, oldview: "1" };
      const found = await search(own, term.from, term.to);
      if (!found.length) continue;
      if (!found.every((r) => r.ty_col != null || within(words(r.da_date), term))) throw new ApiError("조회기간 밖의 거래가 있습니다.");
      inside(found, term.from, term.to);
      past.push({ ...term, keys: own, rows: found });
      // 과거데이터로 받은 구분·달에 남은 0건짜리 합계 줄만 뺀다. 빈칸이나 못 읽은 값은 0이 아니다.
      const got = new Set(found.map((r) => words(r.ty_mth) + words(r.da_date).slice(0, 6)));
      rows = rows.filter((r) => !(emptyTotal(r) && within(words(r.da_date), term) && got.has(words(r.ty_mth) + words(r.da_date).slice(0, 6))));
    }
    if (past.length) {
      rows = [...past.flatMap((p) => p.rows), ...rows].map((r, i) => [r, i])
        .sort(([a, i], [b, j]) => words(a.da_date).slice(0, 6).localeCompare(words(b.da_date).slice(0, 6)) || i - j).map(([r]) => r);
    }
    const keysOf = (date) => past.find((p) => within(date, p))?.keys ?? keys;
    const totals = ledgerTotals(rows);
    const compound = rows.filter(isCompound);
    let splits = new Map(), split = null;
    if (compound.length) {
      ledgerGrid(rows, env); // 금액이 잘못된 자료면 분개장을 받기 전에 멈춘다.
      ctx.status("복수거래 계정 찾는 중");
      try {
        const result = compoundSplits(rows, await compoundJournal(keysOf, compound));
        splits = result.splits;
        const left = compound.length - result.solved;
        split = { ok: !left, text: `복수거래 매입 ${compound.length}건 중 ${result.solved}건을 분개장에서 찾아 계정별로 나눴습니다.` +
          (left ? ` ${left}건은 미분류로 두었습니다. 저장한 엑셀의 미분류 시트를 확인하세요.` : "") };
      } catch (e) {
        if (stopped || e.message === CHANGED) throw e;
        splits = new Map(compound.map((r) => [r, "확인 필요: 분개장을 받지 못했습니다."]));
        split = { ok: false, text: `복수거래 매입 ${compound.length}건을 분개장에서 찾지 못해 미분류로 두었습니다. (${e.message})` };
      }
    }
    const grid = ledgerGrid(rows, env, splits);
    const name = `${ctx.company}-매입매출장-${ctx.year}.xlsx`;
    await saveFile(`${ctx.folder}/${name}`, xlsx(grid), name, "");
    return { count: grid.length - 1, totals, split };
  }

  async function runVat(ui) {
    const m = VAT_TITLE.exec(document.title);
    const range = taxRange();
    if (!m || !range) throw new Error("위하고 업체 메인화면에서 눌러 주세요.");
    running = true;
    stopped = false;
    stopReason = DISCONNECTED;
    const ctx = { year: range.year, from: range.from, to: range.to, open: range.open, company: safe(m[2]), owner: m[2], status: ui.status, log: ui.log };
    ctx.folder = `Taxass 부가세자료/${ctx.company} ${ctx.year}`;
    try {
      ui.log(`${m[2].trim()} 매입매출장(${yearMonthDay(range.from)} ~ ${yearMonthDay(range.to)})을 위하고 서버에서 받습니다.`);
      let received;
      try {
        received = await ledgerDirect(ctx);
      } catch (e) {
        if (stopped) throw new Error(stopReason);
        throw e;
      }
      const { count, totals, split } = received;
      ui.log(`거래 ${count}건을 받았습니다.`);
      ui.log(totals.text, !totals.ok);
      if (split) ui.log(split.text, !split.ok);
      return { todo: [], trial: { state: totals.state, accounts: totals.months }, range: { from: range.from, to: range.to } };
    } finally {
      running = false;
      ui.status("끝");
    }
  }

  function accountCode(row) {
    const code = words(row.cd_acctit).trim();
    return /^\d{3}$/.test(code) ? code + "00" : code;
  }

  function ledgerWon(value) {
    if (!/^-?\d+$/.test(words(value).trim()) || !Number.isSafeInteger(Number(value))) {
      throw new ApiError("원장 금액을 정수 원 단위로 읽지 못했습니다.");
    }
    return Number(value);
  }

  function ledgerDate(raw) {
    const date = yearMonthDay(raw);
    if (!/^\d{8}$/.test(raw) || !Number.isFinite(Date.parse(date)) || new Date(date).toISOString().slice(0, 10) !== date) {
      throw new ApiError("기수 또는 전표 일자를 읽지 못했습니다.");
    }
    return date;
  }

  // 계정 목록은 GET에 405를 반환한다.
  const ledgerSearch = (from, to) => ({
    start_slip_date: from, end_slip_date: to, from_search_date: from, to_search_date: to,
    cd_details: "", gb_code: 0, gb_semok: 0, gubn_mon: 1, gubn_total: 1,
    gubn_balance: 0, balance_color: 0, require_return: 1, sort: 1,
    mn_gubun: 0, mn_start: 0, mn_end: "9999999999999999",
  });

  // bsflist_01(GET, ty_year=0 필수, 빈 인자면 500)은 잔액 있는 재무상태표 계정을 준다. mn_amt=잔액(=원장 전기이월),
  // tot=거래처별 이월 합계(=초기이월 인쇄 합계), cd_bjoh 0 외(12 받을어음, 13 지급어음, 15 차입금)는 초기이월 인쇄 gubun 1에
  // 줄이 없다.
  // 거래처별 이월을 하나도 넣지 않은 계정은 tot가 null로 온다.
  // tot와 원장 잔액이 다르면 Rust read_ledger가 차액을 ‘거래처 없음’ 한 줄로 둔다.
  // acctit_list에만 있는 계정은 그 기간 원장 자료가 있고 이월이 없는 계정이다.
  function ledgerAccount(r, opening) {
    const code = accountCode(r);
    const name = words(r.nm_acctit).trim();
    if (!/^\d{5}$/.test(code) || !name) throw new ApiError("계정 코드와 이름을 확인하세요.");
    const side = words(r.cd_bjoh).trim() || "0";
    const amount = !opening || r.tot === null ? 0 : ledgerWon(r.tot);
    const balance = opening ? ledgerWon(r.mn_amt) : 0;
    // sabk0107은 현금(10100) 거래를 싣지 않는다.
    const note = side !== "0" ? "어음·차입금 계정은 직접 받기에서 뺍니다." :
      code === "10100" ? "현금은 위하고 계정별원장에 거래가 나오지 않아 받지 않습니다." : "";
    return { code, name, amount, balance, selectable: !note, note };
  }

  async function probeLedger({ company, gisu, companyCode }) {
    const m = VAT_TITLE.exec(document.title);
    const range = fiscalRange();
    if (running || !m || !HOSTS.includes(location.origin)) throw Error(CHANGED);
    if (!range || range.from > range.to) throw new ApiError(STALE_PERIOD);
    ledgerDate(range.from);
    ledgerDate(range.to);
    let keys = companyKeys(null);
    if (flat(m[2]) !== flat(company || "") || !Number.isInteger(gisu) || gisu <= 0 || Number(keys.gisu) !== gisu ||
        (m[1].endsWith("기") && parseInt(m[1], 10) !== gisu)) {
      throw new ApiError("Taxass에서 선택한 업체·기수와 위하고 메인화면이 다릅니다.");
    }
    if (companyCode && companyCode !== keys.cno) throw new ApiError("위하고 업체코드가 입력한 코드와 다릅니다.");
    const token = { nonce: crypto.randomUUID(), href: location.href, title: document.title, range, keys };
    confirmed = token;
    stopped = false;
    const accounts = new Map();
    for (const oldview of ["0", "1"]) {
      if (accounts.size) break;
      token.keys = keys = { ...keys, oldview };
      for (const [path, opening] of [["/smarta/sabm0109/bsflist_01/", true], ["/smarta/sabk0107/acctit_list/", false]]) {
        const data = opening ? await wehago(keys, path, { ty_year: 0 }) :
          await wehago(keys, path, { ...ledgerSearch(range.from, range.to), cd_acctits: "" }, true);
        if (confirmed !== token || token.href !== location.href || token.title !== document.title) throw Error(CHANGED);
        const rows = list(opening ? data?.result ?? data : data?.data ?? data?.result, "계정 목록");
        for (const r of rows) {
          const account = ledgerAccount(r, opening);
          const known = accounts.get(account.code);
          if (known) {
            if (opening || flat(known.name) !== flat(account.name)) throw new ApiError("계정 코드가 중복되거나 이름이 다릅니다.");
            continue;
          }
          accounts.set(account.code, account);
        }
      }
    }
    if (!accounts.size) throw new ApiError("이 기수에 원장 자료가 있는 계정이 없습니다.");
    token.accounts = accounts;
    const sorted = [...accounts.values()].sort((a, b) => a.code.localeCompare(b.code));
    return { nonce: token.nonce, company: m[2].trim(), companyCode: keys.cno, gisu, year: Number(range.year), from: range.from, to: range.to, accounts: sorted };
  }

  // 원장 응답에는 건수·합계가 없어 빠진 줄을 원장만으로 알 수 없다. 합계잔액시산표(SACL0104, GET sacl0104/account/ div=1의
  // gubun 3 줄: cd_acctit, llp 차변잔액, rrp 대변잔액)의 계정별 기말 잔액을 원장 전기이월+증감과 맞춰 본다.
  // [LED-D01]
  function ledgerTrial(ledger, trial, codes) {
    const rows = list(trial?.main_rows, "합계잔액시산표").filter((r) => Number(r.gubun) === 3);
    const net = new Map(codes.map(c => [c, { closing: 0, name: c, known: true }]));
    for (const r of list(ledger?.tables?.DataTable, "계정별 원장")) {
      const a = net.get(accountCode(r));
      if (!a) continue;
      a.name = words(r.nm_acctit).trim() || a.name;
      const carry = !words(r.da_date).trim() && !words(r.cd_trade).trim() && flat(words(r.nm_remark)) === "전기이월";
      if (!carry && !words(r.da_date_all).trim()) continue;
      const change = ledgerWon(r.mn_bungae_cha || 0) - ledgerWon(r.mn_bungae_dae || 0);
      if (carry && Math.abs(change) !== Math.abs(ledgerWon(r.mn_balance))) a.known = false;
      a.closing += change;
    }
    const bad = [], unknown = [];
    for (const [code, a] of net) {
      const matches = rows.filter(x => accountCode(x) === code);
      if (!a.known || matches.length !== 1) {
        unknown.push(a.name);
        continue;
      }
      const { llp, rrp } = matches[0];
      if (llp == null && rrp == null) unknown.push(a.name);
      else if (ledgerWon(llp || 0) - ledgerWon(rrp || 0) !== a.closing) bad.push(a.name);
    }
    const notes = [];
    if (bad.length) notes.push(`위하고 합계잔액시산표의 기말 잔액과 받은 원장이 다른 계정이 있습니다. 차변·대변과 누락 여부를 확인하세요: ${bad.join(", ")}`);
    if (unknown.length) notes.push(`시산표의 계정 줄 또는 잔액 방향을 특정할 수 없어 대조하지 못했습니다: ${unknown.join(", ")}`);
    if (!notes.length) notes.push(`위하고 합계잔액시산표와 받은 원장의 기말 잔액이 ${codes.length}개 계정 모두 같습니다.`);
    return { notes, trial: { state: bad.length ? "differs" : unknown.length ? "unchecked" : "match", accounts: codes.length } };
  }

  function ledgerBooks(ledger, opening, codes, { range, accounts, keys }, company) {
    const { from, to, year } = range;
    const owner = (v) => flat(words(v).replace(/^\s*회사명\s*:/, "")) === flat(company);
    if (!owner(ledger?.parameter?.["@@CO_NM"]) || !owner(opening?.parameter?.["@@NM_COMP"])) {
      throw new ApiError("인쇄 자료의 업체명이 위하고 메인화면과 다릅니다.");
    }
    const dot = (d) => `${d.slice(0, 4)}.${d.slice(4, 6)}.${d.slice(6)}`;
    if (words(ledger.parameter["@@DA_DATE"]).replace(/\s/g, "") !== `${dot(from)}~${dot(to)}`) {
      throw new ApiError("원장 인쇄 자료의 조회기간이 요청한 기수 기간과 다릅니다.");
    }
    // 값 앞에 이름표가 붙어 온다.
    const yyyy = /(\d{4})\s*년?\s*$/.exec(words(opening.parameter["@@YYYY"]))?.[1];
    if (yyyy !== year && yyyy !== to.slice(0, 4)) throw new ApiError("초기이월 연도가 기수와 다릅니다.");
    const rows = list(ledger?.tables?.DataTable, "계정별 원장");
    // 고른 계정에 거래처별 이월이 하나도 없으면 위하고가 aaa 표를 보내지 않는다. 이월 합계가 있는 계정이 섞이면 누락이다.
    const noCarry = opening?.tables?.aaa == null && codes.every(c => accounts.get(c).amount === 0);
    const balances = noCarry ? [] : list(opening?.tables?.aaa, "거래처별 초기이월");
    const account = (r) => {
      const code = accountCode(r);
      if (!codes.includes(code) || !words(r.nm_acctit).trim()) throw new ApiError("선택하지 않았거나 이름이 없는 계정입니다.");
      return code;
    };
    const term = `${ledgerDate(from)} ~ ${ledgerDate(to)}`;
    const scopeFields = ["Taxass 원장 v1", "업체코드 : " + keys.cno, "기수 : " + keys.gisu, "회계기간 : " + term];
    const book = [["계정별 원장", ...scopeFields], ["조회기간 : " + term], ["회사명 : " + company]];
    const seen = new Set(), carryByCode = new Map(), openingByCode = new Map();
    let previous;
    for (const r of rows) {
      const code = account(r);
      if (code !== previous) {
        if (seen.has(code)) throw new ApiError("원장의 계정 구간이 중복됩니다.");
        previous = code;
        const label = code.endsWith("00") ? code.slice(0, 3) : code;
        book.push([`계정과목 : [${label}]${r.nm_acctit}`], ["날짜", "적요", "코드", "거래처", "차변", "대변", "잔액"]);
      }
      const memo = words(r.nm_remark);
      const caption = flat(memo);
      const summary = !words(r.da_date).trim() && !words(r.cd_trade).trim();
      const total = summary && /^\[(월계|누계)\]$/.test(caption);
      let date = "";
      if (!total && !(summary && caption === "전기이월")) {
        const raw = words(r.da_date_all);
        date = ledgerDate(raw);
        if (raw < from || raw > to) throw new ApiError("조회기간 밖의 전표가 있습니다.");
      }
      if (summary && caption === "전기이월") carryByCode.set(code, ledgerWon(r.mn_balance));
      if (!total) seen.add(code);
      book.push([date, memo, date ? words(r.cd_trade) : "", date ? words(r.nm_trade) : "",
        ledgerWon(r.mn_bungae_cha || 0), ledgerWon(r.mn_bungae_dae || 0), total ? "" : ledgerWon(r.mn_balance)]);
    }
    const carry = [["거래처별 초기이월", ...scopeFields], ["회사명 : " + company, "년도 : " + yyyy],
      ["코드", "거래처명", "코드", "계정과목", "금액"]];
    const opened = new Set();
    for (const r of balances) {
      const code = account(r);
      if (!words(r.cd_refer).trim()) throw new ApiError("초기이월에 거래처 코드가 없습니다.");
      opened.add(code);
      openingByCode.set(code, (openingByCode.get(code) || 0) + ledgerWon(r.mn_bsftype));
      carry.push([words(r.cd_refer), words(r.nm_trade), code, words(r.nm_acctit), ledgerWon(r.mn_bsftype)]);
    }
    const missing = codes.filter(c => !seen.has(c) || (accounts.get(c).amount !== 0 && !opened.has(c)));
    if (missing.length) {
      throw new ApiError(`원장 또는 초기이월이 누락됐습니다. 계정 ${missing.join(", ")}. 0건으로 보지 않았습니다. 해당 계정을 확인하거나 나머지만 골라 다시 받으세요.`);
    }
    const changed = codes.filter(c => accounts.get(c).amount !== (openingByCode.get(c) || 0) ||
      accounts.get(c).balance !== (carryByCode.get(c) || 0));
    if (changed.length) throw new ApiError(`계정 선택 때와 이월 잔액이 다릅니다. 계정 목록을 다시 확인하세요: ${changed.join(", ")}`);
    return [xlsx(book), xlsx(carry)];
  }

  async function runLedger(ui) {
    running = true;
    stopped = false;
    stopReason = DISCONNECTED;
    try {
      const { keys, range } = scope.ledger;
      const { from, to } = range;
      const cd_acctits = scope.codes.join(",");
      ui.status("계정별 원장 조회 중");
      const ledger = await wehago(keys, "/smarta/sabk0107/print/", { ...ledgerSearch(from, to), cd_acctits }, true);
      ui.status("거래처별 초기이월 조회 중");
      const opening = await wehago(keys, "/smarta/sabm0109/print_01/", {
        sDate: from, eDate: to, p_vat_sDate: from, p_vat_eDate: to, ty_year: 0, gubun: 1, cd_acctits,
      }, true);
      ui.status("합계잔액시산표 조회 중");
      let notes, trial;
      try {
        const sheet = await wehago(keys, "/smarta/sacl0104/account/", {
          div: 1, ac_start_date: from, search_date: to, yn_private: 1, yn_netamount: 1,
        });
        ({ notes, trial } = ledgerTrial(ledger, sheet, scope.codes));
      } catch (e) {
        if (e.message === CHANGED) throw e;
        notes = [`위하고 합계잔액시산표를 받지 못해 원장이 빠짐없는지 대조하지 못했습니다. (${e.message})`];
        trial = { state: "unchecked", accounts: scope.codes.length };
      }
      front();
      const books = ledgerBooks(ledger, opening, scope.codes, scope.ledger, scope.company);
      const company = safe(scope.company);
      const folder = `Taxass 거래처원장/${company} ${from}-${to}/${scope.nonce.slice(0, 12)}`;
      ui.status("엑셀 저장 중");
      for (const [i, kind] of ["계정별원장", "거래처별초기이월"].entries()) {
        const name = `${company}-${kind}-${from}-${to}.xlsx`;
        await saveFile(`${folder}/${name}`, books[i], name, "");
      }
      ui.log(`${scope.codes.length}개 계정의 두 파일을 받았습니다.`);
      for (const note of notes) ui.log(note, trial.state !== "match");
      return { todo: [], notes, trial };
    } finally {
      running = false;
      ui.status("끝");
    }
  }

  // 급여 표와 맞춰 볼 예수금·가지급금·미수금 원장. 전년도 1월 1일이 든 기수의 첫날부터 기수마다 따로 받는다. [PAY-D22]
  // 전표는 날짜로 와서 여러 기수가 한 번에 오지만, 전기이월은 요청한 gisu의 것이 온다. 위하고가 과거데이터로 옮긴 기수는
  // oldview=0이면 오류 없이 빈 표가 오고 oldview=1과 그 gisu로 물어야 온다(그때는 그 기수만 온다). 2026-12-28 확인.
  // 가지급금은 업체에 따라 134나 137이고, 남은 번호는 다른 계정일 수 있어 이름도 본다(사용자 2026-12-29).
  const TAX_ACCOUNTS = ["25400", "13400", "13700", "12000"];
  const taxAccount = (r) => !["13400", "13700"].includes(accountCode(r)) || flat(words(r.nm_acctit)).includes("가지급금");
  function taxPeriod(range, calendar) {
    const start = range.from.slice(4);
    return { from: `${calendar - (start === "0101" ? 1 : 2)}${start}`, to: `${calendar}1231` };
  }
  async function taxTable(keys, from, to) {
    const book = await wehago(keys, "/smarta/sabk0107/print/", { ...ledgerSearch(from, to), cd_acctits: TAX_ACCOUNTS.join(",") }, true);
    const dot = (d) => `${d.slice(0, 4)}.${d.slice(4, 6)}.${d.slice(6)}`;
    if (words(book?.parameter?.["@@DA_DATE"]).replace(/\s/g, "") !== `${dot(from)}~${dot(to)}`) {
      throw new ApiError("원장 자료의 조회기간이 요청한 기간과 다릅니다.");
    }
    // 세 계정에 전표가 하나도 없으면 표 자체가 오지 않는다.
    const table = book?.tables?.DataTable;
    const all = table == null ? [] : list(table, "계정별 원장");
    if (all.length && flat(words(book.parameter["@@CO_NM"]).replace(/^\s*회사명\s*:/, "")) !== flat(scope.company)) {
      throw new ApiError("원장 자료의 업체명이 위하고 메인화면과 다릅니다.");
    }
    if (all.some((r) => !TAX_ACCOUNTS.includes(accountCode(r)))) throw new ApiError("요청하지 않은 계정이 원장에 있습니다.");
    return { book, all: all.filter(taxAccount) };
  }
  async function runTax(ui) {
    running = true;
    stopped = false;
    stopReason = DISCONNECTED;
    try {
      const { keys, range, gisu } = scope.vatTab;
      const { from, to } = taxPeriod(range, scope.calendar);
      const lines = [];
      // 가지급금·미수금 기초잔액: 자료가 있는 첫 기수의 이월. 전표가 받은 기간보다 앞에 있는 환급은 여기에 있어야 한다. 줄이 없으면 0이다.
      let opening = null;
      let verified = true;
      for (const term of fiscalTerms(range, gisu, from, to)) {
        ui.status(`${term.gisu}기 원장 조회 중`);
        let own = { ...keys, gisu: term.gisu };
        let { book, all } = await taxTable(own, term.from, term.to);
        if (!all.length) {
          own = { ...own, oldview: "1" };
          ({ book, all } = await taxTable(own, term.from, term.to));
        }
        if (!all.length) continue;
        let carry = 0;
        for (const r of all) {
          const code = accountCode(r);
          const date = words(r.da_date_all).trim();
          const [debit, credit] = [ledgerWon(r.mn_bungae_cha || 0), ledgerWon(r.mn_bungae_dae || 0)];
          if (!date) {
            if (code !== TAX_ACCOUNTS[0] && flat(words(r.nm_remark)) === "전기이월") carry += debit - credit;
            continue;
          }
          ledgerDate(date);
          if (date < term.from || date > term.to) throw new ApiError("조회기간 밖의 전표가 있습니다.");
          lines.push([code, date, words(r.nm_remark), debit, credit]);
        }
        opening ??= carry;
        ui.status(`${term.gisu}기 원장 합계 확인 중`);
        try {
          const sheet = await wehago(own, "/smarta/sacl0104/account/", {
            div: 1, ac_start_date: term.from, search_date: term.to, yn_private: 1, yn_netamount: 1,
          });
          if (ledgerTrial(book, sheet, [...new Set(all.map(accountCode))]).trial.state !== "match") verified = false;
        } catch (e) {
          if (e.message === CHANGED) throw e;
          verified = false;
        }
      }
      opening ??= 0;
      front();
      await tell({ type: "taxBook", from, to, gisu, start: range.from, verified, opening, lines });
      ui.log(`원장 ${lines.length}줄을 받았습니다.`);
      return { todo: [] };
    } finally {
      running = false;
      ui.status("끝");
    }
  }

  // ---------- 신고서 대조용 신고서 조회 [PAY-D25] ----------
  // 저장·마감·삭제가 같은 주소의 PUT·POST·DELETE이므로 GET만 쓴다. 저장된 신고서만 목록에 온다.
  // 본표 주소는 저장된 신고서가 없어도 급여로 새로 계산한 값을 주므로, 목록에 있는 것만 묻고 총합계를 목록과 맞춘다(2026-12-28 확인).
  async function payReturns(ui) {
    const base = companyKeys(scope.year);
    const ty_report = words((await wehago(base, "/smarta/common/com/tyrpt/", {}))?.ty_report);
    const found = new Map();
    for (const year of [scope.calendar, scope.calendar + 1]) {
      ui.status(`${year}년 신고서 목록 조회 중`);
      for (const oldview of ["0", "1"]) {
        const keys = { ...base, ym_insa: String(year), oldview };
        const rows = list(await wehago(keys, "/smarta/swta0101/sglist/", { ty_gijun: "1" }), "신고서 목록");
        let hit = false;
        for (const r of rows) {
          const [from, to, payFrom, payTo] = ["ym_rvrsfrom", "ym_rvrsto", "ym_payfrom", "ym_payto"].map((k) => words(r[k]));
          const [report, count] = [words(r.fg_report), Number(r.cnt_chasu || 1)];
          if (![from, to, payFrom, payTo].every((m) => /^\d{6}$/.test(m)) || !/^[0-3]$/.test(report) || !(count > 0)) {
            throw new ApiError("신고서 목록의 모양이 예전과 다릅니다.");
          }
          // 매월신고도 지급월이 두 달에 걸칠 수 있다(2월 귀속 연말정산을 2~3월에 지급). 반기는 귀속이 여러 달이거나 지급이 석 달 이상이다. [PAY-D28]
          const nth = (ym) => Number(ym.slice(0, 4)) * 12 + Number(ym.slice(4));
          const half = from !== to || nth(payTo) - nth(payFrom) > 1;
          if (Number((half ? payTo : from).slice(0, 4)) !== scope.calendar) continue;
          hit = true;
          const key = [from, payFrom, payTo, report, count].join();
          if (!found.has(key)) found.set(key, { r, keys, from, to, payFrom, payTo, report, count, half });
        }
        // 현재 목록에 다른 해 신고서만 있어도 찾는 해의 신고서는 과거 목록에 있을 수 있다. 같은 해가 두 목록에 나뉜 경우는 본 적이 없다. [PAY-D25]
        if (hit) break;
      }
    }
    const returns = [];
    for (const { r, keys, from, to, payFrom, payTo, report, count, half } of found.values()) {
      ui.status(`신고서 ${returns.length + 1}/${found.size} 조회 중`);
      const sheet = await wehago(keys, "/smarta/swta0101/", {
        ym_rvrsfrom: from, ym_rvrsto: to, ym_payfrom: payFrom, ym_payto: payTo, fg_report: report, cnt_chasu: count, ty_report, is_ai: "0", gubun: "",
      });
      // 수정신고서는 당초(mod_gu 1)와 정정(0) 줄이 함께 온다.
      const lines = list(sheet?.grp1, "신고서").filter((x) => words(x.mod_gu) === "0");
      const when = `${payTo.slice(0, 4)}년 ${Number(payTo.slice(4))}월 지급분 신고서`;
      const codes = lines.map((x) => words(x.cd_srctax)).filter((c) => /^A\d\d$/.test(c));
      const twice = codes.find((c, i) => codes.indexOf(c) !== i);
      if (twice) throw new ApiError(`${when}에 ${twice} 줄이 두 번 있습니다. 위하고에서 신고서를 확인하세요.`);
      // 위하고는 0원을 숫자 0으로 보낸다(2026-12-29 확인). 목록과 A99의 금액이 없거나 null·빈칸이면 0원으로 보지 않는다. 상세 줄의 빈칸은 정상이다.
      const whole = lines.find((x) => words(x.cd_srctax) === "A99");
      const unread = (v) => v === undefined || words(v).trim() === "";
      for (const k of ["am_totincom", "am_incomrtntax"]) {
        if (unread(r[k]) || (whole && unread(whole[k]))) throw new ApiError(`${when}의 총합계 금액을 확인할 수 없습니다. 위하고에서 신고서를 확인하세요.`);
      }
      const rows = lines.map((x) => [words(x.cd_srctax), ...["num_incompay", "am_totincom", "am_incomrtntax"].map((k) => ledgerWon(x[k] || 0))]);
      const total = rows.find((x) => x[0] === "A99");
      if (!total || total[2] !== ledgerWon(r.am_totincom || 0) || total[3] !== ledgerWon(r.am_incomrtntax || 0)) {
        throw new ApiError(`${when}의 총합계가 목록과 다릅니다. 위하고에서 신고서를 다시 저장한 뒤 가져오세요.`);
      }
      returns.push({ earned: from, paid: payTo, half, report: Number(report), count, rows });
    }
    return returns;
  }
  // 위하고는 신고기간의 일자를 00으로 보내기도 한다. 그때는 달만, 일자가 적혔으면 그날까지 같아야 한다. [VAT-D06]
  const filedOn = (raw, day) => {
    const date = words(raw).replace(/\D/g, "");
    return date === day || date === day.slice(0, 6) || date === day.slice(0, 6) + "00";
  };
  async function vatReturns(ui) {
    const { from, to } = scope;
    const base = companyKeys(null);
    const terms = fiscalTerms(fiscalRange(), Number(base.gisu), from, to);
    const returns = new Map();
    for (const oldview of ["0", "1"]) {
      for (const { gisu } of terms) {
        const keys = { ...base, gisu, oldview };
        // 0은 정기(ty_rpt 1), 1부터는 수정 차수(ty_rpt 3)다.
        for (let count = 0; count < 30; count++) {
          ui.status(count ? `수정 ${count}차 신고서 확인 중` : "정기 신고서 확인 중");
          const type = count ? "3" : "1";
          const ask = {
            is_op: "F", da_fndbegin: from.slice(0, 6), da_fndend: to.slice(0, 6), ty_rpt: type, ty_united: "1", ty_simple: "1",
            no_count: count, ty_rpt_change: "0", da_fndbegin_ymd: from, da_fndend_ymd: to,
          };
          if (!list(await wehago(keys, "/smarta/savf0101/vatrpt_exists/", ask), "신고서 목록").length) {
            if (count) break;
            continue;
          }
          if (returns.has(count)) continue;
          const sheet = await wehago(keys, "/smarta/savf0101/vatrpt/", ask);
          const rows = list(sheet?.div_1, "신고서");
          if (!rows.length || !rows.every((r) => words(r.ty_rpt) === type && Number(r.no_count) === count &&
              filedOn(r.da_fndbegin, from) && filedOn(r.da_fndend, to))) {
            throw new ApiError("받은 신고서의 기간이나 차수가 요청과 다릅니다.");
          }
          const cells = {};
          for (const r of rows) {
            const [cell, value] = [words(r.no_cell), words(r.str_save).trim()];
            if (Object.hasOwn(cells, cell) && cells[cell] !== value) throw new ApiError(`받은 신고서의 같은 칸(${cell})에 서로 다른 값이 있습니다.`);
            cells[cell] = value;
          }
          const late = list(sheet.div_100_101_102_103, "신고서").some((r) => Number(r.no_div) === 100 && Number(r.no_cell) === 1001 && words(r.str_save) === "4");
          returns.set(count, { count, late, cells });
        }
      }
      if (returns.size) break;
    }
    return [...returns.values()].sort((a, b) => a.count - b.count);
  }
  async function runReturns(ui) {
    running = true;
    stopped = false;
    stopReason = DISCONNECTED;
    try {
      const returns = await (scope.vat ? vatReturns : payReturns)(ui);
      front();
      await tell({ type: "returns", returns });
      ui.log(`신고서 ${returns.length}개를 읽었습니다.`);
      return { todo: [] };
    } finally {
      running = false;
      ui.status("끝");
    }
  }

  // ---------- 진행 창(받는 동안 이 탭에 띄운다) ----------
  function makePanel(heading = "Taxass 급여 받기") {
    const box = document.createElement("div");
    box.id = "taxass-payroll";
    box.style.cssText =
      "position:fixed;right:16px;bottom:16px;z-index:2147483647;width:300px;background:#fff;border:1px solid #2656c5;" +
      "border-radius:8px;padding:10px 12px;font:13px 'Malgun Gothic',sans-serif;color:#222;box-shadow:0 2px 10px rgba(0,0,0,.2)";
    const head = document.createElement("div");
    head.style.cssText = "display:flex;align-items:center;margin-bottom:6px";
    const title = document.createElement("span");
    title.textContent = heading;
    title.style.cssText = "font-weight:bold;color:#2656c5;flex:1";
    const state = document.createElement("span");
    state.style.cssText = "font-size:12px;color:#2656c5;margin-right:6px";
    const close = document.createElement("button");
    close.textContent = "×";
    close.title = "닫기";
    close.style.cssText = "border:0;background:none;font-size:16px;cursor:pointer;color:#888;padding:0 2px";
    close.addEventListener("click", () => {
      if (!running) box.remove();
    });
    head.append(title, state, close);
    const log = document.createElement("div");
    log.style.cssText = "max-height:220px;overflow:auto;font-size:12px;white-space:pre-wrap";
    box.append(head, log);
    document.body.append(box);
    return {
      // 다 받으면 앱에도 같은 기록이 있으므로 잠시 보여 준 뒤 닫는다. 손으로 할 일이 남으면 닫지 않는다.
      done: () => setTimeout(() => { if (!running) box.remove(); }, 5000),
      status: (t) => (state.textContent = t),
      log: (t, bad) => {
        const line = document.createElement("div");
        line.textContent = t;
        if (bad) line.style.cssText = "color:#c0392b;font-weight:bold";
        log.append(line);
        log.scrollTop = log.scrollHeight;
      },
    };
  }

  if (!EXT) {
    // 확장 없이 페이지에 붙여 시험할 때 쓰는 입구
    window.__taxassPayrollRun = (ui) => run(ui);
    return;
  }

  // 받는 동안 진행을 이 탭의 창과 Taxass(배경 스크립트를 거쳐)에 함께 알린다.
  function start({ prior, priorDaily, settlement, nextMonth, kinds, target, nonce }, job = run, heading = undefined) {
    const old = document.getElementById("taxass-payroll");
    if (old) old.remove();
    const panel = makePanel(heading);
    const inform = (msg) => tell(msg).catch(() => {});
    const ui = {
      status: (t) => {
        panel.status(t);
        inform({ type: "status", text: t });
      },
      log: (t, bad) => {
        panel.log(t, bad);
        inform({ type: "log", text: t, bad: !!bad });
      },
      // 앱의 월별 표에 보일 진행. month 0은 연간 자료다.
      progress: (kind, month, state) => inform({ type: "progress", kind, month, state }),
      prior: () => prior,
      priorDaily: () => priorDaily,
      settlement: () => settlement,
      nextMonth: () => nextMonth,
      kinds: () => kinds,
      target: () => target,
    };
    job(ui).then(
      (r) => {
        inform({ type: "finished", ...r });
        if (!r.todo.length) panel.done?.();
      },
      (e) => {
        ui.log(`멈춤 - ${e.message}`, true);
        if (e.message === CHANGED) inform({ type: "siteChanged" });
        else inform({ type: "finished", todo: ["전체"] });
      },
    ).finally(() => { if (scope?.nonce === nonce) scope = null; });
  }

  window.addEventListener("pagehide", () => {
    confirmed = null;
    if (running) {
      stopped = true;
      stopReason = CHANGED;
      waiter?.resolve({ error: CHANGED });
      tell({ type: "leaving" }).catch(() => {});
    }
  });
  chrome.runtime.onMessage.addListener((msg, _sender, reply) => {
    if (!msg) return;
    if (msg.type === "stop" && (!scope || scope.nonce === msg.nonce)) {
      stopped = true;
      stopReason = msg.message || DISCONNECTED;
      waiter?.resolve({ error: stopReason });
      reply({ ok: true });
    } else if (msg.type === "downloaded" && waiter && waiter.token === msg.token) {
      waiter.resolve(msg);
    } else if (msg.type === "ping") {
      reply({ ok: true, nonce: scope?.nonce });
    } else if (msg.type === "probe") {
      // DOM 변경·클릭·업체 정보 저장 없이 현재 문서만 확인한다.
      const m = MAIN_TITLE.exec(document.title);
      if (running || !m || !m[2].trim() || !HOSTS.includes(location.origin)) {
        confirmed = null;
        return reply({ ok: false });
      }
      const nonce = crypto.randomUUID();
      confirmed = { nonce, href: location.href, title: document.title };
      reply({ nonce, year: Number(m[1]), company: m[2].trim(), companyCode: shownCode() });
    } else if (msg.type === "probeLedger") {
      probeLedger(msg).then(reply, (e) => reply({ error: e.message }));
      return true;
    } else if (msg.type === "runLedger") {
      const token = confirmed;
      confirmed = null;
      if (running || !token?.accounts || Number(token.keys.gisu) !== msg.gisu || token.nonce !== msg.nonce || token.href !== location.href ||
          token.title !== document.title || Number(token.range.year) !== msg.year ||
          VAT_TITLE.exec(document.title)?.[2].trim() !== msg.company) return reply({ started: false, error: CHANGED });
      if (!Array.isArray(msg.codes) || !msg.codes.length || new Set(msg.codes).size !== msg.codes.length ||
          !msg.codes.every(c => token.accounts.get(c)?.selectable)) return reply({ started: false, error: "대조할 계정을 다시 선택하세요." });
      scope = { ...msg, vat: true, ledger: token };
      start(scope, runLedger, "Taxass 거래처원장 받기");
      reply({ started: true });
    } else if (msg.type === "probeTax") {
      confirmed = null;
      const m = VAT_TITLE.exec(document.title);
      const range = fiscalRange();
      if (running || !m || !/^\d+기$/.test(m[1]) || !HOSTS.includes(location.origin)) {
        return reply({ error: "위하고 회계 메인화면(기수 표시)을 열어 주세요." });
      }
      if (!range) return reply({ error: STALE_PERIOD });
      try {
        confirmed = { nonce: crypto.randomUUID(), href: location.href, title: document.title, range, gisu: parseInt(m[1], 10), keys: companyKeys(null) };
      } catch (e) {
        return reply({ error: e.message });
      }
      reply({ nonce: confirmed.nonce, year: Number(range.year), company: m[2].trim(), companyCode: shownCode() });
    } else if (msg.type === "runTax") {
      const token = confirmed;
      confirmed = null;
      if (running) return reply({ started: false, error: "이미 받는 중입니다." });
      if (!token?.keys || token.accounts || token.nonce !== msg.nonce || token.href !== location.href ||
          token.title !== document.title || Number(token.range.year) !== msg.year ||
          VAT_TITLE.exec(document.title)?.[2].trim() !== msg.company || !Number.isInteger(msg.calendar)) {
        return reply({ started: false, error: CHANGED });
      }
      scope = { ...msg, vat: true, vatTab: token };
      start(scope, runTax, "Taxass 원장 받기");
      reply({ started: true });
    } else if (msg.type === "probeVat") {
      const m = VAT_TITLE.exec(document.title);
      const range = taxRange();
      if (m && !/^\d+기$/.test(m[1])) {
        confirmed = null;
        return reply({ error: "위하고 회계 메인화면(기수 표시)을 열어 주세요." });
      }
      if (m && !range && /^\d+기$/.test(m[1]) ) {
        confirmed = null;
        return reply({ error: STALE_PERIOD });
      }
      if (running || !m || !m[2].trim() || !range || !HOSTS.includes(location.origin)) {
        confirmed = null;
        return reply({ ok: false });
      }
      const nonce = crypto.randomUUID();
      confirmed = { nonce, href: location.href, title: document.title };
      reply({ nonce, year: Number(range.year), company: m[2].trim(), companyCode: shownCode() });
    } else if (msg.type === "runVat" || msg.type === "runVatReturns") {
      const token = confirmed;
      confirmed = null;
      const m = VAT_TITLE.exec(document.title);
      const range = taxRange();
      if (running) return reply({ started: false, error: "이미 받는 중입니다." });
      if (!token || token.nonce !== msg.nonce || token.href !== location.href || token.title !== document.title ||
          !m || !range || Number(range.year) !== msg.year || m[2].trim() !== msg.company) {
        return reply({ started: false, error: CHANGED });
      }
      const returns = msg.type === "runVatReturns";
      if (returns && !(/^\d{8}$/.test(msg.from) && /^\d{8}$/.test(msg.to) && msg.from < msg.to)) {
        return reply({ started: false, error: "신고기간을 확인해 주세요." });
      }
      scope = { ...msg, vat: true, vatTab: token };
      if (returns) start(scope, runReturns, "Taxass 신고서 가져오기");
      else start(scope, runVat, "Taxass 부가세 받기");
      reply({ started: true });
    } else if (msg.type === "runScoped" || msg.type === "runPayReturns") {
      const token = confirmed;
      confirmed = null;
      const m = MAIN_TITLE.exec(document.title);
      if (running) return reply({ started: false, error: "이미 받는 중입니다." });
      if (!token || token.nonce !== msg.nonce || token.href !== location.href || token.title !== document.title ||
          !m || +m[1] !== msg.year || m[2].trim() !== msg.company) {
        return reply({ started: false, error: CHANGED });
      }
      if (msg.type === "runPayReturns") {
        if (!Number.isInteger(msg.calendar)) return reply({ started: false, error: "장부의 연도를 확인해 주세요." });
        scope = msg;
        start(scope, runReturns, "Taxass 신고서 가져오기");
        return reply({ started: true });
      }
      if (!Array.isArray(msg.months) || !msg.months.every((n) => Number.isInteger(n) && n >= (msg.prior ? 0 : 1) && n <= 12) ||
          new Set(msg.months).size !== msg.months.length || !Array.isArray(msg.kinds) ||
          !chosenSteps(msg.kinds, msg.months).length) {
        return reply({ started: false, error: "받을 자료와 급여 귀속월을 확인해 주세요." });
      }
      if (msg.target !== undefined && !/^\d{4}$/.test(String(msg.target))) {
        return reply({ started: false, error: "받을 연도를 확인해 주세요." });
      }
      scope = msg;
      start(msg);
      reply({ started: true });
    }
  });
})();
