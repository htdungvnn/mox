//! Authenticated loopback bridge between the mox engine and the browser
//! subtitle extension.
//!
//! Phase 1 defines the wire protocol and its validation rules. The WebSocket
//! transport (Phase 5) will implement the same types.

#![forbid(unsafe_code)]

pub mod protocol;
pub mod secret;
pub mod security;
pub mod server;

pub use protocol::{
    BridgeEnvelope, ClientHello, ClientSubtitleMessage, ClientToServer, PairingInfo, ServerHello,
    ServerToClient, SubtitlePreferences, PROTOCOL_NAME,
};
pub use secret::redacted_debug;
pub use security::{OriginDecision, PairingAttempt, PairingSecret, SessionToken};
pub use server::{
    BridgeConfig, BridgeError, BridgePublisher, BridgeServer, BridgeStatus, PublisherSink,
};

/// Default loopback port used by the local bridge.
pub const DEFAULT_PORT: u16 = 9420;
