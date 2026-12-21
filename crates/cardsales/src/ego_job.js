// ego-browser nodejs 에서 실행되는 작업 스크립트: 사용자가 에고라이트에 로그인해 둔 계정으로 요청들을 페이지 안에서 보내 파일로 저장한다
import fs from "node:fs";
const JOB = __JOB__;
const BASE = JOB.base;
// ego-browser는 스크립트가 끝날 때까지 출력을 모아 두므로, 앱이 알아야 하는 소식은 파일에 한 줄씩 덧붙인다.
const emit = (o) => fs.appendFileSync(JOB.events, JSON.stringify(o) + "\n");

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

// 로그인 상태면 가맹점그룹 배열, 아니면 null.
async function merchantGroups(page) {
  try {
    const r = await page.fetch("/page/api/commonCode/merGrpCode", {
      headers: { "Cache-Control": "no-cache", AJAX: "true", Accept: "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest" },
      timeout: 30000,
    });
    if (r.status !== 200) return null;
    const j = JSON.parse(r.body);
    return Array.isArray(j) ? j : null;
  } catch {
    return null;
  }
}

// 지금 로그인된 회원 아이디 (조회 화면에 들어 있는 값). 모르면 null.
async function memberId(page) {
  try {
    const r = await page.fetch("/page/purchase/term", { headers: {"Cache-Control": "no-cache"}, timeout: 30000 });
    if (r.status !== 200) return null;
    const m = r.body.match(/회원ID'\]\s*=\s*"([^"]*)"/);
    return m ? m[1] : null;
  } catch {
    return null;
  }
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
let verified = await session();
if (!verified) {
  emit({type: "not_logged_in"});
  await task.finish({keep: []});
} else {
  for (const [index, req] of JOB.requests.entries()) {
    const r = await page.fetch(req.url, {headers: {...req.headers, "Cache-Control": "no-cache"}, saveAs: req.saveAs, timeout: 180000});
    emit({type: "fetched", index, status: r.status, contentType: (r.headers && r.headers["content-type"]) || ""});
    verified = await session();
  }
  emit(verified);
  if (JOB.finish) await task.finish({keep: []});
  emit({type: "done"});
}
