//! Structured error types shared by the engine, the pipeline, and the bridge.

use thiserror::Error;

/// Failures while capturing or validating audio.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AudioCaptureError {
    #[error("audio capture permission was denied")]
    PermissionDenied,
    #[error("the requested audio device is not available: {0}")]
    DeviceUnavailable(String),
    #[error("the audio capture backend failed: {0}")]
    Backend(String),
    #[error("capture is already running")]
    AlreadyRunning,
    #[error("capture is not running")]
    NotRunning,
}

/// Failures from the speech recognition engine.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SttError {
    #[error("no speech recognition model is loaded")]
    NoModelLoaded,
    #[error("the speech recognition model is invalid or unsupported: {0}")]
    InvalidModel(String),
    #[error("speech recognition failed: {0}")]
    Inference(String),
    #[error("the segment contains no usable audio")]
    EmptyAudio,
}

/// Failures from the translation engine.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TranslationError {
    #[error("no translation model is loaded")]
    NoModelLoaded,
    #[error("the translation model is invalid or unsupported: {0}")]
    InvalidModel(String),
    #[error("translation failed: {0}")]
    Inference(String),
    #[error("the translation request was cancelled")]
    Cancelled,
    #[error("the request belongs to a superseded revision and was discarded")]
    StaleRequest,
}

/// Failures from the model repository.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ModelError {
    #[error("unknown model: {0}")]
    UnknownModel(String),
    #[error("model file is missing: {0}")]
    NotInstalled(String),
    #[error("model integrity verification failed: {0}")]
    IntegrityCheckFailed(String),
    #[error("model download failed: {0}")]
    Download(String),
    #[error("model storage failed: {0}")]
    Storage(String),
}

/// Failures while delivering subtitle events to subscribers.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SubtitleDeliveryError {
    #[error("the subscriber has disconnected")]
    Disconnected,
    #[error("the subscriber queue is full")]
    Backpressure,
    #[error("the subscriber rejected the event: {0}")]
    Rejected(String),
}
