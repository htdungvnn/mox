/**
 * Connection state machine shared by the background worker and the popup.
 *
 * The background service worker is the single owner of the WebSocket and
 * authentication state. The popup only renders the state it is sent; it never
 * opens a socket of its own and never sees the session token.
 *
 * Everything here is pure so it can be unit tested with `node --test`.
 */

/** Storage key for the authoritative state (session storage: no long-term persistence). */
export const CONNECTION_STATE_KEY = "mox.connection.state";

export const DEFAULT_BRIDGE_URL = "ws://127.0.0.1:9420";

export type ConnectionPhase =
  /** No socket, nothing in progress. */
  | "disconnected"
  /** Socket is being created / the TCP+WS handshake is in flight. */
  | "connecting"
  /** WebSocket is open, bridge has not greeted us yet. */
  | "connected"
  /** Bridge greeted us; hello/pairing handshake is in progress. */
  | "pairing"
  /** Bridge accepted the pairing code: the extension is authorized. */
  | "authenticated"
  /** The connection dropped and is being retried automatically. */
  | "reconnecting"
  /** A terminal or actionable failure. */
  | "error";

export type ConnectionErrorKind =
  | "backend_unavailable"
  | "invalid_pairing_code"
  | "pairing_expired"
  | "protocol_mismatch"
  | "connection_closed"
  | "invalid_bridge_url"
  | "unknown";

/** State snapshot. Must never contain the session token or session id. */
export interface ConnectionState {
  phase: ConnectionPhase;
  bridgeUrl: string;
  /** Code advertised by the bridge, shown as a hint only. */
  pairingCodeHint: string | null;
  pairingExpiresInSecs: number | null;
  errorKind: ConnectionErrorKind | null;
  message: string | null;
  updatedAt: number;
}

export type ConnectionEvent =
  | { type: "connect_requested"; bridgeUrl: string }
  | { type: "socket_opened" }
  | { type: "server_hello"; pairing: { code: string; expiresInSecs: number } | null }
  | { type: "paired" }
  | { type: "pairing_rejected"; reason: string }
  | { type: "socket_closed" }
  | { type: "socket_error" }
  | { type: "disconnect_requested" }
  | { type: "retry_requested" }
  | { type: "restored"; state: ConnectionState };

export function initialState(bridgeUrl: string = DEFAULT_BRIDGE_URL, now = Date.now()): ConnectionState {
  return {
    phase: "disconnected",
    bridgeUrl,
    pairingCodeHint: null,
    pairingExpiresInSecs: null,
    errorKind: null,
    message: null,
    updatedAt: now,
  };
}

/** Classify a bridge rejection reason into an actionable error kind. */
export function errorKindForReason(reason: string): ConnectionErrorKind {
  const lowered = reason.toLowerCase();
  if (lowered.includes("expired")) return "pairing_expired";
  if (lowered.includes("protocol")) return "protocol_mismatch";
  if (lowered.includes("pairing")) return "invalid_pairing_code";
  return "unknown";
}

function withError(
  state: ConnectionState,
  kind: ConnectionErrorKind,
  message: string,
  phase: ConnectionPhase = "error",
): ConnectionState {
  return {
    ...state,
    phase,
    errorKind: kind,
    message,
    updatedAt: Date.now(),
  };
}

/** Pure transition function. Unknown combinations keep the state unchanged. */
export function reduce(state: ConnectionState, event: ConnectionEvent): ConnectionState {
  switch (event.type) {
    case "connect_requested":
      return {
        ...state,
        phase: "connecting",
        bridgeUrl: event.bridgeUrl,
        errorKind: null,
        message: null,
        updatedAt: Date.now(),
      };
    case "socket_opened":
      // A fresh socket invalidates any hint from the previous bridge instance.
      return {
        ...state,
        phase: "connected",
        pairingCodeHint: null,
        pairingExpiresInSecs: null,
        errorKind: null,
        message: null,
        updatedAt: Date.now(),
      };
    case "server_hello":
      return {
        ...state,
        phase: "pairing",
        pairingCodeHint: event.pairing?.code ?? null,
        pairingExpiresInSecs: event.pairing?.expiresInSecs ?? null,
        updatedAt: Date.now(),
      };
    case "paired":
      return {
        ...state,
        phase: "authenticated",
        errorKind: null,
        message: null,
        updatedAt: Date.now(),
      };
    case "pairing_rejected":
      return withError(
        state,
        errorKindForReason(event.reason),
        event.reason,
      );
    case "socket_error":
      return withError(state, "backend_unavailable", "Cannot reach the Mox Desktop bridge.");
    case "socket_closed": {
      switch (state.phase) {
        case "authenticated":
        case "pairing":
        case "connected":
          return {
            ...state,
            phase: "reconnecting",
            errorKind: null,
            message: "Connection closed. Reconnecting…",
            updatedAt: Date.now(),
          };
        case "connecting":
          return withError(
            state,
            "backend_unavailable",
            "Mox Desktop is not reachable. Start the app and retry.",
          );
        case "disconnected":
        case "reconnecting":
        case "error":
        default:
          return state;
      }
    }
    case "disconnect_requested":
      return {
        ...state,
        phase: "disconnected",
        errorKind: null,
        message: null,
        pairingCodeHint: null,
        pairingExpiresInSecs: null,
        updatedAt: Date.now(),
      };
    case "retry_requested":
      return {
        ...state,
        phase: "connecting",
        errorKind: null,
        message: null,
        updatedAt: Date.now(),
      };
    case "restored": {
      const restored = event.state;
      // The socket never survives a service-worker restart: an authenticated
      // snapshot becomes a reconnect attempt rather than a lie.
      const phase: ConnectionPhase =
        restored.phase === "authenticated" ||
        restored.phase === "pairing" ||
        restored.phase === "connected" ||
        restored.phase === "connecting"
          ? "reconnecting"
          : restored.phase;
      return { ...restored, phase, updatedAt: Date.now() };
    }
    default:
      return state;
  }
}

/** Only loopback WebSocket URLs are accepted. */
export function validBridgeUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return (
      url.protocol === "ws:" &&
      (url.hostname === "127.0.0.1" || url.hostname === "localhost")
    );
  } catch {
    return false;
  }
}
