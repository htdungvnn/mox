//! Platform-independent domain models, engine interfaces, session state,
//! and subtitle contracts for mox.
//!
//! This crate must not depend on GPUI, native platform APIs, or an async runtime.

#![forbid(unsafe_code)]

pub mod audio;
pub mod config;
pub mod engine;
pub mod error;
pub mod history;
pub mod ids;
pub mod language;
pub mod models;
pub mod pipeline;
pub mod session;
pub mod speech;
pub mod subtitle;
pub mod translation;
pub mod vad;

pub use audio::{AudioDeviceInfo, AudioFrame, AudioSource, SampleRate};
pub use config::{
    AppConfig, AudioConfig, BrowserConnectionConfig, SubtitleAppearance, TranslationConfig,
};
pub use engine::{
    AudioCapture, AudioFrameSink, ModelRepository, SessionController, SttEngine, SubtitleSink,
    TranslatorEngine,
};
pub use error::{AudioCaptureError, ModelError, SttError, SubtitleDeliveryError, TranslationError};
pub use history::{FinalTranscriptEntry, TranscriptHistory};
pub use ids::{ModelId, Revision, SegmentId, SessionId};
pub use language::{Language, RecognitionLanguage};
pub use models::{format_size, ModelDescriptor, ModelFormat, ModelRole};
pub use pipeline::{
    SegmentBuffer, SpeechStream, SpeechUpdate, StreamConfig, StreamStats, SubtitleAssembler,
};
pub use session::{
    BrowserConnectionStatus, EngineStatus, SessionTransitionError, TranslationSession,
};
pub use speech::{SpeechSegment, SpeechSegmentKind};
pub use subtitle::{
    ApplyOutcome, SegmentTracker, SubtitleEvent, SubtitleStage, SubtitleState, PROTOCOL_VERSION,
};
pub use translation::{TranslationContext, TranslationOutput, TranslationRequest};
pub use vad::{SpeechRun, SpeechSegmenter, VadConfig, VadFrame};
