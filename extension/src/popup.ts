/** Popup: edit the bridge address and pairing code, then reconnect. */

// Module scope keeps these element handles from colliding with page globals.
export {};

const BRIDGE_URL_KEY = "mox.bridge.url";
const PAIRING_CODE_KEY = "mox.pairing.code";

const urlInput = document.getElementById("bridge-url") as HTMLInputElement;
const codeInput = document.getElementById("pairing-code") as HTMLInputElement;
const connectButton = document.getElementById("connect") as HTMLButtonElement;
const status = document.getElementById("status") as HTMLParagraphElement;

async function load(): Promise<void> {
  const stored = await chrome.storage.local.get([BRIDGE_URL_KEY, PAIRING_CODE_KEY]);
  urlInput.value = (stored[BRIDGE_URL_KEY] as string | undefined) ?? "ws://127.0.0.1:9420";
  codeInput.value = (stored[PAIRING_CODE_KEY] as string | undefined) ?? "";
}

function validBridgeUrl(value: string): boolean {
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
  void chrome.storage.local
    .set({ [BRIDGE_URL_KEY]: url, [PAIRING_CODE_KEY]: code })
    .then(() => chrome.runtime.sendMessage({ type: "mox.reconnect" }))
    .then(() => {
      status.textContent = "Reconnecting…";
    });
});

chrome.runtime.onMessage.addListener((message: unknown) => {
  if (typeof message === "object" && message !== null) {
    const msg = message as { type?: string; status?: string };
    if (msg.type === "mox.bridge-status" && msg.status) {
      status.textContent = msg.status;
    }
  }
});

void load();
