// ego-browser nodejs 에서 실행되는 작업 스크립트: 사용자가 에고라이트에 로그인해 둔 계정으로 요청들을 페이지 안에서 보내 파일로 저장한다
import fs from "node:fs";
const JOB = __JOB__;
const BASE = JOB.base;
// ego-browser는 스크립트가 끝날 때까지 출력을 모아 두므로, 앱이 알아야 하는 소식은 파일에 한 줄씩 덧붙인다.
const emit = (o) => fs.appendFileSync(JOB.events, JSON.stringify(o) + "\n");

async function openSpace() {
  const entry = (await listTaskSpaces()).find((s) => s.name === JOB.space);
  if (!entry) return await taskSpace(JOB.space);
  if (entry.ownership === "user") return await claimTaskSpace(entry.id);
  if (entry.ownership === "agentDelegatedToUser") return await takeOverTaskSpace(entry.id);
  return await taskSpace(entry.id);
}

async function mainPage(task) {
  const pages = await task.pages();
  if (pages.length) return pages[0];
  const tabs = await task.tabs();
  return tabs.length ? await task.adopt(tabs[0].page) : await task.newPage();
}

async function onSite(page) {
  if (!(await page.url()).startsWith(BASE)) {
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
      headers: { AJAX: "true", Accept: "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest" },
      timeout: 30000,
    });
    const j = JSON.parse(r.body);
    return Array.isArray(j) ? j : null;
  } catch {
    return null;
  }
}

// 지금 로그인된 회원 아이디 (조회 화면에 들어 있는 값). 모르면 null.
async function memberId(page) {
  try {
    const r = await page.fetch("/page/purchase/term", { timeout: 30000 });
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
const groups = await merchantGroups(page);
if (!groups) {
  // 로그인은 사용자가 에고라이트에서 직접 해 두므로, 여기서는 알리고 끝낸다.
  emit({ type: "not_logged_in" });
  await task.finish({ keep: [] });
} else {
  emit({ type: "session", memberId: await memberId(page), groups });
  for (const [index, req] of JOB.requests.entries()) {
    const r = await page.fetch(req.url, { headers: req.headers, saveAs: req.saveAs, timeout: 180000 });
    emit({ type: "fetched", index, status: r.status, contentType: (r.headers && r.headers["content-type"]) || "" });
  }
  if (JOB.finish) await task.finish({ keep: [] });
  emit({ type: "done" });
}
