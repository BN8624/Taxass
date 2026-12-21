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
  function selectStore(name) {
    const businessSelect = document.getElementById("biz_no");
    const storeSelect = document.getElementById("aflt_nm");
    if (!visible(businessSelect) || !visible(storeSelect)) return "controls";
    const businesses = optionsOf(businessSelect);
    if (businesses.length === 1 && businessSelect.value !== businesses[0].value) {
      setValue(businessSelect, businesses[0].value);
      return "pending";
    }
    if (window.jQuery?.active > 0) return "pending";
    const stores = optionsOf(storeSelect);
    const matching = stores.filter((opt) => text(opt) === normalize(name));
    if ((businesses.length > 1 || stores.length > 1) && matching.length !== 1) return "store";
    const selected = matching[0] ?? stores[0];
    if (selected && storeSelect.value !== selected.value) setValue(storeSelect, selected.value);
    return "selected";
  }

  const download = () => document.getElementById("btnExcel");
  const noRows = () => {
    const empty = document.getElementById("divNoResultList");
    return visible(empty) && /내역이없습니다/.test(text(empty));
  };
  let searchState = null;

  function query(from, to, name) {
    const page = access();
    if (page === "login") return "login";
    if (page !== "report") return "pending";
    const start = document.getElementById("str_dt");
    const end = document.getElementById("end_dt");
    const queryButton = document.getElementById("inq_btn");
    const rows = document.getElementById("recResultList");
    if (![start, end, queryButton].every(visible) || !rows) return "controls";
    const store = selectStore(name);
    if (store !== "selected") return store;
    setValue(start, from);
    setValue(end, to);
    if (start.value !== from || end.value !== to) return "controls";

    searchState?.observer.disconnect();
    const current = { rowsChanged: false, from, to, business: document.getElementById("biz_no").value,
      store: document.getElementById("aflt_nm").value, request: null, success: false, emptyResponse: false, observer: null };
    searchState = current;
    current.observer = new MutationObserver(records => {
      const nowRows = document.getElementById("recResultList");
      for (const record of records) {
        if (nowRows && (nowRows !== rows || nowRows.contains(record.target))) current.rowsChanged = true;
      }
    });
    current.observer.observe(rows.parentElement, { childList: true, subtree: true, characterData: true });

    // 2026-12 실측: 조회는 POST UI_HP_002_03_01.jct, 본문 _JSON_=encodeURIComponent(JSON) 안의 STR_DT·END_DT(YYYYMMDD)다.
    // 빈 결과는 #divNoResultList의 style만 바뀌고, 연속 빈 조회에는 DOM 변화가 전혀 없다.
    // 그래서 빈 달은 화면 변화가 아니라 이 기간 요청의 성공 응답(LIST 0건)으로만 인정한다.
    const decode = (raw) => {
      try { return JSON.parse(raw); } catch {}
      try { return JSON.parse(decodeURIComponent(raw)); } catch { return null; }
    };
    let submitting = true;
    const jq = window.jQuery;
    if (jq) jq(document).off(".zeroPayDesktopSearch").on("ajaxSend.zeroPayDesktopSearch", (_, xhr, settings) => {
      if (!submitting || searchState !== current) return;
      const form = new URLSearchParams(typeof settings.data === "string" ? settings.data : "");
      const sources = [new URL(settings.url, location.origin).searchParams, form];
      const body = decode(form.get("_JSON_") ?? "");
      if (body && typeof body === "object") sources.push(new Map(Object.entries(body).map(([k, v]) => [k, String(v)])));
      const plain = (value) => value?.replace(/[-./]/g, "");
      const matches = (el, fallback, value) => sources.some(params =>
        [el.name, el.id, fallback, fallback.toUpperCase()].some(key => key && plain(params.get(key)) === plain(value)));
      if (!matches(start, "str_dt", from) || !matches(end, "end_dt", to)) return;
      current.request = xhr;
      current.success = false;
      current.emptyResponse = false;
      xhr.done((data) => {
        if (current.request !== xhr) return;
        const reply = typeof data === "string" ? decode(data) : data;
        current.success = reply?.COMMON_HEAD?.ERROR !== true;
        current.emptyResponse = current.success && Array.isArray(reply?.LIST) && reply.LIST.length === 0
          && (reply.TOTAL_CNT === undefined || Number(reply.TOTAL_CNT) === 0);
      });
    });
    try { queryButton.click(); } finally { submitting = false; }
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
    if (noRows()) return state.success && state.emptyResponse ? "empty" : "pending";
    if (state.rowsChanged && visible(download()) && q("tr", rows).some(row => row.cells.length > 1)) return "ready";
    return "pending";
  }

  function save() {
    if (result() !== "ready") return "pending";
    download().click();
    searchState?.observer.disconnect();
    return "clicked";
  }

  Object.defineProperty(window, "__zeroPayDesktop", { value: { access, signIn, query, result, save } });
})();
