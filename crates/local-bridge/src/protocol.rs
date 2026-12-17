//! Browser-facing wire protocol.
//!
//! Every frame is a JSON object with a `type` discriminator. Subtitle events
//! are nested as `payload` so the bridge can validate the envelope before
//! forwarding to the presentation layer.

use mox_core::{SubtitleEvent, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};

use crate::security::PairingSecret;

/// Name advertised in the handshake.
pub const PROTOCOL_NAME: &str = "mox-bridge";

/// Static information the extension needs to render a pairing screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInfo {
    /// Human-readable code shown in the GPUI window and typed into the
    /// extension, e.g. `MOX-7K2Q`.
    pub code: String,
    /// Seconds until the pairing secret expires.
    pub expires_in_secs: u64,
}

/// First message from the extension after the WebSocket opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientHello {
    pub protocol_version: u32,
    pub pairing_code: String,
    pub client_name: String,
    /// Origin of the page running the extension, for validation/diagnostics.
    pub origin: Option<String>,
}

/// First message from the server after the socket opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerHello {
    pub protocol_version: u32,
    pub pairing: Option<PairingInfo>,
}

/// Subtitle presentation preferences pushed by the extension.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SubtitlePreferences {
    pub instant_visible: bool,
    pub final_visible: bool,
    pub font_scale: f32,
    pub background_opacity: f32,
    pub final_panel_collapsed: bool,
}

impl Default for SubtitlePreferences {
    fn default() -> Self {
        Self {
            instant_visible: true,
            final_visible: true,
            font_scale: 1.0,
            background_opacity: 0.8,
            final_panel_collapsed: false,
        }
    }
}

/// Messages sent by the extension.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientToServer {
    Hello(ClientHello),
    /// Authenticate with the pairing code; may follow `Hello`.
    Pair {
        pairing_code: String,
    },
    /// Keepalive.
    Ping {
        nonce: u64,
    },
    /// Presentation preference update.
    Preferences(SubtitlePreferences),
    /// The extension asked to hide or close a subtitle surface.
    OverlayHidden,
}

/// Messages sent by the engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerToClient {
    Hello(ServerHello),
    /// Pairing succeeded; the client is now authorized for the session.
    Paired {
        session_id: String,
    },
    /// Pairing failed; the client should not retry with the same code.
    PairingRejected {
        reason: String,
    },
    /// One subtitle update.
    Subtitle(Box<SubtitleEvent>),
    /// Keepalive reply.
    Pong {
        nonce: u64,
    },
    /// Session state snapshot for diagnostics.
    Status {
        engine: String,
        browser: String,
    },
}

/// Maximum accepted JSON payload size for a single bridge message (1 MiB).
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// Smaller per-frame limit for inbound browser messages.
///
/// The extension only sends small control frames (hello, pair, ping,
/// preferences). Subtitle traffic flows the other way, so a tight limit here
/// bounds memory use from a misbehaving client.
pub const MAX_CLIENT_MESSAGE_BYTES: usize = 64 * 1024;

/// Parse a raw client frame with schema and size validation.
pub fn parse_client_message(raw: &[u8]) -> Result<ClientToServer, BridgeError> {
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(BridgeError::MessageTooLarge {
            size: raw.len(),
            limit: MAX_MESSAGE_BYTES,
        });
    }
    serde_json::from_slice(raw).map_err(BridgeError::from)
}

/// Serialize a server frame.
///
/// `Subtitle` is flattened onto the envelope: the event already carries
/// `"type":"subtitle"`, so the envelope's tag and the event's own field must
/// not both appear (duplicate JSON keys break strict deserializers).
pub fn encode_server_message(message: &ServerToClient) -> Result<String, BridgeError> {
    let encoded = match message {
        ServerToClient::Subtitle(event) => {
            let mut object = match serde_json::to_value(event.as_ref())? {
                serde_json::Value::Object(object) => object,
                other => return Err(BridgeError::InvalidEnvelope(other.to_string())),
            };
            object.insert(
                "type".to_owned(),
                serde_json::Value::String("subtitle".to_owned()),
            );
            serde_json::to_string(&serde_json::Value::Object(object))?
        }
        other => serde_json::to_string(other)?,
    };
    if encoded.len() > MAX_MESSAGE_BYTES {
        return Err(BridgeError::MessageTooLarge {
            size: encoded.len(),
            limit: MAX_MESSAGE_BYTES,
        });
    }
    Ok(encoded)
}

/// Parse a raw server frame (used by the extension's TS client and tests).
pub fn parse_server_message(raw: &[u8]) -> Result<ServerToClient, BridgeError> {
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(BridgeError::MessageTooLarge {
            size: raw.len(),
            limit: MAX_MESSAGE_BYTES,
        });
    }
    let value: serde_json::Value = serde_json::from_slice(raw)?;
    if value.get("type").and_then(|t| t.as_str()) == Some("subtitle") {
        let event: SubtitleEvent = serde_json::from_value(value)?;
        return Ok(ServerToClient::Subtitle(Box::new(event)));
    }
    serde_json::from_value(value).map_err(BridgeError::from)
}

/// Generic envelope for transports that wrap payloads as text.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeEnvelope {
    pub text: String,
}

impl BridgeEnvelope {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

/// Errors produced by protocol parsing and validation.
#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    #[error("message is {size} bytes, exceeding the {limit} byte limit")]
    MessageTooLarge { size: usize, limit: usize },
    #[error("invalid bridge message: {0}")]
    InvalidMessage(#[from] serde_json::Error),
    #[error("unsupported protocol version {0} (expected {expected})", expected = PROTOCOL_VERSION)]
    UnsupportedVersion(u32),
    #[error("client is not authenticated")]
    Unauthenticated,
    #[error("pairing code is invalid or expired")]
    PairingRejected,
    #[error("origin {0:?} is not allowed")]
    OriginRejected(String),
    #[error("session token expired")]
    SessionExpired,
    #[error("envelope could not be represented as a JSON object: {0}")]
    InvalidEnvelope(String),
}

/// Validate the protocol version from a client handshake.
pub fn check_protocol_version(version: u32) -> Result<(), BridgeError> {
    if version == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(BridgeError::UnsupportedVersion(version))
    }
}

/// Constant-time comparison of a presented pairing code with the active secret.
pub fn pairing_code_matches(secret: &PairingSecret, presented: &str) -> bool {
    crate::security::ct_eq(secret.code().as_bytes(), presented.trim().as_bytes())
}

/// Message carrying both the raw event and its validation state before it is
/// forwarded to the extension.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientSubtitleMessage {
    pub event: SubtitleEvent,
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use mox_core::{
        ids::{Revision, SegmentId, SessionId},
        SubtitleEvent,
    };

    use super::*;

    fn event() -> SubtitleEvent {
        SubtitleEvent::instant(
            SessionId::new("s"),
            SegmentId::FIRST,
            Revision::INITIAL,
            Duration::from_millis(0),
            Duration::from_millis(500),
            None,
            "hi",
            "xin chào",
        )
    }

    #[test]
    fn parses_hello_and_rejects_garbage() {
        let raw = br#"{"type":"hello","protocol_version":1,"pairing_code":"MOX-AAAA","client_name":"chrome","origin":"chrome-extension://abc"}"#;
        let parsed = parse_client_message(raw).expect("hello parses");
        assert!(matches!(parsed, ClientToServer::Hello(_)));

        assert!(matches!(
            parse_client_message(b"{\"type\":\"nope\"}"),
            Err(BridgeError::InvalidMessage(_))
        ));
    }

    #[test]
    fn oversized_messages_are_rejected_before_parsing() {
        let huge = vec![b' '; MAX_MESSAGE_BYTES + 1];
        assert!(matches!(
            parse_client_message(&huge),
            Err(BridgeError::MessageTooLarge { .. })
        ));
    }

    #[test]
    fn protocol_version_is_enforced() {
        assert!(check_protocol_version(PROTOCOL_VERSION).is_ok());
        assert!(matches!(
            check_protocol_version(99),
            Err(BridgeError::UnsupportedVersion(99))
        ));
    }

    #[test]
    fn subtitle_messages_roundtrip() {
        let msg = ServerToClient::Subtitle(Box::new(event()));
        let encoded = encode_server_message(&msg).expect("encode");
        assert!(encoded.contains("\"type\":\"subtitle\""));
        assert!(encoded.contains("\"vietnamese\":\"xin chào\""));
        // Exactly one discriminator key, no duplicate JSON fields.
        assert_eq!(encoded.matches("\"type\"").count(), 1);
        let decoded = parse_server_message(encoded.as_bytes()).expect("decode");
        assert_eq!(decoded, msg);
    }

    #[test]
    fn pairing_code_must_match_exactly() {
        let secret = PairingSecret::generate().expect("secret");
        assert!(pairing_code_matches(&secret, secret.code()));
        assert!(pairing_code_matches(
            &secret,
            &format!(" {} ", secret.code())
        ));
        assert!(!pairing_code_matches(&secret, "MOX-0000"));
    }
}
