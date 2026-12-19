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
pub mod history_store;
pub mod ids;
pub mod language;
pub mod metrics;
pub mod models;
pub mod paths;
pub mod pipeline;
pub mod session;
pub mod settings;
pub mod speech;
pub mod subprocess;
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
pub use history_store::{HistoryError, HistoryStore, Retention, SessionRecord, HISTORY_EXTENSION};
pub use ids::{ModelId, Revision, SegmentId, SessionId};
pub use language::{Language, RecognitionLanguage, TranslationLanguage};
pub use metrics::{LatencySummary, LatencyTracker, PipelineLatency};
pub use models::{format_size, ModelDescriptor, ModelFormat, ModelRole};
pub use paths::{default_data_dir, default_history_dir, default_model_dir};
pub use pipeline::{
    SegmentBuffer, SpeechStream, SpeechUpdate, StreamConfig, StreamStats, SubtitleAssembler,
};
pub use session::{
    BrowserConnectionStatus, EngineStatus, SessionTransitionError, TranslationSession,
};
pub use settings::{ConfigError, LoadedConfig, SettingsStore, CONFIG_FILE_NAME};
pub use speech::{SpeechSegment, SpeechSegmentKind};
pub use subprocess::{
    executable_name, resolve_sibling_executable, sibling_executable_candidates, STT_HELPER_NAME,
};
pub use subtitle::{
    ApplyOutcome, SegmentTracker, SubtitleEvent, SubtitleStage, SubtitleState, SubtitleTiming,
    PROTOCOL_VERSION,
};
pub use translation::{TranslationContext, TranslationOutput, TranslationRequest};
pub use vad::{SpeechRun, SpeechSegmenter, VadConfig, VadFrame};
