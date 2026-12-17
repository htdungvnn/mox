/**
 * Content script: mounts the dual-layer subtitle overlay into a Shadow DOM
 * root so host page styles cannot leak in, and renders Instant Bottom /
 * Final Right events forwarded by the background worker.
 *
 * Presentation only; no audio capture or inference.
 */

import { isSubtitleEvent, shortLanguageTag, type SubtitleEvent } from "./shared/protocol.js";
import { SubtitleStore, formatClock } from "./shared/store.js";

const HOST_ID = "mox-subtitle-overlay-host";

interface OverlayElements {
  root: ShadowRoot;
  instant: HTMLElement;
  instantText: HTMLElement;
  finalPanel: HTMLElement;
  finalList: HTMLElement;
  status: HTMLElement;
  toolbar: HTMLElement;
}

const state = {
  store: new SubtitleStore(5),
  instantVisible: true,
  finalVisible: true,
  finalCollapsed: false,
  fontScale: 1,
  opacity: 0.8,
};

let elements: OverlayElements | null = null;

function mountOverlay(): OverlayElements {
  const existing = document.getElementById(HOST_ID);
  if (existing) existing.remove();

  const host = document.createElement("div");
  host.id = HOST_ID;
  host.style.all = "initial";
  host.style.position = "fixed";
  host.style.inset = "0";
  host.style.zIndex = "2147483647";
  host.style.pointerEvents = "none";

  const root = host.attachShadow({ mode: "open" });
  const style = document.createElement("link");
  style.rel = "stylesheet";
  style.href = chrome.runtime.getURL("overlay.css");
  root.append(style);

  // Layer container pinned to the video viewport.
  const layer = document.createElement("div");
  layer.className = "mox-layer";

  // --- Final Right panel ---
  const finalPanel = document.createElement("aside");
  finalPanel.className = "mox-final";
  finalPanel.setAttribute("aria-label", "Final Vietnamese translations");
  const finalHeader = document.createElement("div");
  finalHeader.className = "mox-final-header";
  const finalTitle = document.createElement("span");
  finalTitle.className = "mox-final-title";
  finalTitle.innerHTML = '<span class="mox-dot mox-dot-emerald"></span>Final';
  const finalModel = document.createElement("span");
  finalModel.className = "mox-muted";
  finalModel.textContent = "mox";
  finalHeader.append(finalTitle, finalModel);
  const finalList = document.createElement("div");
  finalList.className = "mox-final-list";
  finalPanel.append(finalHeader, finalList);

  // --- Instant Bottom caption ---
  const instant = document.createElement("section");
  instant.className = "mox-instant";
  instant.setAttribute("aria-label", "Instant provisional caption");
  const instantDot = document.createElement("span");
  instantDot.className = "mox-dot mox-dot-blue";
  const instantText = document.createElement("p");
  instantText.className = "mox-instant-text";
  instant.append(instantDot, instantText);

  // --- Hover toolbar ---
  const toolbar = document.createElement("div");
  toolbar.className = "mox-toolbar";
  const status = document.createElement("span");
  status.className = "mox-status";
  status.textContent = "mox · connecting";
  toolbar.append(status);

  const toolbarButtons: Array<[string, string, () => void]> = [
    ["Instant", "⚡", () => toggleInstant()],
    ["Final", "▤", () => toggleFinal()],
    ["A-", "A−", () => stepFont(-1)],
    ["A+", "A+", () => stepFont(1)],
    ["Opacity", "◐", () => cycleOpacity()],
    ["Collapse", "›", () => collapseFinal()],
    ["Close", "✕", () => hideOverlay()],
  ];
  for (const [label, text, action] of toolbarButtons) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "mox-toolbar-button";
    button.title = label;
    button.setAttribute("aria-label", label);
    button.textContent = text;
    button.addEventListener("click", action);
    toolbar.append(button);
  }

  layer.append(toolbar, finalPanel, instant);
  root.append(layer);
  document.documentElement.append(host);

  elements = { root, instant, instantText, finalPanel, finalList, status, toolbar };
  applyVisibility();
  return elements;
}

function ensureOverlay(): OverlayElements {
  return elements ?? mountOverlay();
}

function applyVisibility(): void {
  if (!elements) return;
  elements.instant.hidden = !state.instantVisible;
  elements.finalPanel.hidden = !state.finalVisible || state.finalCollapsed;
  elements.instant.style.setProperty("--mox-font-scale", String(state.fontScale));
  elements.finalPanel.style.setProperty("--mox-font-scale", String(state.fontScale));
  elements.instant.style.setProperty("--mox-opacity", String(state.opacity));
  elements.finalPanel.style.setProperty("--mox-opacity", String(state.opacity));
}

function toggleInstant(): void {
  state.instantVisible = !state.instantVisible;
  applyVisibility();
  publishPreferences();
}

function toggleFinal(): void {
  state.finalVisible = !state.finalVisible;
  applyVisibility();
  publishPreferences();
}

function stepFont(delta: number): void {
  state.fontScale = Math.min(1.5, Math.max(0.75, state.fontScale + delta * 0.125));
  applyVisibility();
  publishPreferences();
}

function cycleOpacity(): void {
  const levels = [0.8, 0.95, 0.65];
  const index = levels.indexOf(state.opacity);
  state.opacity = levels[(index + 1) % levels.length] ?? 0.8;
  applyVisibility();
  publishPreferences();
}

function collapseFinal(): void {
  state.finalCollapsed = !state.finalCollapsed;
  applyVisibility();
  publishPreferences();
}

function hideOverlay(): void {
  state.instantVisible = false;
  state.finalVisible = false;
  applyVisibility();
}

function render(): void {
  const el = ensureOverlay();
  const instantEvent = state.store.instantEvent;
  el.instantText.textContent = instantEvent?.vietnamese ?? "";
  el.instant.hidden = !state.instantVisible || !instantEvent;

  el.finalList.replaceChildren();
  for (const entry of state.store.finals) {
    const row = document.createElement("div");
    row.className = "mox-final-entry";
    const meta = document.createElement("div");
    meta.className = "mox-final-meta";
    const time = document.createElement("span");
    time.className = "mox-clock";
    time.textContent = formatClock(entry.startMs);
    const language = document.createElement("span");
    language.className = "mox-lang";
    language.textContent = entry.language;
    meta.append(time, language);
    const text = document.createElement("p");
    text.textContent = entry.vietnamese;
    row.append(meta, text);
    el.finalList.append(row);
  }
}

function handleEvent(raw: unknown): void {
  if (!isSubtitleEvent(raw)) return;
  const event: SubtitleEvent = raw;
  state.store.bindSession(event.session_id);
  const result = state.store.apply(event, shortLanguageTag(event.language));
  if (result.accepted) render();
}

/** Push current presentation preferences to the background worker. */
function publishPreferences(): void {
  void chrome.runtime
    .sendMessage({
      type: "mox.preferences",
      preferences: {
        instant_visible: state.instantVisible,
        final_visible: state.finalVisible,
        font_scale: state.fontScale,
        background_opacity: state.opacity,
        final_panel_collapsed: state.finalCollapsed,
      },
    })
    .catch(() => {
      // Service worker asleep; the next toggle retries.
    });
}

chrome.runtime.onMessage.addListener((message: unknown) => {
  if (typeof message !== "object" || message === null) return;
  const msg = message as { type?: string; event?: unknown };
  if (msg.type === "mox.subtitle") handleEvent(msg.event);
});

// SPA navigations can remove the host node; remount lazily on the next event.
const observer = new MutationObserver(() => {
  if (!document.getElementById(HOST_ID)) elements = null;
});
observer.observe(document.documentElement, { childList: true, subtree: false });

ensureOverlay();
