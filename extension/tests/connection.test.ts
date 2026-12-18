import assert from "node:assert/strict";
import { test } from "node:test";

import type { ConnectionState } from "../src/shared/connection.js";
import {
  errorKindForReason,
  initialState,
  reduce,
  validBridgeUrl,
} from "../src/shared/connection.js";

function phase(state: ConnectionState, expected: string): void {
  assert.equal(state.phase, expected);
}

test("successful pairing walks connecting -> pairing -> authenticated", () => {
  let state = initialState();
  state = reduce(state, { type: "connect_requested", bridgeUrl: "ws://127.0.0.1:9420" });
  phase(state, "connecting");
  state = reduce(state, { type: "socket_opened" });
  phase(state, "connected");
  state = reduce(state, { type: "server_hello", pairing: { code: "MOX-ABCD", expiresInSecs: 60 } });
  phase(state, "pairing");
  assert.equal(state.pairingCodeHint, "MOX-ABCD");
  state = reduce(state, { type: "paired" });
  phase(state, "authenticated");
});

test("websocket handshake alone is not reported as authenticated", () => {
  let state = initialState();
  state = reduce(state, { type: "connect_requested", bridgeUrl: "ws://127.0.0.1:9420" });
  state = reduce(state, { type: "socket_opened" });
  assert.notEqual(state.phase, "authenticated");
  state = reduce(state, { type: "server_hello", pairing: null });
  assert.notEqual(state.phase, "authenticated");
});

test("rejection surfaces an actionable error and is classified", () => {
  let state = initialState();
  state = reduce(state, { type: "connect_requested", bridgeUrl: "ws://127.0.0.1:9420" });
  state = reduce(state, { type: "pairing_rejected", reason: "pairing code expired" });
  phase(state, "error");
  assert.equal(state.errorKind, "pairing_expired");

  state = reduce(initialState(), { type: "pairing_rejected", reason: "pairing code rejected" });
  assert.equal(state.errorKind, "invalid_pairing_code");

  state = reduce(initialState(), { type: "pairing_rejected", reason: "unsupported protocol version" });
  assert.equal(state.errorKind, "protocol_mismatch");
});

test("errorKindForReason maps known reasons", () => {
  assert.equal(errorKindForReason("pairing code expired"), "pairing_expired");
  assert.equal(errorKindForReason("unsupported protocol version"), "protocol_mismatch");
  assert.equal(errorKindForReason("pairing code rejected"), "invalid_pairing_code");
  assert.equal(errorKindForReason("something else"), "unknown");
});

test("losing the socket after authentication goes to reconnecting, not disconnected", () => {
  let state = initialState();
  state = reduce(state, { type: "connect_requested", bridgeUrl: "ws://127.0.0.1:9420" });
  state = reduce(state, { type: "socket_opened" });
  state = reduce(state, { type: "server_hello", pairing: null });
  state = reduce(state, { type: "paired" });
  state = reduce(state, { type: "socket_closed" });
  phase(state, "reconnecting");
});

test("failed first connection reports the backend as unavailable", () => {
  let state = initialState();
  state = reduce(state, { type: "connect_requested", bridgeUrl: "ws://127.0.0.1:9420" });
  state = reduce(state, { type: "socket_closed" });
  phase(state, "error");
  assert.equal(state.errorKind, "backend_unavailable");
});

test("manual disconnect clears authentication and pairing hints", () => {
  let state = initialState();
  state = reduce(state, { type: "connect_requested", bridgeUrl: "ws://127.0.0.1:9420" });
  state = reduce(state, { type: "socket_opened" });
  state = reduce(state, { type: "server_hello", pairing: { code: "MOX-ABCD", expiresInSecs: 60 } });
  state = reduce(state, { type: "paired" });
  state = reduce(state, { type: "disconnect_requested" });
  phase(state, "disconnected");
  assert.equal(state.pairingCodeHint, null);
});

test("a restored authenticated snapshot is downgraded to reconnecting", () => {
  const saved: ConnectionState = { ...initialState(), phase: "authenticated" };
  const state = reduce(initialState(), { type: "restored", state: saved });
  phase(state, "reconnecting");
});

test("a restored error snapshot is kept", () => {
  const saved: ConnectionState = {
    ...initialState(),
    phase: "error",
    errorKind: "invalid_pairing_code",
  };
  const state = reduce(initialState(), { type: "restored", state: saved });
  phase(state, "error");
  assert.equal(state.errorKind, "invalid_pairing_code");
});

test("retry moves the state back to connecting", () => {
  const errored = reduce(initialState(), { type: "socket_error" });
  phase(errored, "error");
  const retried = reduce(errored, { type: "retry_requested" });
  phase(retried, "connecting");
});

test("only loopback ws urls are accepted", () => {
  assert.equal(validBridgeUrl("ws://127.0.0.1:9420"), true);
  assert.equal(validBridgeUrl("ws://localhost:9420"), true);
  assert.equal(validBridgeUrl("wss://example.com"), false);
  assert.equal(validBridgeUrl("http://127.0.0.1:9420"), false);
  assert.equal(validBridgeUrl("not a url"), false);
});
