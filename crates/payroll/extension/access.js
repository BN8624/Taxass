// 메모리 절약으로 재워 둔 탭. tabs.query에는 그대로 나오지만 스크립트를 넣으면 권한이 없다는 영어 오류가 난다.
globalThis.taxassAsleep = (tab) => !!tab.discarded || tab.status === "unloaded";

// 사이트 접근 권한이 꺼지면 tabs.query가 열린 탭도 빈 목록으로 돌려준다. 탭을 못 찾았을 때만 부른다.
// 권한 요청은 사용자가 누른 단추에서만 되므로 허용 화면(access.html)을 연다. background.js와 card.js가 함께 쓴다.
// 막 연 탭은 getContexts에 아직 안 나오므로 연 탭을 기억하고 차례로 처리한다. 배경 스크립트가 다시 시작되면 getContexts로 찾는다.
let accessTab = Promise.resolve(null);
async function showAccessPage(last) {
  const url = chrome.runtime.getURL("access.html");
  const id = last ?? (await chrome.runtime.getContexts({ contextTypes: ["TAB"], documentUrls: [url] }))[0]?.tabId;
  const open = id === undefined ? null : await chrome.tabs.update(id, { active: true }).catch(() => null);
  const tab = open || (await chrome.tabs.create({ url }));
  await chrome.windows.update(tab.windowId, { focused: true });
  return tab.id;
}

const denied = (message) => Object.assign(Error(message), { elsewhere: "access" });

globalThis.taxassNeedAccess = async (origin, name) => {
  if (await chrome.permissions.contains({ origins: [origin] })) return;
  try {
    accessTab = accessTab.catch(() => null).then(showAccessPage);
    await accessTab;
  } catch (e) {
    console.error("허용 화면을 열지 못했습니다", e);
    throw denied(`Taxass 도우미의 ${name} 사이트 접근 권한이 꺼져 있습니다. 확장 프로그램 목록에서 Taxass 도우미의 세부정보를 열고 사이트 액세스를 허용해 주세요.`);
  }
  throw denied(`Taxass 도우미의 ${name} 사이트 접근 권한이 꺼져 있습니다. 브라우저에 열린 'Taxass 도우미 권한' 화면에서 [허용]을 누른 뒤 다시 시도해 주세요.`);
};
