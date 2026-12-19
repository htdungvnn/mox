//! Versioned local IPC contract between the main `mox` process and the STT
//! helper process.
//!
//! This crate is deliberately free of any inference dependency: it never
//! links whisper.cpp or llama.cpp, so both processes (and their tests) can
//! share it without pulling a native `ggml` copy across the boundary.
//!
//! Wire format: a 4-byte big-endian payload length followed by one JSON
//! [`Envelope`] of exactly that length. Lengths are bounded by
//! [`MAX_FRAME_BYTES`], so a hostile or corrupt peer cannot make the reader
//! allocate unbounded memory.

#![forbid(unsafe_code)]

pub mod transport;

use std::time::Duration;

use mox_core::{ids::SegmentId, language::Language, speech::SpeechSegmentKind};
use serde::{Deserialize, Serialize};

/// Protocol version. Bump on any incompatible message change; both sides
/// refuse to run when their versions differ.
pub const PROTOCOL_VERSION: u32 = 1;

/// Magic bytes every payload starts with, so a non-mox stream is rejected
/// before parsing.
pub const MAGIC: [u8; 4] = *b"MOX1";

/// Upper bound for one encoded payload (JSON envelope).
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// Upper bound for one audio frame's sample count (16 kHz mono).
///
/// One second of audio is 64_000 bytes; 16 s leaves room for a long final
/// segment window while still bounding memory per message.
pub const MAX_AUDIO_SAMPLES: usize = 16_000 * 16;

/// Upper bound for transcript text in one message.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

/// Default heartbeat interval; the client declares its own in the handshake.
pub const DEFAULT_HEARTBEAT: Duration = Duration::from_secs(2);

/// Default time without any helper message before the helper is considered
/// unresponsive (several missed heartbeats).
pub const DEFAULT_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default startup budget: spawn -> handshake -> model loaded.
pub const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(60);

/// Default budget for a graceful shutdown before forced termination.
pub const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Explicit, machine-readable error kinds carried by [`HelperEvent::Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HelperErrorKind {
    /// The handshake was malformed, oversized, or the peer is not mox.
    Protocol,
    /// The peer speaks a different protocol version.
    VersionMismatch,
    /// The helper is already serving a connection.
    Busy,
    /// No client connected in time.
    IdleTimeout,
    /// The model path was rejected (missing, not a file, wrong extension).
    InvalidModel,
    /// Loading the whisper model failed.
    ModelLoad,
    /// The Silero VAD model failed.
    Vad,
    /// Whisper inference failed.
    Inference,
    /// The audio stream violated the protocol (rate, length, timeline).
    InvalidAudio,
    /// Authentication failed.
    Unauthorized,
    /// An internal helper failure.
    Internal,
}

/// One audio block sent from the main process to the helper.
///
/// Samples are 16 kHz mono `f32`, normalized to `[-1.0, 1.0]`, with a
/// session-relative start timestamp so the helper never has to guess the
/// timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioFrameMsg {
    /// Sequence number within the session, strictly increasing from 0.
    pub sequence: u64,
    /// Start of the first sample, in milliseconds on the session timeline.
    pub start_ms: u64,
    /// Sample rate in Hz (always 16_000 for protocol v1).
    pub sample_rate: u32,
    /// Mono PCM samples.
    pub samples: Vec<f32>,
}

impl AudioFrameMsg {
    /// End of the block on the session timeline.
    pub fn end_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return self.start_ms;
        }
        self.start_ms + (self.samples.len() as u64 * 1000) / u64::from(self.sample_rate)
    }

    /// Structural validation done by the receiver before using the audio.
    pub fn validate(&self) -> Result<(), HelperErrorKind> {
        if self.samples.is_empty() || self.samples.len() > MAX_AUDIO_SAMPLES {
            return Err(HelperErrorKind::InvalidAudio);
        }
        if self.sample_rate != 16_000 {
            return Err(HelperErrorKind::InvalidAudio);
        }
        if !self
            .samples
            .iter()
            .all(|sample| sample.is_finite() && (-1.001..=1.001).contains(sample))
        {
            return Err(HelperErrorKind::InvalidAudio);
        }
        Ok(())
    }
}

/// One recognition result returned by the helper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptMsg {
    pub segment_id: SegmentId,
    pub kind: SpeechSegmentKind,
    /// Monotonic per-segment revision (1, 2, 3, ...). A Final always has a
    /// revision above every partial of the same segment.
    pub revision: u32,
    /// Session-relative speech start (source audio timeline).
    pub start_ms: u64,
    /// Session-relative speech end.
    pub end_ms: u64,
    /// Detected (or hinted) source language.
    pub language: Option<Language>,
    /// Recognized source text.
    pub text: String,
}

/// Messages sent by the main process to the helper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Version + authentication + configuration handshake.
    Hello(Hello),
    /// Load (or replace) the whisper model.
    InitializeModel { model_path: String },
    /// One block of 16 kHz audio.
    Audio(AudioFrameMsg),
    /// Suspend recognition; queued audio is dropped and the timeline keeps
    /// advancing with the next frame's timestamps.
    Pause,
    /// Resume after [`ClientMessage::Pause`].
    Resume,
    /// Flush the open segment and report the trailing Final, keep the process.
    Stop,
    /// Report liveness.
    Heartbeat { sequence: u64 },
    /// Release the model and exit cleanly.
    Shutdown,
}

/// Messages sent by the helper to the main process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HelperMessage {
    /// Handshake reply; carries the helper's version and heartbeat policy.
    HelloAck {
        protocol_version: u32,
        heartbeat_ms: u64,
    },
    /// The whisper model is loaded and inference can start.
    ModelReady { model: String, load_ms: u64 },
    /// Provisional recognition result.
    Partial(TranscriptMsg),
    /// Finalized recognition result.
    Final(TranscriptMsg),
    /// VAD/speech activity changed.
    SpeechActivity { active: bool },
    /// Reply to [`ClientMessage::Heartbeat`].
    HeartbeatAck { sequence: u64 },
    /// The trailing segment was flushed after Stop.
    Stopped,
    /// Explicit failure with an actionable message.
    Error {
        kind: HelperErrorKind,
        message: String,
        /// True when the error ends the session.
        fatal: bool,
    },
    /// The helper is about to exit cleanly.
    Shutdown,
}

/// Handshake payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol_version: u32,
    /// Random per-supervisor secret; the helper only accepts the client that
    /// was started with it (passed as an inherited argument, never on disk).
    pub auth_token: String,
    /// Optional recognition language hint.
    pub language: Option<Language>,
    /// Requested heartbeat interval.
    pub heartbeat_ms: u64,
}

/// One framed message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "direction", rename_all = "snake_case")]
pub enum Envelope {
    Client(ClientMessage),
    Helper(HelperMessage),
}

impl Envelope {
    pub fn client(message: ClientMessage) -> Self {
        Envelope::Client(message)
    }

    pub fn helper(message: HelperMessage) -> Self {
        Envelope::Helper(message)
    }
}

/// Encode an envelope into one length-prefixed frame.
pub fn encode_frame(envelope: &Envelope) -> Result<Vec<u8>, FrameError> {
    let payload =
        serde_json::to_vec(envelope).map_err(|error| FrameError::Encode(error.to_string()))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge {
            len: payload.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let mut frame = Vec::with_capacity(4 + payload.len());
    let len = u32::try_from(payload.len()).map_err(|_| FrameError::TooLarge {
        len: payload.len(),
        max: MAX_FRAME_BYTES,
    })?;
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

/// Decode one payload (without its length prefix) into an envelope.
pub fn decode_payload(bytes: &[u8]) -> Result<Envelope, FrameError> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge {
            len: bytes.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    serde_json::from_slice(bytes).map_err(|error| {
        // Include the payload size so a truncated or interleaved frame is
        // distinguishable from a protocol-level field mismatch: the serde
        // "line 1 column N" is relative to this payload only.
        FrameError::Decode(format!("{error} (payload was {} bytes)", bytes.len()))
    })
}

/// Read the length prefix of a frame.
pub fn frame_length(prefix: [u8; 4]) -> Result<usize, FrameError> {
    let len = u32::from_be_bytes(prefix) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge {
            len,
            max: MAX_FRAME_BYTES,
        });
    }
    Ok(len)
}

/// Framing failures.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("the IPC message could not be encoded: {0}")]
    Encode(String),
    #[error("the IPC message could not be decoded: {0}")]
    Decode(String),
    #[error("the IPC message is {len} bytes, over the {max} byte limit")]
    TooLarge { len: usize, max: usize },
}

impl std::fmt::Display for HelperErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let label = match self {
            HelperErrorKind::Protocol => "protocol",
            HelperErrorKind::VersionMismatch => "version mismatch",
            HelperErrorKind::Busy => "busy",
            HelperErrorKind::IdleTimeout => "idle timeout",
            HelperErrorKind::InvalidModel => "invalid model",
            HelperErrorKind::ModelLoad => "model load",
            HelperErrorKind::Vad => "voice activity detection",
            HelperErrorKind::Inference => "inference",
            HelperErrorKind::InvalidAudio => "invalid audio",
            HelperErrorKind::Unauthorized => "unauthorized",
            HelperErrorKind::Internal => "internal",
        };
        f.write_str(label)
    }
}

/// True when both sides speak the same protocol.
pub fn versions_compatible(peer: u32) -> bool {
    peer == PROTOCOL_VERSION
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio() -> AudioFrameMsg {
        AudioFrameMsg {
            sequence: 7,
            start_ms: 320,
            sample_rate: 16_000,
            samples: vec![0.0, 0.5, -0.5],
        }
    }

    #[test]
    fn frames_roundtrip_through_the_wire_format() {
        for envelope in [
            Envelope::client(ClientMessage::Hello(Hello {
                protocol_version: PROTOCOL_VERSION,
                auth_token: "token".into(),
                language: Some(Language::English),
                heartbeat_ms: 2000,
            })),
            Envelope::client(ClientMessage::Audio(audio())),
            Envelope::client(ClientMessage::InitializeModel {
                model_path: "/models/ggml-tiny.bin".into(),
            }),
            Envelope::helper(HelperMessage::Partial(TranscriptMsg {
                segment_id: SegmentId::FIRST,
                kind: SpeechSegmentKind::Partial,
                revision: 1,
                start_ms: 0,
                end_ms: 400,
                language: Some(Language::Japanese),
                text: "こんに".into(),
            })),
            Envelope::helper(HelperMessage::Error {
                kind: HelperErrorKind::ModelLoad,
                message: "boom".into(),
                fatal: true,
            }),
        ] {
            let frame = encode_frame(&envelope).expect("encode");
            let len = frame_length(frame[..4].try_into().unwrap()).expect("length");
            assert_eq!(len, frame.len() - 4);
            let decoded = decode_payload(&frame[4..]).expect("decode");
            assert_eq!(decoded, envelope);
        }
    }

    #[test]
    fn oversized_payloads_are_rejected() {
        assert!(matches!(
            frame_length(u32::MAX.to_be_bytes()),
            Err(FrameError::TooLarge { .. })
        ));
        assert!(matches!(
            frame_length([0, 0, 0, 0]),
            Err(FrameError::TooLarge { .. })
        ));
    }

    #[test]
    fn malformed_payload_is_rejected() {
        assert!(matches!(
            decode_payload(b"not json"),
            Err(FrameError::Decode(_))
        ));
    }

    #[test]
    fn audio_validation_bounds_rate_length_and_range() {
        assert_eq!(audio().validate(), Ok(()));

        let mut wrong_rate = audio();
        wrong_rate.sample_rate = 48_000;
        assert_eq!(wrong_rate.validate(), Err(HelperErrorKind::InvalidAudio));

        let mut empty = audio();
        empty.samples.clear();
        assert_eq!(empty.validate(), Err(HelperErrorKind::InvalidAudio));

        let mut out_of_range = audio();
        out_of_range.samples = vec![2.0];
        assert_eq!(out_of_range.validate(), Err(HelperErrorKind::InvalidAudio));

        let mut nan = audio();
        nan.samples = vec![f32::NAN];
        assert_eq!(nan.validate(), Err(HelperErrorKind::InvalidAudio));
    }

    #[test]
    fn end_timestamp_follows_sample_count() {
        let msg = AudioFrameMsg {
            sequence: 0,
            start_ms: 100,
            sample_rate: 16_000,
            samples: vec![0.0; 16_000],
        };
        assert_eq!(msg.end_ms(), 1100);
    }

    #[test]
    fn only_the_current_version_is_compatible() {
        assert!(versions_compatible(PROTOCOL_VERSION));
        assert!(!versions_compatible(PROTOCOL_VERSION + 1));
    }
}
