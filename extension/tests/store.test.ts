import assert from "node:assert/strict";
import { test } from "node:test";

import {
  SubtitleStore,
  defaultPreferences,
  formatClock,
  sanitizePreferences,
} from "../src/shared/store.js";
import type { SubtitleEvent } from "../src/shared/protocol.js";

function event(overrides: Partial<SubtitleEvent> = {}): SubtitleEvent {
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
    vietnamese: "xin chào",
    state: "provisional",
    ...overrides,
  };
}

test("instant revisions increase monotonically", () => {
  const store = new SubtitleStore(5);
  store.bindSession("session-1");
  assert.equal(store.apply(event({ revision: 1 }), "EN").accepted, true);
  assert.equal(store.apply(event({ revision: 2 }), "EN").accepted, true);
  assert.deepEqual(store.apply(event({ revision: 2 }), "EN"), {
    accepted: false,
    reason: "stale_revision",
  });
  assert.deepEqual(store.apply(event({ revision: 1 }), "EN"), {
    accepted: false,
    reason: "stale_revision",
  });
});

test("final supersedes instant and blocks further updates", () => {
  const store = new SubtitleStore(5);
  store.bindSession("session-1");
  store.apply(event({ revision: 1 }), "EN");
  assert.equal(store.instantEvent?.revision, 1);
  assert.equal(
    store.apply(event({ revision: 2, stage: "final", state: "finalized" }), "EN").accepted,
    true,
  );
  assert.equal(store.instantEvent, null);
  assert.deepEqual(store.apply(event({ revision: 3 }), "EN"), {
    accepted: false,
    reason: "already_final",
  });
  assert.equal(store.finals.length, 1);
});

test("foreign session events are rejected after binding", () => {
  const store = new SubtitleStore(5);
  store.bindSession("session-a");
  assert.deepEqual(store.apply(event({ session_id: "session-b" }), "EN"), {
    accepted: false,
    reason: "foreign_session",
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
      "EN",
    );
  }
  assert.deepEqual(
    store.finals.map((entry) => entry.segmentId),
    [3, 4, 5],
  );
});

test("invalid timing is rejected", () => {
  const store = new SubtitleStore(5);
  assert.deepEqual(store.apply(event({ start_ms: 500, end_ms: 100 }), "EN"), {
    accepted: false,
    reason: "invalid",
  });
});

test("formatClock renders mm:ss and hh:mm:ss", () => {
  assert.equal(formatClock(84_000), "01:24");
  assert.equal(formatClock(3_725_000), "01:02:05");
  assert.equal(formatClock(-5), "00:00");
});

test("overlay is off by default and never auto-enables", () => {
  const prefs = defaultPreferences();
  assert.equal(prefs.enabled, false);
  assert.equal(prefs.instant_visible, true);
  assert.equal(prefs.final_visible, true);
  assert.equal(prefs.instant_box, null);
  assert.equal(prefs.final_box, null);
  // Anything missing or malformed still defaults to off.
  assert.equal(sanitizePreferences(undefined).enabled, false);
  assert.equal(sanitizePreferences({ enabled: "yes" }).enabled, false);
});

test("disabling the master switch keeps per-region state intact for re-enable", () => {
  // The content script hides every region while `enabled` is false; turning it
  // back on must restore exactly what the user had configured, including a
  // deliberately collapsed Final panel.
  const prefs = sanitizePreferences({
    enabled: false,
    instant_visible: true,
    final_visible: true,
    final_collapsed: true,
  });
  assert.equal(prefs.enabled, false);
  assert.equal(prefs.final_collapsed, true);
  const reenabled = sanitizePreferences({ ...prefs, enabled: true });
  assert.equal(reenabled.final_collapsed, true);
});

test("appearance values are clamped to the supported ranges", () => {
  const prefs = sanitizePreferences({
    enabled: true,
    font_size: 99,
    background_opacity: -4,
    blur: 7.6,
  });
  assert.equal(prefs.enabled, true);
  assert.equal(prefs.font_size, 22);
  assert.equal(prefs.background_opacity, 0);
  assert.equal(prefs.blur, 8);
  const low = sanitizePreferences({ font_size: 1, background_opacity: 400, blur: 99 });
  assert.equal(low.font_size, 13);
  assert.equal(low.background_opacity, 90);
  assert.equal(low.blur, 20);
});

test("region boxes are sanitized: invalid dropped, negatives floored", () => {
  assert.equal(sanitizePreferences({ instant_box: { x: "1" } }).instant_box, null);
  assert.deepEqual(
    sanitizePreferences({ final_box: { x: -10, y: 4, width: 200, height: 80 } }).final_box,
    { x: 0, y: 4, width: 200, height: 80 },
  );
  assert.equal(sanitizePreferences({ final_box: { x: Infinity, y: 0, width: 1, height: 1 } }).final_box, null);
});
