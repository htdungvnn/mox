/**
 * Background service worker: owns the WebSocket connection to the local mox
 * bridge and fans subtitle events out to the active presentation tab.
 *
 * The extension never captures audio or runs inference; it only displays
 * events produced by the Rust engine.
 */

import type { ClientToServer, ServerToClient } from "./shared/protocol.js";
import { isSubtitleEvent, PROTOCOL_VERSION } from "./shared/protocol.js";

const BRIDGE_URL_KEY = "mox.bridge.url";
const PAIRING_CODE_KEY = "mox.pairing.code";
const RECONNECT_MIN_MS = 1_000;
const RECONNECT_MAX_MS = 15_000;

interface StoredSettings {
  bridgeUrl: string;
  pairingCode: string;
}

let socket: WebSocket | null = null;
/** Pairing code advertised by the bridge, forwarded to the popup. */
let pairingInfo: { code: string; expiresInSecs: number } | null = null;
let reconnectDelay = RECONNECT_MIN_MS;
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
let pingTimer: ReturnType<typeof setInterval> | null = null;
let nonce = 0;

async function loadSettings(): Promise<StoredSettings> {
  const stored = await chrome.storage.local.get([BRIDGE_URL_KEY, PAIRING_CODE_KEY]);
  return {
    bridgeUrl: (stored[BRIDGE_URL_KEY] as string | undefined) ?? "ws://127.0.0.1:9420",
    pairingCode: (stored[PAIRING_CODE_KEY] as string | undefined) ?? "",
  };
}

async function send(message: ClientToServer): Promise<void> {
  if (socket?.readyState === WebSocket.OPEN) {
    socket.send(JSON.stringify(message));
  }
}

async function connect(): Promise<void> {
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
      client_name: `mox-extension/${chrome.runtime.getManifest().version}`,
      // The bridge validates this against its allowlist as defense in depth.
      origin: `chrome-extension://${chrome.runtime.id}`,
    });
    pingTimer = setInterval(() => {
      nonce += 1;
      void send({ type: "ping", nonce });
    }, 20_000);
  });

  socket.addEventListener("message", (event: MessageEvent<string>) => {
    let parsed: unknown;
    try {
      parsed = JSON.parse(event.data);
    } catch {
      return;
    }
    handleServerMessage(parsed as ServerToClient);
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

function reportStatus(status: string): void {
  // Popup may not be open; ignore the "no receiver" error.
  void chrome.runtime.sendMessage({ type: "mox.bridge-status", status }).catch(() => {});
}

function handleServerMessage(message: ServerToClient): void {
  switch (message.type) {
    case "hello":
      pairingInfo = message.pairing
        ? { code: message.pairing.code, expiresInSecs: message.pairing.expires_in_secs }
        : null;
      reportStatus(
        pairingInfo
          ? `Bridge ready. Pairing code: ${pairingInfo.code}`
          : "Bridge connected.",
      );
      void chrome.storage.local.set({ "mox.bridge.pairingInfo": pairingInfo });
      break;
    case "paired":
      reportStatus("Paired with mox.");
      break;
    case "subtitle": {
      const event = message as unknown;
      if (!isSubtitleEvent(event)) return;
      void forwardToActiveTab(event as unknown as Record<string, unknown>);
      break;
    }
    case "pairing_rejected":
      // Do not hammer the bridge with the same rejected code.
      reportStatus(`Pairing rejected: ${message.reason}`);
      reconnectDelay = RECONNECT_MAX_MS;
      break;
    case "pong":
    case "status":
      break;
  }
}

async function forwardToActiveTab(event: Record<string, unknown>): Promise<void> {
  // Pick the active tab of the last focused window, skipping extension pages
  // (e.g. our own popup) so subtitles only ever go to a presentation tab.
  const tabs = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  const tab = tabs.find((candidate) => {
    const url = candidate.url ?? "";
    return /^https?:/.test(url) && candidate.id !== undefined;
  });
  if (tab?.id === undefined) return;
  try {
    await chrome.tabs.sendMessage(tab.id, { type: "mox.subtitle", event });
  } catch {
    // No content script in that tab; the next event will retry.
  }
}

function cleanup(): void {
  socket = null;
  if (pingTimer !== null) {
    clearInterval(pingTimer);
    pingTimer = null;
  }
}

function scheduleReconnect(): void {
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

chrome.runtime.onMessage.addListener((message: unknown, _sender, sendResponse) => {
  if (typeof message !== "object" || message === null) return false;
  const msg = message as { type?: string; preferences?: Record<string, unknown> };
  if (msg.type === "mox.preferences" && msg.preferences) {
    // The bridge expects a nested `preferences` payload object.
    void send({ type: "preferences", ...msg.preferences } as unknown as ClientToServer);
    sendResponse({ ok: true });
  } else if (msg.type === "mox.connect") {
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
