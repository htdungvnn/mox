import assert from "node:assert/strict";
import { test } from "node:test";

import {
  isServerMessage,
  isSubtitleEvent,
  PROTOCOL_VERSION,
  shortLanguageTag,
} from "../src/shared/protocol.js";

const valid = {
  type: "subtitle",
  protocol_version: PROTOCOL_VERSION,
  session_id: "s",
  segment_id: 1,
  stage: "instant",
  revision: 1,
  start_ms: 0,
  end_ms: 10,
  language: { kind: "japanese" },
  original: "こんにちは",
  vietnamese: "xin chào",
  state: "provisional",
};

test("valid subtitle events pass validation", () => {
  assert.equal(isSubtitleEvent(valid), true);
});

test("protocol version mismatch is rejected", () => {
  assert.equal(isSubtitleEvent({ ...valid, protocol_version: PROTOCOL_VERSION + 1 }), false);
});

test("missing fields are rejected", () => {
  const { vietnamese: _omitted, ...rest } = valid;
  assert.equal(isSubtitleEvent(rest), false);
  assert.equal(isSubtitleEvent(null), false);
  assert.equal(isSubtitleEvent("subtitle"), false);
});

test("server message discriminator is validated", () => {
  assert.equal(isServerMessage({ type: "paired", session_id: "x" }), true);
  assert.equal(isServerMessage({ type: "unknown" }), false);
  assert.equal(isServerMessage(undefined), false);
});

test("language tags cover the initial languages", () => {
  assert.equal(shortLanguageTag({ kind: "english" }), "EN");
  assert.equal(shortLanguageTag({ kind: "japanese" }), "JP");
  assert.equal(shortLanguageTag({ kind: "chinese" }), "ZH");
  assert.equal(shortLanguageTag(null), "--");
  assert.equal(shortLanguageTag({ kind: "other", tag: "ko" }), "KO");
});
