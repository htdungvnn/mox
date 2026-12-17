// src/shared/protocol.ts
var PROTOCOL_VERSION = 1;
function isSubtitleEvent(value) {
  if (typeof value !== "object" || value === null) return false;
  const e = value;
  return e.type === "subtitle" && e.protocol_version === PROTOCOL_VERSION && typeof e.session_id === "string" && typeof e.segment_id === "number" && (e.stage === "instant" || e.stage === "final") && typeof e.revision === "number" && typeof e.start_ms === "number" && typeof e.end_ms === "number" && typeof e.original === "string" && typeof e.vietnamese === "string" && (e.state === "provisional" || e.state === "finalized");
}
function shortLanguageTag(language) {
  if (!language) return "--";
  switch (language.kind) {
    case "english":
      return "EN";
    case "japanese":
      return "JP";
    case "chinese":
      return "ZH";
    case "vietnamese":
      return "VI";
    case "other":
      return (language.tag ?? "??").toUpperCase().slice(0, 2);
  }
}

// src/shared/store.ts
var SubtitleStore = class {
  constructor(finalCapacity = 5) {
    this.finalCapacity = finalCapacity;
  }
  finalCapacity;
  sessionId = null;
  revisions = /* @__PURE__ */ new Map();
  finalized = /* @__PURE__ */ new Set();
  instant = null;
  finalEntries = [];
  get session() {
    return this.sessionId;
  }
  get instantEvent() {
    return this.instant;
  }
  get finals() {
    return this.finalEntries;
  }
  /** Bind to a session; events from other sessions are then rejected. */
  bindSession(sessionId) {
    if (this.sessionId === sessionId) return;
    this.sessionId = sessionId;
    this.reset();
  }
  reset() {
    this.revisions.clear();
    this.finalized.clear();
    this.instant = null;
    this.finalEntries = [];
  }
  isFinalized(segmentId) {
    return this.finalized.has(segmentId);
  }
  apply(event, languageTag) {
    if (this.sessionId !== null && event.session_id !== this.sessionId) {
      return { accepted: false, reason: "foreign_session" };
    }
    if (event.end_ms < event.start_ms) {
      return { accepted: false, reason: "invalid" };
    }
    if (this.finalized.has(event.segment_id)) {
      return { accepted: false, reason: "already_final" };
    }
    const last = this.revisions.get(event.segment_id);
    if (last !== void 0 && event.revision <= last) {
      return { accepted: false, reason: "stale_revision" };
    }
    this.revisions.set(event.segment_id, event.revision);
    if (event.stage === "final") {
      this.finalized.add(event.segment_id);
      this.instant = null;
      this.finalEntries.push({
        segmentId: event.segment_id,
        startMs: event.start_ms,
        language: languageTag,
        vietnamese: event.vietnamese,
        revision: event.revision
      });
      this.finalEntries.sort((a, b) => a.segmentId - b.segmentId);
      while (this.finalEntries.length > this.finalCapacity) {
        this.finalEntries.shift();
      }
    } else {
      this.instant = event;
    }
    return { accepted: true };
  }
};
function formatClock(ms) {
  const total = Math.max(0, Math.floor(ms / 1e3));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor(total % 3600 / 60);
  const seconds = total % 60;
  const mm = String(minutes).padStart(2, "0");
  const ss = String(seconds).padStart(2, "0");
  return hours > 0 ? `${String(hours).padStart(2, "0")}:${mm}:${ss}` : `${mm}:${ss}`;
}

// src/content.ts
var HOST_ID = "mox-subtitle-overlay-host";
var state = {
  store: new SubtitleStore(5),
  instantVisible: true,
  finalVisible: true,
  finalCollapsed: false,
  fontScale: 1,
  opacity: 0.8
};
var elements = null;
function mountOverlay() {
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
  const layer = document.createElement("div");
  layer.className = "mox-layer";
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
  const instant = document.createElement("section");
  instant.className = "mox-instant";
  instant.setAttribute("aria-label", "Instant provisional caption");
  const instantDot = document.createElement("span");
  instantDot.className = "mox-dot mox-dot-blue";
  const instantText = document.createElement("p");
  instantText.className = "mox-instant-text";
  instant.append(instantDot, instantText);
  const toolbar = document.createElement("div");
  toolbar.className = "mox-toolbar";
  const status = document.createElement("span");
  status.className = "mox-status";
  status.textContent = "mox \xB7 connecting";
  toolbar.append(status);
  const toolbarButtons = [
    ["Instant", "\u26A1", () => toggleInstant()],
    ["Final", "\u25A4", () => toggleFinal()],
    ["A-", "A\u2212", () => stepFont(-1)],
    ["A+", "A+", () => stepFont(1)],
    ["Opacity", "\u25D0", () => cycleOpacity()],
    ["Collapse", "\u203A", () => collapseFinal()],
    ["Close", "\u2715", () => hideOverlay()]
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
function ensureOverlay() {
  return elements ?? mountOverlay();
}
function applyVisibility() {
  if (!elements) return;
  elements.instant.hidden = !state.instantVisible;
  elements.finalPanel.hidden = !state.finalVisible || state.finalCollapsed;
  elements.instant.style.setProperty("--mox-font-scale", String(state.fontScale));
  elements.finalPanel.style.setProperty("--mox-font-scale", String(state.fontScale));
  elements.instant.style.setProperty("--mox-opacity", String(state.opacity));
  elements.finalPanel.style.setProperty("--mox-opacity", String(state.opacity));
}
function toggleInstant() {
  state.instantVisible = !state.instantVisible;
  applyVisibility();
}
function toggleFinal() {
  state.finalVisible = !state.finalVisible;
  applyVisibility();
}
function stepFont(delta) {
  state.fontScale = Math.min(1.5, Math.max(0.75, state.fontScale + delta * 0.125));
  applyVisibility();
}
function cycleOpacity() {
  const levels = [0.8, 0.95, 0.65];
  const index = levels.indexOf(state.opacity);
  state.opacity = levels[(index + 1) % levels.length] ?? 0.8;
  applyVisibility();
}
function collapseFinal() {
  state.finalCollapsed = !state.finalCollapsed;
  applyVisibility();
}
function hideOverlay() {
  state.instantVisible = false;
  state.finalVisible = false;
  applyVisibility();
}
function render() {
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
function handleEvent(raw) {
  if (!isSubtitleEvent(raw)) return;
  const event = raw;
  state.store.bindSession(event.session_id);
  const result = state.store.apply(event, shortLanguageTag(event.language));
  if (result.accepted) render();
}
chrome.runtime.onMessage.addListener((message) => {
  if (typeof message !== "object" || message === null) return;
  const msg = message;
  if (msg.type === "mox.subtitle") handleEvent(msg.event);
});
var observer = new MutationObserver(() => {
  if (!document.getElementById(HOST_ID)) elements = null;
});
observer.observe(document.documentElement, { childList: true, subtree: false });
ensureOverlay();
