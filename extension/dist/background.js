// src/shared/protocol.ts
var PROTOCOL_VERSION = 1;
function isSubtitleEvent(value) {
  if (typeof value !== "object" || value === null) return false;
  const e = value;
  return e.type === "subtitle" && e.protocol_version === PROTOCOL_VERSION && typeof e.session_id === "string" && typeof e.segment_id === "number" && (e.stage === "instant" || e.stage === "final") && typeof e.revision === "number" && typeof e.start_ms === "number" && typeof e.end_ms === "number" && typeof e.original === "string" && typeof e.vietnamese === "string" && (e.state === "provisional" || e.state === "finalized");
}

// src/background.ts
var BRIDGE_URL_KEY = "mox.bridge.url";
var PAIRING_CODE_KEY = "mox.pairing.code";
var RECONNECT_MIN_MS = 1e3;
var RECONNECT_MAX_MS = 15e3;
var socket = null;
var reconnectDelay = RECONNECT_MIN_MS;
var reconnectTimer = null;
var pingTimer = null;
var nonce = 0;
async function loadSettings() {
  const stored = await chrome.storage.local.get([BRIDGE_URL_KEY, PAIRING_CODE_KEY]);
  return {
    bridgeUrl: stored[BRIDGE_URL_KEY] ?? "ws://127.0.0.1:9420",
    pairingCode: stored[PAIRING_CODE_KEY] ?? ""
  };
}
async function send(message) {
  if (socket?.readyState === WebSocket.OPEN) {
    socket.send(JSON.stringify(message));
  }
}
async function connect() {
  if (socket && socket.readyState <= WebSocket.OPEN) return;
  const { bridgeUrl, pairingCode } = await loadSettings();
  try {
    socket = new WebSocket(bridgeUrl);
  } catch {
    scheduleReconnect();
    return;
  }
  socket.addEventListener("open", () => {
    reconnectDelay = RECONNECT_MIN_MS;
    void send({
      type: "hello",
      protocol_version: PROTOCOL_VERSION,
      pairing_code: pairingCode,
      client_name: `mox-extension/${chrome.runtime.getManifest().version}`
    });
    pingTimer = setInterval(() => {
      nonce += 1;
      void send({ type: "ping", nonce });
    }, 2e4);
  });
  socket.addEventListener("message", (event) => {
    let parsed;
    try {
      parsed = JSON.parse(event.data);
    } catch {
      return;
    }
    handleServerMessage(parsed);
  });
  socket.addEventListener("close", () => {
    cleanup();
    scheduleReconnect();
  });
  socket.addEventListener("error", () => {
    cleanup();
    scheduleReconnect();
  });
}
function handleServerMessage(message) {
  switch (message.type) {
    case "paired":
      break;
    case "subtitle": {
      const event = message;
      if (!isSubtitleEvent(event)) return;
      void forwardToActiveTab(event);
      break;
    }
    case "pairing_rejected":
    case "hello":
    case "pong":
    case "status":
      break;
  }
}
async function forwardToActiveTab(event) {
  const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  if (tab?.id === void 0) return;
  try {
    await chrome.tabs.sendMessage(tab.id, { type: "mox.subtitle", event });
  } catch {
  }
}
function cleanup() {
  socket = null;
  if (pingTimer !== null) {
    clearInterval(pingTimer);
    pingTimer = null;
  }
}
function scheduleReconnect() {
  if (reconnectTimer !== null) return;
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    void connect();
  }, reconnectDelay);
  reconnectDelay = Math.min(reconnectDelay * 2, RECONNECT_MAX_MS);
}
chrome.runtime.onInstalled.addListener(() => {
  void connect();
});
chrome.runtime.onStartup.addListener(() => {
  void connect();
});
chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  if (typeof message !== "object" || message === null) return false;
  const msg = message;
  if (msg.type === "mox.connect") {
    void connect();
    sendResponse({ ok: true });
  } else if (msg.type === "mox.reconnect") {
    cleanup();
    if (reconnectTimer !== null) clearTimeout(reconnectTimer);
    reconnectTimer = null;
    reconnectDelay = RECONNECT_MIN_MS;
    void connect();
    sendResponse({ ok: true });
  }
  return false;
});
void connect();
