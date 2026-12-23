// access.html의 단추. permissions.request는 누른 직후(await 전)에 불러야 브라우저가 받아 준다.
const origins = chrome.runtime.getManifest().host_permissions;
const byId = (id) => document.getElementById(id);

function show(granted) {
  byId("allow").hidden = granted;
  byId("settings").hidden = granted;
  byId("result").textContent = granted
    ? "허용됐습니다. 이 탭을 닫고 Taxass에서 다시 눌러 주세요."
    : "아직 허용되지 않았습니다. [허용]을 다시 누르거나, [확장 설정 열기]에서 '사이트 액세스'의 사이트를 모두 허용해 주세요.";
}

byId("allow").addEventListener("click", () => {
  chrome.permissions.request({ origins }).catch(() => false)
    .then(() => chrome.permissions.contains({ origins })).then(show);
});
byId("settings").addEventListener("click", () => {
  chrome.tabs.create({ url: "chrome://extensions/?id=" + chrome.runtime.id });
});
chrome.permissions.contains({ origins }).then((granted) => { if (granted) show(true); });
chrome.permissions.onAdded.addListener(() => chrome.permissions.contains({ origins }).then((granted) => { if (granted) show(true); }));
