/**
 * Popup: renders the connection state owned by the background worker.
 *
 * The popup never opens a WebSocket. It asks the worker for a snapshot when it
 * opens and re-renders on pushed updates.
 */

import type { ConnectionState } from "./shared/connection.js";
import { DEFAULT_BRIDGE_URL, validBridgeUrl } from "./shared/connection.js";
import { defaultPreferences, type OverlayPreferences } from "./shared/store.js";

// Module scope keeps these element handles from colliding with page globals.
export {};

const BRIDGE_URL_KEY = "mox.bridge.url";
const PAIRING_CODE_KEY = "mox.pairing.code";

const urlInput = document.getElementById("bridge-url") as HTMLInputElement;
const codeInput = document.getElementById("pairing-code") as HTMLInputElement;
const connectButton = document.getElementById("connect") as HTMLButtonElement;
const disconnectButton = document.getElementById("disconnect") as HTMLButtonElement;
const retryButton = document.getElementById("retry") as HTMLButtonElement;
const statusLine = document.getElementById("status") as HTMLParagraphElement;
const pairingField = document.getElementById("pairing-field") as HTMLLabelElement;
const codeHint = document.getElementById("code-hint") as HTMLSpanElement;
const addressLine = document.getElementById("address-line") as HTMLParagraphElement;
const backendStatus = document.getElementById("backend-status") as HTMLSpanElement;
const authStatus = document.getElementById("auth-status") as HTMLSpanElement;
const overlayStatus = document.getElementById("overlay-status") as HTMLSpanElement;

const toggleEnabled = document.getElementById("toggle-enabled") as HTMLButtonElement;
const toggleInstant = document.getElementById("toggle-instant") as HTMLButtonElement;
const toggleFinal = document.getElementById("toggle-final") as HTMLButtonElement;
const rangeFontSize = document.getElementById("range-font-size") as HTMLInputElement;
const rangeOpacity = document.getElementById("range-opacity") as HTMLInputElement;
const rangeBlur = document.getElementById("range-blur") as HTMLInputElement;
const valFontSize = document.getElementById("val-font-size") as HTMLSpanElement;
const valOpacity = document.getElementById("val-opacity") as HTMLSpanElement;
const valBlur = document.getElementById("val-blur") as HTMLSpanElement;
const resetLayout = document.getElementById("reset-layout") as HTMLButtonElement;

/**
 * Latest preference snapshot. Seeded with the defaults so a click always has
 * something to toggle, even before the worker's first reply arrives.
 */
let preferences: OverlayPreferences = defaultPreferences();

const STATUS_CLASSES = ["status-connected", "status-pending", "status-error", "status-idle"];

function setStatusText(text: string, tone: "connected" | "pending" | "error" | "idle"): void {
  statusLine.textContent = text;
  statusLine.classList.remove(...STATUS_CLASSES);
  statusLine.classList.add(`status-${tone}`);
}

function setHidden(element: HTMLElement, hidden: boolean): void {
  element.hidden = hidden;
}

/** Render one authoritative snapshot; no state is derived locally. */
function render(state: ConnectionState): void {
  urlInput.value = state.bridgeUrl;
  addressLine.textContent = state.bridgeUrl;

  const showPairingInput = state.phase === "disconnected" || state.phase === "error";
  setHidden(pairingField, !showPairingInput);

  const busy = state.phase === "connecting" || state.phase === "pairing";
  connectButton.disabled = busy;
  setHidden(connectButton, state.phase === "authenticated");
  setHidden(disconnectButton, state.phase !== "authenticated");
  const canRetry = state.phase === "reconnecting" || state.phase === "error";
  setHidden(retryButton, !canRetry);

  switch (state.phase) {
    case "disconnected":
      setStatusText("Not connected", "error");
      break;
    case "connecting":
      setStatusText("Connecting…", "pending");
      break;
    case "connected":
      setStatusText("Connected to bridge. Pairing…", "pending");
      break;
    case "pairing":
      setStatusText(
        state.pairingCodeHint
          ? `Pairing… code shown in Mox Desktop`
          : "Pairing…",
        "pending",
      );
      break;
    case "authenticated":
      setStatusText("Connected to Mox Desktop", "connected");
      break;
    case "reconnecting":
      setStatusText(state.message ?? "Reconnecting…", "pending");
      break;
    case "error":
      setStatusText(actionableError(state), "error");
      break;
  }

  // A hint from the bridge is useful before authentication only.
  const hint = showPairingInput && state.pairingCodeHint ? `Bridge code: ${state.pairingCodeHint}` : "";
  codeHint.textContent = hint;

  backendStatus.textContent =
    state.phase === "error" && state.errorKind === "backend_unavailable"
      ? "Disconnected"
      : state.phase === "connecting" || state.phase === "connected"
        ? "Connecting"
        : state.phase === "disconnected"
          ? "Disconnected"
          : "Connected";
  authStatus.textContent = state.phase === "authenticated" ? "Authenticated" : "Not paired";
}

/** Render the overlay controls from the latest preference snapshot. */
function renderPreferences(next: OverlayPreferences): void {
  preferences = next;
  const setSwitch = (button: HTMLButtonElement, checked: boolean): void => {
    button.setAttribute("aria-checked", String(checked));
  };
  setSwitch(toggleEnabled, next.enabled);
  setSwitch(toggleInstant, next.instant_visible);
  setSwitch(toggleFinal, next.final_visible);
  rangeFontSize.value = String(next.font_size);
  rangeOpacity.value = String(next.background_opacity);
  rangeBlur.value = String(next.blur);
  valFontSize.textContent = `${next.font_size}px`;
  valOpacity.textContent = `${next.background_opacity}%`;
  valBlur.textContent = `${next.blur}px`;
  overlayStatus.textContent = next.enabled ? "Enabled" : "Off";
}

/**
 * Send one message to the worker, retrying once: a service worker that was
 * asleep can drop the very first message while it boots.
 */
async function sendToWorker<T>(message: unknown): Promise<T | undefined> {
  for (let attempt = 0; attempt < 2; attempt += 1) {
    try {
      return (await chrome.runtime.sendMessage(message)) as T | undefined;
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 150));
    }
  }
  return undefined;
}

async function requestPreferences(): Promise<void> {
  const response = await sendToWorker<{ preferences?: OverlayPreferences }>({
    type: "mox.get-preferences",
  });
  if (response?.preferences) renderPreferences(response.preferences);
}

async function save(partial: Partial<OverlayPreferences>): Promise<void> {
  // Optimistic render, then adopt whatever the worker persisted.
  renderPreferences({ ...preferences, ...partial });
  const response = await sendToWorker<{ preferences?: OverlayPreferences }>({
    type: "mox.save-preferences",
    preferences: partial,
  });
  if (response?.preferences) {
    renderPreferences(response.preferences);
  } else {
    setStatusText("Could not reach Mox. Reload the extension and retry.", "error");
    await requestPreferences();
  }
}

toggleEnabled.addEventListener("click", () => {
  void save({ enabled: !preferences.enabled });
});
toggleInstant.addEventListener("click", () => {
  void save({ instant_visible: !preferences.instant_visible });
});
toggleFinal.addEventListener("click", () => {
  void save({ final_visible: !preferences.final_visible });
});
rangeFontSize.addEventListener("input", () => {
  void save({ font_size: Number(rangeFontSize.value) });
});
rangeOpacity.addEventListener("input", () => {
  void save({ background_opacity: Number(rangeOpacity.value) });
});
rangeBlur.addEventListener("input", () => {
  void save({ blur: Number(rangeBlur.value) });
});
resetLayout.addEventListener("click", () => {
  void sendToWorker<{ preferences?: OverlayPreferences }>({ type: "mox.reset-layout" }).then(
    (response) => {
      if (response?.preferences) renderPreferences(response.preferences);
      else void requestPreferences();
    },
  );
});

function actionableError(state: ConnectionState): string {
  switch (state.errorKind) {
    case "backend_unavailable":
      return "Backend unavailable. Start Mox Desktop and retry.";
    case "invalid_pairing_code":
      return "Invalid pairing code. Check the code in Mox Desktop.";
    case "pairing_expired":
      return "Pairing code expired. Use the current code in Mox Desktop.";
    case "protocol_mismatch":
      return "Protocol mismatch. Update Mox Desktop and the extension.";
    case "connection_closed":
      return "Connection closed.";
    case "invalid_bridge_url":
      return "Bridge must be ws:// on 127.0.0.1 or localhost";
    default:
      return state.message ?? "Connection error.";
  }
}

async function loadInputs(): Promise<void> {
  const stored = await chrome.storage.local.get([BRIDGE_URL_KEY, PAIRING_CODE_KEY]);
  urlInput.value = (stored[BRIDGE_URL_KEY] as string | undefined) ?? DEFAULT_BRIDGE_URL;
  codeInput.value = (stored[PAIRING_CODE_KEY] as string | undefined) ?? "";
}

/** Ask the background worker for its authoritative snapshot. */
async function requestState(): Promise<void> {
  try {
    const response = (await chrome.runtime.sendMessage({ type: "mox.get-state" })) as
      | { state?: ConnectionState }
      | undefined;
    if (response?.state) render(response.state);
  } catch {
    // Worker not reachable (e.g. extension reloading); leave the last render.
  }
}

connectButton.addEventListener("click", () => {
  const url = urlInput.value.trim();
  if (!validBridgeUrl(url)) {
    setStatusText("Bridge must be ws:// on 127.0.0.1 or localhost", "error");
    return;
  }
  const code = codeInput.value.trim().toUpperCase();
  connectButton.disabled = true;
  void chrome.storage.local
    .set({ [BRIDGE_URL_KEY]: url, [PAIRING_CODE_KEY]: code })
    .then(() => chrome.runtime.sendMessage({ type: "mox.reconnect" }))
    .then(() => requestState());
});

disconnectButton.addEventListener("click", () => {
  void chrome.runtime.sendMessage({ type: "mox.disconnect" }).then(() => requestState());
});

retryButton.addEventListener("click", () => {
  void chrome.runtime.sendMessage({ type: "mox.retry" }).then(() => requestState());
});

chrome.runtime.onMessage.addListener((message: unknown) => {
  if (typeof message === "object" && message !== null) {
    const msg = message as { type?: string; state?: ConnectionState; preferences?: OverlayPreferences };
    if (msg.type === "mox.connection-state" && msg.state) {
      render(msg.state);
    }
    if (msg.type === "mox.preferences" && msg.preferences) {
      renderPreferences(msg.preferences);
    }
  }
});

void loadInputs().then(() => Promise.all([requestState(), requestPreferences()]));
