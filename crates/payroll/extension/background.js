// 위하고 급여 확장의 배경 스크립트: 받은 엑셀을 업체·연도 폴더에 저장하고 다 받으면 화면에 알린다.

// 화면이 곧 받을 파일의 저장 경로(다운로드 폴더 기준). 먼저 알린 순서대로 짝짓는다.
const pending = [];
// 받는 중인 파일: 다운로드 번호 → 알린 탭
const active = new Map();
const FRESH_MS = 60000;

chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  if (msg && msg.type === "expect" && sender.tab) {
    pending.push({ tabId: sender.tab.id, path: msg.path, at: Date.now() });
    reply({ ok: true });
  } else if (msg && msg.type === "forget" && sender.tab) {
    // 받기가 일어나지 않은 경로는 버린다(다음 파일이 그 이름을 가져가지 않게).
    for (let i = pending.length - 1; i >= 0; i--) if (pending[i].tabId === sender.tab.id) pending.splice(i, 1);
    reply({ ok: true });
  }
});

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
      chrome.tabs.sendMessage(tabId, { type: "downloaded", file: it ? it.filename : "", size: it ? it.fileSize : 0 });
    });
  } else if (delta.state.current === "interrupted") {
    active.delete(delta.id);
    chrome.tabs.sendMessage(tabId, { type: "downloaded", error: "파일 받기가 중간에 끊겼습니다." });
  }
});
