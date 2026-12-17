// tests/store.test.ts
import assert from "node:assert/strict";
import { test } from "node:test";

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
  apply(event2, languageTag) {
    if (this.sessionId !== null && event2.session_id !== this.sessionId) {
      return { accepted: false, reason: "foreign_session" };
    }
    if (event2.end_ms < event2.start_ms) {
      return { accepted: false, reason: "invalid" };
    }
    if (this.finalized.has(event2.segment_id)) {
      return { accepted: false, reason: "already_final" };
    }
    const last = this.revisions.get(event2.segment_id);
    if (last !== void 0 && event2.revision <= last) {
      return { accepted: false, reason: "stale_revision" };
    }
    this.revisions.set(event2.segment_id, event2.revision);
    if (event2.stage === "final") {
      this.finalized.add(event2.segment_id);
      this.instant = null;
      this.finalEntries.push({
        segmentId: event2.segment_id,
        startMs: event2.start_ms,
        language: languageTag,
        vietnamese: event2.vietnamese,
        revision: event2.revision
      });
      this.finalEntries.sort((a, b) => a.segmentId - b.segmentId);
      while (this.finalEntries.length > this.finalCapacity) {
        this.finalEntries.shift();
      }
    } else {
      this.instant = event2;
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

// tests/store.test.ts
function event(overrides = {}) {
  return {
    type: "subtitle",
    protocol_version: 1,
    session_id: "session-1",
    segment_id: 1,
    stage: "instant",
    revision: 1,
    start_ms: 100,
    end_ms: 900,
    language: { kind: "english" },
    original: "hello",
    vietnamese: "xin ch\xE0o",
    state: "provisional",
    ...overrides
  };
}
test("instant revisions increase monotonically", () => {
  const store = new SubtitleStore(5);
  store.bindSession("session-1");
  assert.equal(store.apply(event({ revision: 1 }), "EN").accepted, true);
  assert.equal(store.apply(event({ revision: 2 }), "EN").accepted, true);
  assert.deepEqual(store.apply(event({ revision: 2 }), "EN"), {
    accepted: false,
    reason: "stale_revision"
  });
  assert.deepEqual(store.apply(event({ revision: 1 }), "EN"), {
    accepted: false,
    reason: "stale_revision"
  });
});
test("final supersedes instant and blocks further updates", () => {
  const store = new SubtitleStore(5);
  store.bindSession("session-1");
  store.apply(event({ revision: 1 }), "EN");
  assert.equal(store.instantEvent?.revision, 1);
  assert.equal(
    store.apply(event({ revision: 2, stage: "final", state: "finalized" }), "EN").accepted,
    true
  );
  assert.equal(store.instantEvent, null);
  assert.deepEqual(store.apply(event({ revision: 3 }), "EN"), {
    accepted: false,
    reason: "already_final"
  });
  assert.equal(store.finals.length, 1);
});
test("foreign session events are rejected after binding", () => {
  const store = new SubtitleStore(5);
  store.bindSession("session-a");
  assert.deepEqual(store.apply(event({ session_id: "session-b" }), "EN"), {
    accepted: false,
    reason: "foreign_session"
  });
});
test("rebinding to a new session resets state", () => {
  const store = new SubtitleStore(5);
  store.bindSession("session-a");
  store.apply(event({ revision: 4 }), "EN");
  store.bindSession("session-b");
  assert.equal(store.instantEvent, null);
  assert.equal(store.apply(event({ session_id: "session-b", revision: 1 }), "EN").accepted, true);
});
test("final panel keeps a bounded chronological window", () => {
  const store = new SubtitleStore(3);
  store.bindSession("session-1");
  for (let segment = 1; segment <= 5; segment += 1) {
    store.apply(
      event({ segment_id: segment, revision: 1, stage: "final", state: "finalized" }),
      "EN"
    );
  }
  assert.deepEqual(
    store.finals.map((entry) => entry.segmentId),
    [3, 4, 5]
  );
});
test("invalid timing is rejected", () => {
  const store = new SubtitleStore(5);
  assert.deepEqual(store.apply(event({ start_ms: 500, end_ms: 100 }), "EN"), {
    accepted: false,
    reason: "invalid"
  });
});
test("formatClock renders mm:ss and hh:mm:ss", () => {
  assert.equal(formatClock(84e3), "01:24");
  assert.equal(formatClock(3725e3), "01:02:05");
  assert.equal(formatClock(-5), "00:00");
});
