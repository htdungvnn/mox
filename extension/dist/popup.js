// src/popup.ts
var BRIDGE_URL_KEY = "mox.bridge.url";
var PAIRING_CODE_KEY = "mox.pairing.code";
var urlInput = document.getElementById("bridge-url");
var codeInput = document.getElementById("pairing-code");
var connectButton = document.getElementById("connect");
var status = document.getElementById("status");
async function load() {
  const stored = await chrome.storage.local.get([BRIDGE_URL_KEY, PAIRING_CODE_KEY]);
  urlInput.value = stored[BRIDGE_URL_KEY] ?? "ws://127.0.0.1:9420";
  codeInput.value = stored[PAIRING_CODE_KEY] ?? "";
}
function validBridgeUrl(value) {
  try {
    const url = new URL(value);
    return url.protocol === "ws:" && (url.hostname === "127.0.0.1" || url.hostname === "localhost");
  } catch {
    return false;
  }
}
connectButton.addEventListener("click", () => {
  const url = urlInput.value.trim();
  if (!validBridgeUrl(url)) {
    status.textContent = "Bridge must be ws:// on 127.0.0.1 or localhost";
    return;
  }
  const code = codeInput.value.trim().toUpperCase();
  void chrome.storage.local.set({ [BRIDGE_URL_KEY]: url, [PAIRING_CODE_KEY]: code }).then(() => chrome.runtime.sendMessage({ type: "mox.reconnect" })).then(() => {
    status.textContent = "Reconnecting\u2026";
  });
});
chrome.runtime.onMessage.addListener((message) => {
  if (typeof message === "object" && message !== null) {
    const msg = message;
    if (msg.type === "mox.bridge-status" && msg.status) {
      status.textContent = msg.status;
    }
  }
});
void load();
