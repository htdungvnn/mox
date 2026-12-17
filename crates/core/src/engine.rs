//! Engine interfaces implemented by infrastructure crates.
//!
//! Every trait here is platform-independent: no native OS types may leak
//! through. Implementations live in `platform-macos`, `stt`, `translator`,
//! `models`, and `local-bridge`.

use std::{path::PathBuf, sync::mpsc::Sender};

use crate::{
    audio::{AudioDeviceInfo, AudioFrame, AudioSource},
    error::{AudioCaptureError, ModelError, SttError, SubtitleDeliveryError, TranslationError},
    ids::ModelId,
    language::Language,
    models::ModelDescriptor,
    speech::SpeechSegment,
    subtitle::SubtitleEvent,
    translation::{TranslationOutput, TranslationRequest},
};

/// Receives captured audio frames on the pipeline side.
///
/// Implementations must be non-blocking: capture callbacks never wait on
/// inference (SPEC §18.5).
pub trait AudioFrameSink: Send {
    fn on_frame(&mut self, frame: AudioFrame);
}

/// Native audio capture for one platform.
pub trait AudioCapture: Send {
    /// Devices that can be captured right now.
    fn available_devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioCaptureError>;

    /// Begin capturing `source` from an optional device id.
    fn start(
        &mut self,
        source: AudioSource,
        device: Option<&str>,
        sink: Box<dyn AudioFrameSink>,
    ) -> Result<(), AudioCaptureError>;

    /// Stop capturing and release native resources.
    fn stop(&mut self) -> Result<(), AudioCaptureError>;

    /// True between a successful `start` and `stop`.
    fn is_running(&self) -> bool;
}

/// Speech recognition engine (whisper.cpp in production).
pub trait SttEngine: Send {
    fn load_model(&mut self, path: &std::path::Path) -> Result<(), SttError>;

    fn unload_model(&mut self);

    fn loaded_model(&self) -> Option<&std::path::Path>;

    /// Recognize a complete speech segment.
    fn transcribe(
        &mut self,
        audio: &AudioFrame,
        language: Option<Language>,
    ) -> Result<SpeechSegment, SttError>;
}

/// Translation engine (llama.cpp/Qwen in production).
///
/// A single instance serves both Instant and Final requests (SPEC §9.4).
pub trait TranslatorEngine: Send {
    fn load_model(&mut self, path: &std::path::Path) -> Result<(), TranslationError>;

    fn unload_model(&mut self);

    fn loaded_model(&self) -> Option<&std::path::Path>;

    /// Translate one request. Implementations should treat superseded Instant
    /// requests as cancellable work.
    fn translate(
        &mut self,
        request: &TranslationRequest,
    ) -> Result<TranslationOutput, TranslationError>;
}

/// Discovers and manages locally installed models.
pub trait ModelRepository: Send {
    fn list(&self) -> Vec<ModelDescriptor>;

    fn get(&self, id: &ModelId) -> Option<ModelDescriptor>;

    /// Local path of an installed model file.
    fn path_of(&self, id: &ModelId) -> Result<PathBuf, ModelError>;

    /// Root directory where models are stored.
    fn storage_root(&self) -> PathBuf;
}

/// Destination for produced subtitle events.
///
/// The bridge fans events out to authenticated browser clients; the UI keeps
/// its own view of the same stream.
pub trait SubtitleSink: Send {
    fn publish(&mut self, event: SubtitleEvent) -> Result<(), SubtitleDeliveryError>;
}

/// Convenience adapter: a sink that forwards into a channel sender.
#[derive(Debug)]
pub struct ChannelSink {
    sender: Sender<SubtitleEvent>,
}

impl ChannelSink {
    pub fn new(sender: Sender<SubtitleEvent>) -> Self {
        Self { sender }
    }
}

impl SubtitleSink for ChannelSink {
    fn publish(&mut self, event: SubtitleEvent) -> Result<(), SubtitleDeliveryError> {
        self.sender
            .send(event)
            .map_err(|_| SubtitleDeliveryError::Disconnected)
    }
}

/// Controls a translation session's lifecycle.
///
/// Implemented by the application runtime wiring the session state machine to
/// the capture/STT/translation pipeline.
pub trait SessionController: Send {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Start a new session, returning its identifier.
    fn start(&mut self) -> Result<crate::ids::SessionId, Self::Error>;

    fn pause(&mut self) -> Result<(), Self::Error>;

    fn resume(&mut self) -> Result<(), Self::Error>;

    /// Stop the session and release pipeline resources.
    fn stop(&mut self) -> Result<(), Self::Error>;

    /// Current lifecycle state.
    fn status(&self) -> crate::session::EngineStatus;
}
