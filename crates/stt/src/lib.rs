//! Speech recognition engine surface.
//!
//! Phase 1 provides capability metadata and the [`SttEngine`] boundary. The
//! whisper.cpp binding is integrated in Phase 3.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use mox_core::{
    audio::AudioFrame,
    language::Language,
    speech::{SpeechSegment, SpeechSegmentKind},
    SttEngine, SttError,
};

/// Which native backend this build will use.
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

/// Languages the MVP recognizes.
pub const SUPPORTED_LANGUAGES: [Language; 3] =
    [Language::English, Language::Japanese, Language::Chinese];

/// Engine that holds a loaded model but has no inference backend yet.
///
/// `transcribe` returns [`SttError::Inference`] until Phase 3 wires the real
/// whisper.cpp decoder. Nothing here fabricates transcripts.
#[derive(Debug, Default)]
pub struct PlaceholderSttEngine {
    model_path: Option<PathBuf>,
    next_segment: u64,
}

impl PlaceholderSttEngine {
    pub fn backend(&self) -> SttBackend {
        SttBackend::WhisperCpp
    }
}

impl SttEngine for PlaceholderSttEngine {
    fn load_model(&mut self, path: &Path) -> Result<(), SttError> {
        if !path.is_file() {
            return Err(SttError::InvalidModel(path.display().to_string()));
        }
        self.model_path = Some(path.to_path_buf());
        Ok(())
    }

    fn unload_model(&mut self) {
        self.model_path = None;
    }

    fn loaded_model(&self) -> Option<&Path> {
        self.model_path.as_deref()
    }

    fn transcribe(
        &mut self,
        audio: &AudioFrame,
        _language: Option<Language>,
    ) -> Result<SpeechSegment, SttError> {
        if self.model_path.is_none() {
            return Err(SttError::NoModelLoaded);
        }
        if audio.is_empty() {
            return Err(SttError::EmptyAudio);
        }
        self.next_segment += 1;
        Err(SttError::Inference(format!(
            "whisper.cpp inference is not wired yet (segment {}); see Phase 3",
            self.next_segment
        )))
    }
}

/// Convert a partial transcript into a provisional segment.
pub fn partial_segment(
    segment_id: mox_core::ids::SegmentId,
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
    use std::{path::Path, time::Duration};

    use mox_core::{audio::SampleRate, ids::SegmentId};

    use super::*;

    #[test]
    fn placeholder_reports_missing_model() {
        let mut engine = PlaceholderSttEngine::default();
        let audio = AudioFrame::new(vec![0.1; 16_000], SampleRate::STT_INPUT, Duration::ZERO);
        assert_eq!(
            engine.transcribe(&audio, None).unwrap_err(),
            SttError::NoModelLoaded
        );
    }

    #[test]
    fn placeholder_rejects_missing_model_file() {
        let mut engine = PlaceholderSttEngine::default();
        let err = engine.load_model(Path::new("/nonexistent/whisper.bin"));
        assert!(matches!(err, Err(SttError::InvalidModel(_))));
    }

    #[test]
    fn placeholder_never_invents_transcripts() {
        let path = std::env::temp_dir().join(format!("mox-whisper-{}.bin", std::process::id()));
        std::fs::write(&path, b"not really a model").expect("write");
        let mut engine = PlaceholderSttEngine::default();
        engine.load_model(&path).expect("load");
        let audio = AudioFrame::new(vec![0.1; 16_000], SampleRate::STT_INPUT, Duration::ZERO);
        let err = engine
            .transcribe(&audio, Some(Language::English))
            .unwrap_err();
        assert!(matches!(err, SttError::Inference(_)));
        std::fs::remove_file(&path).expect("cleanup");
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
