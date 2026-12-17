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
