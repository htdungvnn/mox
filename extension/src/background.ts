/**
 * Background service worker: owns the WebSocket connection to the local mox
 * bridge and fans subtitle events out to the active presentation tab.
 *
 * The extension never captures audio or runs inference; it only displays
 * events produced by the Rust engine.
 *
 * The worker is also the single source of truth for connection state. The
 * popup asks for a snapshot on open and subscribes to updates; it never opens
 * its own socket.
 */

import type { ClientToServer, ServerToClient } from "./shared/protocol.js";
import { isSubtitleEvent, PROTOCOL_VERSION } from "./shared/protocol.js";
import type { ConnectionEvent, ConnectionState } from "./shared/connection.js";
import {
  CONNECTION_STATE_KEY,
  DEFAULT_BRIDGE_URL,
  initialState,
  reduce,
  validBridgeUrl,
} from "./shared/connection.js";
import {
  defaultPreferences,
  sanitizePreferences,
  type OverlayPreferences,
} from "./shared/store.js";

const BRIDGE_URL_KEY = "mox.bridge.url";
const PAIRING_CODE_KEY = "mox.pairing.code";
const PREFERENCES_KEY = "mox.overlay.preferences";
const RECONNECT_MIN_MS = 1_000;
const RECONNECT_MAX_MS = 15_000;

interface StoredSettings {
  bridgeUrl: string;
  pairingCode: string;
}

let socket: WebSocket | null = null;
let state: ConnectionState = initialState();
/** Pairing code the user saved; kept in memory only (never sent to the popup verbatim). */
let pairingCode = "";
let reconnectDelay = RECONNECT_MIN_MS;
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
let pingTimer: ReturnType<typeof setInterval> | null = null;
let nonce = 0;
/** Set once the bridge rejects the code so automatic retries stop. */
let halted = false;

async function loadSettings(): Promise<StoredSettings> {
  const stored = await chrome.storage.local.get([BRIDGE_URL_KEY, PAIRING_CODE_KEY]);
  return {
    bridgeUrl: (stored[BRIDGE_URL_KEY] as string | undefined) ?? DEFAULT_BRIDGE_URL,
    pairingCode: (stored[PAIRING_CODE_KEY] as string | undefined) ?? "",
  };
}

async function waitForSettings(): Promise<StoredSettings> {
  const settings = await loadSettings();
  pairingCode = settings.pairingCode;
  return settings;
}

/**
 * Apply an event, persist the snapshot, and push it to any open popup.
 *
 * Session storage is used so a stale "authenticated" snapshot does not
 * survive a browser restart; on restore it is downgraded to a reconnect.
 */
function dispatch(event: ConnectionEvent): ConnectionState {
  const previous = state;
  state = reduce(state, event);
  if (state !== previous) {
    void chrome.storage.session.set({ [CONNECTION_STATE_KEY]: state });
    void chrome.runtime.sendMessage({ type: "mox.connection-state", state }).catch(() => {
      // No popup is open; that is expected.
    });
  }
  return state;
}

function snapshot(): ConnectionState {
  return state;
}

async function send(message: ClientToServer): Promise<void> {
  if (socket?.readyState === WebSocket.OPEN) {
    socket.send(JSON.stringify(message));
  }
}

async function connect(): Promise<void> {
  if (socket && socket.readyState <= WebSocket.OPEN) return;
  const { bridgeUrl } = await waitForSettings();
  if (!validBridgeUrl(bridgeUrl)) {
    dispatch({ type: "connect_requested", bridgeUrl });
    dispatch({
      type: "pairing_rejected",
      reason: "Bridge must be ws:// on 127.0.0.1 or localhost",
    });
    return;
  }

  dispatch({ type: "connect_requested", bridgeUrl });
  let next: WebSocket;
  try {
    next = new WebSocket(bridgeUrl);
  } catch {
    dispatch({ type: "socket_error" });
    scheduleReconnect();
    return;
  }
  socket = next;
  // Handlers from a superseded socket (manual disconnect/retry) must not
  // touch the state of the current one.
  const isCurrent = () => socket === next;

  next.addEventListener("open", () => {
    if (!isCurrent()) return;
    reconnectDelay = RECONNECT_MIN_MS;
    dispatch({ type: "socket_opened" });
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

  next.addEventListener("message", (event: MessageEvent<string>) => {
    if (!isCurrent()) return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(event.data);
    } catch {
      return;
    }
    handleServerMessage(parsed as ServerToClient);
  });

  next.addEventListener("close", () => {
    if (!isCurrent()) return;
    cleanup();
    dispatch({ type: "socket_closed" });
    scheduleReconnect();
  });

  next.addEventListener("error", () => {
    if (!isCurrent()) return;
    cleanup();
    dispatch({ type: "socket_error" });
    scheduleReconnect();
  });
}

function handleServerMessage(message: ServerToClient): void {
  switch (message.type) {
    case "hello":
      halted = false;
      dispatch({
        type: "server_hello",
        pairing: message.pairing
          ? { code: message.pairing.code, expiresInSecs: message.pairing.expires_in_secs }
          : null,
      });
      break;
    case "paired":
      halted = false;
      reconnectDelay = RECONNECT_MIN_MS;
      dispatch({ type: "paired" });
      break;
    case "subtitle": {
      const event = message as unknown;
      if (!isSubtitleEvent(event)) return;
      void forwardToActiveTab(event as unknown as Record<string, unknown>);
      break;
    }
    case "pairing_rejected":
      // Do not hammer the bridge with the same rejected code.
      halted = true;
      reconnectDelay = RECONNECT_MAX_MS;
      dispatch({ type: "pairing_rejected", reason: message.reason });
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
  if (reconnectTimer !== null || halted) return;
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    void connect();
  }, reconnectDelay);
  reconnectDelay = Math.min(reconnectDelay * 2, RECONNECT_MAX_MS);
}

function cancelReconnect(): void {
  if (reconnectTimer !== null) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
}

function closeSocket(): void {
  const current = socket;
  cleanup();
  if (current) {
    // Removing listeners is not necessary: handlers check `socket` identity
    // through the state machine, and a manual close dispatches no reconnect.
    try {
      current.close();
    } catch {
      // Already closed.
    }
  }
}

function manualDisconnect(): void {
  halted = true;
  cancelReconnect();
  closeSocket();
  dispatch({ type: "disconnect_requested" });
}

function manualRetry(): void {
  halted = false;
  cancelReconnect();
  closeSocket();
  reconnectDelay = RECONNECT_MIN_MS;
  dispatch({ type: "retry_requested" });
  void connect();
}

/**
 * Overlay preferences persist across browser restarts in local storage.
 * They are owned here so every tab and the popup see the same values.
 */
let preferences: OverlayPreferences = defaultPreferences();

async function loadPreferences(): Promise<OverlayPreferences> {
  const stored = await chrome.storage.local.get([PREFERENCES_KEY]);
  preferences = sanitizePreferences(stored[PREFERENCES_KEY]);
  return preferences;
}

/** Deliver the current preferences to every open presentation tab. */
async function broadcastPreferences(): Promise<void> {
  const tabs = await chrome.tabs.query({});
  await Promise.all(
    tabs.map(async (tab) => {
      if (tab.id === undefined) return;
      try {
        await chrome.tabs.sendMessage(tab.id, {
          type: "mox.preferences",
          preferences,
        });
      } catch {
        // No content script in that tab; nothing to update.
      }
    }),
  );
}

async function savePreferences(partial: unknown): Promise<OverlayPreferences> {
  preferences = sanitizePreferences({ ...preferences, ...(partial as object) });
  await chrome.storage.local.set({ [PREFERENCES_KEY]: preferences });
  await broadcastPreferences();
  // Mirror the subset the Rust bridge understands, so the desktop side can
  // report the presentation settings actually in use.
  void send({
    type: "preferences",
    instant_visible: preferences.instant_visible,
    final_visible: preferences.final_visible,
    font_scale: preferences.font_size / 16,
    background_opacity: preferences.background_opacity / 100,
    final_panel_collapsed: preferences.final_collapsed,
  });
  return preferences;
}

async function restore(): Promise<void> {
  const stored = await chrome.storage.session.get([CONNECTION_STATE_KEY]);
  const saved = stored[CONNECTION_STATE_KEY] as ConnectionState | undefined;
  const settings = await loadSettings();
  state = saved
    ? reduce(initialState(settings.bridgeUrl), { type: "restored", state: saved })
    : initialState(settings.bridgeUrl);
  await loadPreferences();
}

/** Startup work; messages wait for it so replies never race the restore. */
const ready: Promise<void> = restore();

chrome.runtime.onInstalled.addListener(() => {
  void ready.then(() => connect());
});

chrome.runtime.onStartup.addListener(() => {
  void ready.then(() => connect());
});

chrome.runtime.onMessage.addListener((message: unknown, _sender, sendResponse) => {
  if (typeof message !== "object" || message === null) return false;
  const msg = message as {
    type?: string;
    preferences?: Record<string, unknown>;
    bridgeUrl?: string;
    pairingCode?: string;
  };
  switch (msg.type) {
    case "mox.save-preferences":
      void savePreferences(msg.preferences).then((saved) => sendResponse({ preferences: saved }));
      return true;
    case "mox.get-preferences":
      void ready.then(() => sendResponse({ preferences }));
      return true;
    case "mox.reset-layout":
      void savePreferences({ instant_box: null, final_box: null, final_collapsed: false }).then(
        (saved) => sendResponse({ preferences: saved }),
      );
      return true;
    case "mox.connect":
      halted = false;
      cancelReconnect();
      closeSocket();
      void connect();
      sendResponse({ ok: true });
      break;
    case "mox.disconnect":
      manualDisconnect();
      sendResponse({ ok: true });
      break;
    case "mox.retry":
      manualRetry();
      sendResponse({ ok: true });
      break;
    case "mox.reconnect":
      // Popup saved new settings; they take effect on the next connect.
      halted = false;
      cancelReconnect();
      closeSocket();
      reconnectDelay = RECONNECT_MIN_MS;
      void connect();
      sendResponse({ ok: true });
      break;
    case "mox.get-state":
      // Answer with the authoritative snapshot; the popup renders it.
      void ready.then(() => sendResponse({ state: snapshot() }));
      return true;
    default:
      break;
  }
  return false;
});

void ready.then(() => connect());
