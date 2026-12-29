// ego-browser nodejs 에서 실행되는 작업 스크립트: 사용자가 에고라이트에 로그인해 둔 계정으로 요청들을 페이지 안에서 보내 파일로 저장한다
import fs from "node:fs";
const JOB = __JOB__;
const BASE = JOB.base;
// ego-browser는 스크립트가 끝날 때까지 출력을 모아 두므로, 앱이 알아야 하는 소식은 파일에 한 줄씩 덧붙인다.
const emit = (o) => fs.appendFileSync(JOB.events, JSON.stringify(o) + "\n");

// 사이트 요청은 모두 이 함수로 보낸다. 받기의 맨 첫 요청이 아니면 보내기 전에 쉰다(앞 작업의 마지막 요청과도 간격을 둔다).
let first = !JOB.pin;
async function send(page, url, options) {
  if (!first) await new Promise((resolve) => setTimeout(resolve, JOB.gapMs));
  first = false;
  return await page.fetch(url, options);
}

async function openSpace() {
  if (JOB.pin) {
    const entry = (await listTaskSpaces()).find(s => s.id === JOB.pin.page.spaceId);
    if (!entry || entry.ownership === "user" || entry.ownership === "agentDelegatedToUser") {
      throw new Error("처음 확인한 에고라이트 작업공간을 사용할 수 없습니다");
    }
    return await taskSpace(entry.id);
  }
  const entry = (await listTaskSpaces()).find((s) => s.name === JOB.space);
  if (!entry) return await taskSpace(JOB.space);
  if (entry.ownership === "user") return await claimTaskSpace(entry.id);
  if (entry.ownership === "agentDelegatedToUser") return await takeOverTaskSpace(entry.id);
  return await taskSpace(entry.id);
}

async function mainPage(task) {
  if (JOB.pin) {
    const page = (await task.pages()).find(p => p.label === JOB.pin.page.label);
    if (!page || new URL(await page.url()).origin !== new URL(BASE).origin) {
      throw new Error("처음 확인한 에고라이트 카드매출 탭이 아닙니다");
    }
    return page;
  }
  const pages = await task.pages();
  if (pages.length) return pages[0];
  const tabs = await task.tabs();
  return tabs.length ? await task.adopt(tabs[0].page) : await task.newPage();
}

async function onSite(page) {
  if (new URL(await page.url()).origin !== new URL(BASE).origin) {
    await page.goto(BASE + "/page/purchase/term", { timeout: 60000 });
  }
}

// 열린 JavaScript 대화상자(alert)가 있으면 닫는다.
async function closeDialog(page) {
  const info = await page.info().catch(() => null);
  if (info && info.dialog) await page.dismissDialog().catch(() => {});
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

function check(r, step, text) {
  const reason = {401:"인증 필요", 403:"접근 거부", 429:"요청 횟수 제한"}[r.status]
    || (r.status >= 500 ? "서버 오류" : "예상하지 못한 응답");
  const stop = why => { throw new Error(new Date().toLocaleString("ko-KR") + " · " + step + " · HTTP " + r.status + " · " + why + " · 수집 중단 (자동 재시도 없음)"); };
  if (r.status !== 200) stop(reason);
  const limited = /access denied|too many requests|(?:접속|접근|요청)(?:이|을|이 일시적으로)?\s*(?:차단|거부|제한)/i.exec(text);
  if (limited) stop("응답에 접근 제한 문구(" + limited[0].replace(/\s+/g, " ") + ")가 있습니다");
  if (/type\s*=\s*["']?password\b/i.test(text)) stop("로그인 화면이 반환되었습니다");
}

async function merchantGroups(page) {
  const r = await send(page, "/page/api/commonCode/merGrpCode", {
    headers: { "Cache-Control": "no-cache", AJAX: "true", Accept: "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest" },
    timeout: 30000,
  });
  check(r, "로그인 확인", r.body);
  let j;
  try { j = JSON.parse(r.body); } catch { throw new Error("로그인 확인 · HTTP 200 · 로그인 상태를 확인할 수 없는 응답입니다"); }
  return Array.isArray(j) ? j : null;
}

async function memberId(page) {
  const r = await send(page, "/page/purchase/term", { headers: {"Cache-Control": "no-cache"}, timeout: 30000 });
  const m = r.body.match(/회원ID'\]\s*=\s*"([^"]*)"/);
  check(r, "회원 확인", m?.[1] ? "" : r.body);
  return m ? m[1] : null;
}

const task = await openSpace();
const page = await mainPage(task);
await onSite(page);
await closeDialog(page);
const key = {spaceId: task.spaceId, label: page.label};
if (!Number.isSafeInteger(key.spaceId) || !key.label) {
  throw new Error("에고라이트 카드매출 탭을 확인할 수 없습니다");
}
async function session() {
  const groups = await merchantGroups(page);
  const member = groups && await memberId(page);
  const expected = JOB.pin && JOB.pin.identity;
  if (expected && (groups?.length !== 1 || groups[0].code !== expected.group || member?.trim() !== expected.member)) {
    throw new Error("카드매출 계정 또는 가맹점그룹이 달라졌거나 확인할 수 없어 이번 받기를 중단했습니다");
  }
  return groups && {type: "session", page: key, memberId: member, groups};
}
const probe = JOB.pin ? null : await session();
if (!JOB.pin && !probe) {
  emit({type: "not_logged_in"});
  await task.finish({keep: []});
} else {
  for (const [index, req] of JOB.requests.entries()) {
    const r = await send(page, req.url, {headers: {...req.headers, "Cache-Control": "no-cache"}, saveAs: req.saveAs, timeout: 180000});
    const excel = /\/termDetail(Excel|List\/excel)\?/.test(req.url);
    check(r, excel ? "상세 엑셀" : "기간 조회", "");
    if (!excel || /text\/html/i.test(r.headers?.["content-type"])) {
      const text = fs.readFileSync(req.saveAs, "utf8");
      if (excel || !isTermResult(text, req.url)) check(r, excel ? "상세 엑셀" : "기간 조회", text);
      if (excel) throw new Error("상세 엑셀 · HTTP 200 · 엑셀 대신 웹페이지가 반환되었습니다");
    }
    emit({type: "fetched", index, status: r.status, contentType: (r.headers && r.headers["content-type"]) || ""});
  }
  if (JOB.verify) emit(probe || await session());
  if (JOB.finish) await task.finish({keep: []});
  emit({type: "done"});
}
