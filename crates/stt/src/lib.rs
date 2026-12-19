//! Speech recognition: Silero VAD speech segmentation and whisper.cpp
//! transcription.
//!
//! ```text
//! 16 kHz PCM -> SileroVad -> mox_core::SpeechSegmenter -> WhisperEngine
//! ```
//!
//! Both engines are synchronous. The runtime drives them from a worker
//! thread so the GPUI thread is never blocked.
//!
//! Native acceleration comes from the `whisper-rs` (whisper.cpp/ggml) and
//! `silero` (ONNX Runtime) bindings; this crate itself forbids `unsafe`.

#![forbid(unsafe_code)]

pub mod vad;
pub mod whisper;

use std::path::Path;

use mox_core::{
    audio::AudioFrame,
    ids::SegmentId,
    language::Language,
    speech::{SpeechSegment, SpeechSegmentKind},
    SttEngine,
};

pub use vad::{detect_runs, speech_options, SileroVad};
pub use whisper::{
    is_recognizable, language_code, language_from_id, Transcription, WhisperEngine, WhisperParams,
    SUPPORTED_LANGUAGES,
};

/// Model window the Silero VAD consumes at 16 kHz (32 ms).
pub const VAD_FRAME_SAMPLES: usize = 512;

/// Sample rate of the VAD and speech recognition front-end.
pub const VAD_SAMPLE_RATE: u32 = 16_000;

/// Failures from the speech recognition stack.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SttError {
    #[error("no speech recognition model is loaded")]
    NoModelLoaded,
    #[error("the speech recognition model is invalid or unsupported: {0}")]
    InvalidModel(String),
    #[error("speech recognition failed: {0}")]
    Inference(String),
    #[error("voice activity detection failed: {0}")]
    Vad(String),
    #[error("the segment contains no usable audio")]
    EmptyAudio,
}

impl From<SttError> for mox_core::SttError {
    fn from(error: SttError) -> Self {
        match error {
            SttError::NoModelLoaded => mox_core::SttError::NoModelLoaded,
            SttError::InvalidModel(message) => mox_core::SttError::InvalidModel(message),
            SttError::Inference(message) | SttError::Vad(message) => {
                mox_core::SttError::Inference(message)
            }
            SttError::EmptyAudio => mox_core::SttError::EmptyAudio,
        }
    }
}

/// Which native backend this build uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SttBackend {
    /// whisper.cpp through `whisper-rs`.
    WhisperCpp,
}

impl SttBackend {
    pub fn name(self) -> &'static str {
        match self {
            SttBackend::WhisperCpp => "whisper.cpp",
        }
    }
}

/// The production recognition engine: one whisper model plus its params.
#[derive(Debug, Default)]
pub struct LocalSttEngine {
    inner: WhisperEngine,
}

impl LocalSttEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn backend(&self) -> SttBackend {
        SttBackend::WhisperCpp
    }

    pub fn whisper(&self) -> &WhisperEngine {
        &self.inner
    }

    pub fn whisper_mut(&mut self) -> &mut WhisperEngine {
        &mut self.inner
    }
}

impl SttEngine for LocalSttEngine {
    fn load_model(&mut self, path: &Path) -> Result<(), mox_core::SttError> {
        self.inner.load_model(path).map_err(Into::into)
    }

    fn unload_model(&mut self) {
        self.inner.unload_model();
    }

    fn loaded_model(&self) -> Option<&Path> {
        self.inner.loaded_model()
    }

    fn transcribe(
        &mut self,
        audio: &AudioFrame,
        language: Option<Language>,
    ) -> Result<SpeechSegment, mox_core::SttError> {
        self.inner
            .transcribe_final(SegmentId::FIRST, audio, language)
            .map_err(Into::into)
    }
}

/// Convert a partial transcript into a provisional segment.
pub fn partial_segment(
    segment_id: SegmentId,
    start: std::time::Duration,
    end: std::time::Duration,
    language: Option<Language>,
    text: impl Into<String>,
) -> SpeechSegment {
    SpeechSegment {
        segment_id,
        kind: SpeechSegmentKind::Partial,
        start,
        end,
        language,
        text: text.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use mox_core::audio::SampleRate;

    use super::*;

    #[test]
    fn backend_name_is_whisper_cpp() {
        assert_eq!(LocalSttEngine::new().backend().name(), "whisper.cpp");
    }

    #[test]
    fn engine_reports_missing_model_without_fabricating_output() {
        let mut engine = LocalSttEngine::new();
        let audio = AudioFrame::new(vec![0.1; 16_000], SampleRate::STT_INPUT, Duration::ZERO);
        assert_eq!(
            engine.transcribe(&audio, None).unwrap_err(),
            mox_core::SttError::NoModelLoaded
        );
    }

    #[test]
    fn stt_errors_map_onto_core_errors() {
        assert_eq!(
            mox_core::SttError::from(SttError::Vad("boom".into())),
            mox_core::SttError::Inference("boom".into())
        );
        assert_eq!(
            mox_core::SttError::from(SttError::EmptyAudio),
            mox_core::SttError::EmptyAudio
        );
    }

    #[test]
    fn partial_segment_is_marked_partial() {
        let segment = partial_segment(
            SegmentId::FIRST,
            Duration::ZERO,
            Duration::from_millis(400),
            None,
            "こんに",
        );
        assert_eq!(segment.kind, SpeechSegmentKind::Partial);
        assert!(!segment.is_final());
    }
}
