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

function handleServerMessage(message: ServerToClient): void {
  switch (message.type) {
    case "paired":
      break;
    case "subtitle": {
      const event = message as unknown;
      if (!isSubtitleEvent(event)) return;
      void forwardToActiveTab(event as unknown as Record<string, unknown>);
      break;
    }
    case "pairing_rejected":
    case "hello":
    case "pong":
    case "status":
      break;
  }
}

async function forwardToActiveTab(event: Record<string, unknown>): Promise<void> {
  const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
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
  const msg = message as { type?: string };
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
