/**
 * Subtitle event types mirrored from `mox-core` (crates/core/src/subtitle.rs).
 *
 * Keep this file in sync with the Rust contract; protocol version mismatches
 * are rejected by both sides.
 */

export const PROTOCOL_VERSION = 1;

export type SubtitleStage = "instant" | "final";
export type SubtitleState = "provisional" | "finalized";

export interface Language {
  kind: "english" | "japanese" | "chinese" | "vietnamese" | "other";
  tag?: string;
}

export interface SubtitleEvent {
  type: "subtitle";
  protocol_version: number;
  session_id: string;
  segment_id: number;
  stage: SubtitleStage;
  revision: number;
  start_ms: number;
  end_ms: number;
  language: Language | null;
  original: string;
  vietnamese: string;
  state: SubtitleState;
}

/** Messages sent by the extension to the mox bridge. */
export type ClientToServer =
  | {
      type: "hello";
      protocol_version: number;
      pairing_code: string;
      client_name: string;
      origin?: string;
    }
  | { type: "pair"; pairing_code: string }
  | { type: "ping"; nonce: number }
  | { type: "preferences"; instant_visible: boolean; final_visible: boolean; font_scale: number; background_opacity: number; final_panel_collapsed: boolean }
  | { type: "overlay_hidden" };

/** Messages sent by the mox bridge to the extension. */
export type ServerToClient =
  | { type: "hello"; protocol_version: number; pairing: { code: string; expires_in_secs: number } | null }
  | { type: "paired"; session_id: string }
  | { type: "pairing_rejected"; reason: string }
  | ({ type: "subtitle" } & SubtitleEvent)
  | { type: "pong"; nonce: number }
  | { type: "status"; engine: string; browser: string };

/** Structural validation of a server message. */
export function isServerMessage(value: unknown): value is ServerToClient {
  if (typeof value !== "object" || value === null) return false;
  const type = (value as { type?: unknown }).type;
  return (
    type === "hello" ||
    type === "paired" ||
    type === "pairing_rejected" ||
    type === "subtitle" ||
    type === "pong" ||
    type === "status"
  );
}

/** Validate a subtitle payload before rendering it. */
export function isSubtitleEvent(value: unknown): value is SubtitleEvent {
  if (typeof value !== "object" || value === null) return false;
  const e = value as Record<string, unknown>;
  return (
    e.type === "subtitle" &&
    e.protocol_version === PROTOCOL_VERSION &&
    typeof e.session_id === "string" &&
    typeof e.segment_id === "number" &&
    (e.stage === "instant" || e.stage === "final") &&
    typeof e.revision === "number" &&
    typeof e.start_ms === "number" &&
    typeof e.end_ms === "number" &&
    typeof e.original === "string" &&
    typeof e.vietnamese === "string" &&
    (e.state === "provisional" || e.state === "finalized")
  );
}

export function shortLanguageTag(language: Language | null): string {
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
