/**
 * Content script: mounts the dual-layer subtitle overlay into a Shadow DOM
 * root so host page styles cannot leak in, and renders Instant Bottom /
 * Final Right events forwarded by the background worker.
 *
 * Activation: the overlay starts hidden on every page load. Only the popup
 * (through the background worker) enables it, and preferences persist.
 *
 * Presentation only; no audio capture or inference.
 */

import { isSubtitleEvent, shortLanguageTag, type SubtitleEvent } from "./shared/protocol.js";
import {
  SubtitleStore,
  defaultPreferences,
  formatClock,
  sanitizePreferences,
  type OverlayPreferences,
  type RegionBox,
} from "./shared/store.js";

const HOST_ID = "mox-subtitle-overlay-host";

interface OverlayElements {
  root: ShadowRoot;
  host: HTMLElement;
  layer: HTMLElement;
  instant: HTMLElement;
  instantText: HTMLElement;
  finalPanel: HTMLElement;
  finalList: HTMLElement;
  finalPill: HTMLButtonElement;
  finalCollapse: HTMLButtonElement;
}

const state = {
  store: new SubtitleStore(5),
  prefs: defaultPreferences(),
};

let elements: OverlayElements | null = null;

// ---------- Video tracking ----------

/** Resolve the visible video rectangle, or null when no video is playing. */
function videoRect(): { left: number; top: number; width: number; height: number } | null {
  const videos = Array.from(document.querySelectorAll("video")).filter((video) => {
    const rect = video.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0 && !video.hidden;
  });
  if (videos.length === 0) return null;
  // Prefer the largest visible video: that is the one being watched.
  const video = videos.reduce((best, candidate) =>
    candidate.getBoundingClientRect().width * candidate.getBoundingClientRect().height >
    best.getBoundingClientRect().width * best.getBoundingClientRect().height
      ? candidate
      : best,
  );
  const rect = video.getBoundingClientRect();
  return { left: rect.left, top: rect.top, width: rect.width, height: rect.height };
}

// ---------- Mounting ----------

function mountOverlay(): OverlayElements {
  document.getElementById(HOST_ID)?.remove();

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

  // --- Final Right ---
  const finalPanel = document.createElement("aside");
  finalPanel.className = "mox-region mox-surface mox-final";
  // The target language is a user setting; the panel label stays neutral.
  finalPanel.setAttribute("aria-label", "Final translations");
  const finalHeader = document.createElement("div");
  finalHeader.className = "mox-final-header";
  const finalTitle = document.createElement("span");
  finalTitle.className = "mox-final-title";
  finalTitle.textContent = "Final";
  const finalCollapse = document.createElement("button");
  finalCollapse.type = "button";
  finalCollapse.className = "mox-final-collapse";
  finalCollapse.textContent = "›";
  finalCollapse.setAttribute("aria-label", "Collapse Final panel");
  finalCollapse.addEventListener("click", () => setCollapsed(true));
  finalHeader.append(finalTitle, finalCollapse);
  const finalList = document.createElement("div");
  finalList.className = "mox-final-list";
  finalPanel.append(finalHeader, finalList);

  const finalPill = document.createElement("button");
  finalPill.type = "button";
  finalPill.className = "mox-surface mox-final-pill";
  finalPill.textContent = "‹ Final";
  finalPill.setAttribute("aria-label", "Expand Final subtitles");
  finalPill.addEventListener("click", () => setCollapsed(false));

  // --- Instant Bottom ---
  const instant = document.createElement("section");
  instant.className = "mox-region mox-surface mox-instant";
  instant.setAttribute("aria-label", "Instant provisional caption");
  const instantText = document.createElement("p");
  instantText.className = "mox-instant-text";
  instant.append(instantText);

  layer.append(finalPanel, finalPill, instant);
  root.append(layer);
  document.documentElement.append(host);

  elements = { root, host, layer, instant, instantText, finalPanel, finalList, finalPill, finalCollapse };
  makeDraggable(instant, "instant");
  makeDraggable(finalPanel, "final");
  applyPreferences();
  return elements;
}

function ensureOverlay(): OverlayElements {
  return elements ?? mountOverlay();
}

// ---------- Preferences ----------

function applyPreferences(): void {
  if (!elements) return;
  const prefs = state.prefs;
  const host = elements.host;
  host.style.setProperty("--mox-bg-opacity", String(prefs.background_opacity / 100));
  host.style.setProperty("--mox-blur", `${prefs.blur}px`);
  host.style.setProperty("--mox-font-size", `${prefs.font_size}px`);
  host.dataset.enabled = String(prefs.enabled);

  // While enabled, both regions stay mounted even without subtitle data:
  // they show a waiting state instead of vanishing. Collapsing Final is only
  // ever an explicit user action (popup or the panel's own collapse button).
  elements.instant.hidden = !prefs.enabled || !prefs.instant_visible;
  const showFinal = prefs.enabled && prefs.final_visible;
  elements.finalPanel.hidden = !showFinal || prefs.final_collapsed;
  elements.finalPill.hidden = !showFinal || !prefs.final_collapsed;

  positionRegions();
  render();
}

function setPreferences(value: unknown): void {
  const previous = state.prefs;
  state.prefs = sanitizePreferences(value);
  const el = ensureOverlay();
  // Adopt saved boxes only when they changed (e.g. after a reset).
  if (!sameBox(previous.instant_box, state.prefs.instant_box)) applyBox(el.instant, "instant");
  if (!sameBox(previous.final_box, state.prefs.final_box)) applyBox(el.finalPanel, "final");
  applyPreferences();
}

function sameBox(a: RegionBox | null, b: RegionBox | null): boolean {
  if (a === null || b === null) return a === b;
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

function applyBox(element: HTMLElement, which: "instant" | "final"): void {
  const target = which === "instant" ? state.prefs.instant_box : state.prefs.final_box;
  if (target) {
    // Enforce a readable floor so stale/odd saved boxes can't turn a region
    // into a pill: Instant stays a full bar, Final stays a real panel.
    const width = Math.max(target.width, 200);
    const height = Math.max(target.height, which === "instant" ? 40 : 120);
    element.style.left = `${target.x}px`;
    element.style.top = `${target.y}px`;
    element.style.right = "auto";
    element.style.bottom = "auto";
    element.style.width = `${width}px`;
    if (which === "final") element.style.height = `${height}px`;
    element.style.transform = "none";
  } else {
    element.style.left = "";
    element.style.top = "";
    element.style.right = "";
    element.style.bottom = "";
    element.style.width = "";
    element.style.height = "";
    element.style.transform = "";
  }
}

function positionRegions(): void {
  if (!elements) return;
  const rect = videoRect();
  const layer = elements.layer;
  if (!rect) {
    layer.hidden = true;
    return;
  }
  layer.hidden = false;
  layer.style.left = `${rect.left}px`;
  layer.style.top = `${rect.top}px`;
  layer.style.width = `${rect.width}px`;
  layer.style.height = `${rect.height}px`;
  applyBox(elements.instant, "instant");
  applyBox(elements.finalPanel, "final");
}

function setCollapsed(collapsed: boolean): void {
  state.prefs = { ...state.prefs, final_collapsed: collapsed };
  applyPreferences();
  savePreferences();
}

function savePreferences(partial: Partial<OverlayPreferences> = state.prefs): void {
  void chrome.runtime
    .sendMessage({ type: "mox.save-preferences", preferences: partial })
    .catch(() => {
      // Worker asleep; the popup will re-read persisted values next time.
    });
}

// ---------- Drag / resize ----------

function makeDraggable(element: HTMLElement, which: "instant" | "final"): void {
  element.addEventListener("pointerdown", (down: PointerEvent) => {
    if ((down.target as HTMLElement).classList.contains("mox-handle")) return;
    if (!state.prefs.enabled) return;
    down.preventDefault();
    const start = element.getBoundingClientRect();
    const layerRect = elements!.layer.getBoundingClientRect();
    const originX = down.clientX;
    const originY = down.clientY;
    element.classList.add("mox-interacting");
    element.setPointerCapture(down.pointerId);

    const move = (event: PointerEvent): void => {
      const box: RegionBox = {
        x: clampValue(start.left - layerRect.left + event.clientX - originX, 0, layerRect.width - start.width),
        y: clampValue(start.top - layerRect.top + event.clientY - originY, 0, layerRect.height - start.height),
        width: start.width,
        height: start.height,
      };
      setBox(which, box, element);
    };
    const up = (): void => {
      element.classList.remove("mox-interacting");
      element.removeEventListener("pointermove", move);
      element.removeEventListener("pointerup", up);
      element.removeEventListener("pointercancel", up);
      savePreferences();
    };
    element.addEventListener("pointermove", move);
    element.addEventListener("pointerup", up);
    element.addEventListener("pointercancel", up);
  });

  const handle = document.createElement("span");
  handle.className = "mox-affordance mox-handle";
  handle.setAttribute("aria-hidden", "true");
  handle.addEventListener("pointerdown", (down: PointerEvent) => {
    if (!state.prefs.enabled) return;
    down.preventDefault();
    down.stopPropagation();
    const start = element.getBoundingClientRect();
    const originX = down.clientX;
    const originY = down.clientY;
    const layerRect = elements!.layer.getBoundingClientRect();
    handle.setPointerCapture(down.pointerId);
    element.classList.add("mox-interacting");

    const move = (event: PointerEvent): void => {
      const box: RegionBox = {
        x: start.left - layerRect.left,
        y: start.top - layerRect.top,
        width: clampValue(start.width + event.clientX - originX, 120, layerRect.width - (start.left - layerRect.left)),
        height: clampValue(start.height + event.clientY - originY, 40, layerRect.height - (start.top - layerRect.top)),
      };
      setBox(which, box, element);
    };
    const up = (): void => {
      element.classList.remove("mox-interacting");
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
      savePreferences();
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  });
  element.append(handle);
}

function clampValue(value: number, min: number, max: number): number {
  return Math.min(Math.max(min, value), Math.max(min, max));
}

function setBox(which: "instant" | "final", box: RegionBox, element: HTMLElement): void {
  state.prefs = which === "instant"
    ? { ...state.prefs, instant_box: box }
    : { ...state.prefs, final_box: box };
  element.style.left = `${box.x}px`;
  element.style.top = `${box.y}px`;
  element.style.right = "auto";
  element.style.bottom = "auto";
  element.style.width = `${box.width}px`;
  element.style.height = `${box.height}px`;
  element.style.transform = "none";
}

// ---------- Rendering ----------

function render(): void {
  const el = ensureOverlay();
  const instantEvent = state.store.instantEvent;
  // Empty regions show a waiting line; they are never hidden by data loss.
  el.instantText.textContent = instantEvent?.vietnamese ?? "Waiting for speech…";
  el.instant.classList.toggle("mox-waiting", !instantEvent);
  el.instant.hidden = !state.prefs.enabled || !state.prefs.instant_visible;

  el.finalList.replaceChildren();
  if (state.store.finals.length === 0) {
    const empty = document.createElement("p");
    empty.className = "mox-final-empty";
    empty.textContent = "Waiting for speech…";
    el.finalList.append(empty);
  }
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

// ---------- Messaging ----------

chrome.runtime.onMessage.addListener((message: unknown) => {
  if (typeof message !== "object" || message === null) return;
  const msg = message as { type?: string; event?: unknown; preferences?: unknown };
  if (msg.type === "mox.subtitle") handleEvent(msg.event);
  if (msg.type === "mox.preferences") setPreferences(msg.preferences);
});

// SPA navigations can remove the host node; remount lazily on the next event.
const observer = new MutationObserver(() => {
  if (!document.getElementById(HOST_ID)) elements = null;
});
observer.observe(document.documentElement, { childList: true, subtree: false });

// Keep the overlay glued to the video while it moves, resizes, or goes
// fullscreen. A plain rAF loop is cheap and avoids missing transitions.
let lastKey = "";
function track(): void {
  const rect = videoRect();
  const key = rect ? `${rect.left},${rect.top},${rect.width},${rect.height}` : "none";
  if (key !== lastKey) {
    lastKey = key;
    positionRegions();
  }
  requestAnimationFrame(track);
}
requestAnimationFrame(track);

// The overlay starts hidden; ask the worker for the persisted preferences.
void chrome.runtime
  .sendMessage({ type: "mox.get-preferences" })
  .then((response: unknown) => {
    const prefs = (response as { preferences?: unknown } | undefined)?.preferences;
    if (prefs) setPreferences(prefs);
    else mountOverlay();
  })
  .catch(() => {
    mountOverlay();
  });