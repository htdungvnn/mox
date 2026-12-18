/**
 * Pure subtitle presentation state, independent from the DOM.
 *
 * Enforces the same rules as `mox_core::SegmentTracker` and
 * `FinalHistory`:
 * - Instant revisions must increase monotonically.
 * - Final supersedes Instant for a segment.
 * - Stale or foreign-session events are rejected.
 * - The Final panel keeps a bounded, chronological window.
 */

import type { SubtitleEvent } from "../shared/protocol.js";

/** Position of one overlay region, in CSS pixels inside the video viewport. */
export interface RegionBox {
  x: number;
  y: number;
  width: number;
  height: number;
}

/**
 * User-controlled overlay presentation, owned by the background worker.
 *
 * The overlay is off by default and only the popup turns it on; nothing here
 * is ever enabled automatically on page load.
 */
export interface OverlayPreferences {
  enabled: boolean;
  instant_visible: boolean;
  final_visible: boolean;
  font_size: number;
  background_opacity: number;
  blur: number;
  final_collapsed: boolean;
  instant_box: RegionBox | null;
  final_box: RegionBox | null;
}

export const FONT_SIZE_MIN = 13;
export const FONT_SIZE_MAX = 22;
export const OPACITY_MIN = 0;
export const OPACITY_MAX = 90;
export const BLUR_MIN = 0;
export const BLUR_MAX = 20;

export function defaultPreferences(): OverlayPreferences {
  return {
    enabled: false,
    instant_visible: true,
    final_visible: true,
    font_size: 16,
    background_opacity: 55,
    blur: 8,
    final_collapsed: false,
    instant_box: null,
    final_box: null,
  };
}

function clamp(value: unknown, min: number, max: number, fallback: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, Math.round(value)));
}

function box(value: unknown): RegionBox | null {
  if (typeof value !== "object" || value === null) return null;
  const b = value as Record<string, unknown>;
  const nums = [b.x, b.y, b.width, b.height];
  if (!nums.every((n) => typeof n === "number" && Number.isFinite(n))) return null;
  return {
    x: Math.max(0, b.x as number),
    y: Math.max(0, b.y as number),
    width: Math.max(0, b.width as number),
    height: Math.max(0, b.height as number),
  };
}

/** Coerce stored or popup-sent values into a valid preference set. */
export function sanitizePreferences(value: unknown): OverlayPreferences {
  const raw = (typeof value === "object" && value !== null ? value : {}) as Record<string, unknown>;
  const defaults = defaultPreferences();
  const bool = (key: keyof OverlayPreferences): boolean =>
    typeof raw[key] === "boolean" ? (raw[key] as boolean) : (defaults[key] as boolean);
  return {
    enabled: bool("enabled"),
    instant_visible: bool("instant_visible"),
    final_visible: bool("final_visible"),
    font_size: clamp(raw.font_size, FONT_SIZE_MIN, FONT_SIZE_MAX, defaults.font_size),
    background_opacity: clamp(
      raw.background_opacity,
      OPACITY_MIN,
      OPACITY_MAX,
      defaults.background_opacity,
    ),
    blur: clamp(raw.blur, BLUR_MIN, BLUR_MAX, defaults.blur),
    final_collapsed: bool("final_collapsed"),
    instant_box: box(raw.instant_box),
    final_box: box(raw.final_box),
  };
}

export interface FinalEntry {
  segmentId: number;
  startMs: number;
  language: string;
  vietnamese: string;
  revision: number;
}

export interface ApplyResult {
  accepted: boolean;
  reason?: "foreign_session" | "already_final" | "stale_revision" | "invalid";
}

export class SubtitleStore {
  private sessionId: string | null = null;
  private readonly revisions = new Map<number, number>();
  private readonly finalized = new Set<number>();
  private instant: SubtitleEvent | null = null;
  private finalEntries: FinalEntry[] = [];

  constructor(private readonly finalCapacity = 5) {}

  get session(): string | null {
    return this.sessionId;
  }

  get instantEvent(): SubtitleEvent | null {
    return this.instant;
  }

  get finals(): readonly FinalEntry[] {
    return this.finalEntries;
  }

  /** Bind to a session; events from other sessions are then rejected. */
  bindSession(sessionId: string): void {
    if (this.sessionId === sessionId) return;
    this.sessionId = sessionId;
    this.reset();
  }

  reset(): void {
    this.revisions.clear();
    this.finalized.clear();
    this.instant = null;
    this.finalEntries = [];
  }

  isFinalized(segmentId: number): boolean {
    return this.finalized.has(segmentId);
  }

  apply(event: SubtitleEvent, languageTag: string): ApplyResult {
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
    if (last !== undefined && event.revision <= last) {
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
        revision: event.revision,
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
}

/** `mm:ss` for panel entries, from session-relative milliseconds. */
export function formatClock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const mm = String(minutes).padStart(2, "0");
  const ss = String(seconds).padStart(2, "0");
  return hours > 0 ? `${String(hours).padStart(2, "0")}:${mm}:${ss}` : `${mm}:${ss}`;
}
