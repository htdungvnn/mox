// tests/protocol.test.ts
import assert from "node:assert/strict";
import { test } from "node:test";

// src/shared/protocol.ts
var PROTOCOL_VERSION = 1;
function isServerMessage(value) {
  if (typeof value !== "object" || value === null) return false;
  const type = value.type;
  return type === "hello" || type === "paired" || type === "pairing_rejected" || type === "subtitle" || type === "pong" || type === "status";
}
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

// tests/protocol.test.ts
var valid = {
  type: "subtitle",
  protocol_version: PROTOCOL_VERSION,
  session_id: "s",
  segment_id: 1,
  stage: "instant",
  revision: 1,
  start_ms: 0,
  end_ms: 10,
  language: { kind: "japanese" },
  original: "\u3053\u3093\u306B\u3061\u306F",
  vietnamese: "xin ch\xE0o",
  state: "provisional"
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
  assert.equal(isServerMessage(void 0), false);
});
test("language tags cover the initial languages", () => {
  assert.equal(shortLanguageTag({ kind: "english" }), "EN");
  assert.equal(shortLanguageTag({ kind: "japanese" }), "JP");
  assert.equal(shortLanguageTag({ kind: "chinese" }), "ZH");
  assert.equal(shortLanguageTag(null), "--");
  assert.equal(shortLanguageTag({ kind: "other", tag: "ko" }), "KO");
});
