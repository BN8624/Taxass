// 제로페이 페이지 안에서 실행되어 로그인 상태 확인, 로그인, 기간 조회, 결과 확인, 엑셀 다운로드를 하는 스크립트
(() => {
  if (window.top !== window || !["https://www.zeropay.or.kr", "https://zeropay.or.kr"].includes(location.origin)) return;

  const q = (selector, root = document) => [...root.querySelectorAll(selector)];
  const visible = (el) => el && el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden";
  const normalize = (text) => (text ?? "").replace(/\s+/g, "").trim();
  const text = (el) => normalize(el?.innerText || el?.value || el?.textContent);
  const buttons = (root = document) => q("button,a,input[type=button],input[type=submit],[role=button]", root).filter(visible);
  const business = () => document.getElementById("iptBizNo");
  const password = () => document.getElementById("iptPassWord");
  const loginButton = () => document.getElementById("btnLogin");
  const securedInput = () => {
    try { return Boolean(password()?.readOnly || window.zt?.isEncActive?.("iptPassWord")); }
    catch { return true; }
  };
  const capture = (event) => {
    if (!CAPTURE_KEY || !event.isTrusted || location.pathname !== "/UI_HP_005.act" || securedInput()) return;
    if (!visible(business()) || !visible(password())) return;
    const id = business().value.replace(/[^0-9]/g, "");
    const value = password().value;
    const role = document.querySelector("input[name=iptRadio]:checked")?.value;
    if (id.length === 10 && value && role) {
      window.ipc.postMessage(JSON.stringify({ key: CAPTURE_KEY, id, password: value, role }));
    }
  };
  document.addEventListener("click", (event) => {
    if (event.target.closest?.("#btnLogin")) capture(event);
  }, true);
  document.addEventListener("keyup", (event) => {
    if (event.key === "Enter" && event.target === password()) capture(event);
  }, true);

  function access() {
    if (document.readyState === "loading" || (window.jQuery && !window.jQuery.isReady)) return "loading";
    if (location.pathname === "/UI_HP_002_03_01.act" && !visible(business())) return "report";
    if (q("a").some((button) => visible(button) && text(button) === "로그아웃"
      && button.getAttribute("href")?.includes("_logOut.logout"))) return "signed";
    if (visible(business()) && visible(password()) && visible(loginButton())) return "login";
    return "unknown";
  }

  function signIn(login) {
    if (access() !== "login") return "pending";
    if (securedInput()) return "manual";
    const role = q("input[name=iptRadio]").find((el) => el.value === login.role);
    if (!role) return "manual";
    if (!role.checked) role.click();
    setValue(business(), login.id);
    setValue(password(), login.password);
    loginButton().click();
    return "submitted";
  }

  function setValue(el, value) {
    el.value = value;
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  }

  const optionsOf = (select) => [...select.options].filter((opt) => !opt.disabled && opt.value
    && !/^(전체|선택|전체가맹점|전체매장|가맹점선택|매장선택)$/.test(text(opt)));
  const selectedOption = (el) => {
    if (!visible(el)) return null;
    const choices = optionsOf(el).filter(opt => opt.value === el.value);
    return choices.length === 1 ? choices[0] : null;
  };
  function currentStore() {
    if (access() !== "report" || window.jQuery?.active > 0) return "pending";
    const biz = selectedOption(document.getElementById("biz_no")), shop = selectedOption(document.getElementById("aflt_nm"));
    if (!biz || !shop) return "pending";
    return JSON.stringify({key:{business:biz.value, store:shop.value},
      businessLabel:(biz.innerText || biz.textContent || "").trim(), storeLabel:(shop.innerText || shop.textContent || "").trim()});
  }
  const same = (a,b) => a && b && Boolean(a.business && a.store) && a.business === b.business && a.store === b.store;
  const selected = () => { try {return JSON.parse(currentStore());} catch {return null;} };
  let offer = null;
  // [ZERO-D03] 이 로그인의 사업장과 매장이 하나씩뿐이면 고를 것이 없으므로 묻지 않고 연결한다.
  // 목록을 못 읽거나 답이 늦으면 추측하지 않고 묻는다.
  let sole = null;
  async function soleStore() {
    const businesses = await businessList();
    if (businesses.length !== 1) return "choose";
    const stores = await storeList(businesses[0]);
    return stores.length === 1 ? "bound:" + JSON.stringify({ business: businesses[0], store: stores[0] }) : "choose";
  }
  // 사업장만 하나이면 그것은 미리 골라 둔다. 여럿 가운데 고르는 것은 사용자다.
  function preselect(picked) {
    if (window.jQuery?.active > 0) return;
    const businessSelect = document.getElementById("biz_no"), storeSelect = document.getElementById("aflt_nm");
    for (const [el, mark] of [[businessSelect, "business"], [storeSelect, "store:" + businessSelect?.value]]) {
      if (!visible(el)) return;
      if (el.value) continue;
      const choices = optionsOf(el);
      if (choices.length !== 1 || picked.has(mark)) return;
      picked.add(mark);
      setValue(el, choices[0].value);
      if (window.jQuery?.active > 0) return;
    }
  }
  const particle = (name) => {
    const code = name.charCodeAt(name.length - 1) - 0xAC00;
    return code < 0 || code > 11171 ? "이(가)" : code % 28 ? "이" : "가";
  };
  function show(el, value) { if (el.textContent !== value) el.textContent = value; }
  function confirmStore(alias) {
    const page = access();
    if (page === "login" || page === "signed") return page;
    if (page !== "report") return "pending";
    if (!sole) {
      const current = sole = { value: "pending", since: Date.now() };
      soleStore().then(value => { current.value = value; }, error => { current.value = error === "login" ? "login" : "choose"; });
    }
    if (sole.value === "pending" && Date.now() - sole.since > 15000) sole.value = "choose";
    if (sole.value !== "choose") {
      const value = sole.value;
      if (value !== "pending") sole = null;
      return value;
    }
    if (!offer) {
      const box = document.createElement("section"), title = document.createElement("div"), detail = document.createElement("div");
      const accept = document.createElement("button"), cancel = document.createElement("button");
      const button = "all:initial;box-sizing:border-box;padding:9px 22px;margin-right:8px;border-radius:8px;cursor:pointer;font:600 15px sans-serif;";
      box.style.cssText = "position:fixed;right:12px;top:12px;z-index:2147483647;width:360px;box-sizing:border-box;padding:16px 18px;background:white;color:#1a2433;border:2px solid #185c48;border-radius:12px;text-align:left";
      title.style.cssText = "font:600 17px sans-serif;color:#1a2433;margin-bottom:8px";
      detail.style.cssText = "font:14px/1.6 sans-serif;color:#5a6b85;margin-bottom:12px;white-space:pre-line";
      accept.style.cssText = button + "background:#2b5bd7;color:white;border:1px solid #2b5bd7";
      cancel.style.cssText = button + "background:white;color:#1a2433;border:1px solid #9aa7bb";
      accept.type = cancel.type = "button";
      accept.textContent = "연결"; cancel.textContent = "취소";
      box.append(title, detail, accept, cancel); document.body.append(box);
      const current = offer = {box,title,detail,accept,shown:null,choice:null,picked:new Set()};
      accept.onclick = event => {
        const live = selected();
        if (event.isTrusted && same(current.shown?.key, live?.key)) current.choice = live.key;
      };
      cancel.onclick = event => { if (event.isTrusted) current.choice = "cancel"; };
    }
    if (!offer.choice) preselect(offer.picked);
    const live = selected();
    if (offer.choice === "cancel" || same(offer.choice, live?.key)) {
      const result = offer.choice === "cancel" ? "cancel" : "bound:" + JSON.stringify(live.key);
      offer.box.remove(); offer = null; return result;
    }
    offer.choice = null; offer.shown = live;
    if (live) {
      // 이름이 같은 매장이 여럿이면 관리번호로 가른다.
      const twins = optionsOf(document.getElementById("aflt_nm")).filter(opt => text(opt) === normalize(live.storeLabel)).length > 1;
      show(offer.title, "이 매장이 " + alias + particle(alias) + " 맞나요?");
      show(offer.detail, "사업자번호 " + live.businessLabel + "\n매장 " + live.storeLabel + (twins ? " (" + live.key.store + ")" : ""));
    } else {
      show(offer.title, "사업장과 매장을 골라 주세요");
      show(offer.detail, "이 화면의 ‘사업자 등록번호’를 고르면 ‘가맹점’ 목록이 나옵니다. 둘 다 고르면 연결할 수 있습니다.");
    }
    offer.accept.disabled = !live;
    offer.accept.style.opacity = live ? "1" : "0.4";
    return "choose";
  }
  function selectStore(binding) {
    const page = access();
    if (page === "login" || page === "signed") return page;
    if (page !== "report") return "pending";
    if (!binding?.business || !binding.store) return "store";
    const businessSelect = document.getElementById("biz_no"), storeSelect = document.getElementById("aflt_nm");
    if (!visible(businessSelect) || !visible(storeSelect)) return "controls";
    if (window.jQuery?.active > 0) return "pending";
    for (const [el,id] of [[businessSelect,binding.business],[storeSelect,binding.store]]) {
      if (optionsOf(el).filter(opt=>opt.value===id).length!==1) return "store";
      if (el.value!==id) { setValue(el,id); return "pending"; }
    }
    return same(selected()?.key,binding) ? "selected" : "store";
  }
  const download = () => document.getElementById("btnExcel");
  const noRows = () => {
    const empty = document.getElementById("divNoResultList");
    return visible(empty) && /내역이없습니다/.test(text(empty));
  };
  let searchState = null;
  const decode = (raw) => {
    try { return JSON.parse(raw); } catch {}
    try { return JSON.parse(decodeURIComponent(raw)); } catch { return null; }
  };

  // [ZERO-D02] TRAN_DIV 01 사업장 목록, 02 매장 목록, 03 건수·금액 요약, 06 엑셀에 쓰는 전체 거래.
  // 04는 메모 저장이므로 보내지 않는다. 받은 값이 맞는지는 reply.rs가 확인한다.
  const LOOKUPS = ["01", "02", "03", "06"];
  const FIELDS = ["TRAN_OCC_DATE", "OTRAN_TIME", "BIZ_NO", "AFLT_MANAGEMENT_NO", "AFLT_NM", "TRAN_ID", "PAY_TYPE",
    "OTRAN_BANK_NM", "OTRAN_BANK_CD", "TAX_REFUND", "TRAN_STATE", "TRAN_AMT", "AFLT_FEE", "DEPOSIT_SCH", "MEMO"];
  const pick = (row, names) => Object.fromEntries(names.filter(name => row?.[name] !== undefined).map(name => [name, row[name]]));
  async function lookup(division, body) {
    if (!LOOKUPS.includes(division)) throw new Error("허용하지 않은 요청입니다.");
    let response;
    try {
      response = await fetch("/UI_HP_002_03_01.jct", { method: "POST", credentials: "same-origin",
        headers: { "Content-Type": "application/x-www-form-urlencoded; charset=UTF-8", "X-Requested-With": "XMLHttpRequest" },
        body: "_JSON_=" + encodeURIComponent(encodeURIComponent(JSON.stringify({ ...body, TRAN_DIV: division }))) });
    } catch { throw new Error("제로페이 서버에 연결하지 못했습니다."); }
    if (!response.ok) throw new Error("제로페이 서버가 요청을 처리하지 못했습니다(HTTP " + response.status + ").");
    const data = decode(await response.text());
    if (data?.COMMON_HEAD?.CODE === "SESS_001") throw "login";
    if (data?.COMMON_HEAD?.ERROR !== false) throw new Error(data?.COMMON_HEAD?.MESSAGE
      ? "제로페이 서버 안내. " + data.COMMON_HEAD.MESSAGE : "제로페이 서버 응답을 읽지 못했습니다.");
    return data;
  }
  const list = value => Array.isArray(value) ? value : [];
  const ownerOf = business => ({ BIZ_NO: business.slice(0, 10), SER_BIZ_NO: business.slice(10) });
  const businessList = async () => list((await lookup("01", {})).BIZNO_LIST).map(row => row.BIZ_NO + row.SER_BIZ_NO);
  const storeList = async business => list((await lookup("02", ownerOf(business))).AFLT_LIST).map(row => row.AFLT_MANAGEMENT_NO);
  async function collect(from, to, binding) {
    const owner = ownerOf(binding.business);
    const businesses = await businessList();
    const stores = await storeList(binding.business);
    const body = { STR_DT: from.replaceAll("-", ""), END_DT: to.replaceAll("-", ""), ...owner,
      AFLT_MANAGEMENT_NO: binding.store, TRAN_GUBU_CD: "", TRAN_ID: "", SEARCH_CD: "", ZPP_ORG: "" };
    const count = async () => pick(await lookup("03", { ...body, PAGE_NO: 1, PAGE_SIZE: 20 }), ["TOTAL_CNT", "TOT_TRAN_AMT"]);
    let summary = await count();
    const rows = (await lookup("06", body)).LIST;
    // 두 요청 사이에 새 결제가 들어왔을 수 있어 건수가 다르면 요약만 한 번 더 본다.
    if (list(rows).length !== Number(summary.TOTAL_CNT)) summary = await count();
    return JSON.stringify({ from, to, business: binding.business, store: binding.store, businesses, stores, summary,
      rows: Array.isArray(rows) ? rows.map(row => pick(row, FIELDS)) : null });
  }
  let direct = null;
  function request(from, to, binding) {
    direct = null;
    const page = access();
    if (page === "login") return "login";
    if (page !== "report") return "pending";
    const current = direct = { value: "pending" };
    collect(from, to, binding).then(
      json => { current.value = "reply:" + json; },
      error => { current.value = error === "login" ? "login" : "failed:" + (error?.message || "제로페이 서버 응답을 읽지 못했습니다."); });
    return "requested";
  }
  const reply = () => direct?.value ?? "pending";

  function clearSearch() {
    searchState?.observer?.disconnect();
    searchState = null;
  }
  // 직접 다운로드에서 사용자가 누른 조회만 지켜본다.
  function query(from, to, binding) {
    clearSearch();
    const page = access();
    if (page === "login") return "login";
    if (page !== "report") return "pending";
    const start = document.getElementById("str_dt");
    const end = document.getElementById("end_dt");
    const queryButton = document.getElementById("inq_btn");
    const rows = document.getElementById("recResultList");
    if (![start, end, queryButton].every(visible) || !rows) return "controls";
    const store = selectStore(binding);
    if (store !== "selected") return store;
    if (start.value !== from || end.value !== to) return "controls";

    const current = { rowsChanged: false, from, to, business: document.getElementById("biz_no").value,
      store: document.getElementById("aflt_nm").value, request: null, response: null, observer: null };
    searchState = current;
    current.observer = new MutationObserver(records => {
      if (current.response !== "rows") return;
      const nowRows = document.getElementById("recResultList");
      for (const record of records) {
        if (nowRows && (nowRows !== rows || nowRows.contains(record.target))) current.rowsChanged = true;
      }
    });
    current.observer.observe(rows.parentElement, { childList: true, subtree: true, characterData: true });

    // 연속 빈 조회에서는 포털의 빈 결과 표시가 그대로일 수 있다.
    let submitting = true;
    const jq = window.jQuery;
    if (jq) jq(document).off(".zeroPayDesktopSearch").on("ajaxSend.zeroPayDesktopSearch", (_, xhr, settings) => {
      if (!submitting || searchState !== current) return;
      const url = new URL(settings.url, location.origin);
      if (url.origin !== location.origin || !url.pathname.endsWith("/UI_HP_002_03_01.jct")) return;
      const form = new URLSearchParams(typeof settings.data === "string" ? settings.data : "");
      const body = decode(form.get("_JSON_") ?? "");
      const plain = value => String(value ?? "").replace(/[-./]/g, "");
      if (plain(body?.STR_DT) !== plain(from) || plain(body?.END_DT) !== plain(to)) return;
      current.request = xhr;
      current.rowsChanged = false;
      current.response = null;
      xhr.done((data) => {
        if (current.request !== xhr) return;
        const reply = typeof data === "string" ? decode(data) : data;
        if (!Array.isArray(reply?.LIST) || (reply.COMMON_HEAD?.ERROR ?? false) !== false) return;
        if (reply.LIST.length > 0) current.response = "rows";
        else if (reply.TOTAL_CNT === undefined || Number(reply.TOTAL_CNT) === 0) current.response = "empty";
      });
    });
    // 실제 클릭에서는 microtask가 사이트의 클릭 처리기보다 먼저 돌아 조회 요청을 놓친다(2026-12-23 실제 확인).
    setTimeout(() => { submitting = false; }, 0);
    return "requested";
  }

  function result() {
    if (access() === "login") return "login";
    const state = searchState;
    if (!state || window.jQuery?.active > 0) return "pending";
    if (document.getElementById("str_dt")?.value !== state.from || document.getElementById("end_dt")?.value !== state.to
      || document.getElementById("biz_no")?.value !== state.business || document.getElementById("aflt_nm")?.value !== state.store) return "pending";
    const rows = document.getElementById("recResultList");
    if (!rows) return "pending";
    if (noRows()) return state.response === "empty" ? "empty" : "pending";
    if (state.response === "rows" && state.rowsChanged && visible(download()) && q("tr", rows).some(row => row.cells.length > 1)) return "ready";
    return "pending";
  }

  function save() {
    if (result() !== "ready") return "pending";
    download().click();
    searchState?.observer.disconnect();
    return "clicked";
  }

  let manual = null;
  function manualGuard(from,to,binding) {
    if (access() === "login") return "login";
    if (access() !== "report") return "pending";
    if (!manual || !same(manual.binding,binding) || manual.from !== from || manual.to !== to)
      manual = {binding,from,to,requested:false};
    if (manual.requested) { manual.requested = false; return result() === "ready" ? "manual-download" : "pending"; }
    return "pending";
  }
  if (typeof MANUAL_MODE !== "undefined" && MANUAL_MODE) {
    document.addEventListener("click", event => {
      if (!event.isTrusted || access() !== "report") return;
      const search = event.target.closest?.("#inq_btn"), excel = event.target.closest?.("#btnExcel");
      if (!search && !excel) return;
      const stop = () => { event.preventDefault(); event.stopImmediatePropagation(); };
      if (!manual || !same(selected()?.key, manual.binding)
        || document.getElementById("str_dt")?.value !== manual.from || document.getElementById("end_dt")?.value !== manual.to) {
        stop(); clearSearch();
        window.alert("Taxass에서 확인한 사업장·매장과 요청 기간을 선택하세요."); return;
      }
      if (search) {
        if (query(manual.from,manual.to,manual.binding) !== "requested") stop();
      } else {
        stop();
        if (result() === "ready") manual.requested = true;
        else window.alert("현재 사업장·매장과 기간으로 다시 조회한 뒤 다운로드하세요.");
      }
    }, true);
  }
  Object.defineProperty(window, "__zeroPayDesktop", { value: { access, signIn, currentStore, confirmStore, selectStore, request, reply, query, result, save, manualGuard } });
})();
