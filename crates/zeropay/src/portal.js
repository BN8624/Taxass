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
    const empty = document.getElementById("divNoResultList");
    const current = { rowsChanged: false, emptyChanged: false, previousEmpty: noRows() ? empty : null,
      from, to, business: document.getElementById("biz_no").value, store: document.getElementById("aflt_nm").value,
      request: null, success: false, observer: null };
    searchState = current;
    current.observer = new MutationObserver(records => {
      const nowRows = document.getElementById("recResultList");
      const nowEmpty = document.getElementById("divNoResultList");
      for (const record of records) {
        if (nowRows && (nowRows !== rows || nowRows.contains(record.target))) current.rowsChanged = true;
        if (nowEmpty && (nowEmpty !== empty || nowEmpty.contains(record.target))) current.emptyChanged = true;
      }
    });
    current.observer.observe(rows.parentElement, { childList: true, subtree: true, characterData: true });
    if (empty) current.observer.observe(empty, { childList: true, subtree: true, characterData: true });

    // ajaxStop은 실패·다른 요청에도 온다. 조회 버튼에서 낸 해당 기간 요청의 성공만 인정한다.
    let submitting = true;
    const jq = window.jQuery;
    if (jq) jq(document).off(".zeroPayDesktopSearch").on("ajaxSend.zeroPayDesktopSearch", (_, xhr, settings) => {
      if (!submitting || searchState !== current) return;
      const sources = [new URL(settings.url, location.origin).searchParams, new URLSearchParams(settings.data)];
      const matches = (el, fallback, value) => sources.some(params =>
        [el.name, el.id, fallback].some(key => key && params.get(key)?.replace(/[-./]/g,"") === value.replace(/[-./]/g,"")));
      if (!matches(start, "str_dt", from) || !matches(end, "end_dt", to)) return;
      current.request = xhr;
      current.success = false;
      xhr.done(() => { if (current.request === xhr) current.success = true; });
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
    if (noRows()) {
      const fresh = document.getElementById("divNoResultList") !== state.previousEmpty || state.emptyChanged;
      return fresh && state.success ? "empty" : "pending";
    }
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
