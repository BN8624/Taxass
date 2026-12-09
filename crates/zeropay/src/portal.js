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
    const current = { changed: false, requestDone: false, observer: null };
    searchState = current;
    current.observer = new MutationObserver((records) => {
      if (records.length) current.changed = true;
    });
    current.observer.observe(rows.parentElement, { childList: true, subtree: true, characterData: true });
    const empty = document.getElementById("divNoResultList");
    if (empty) current.observer.observe(empty, { attributes: true, attributeFilter: ["style", "class", "hidden"] });
    const jq = window.jQuery;
    if (jq) {
      jq(document).off(".zeroPayDesktopSearch").one("ajaxStop.zeroPayDesktopSearch", () => { current.requestDone = true; });
    }
    queryButton.click();
    return "requested";
  }

  function result() {
    if (access() === "login") return "login";
    if (!searchState || !(searchState.changed || searchState.requestDone)) return "pending";
    if (window.jQuery?.active > 0) return "pending";
    const rows = document.getElementById("recResultList");
    if (!rows) return "pending";
    if (noRows()) return "empty";
    if (visible(download()) && q("tr", rows).some((row) => row.cells.length > 1)) return "ready";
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
