//! whisper.cpp speech recognition through `whisper-rs`.
//!
//! One [`WhisperEngine`] owns one loaded model context shared by every
//! inference state it creates, so a session never loads duplicate model
//! instances. Inference is synchronous and CPU-bound; callers run it on a
//! worker thread (the runtime does exactly that) so the UI never blocks.

use std::path::{Path, PathBuf};

use mox_core::{
    audio::AudioFrame,
    ids::SegmentId,
    language::Language,
    speech::{SpeechSegment, SpeechSegmentKind},
};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

use crate::SttError;

/// Languages the MVP recognizes, mapped to whisper.cpp language codes.
pub const SUPPORTED_LANGUAGES: [Language; 3] =
    [Language::English, Language::Japanese, Language::Chinese];

/// whisper.cpp language code for a [`Language`], or `None` for automatic
/// detection.
///
/// Only languages whisper.cpp is actually used for here map to a code:
/// English, Japanese, and Chinese. Vietnamese is an output language, and an
/// unknown `Other` tag is never forwarded as a hint (whisper would silently
/// fall back to English), so both select automatic detection instead.
pub fn language_code(language: Option<Language>) -> Option<&'static str> {
    match language? {
        Language::English => Some("en"),
        Language::Japanese => Some("ja"),
        Language::Chinese => Some("zh"),
        Language::Vietnamese | Language::Other(_) => None,
    }
}

/// True when whisper.cpp can be asked to recognize `language` explicitly.
pub fn is_recognizable(language: &Language) -> bool {
    language.is_recognizable()
}

/// Map whisper.cpp's detected language id back to a domain language.
pub fn language_from_id(id: i32) -> Option<Language> {
    let code = whisper_rs::get_lang_str(id)?;
    match code {
        "en" => Some(Language::English),
        "ja" => Some(Language::Japanese),
        "zh" => Some(Language::Chinese),
        other => Some(Language::Other(other.to_owned())),
    }
}

/// Tuning for transcription.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WhisperParams {
    /// Recognition language hint; `None` lets the model detect it.
    pub language: Option<Language>,
    /// Worker threads; `0` uses the available parallelism.
    pub threads: usize,
    /// Translation flag is always off: mox translates with its own engine.
    pub translate: bool,
}

impl WhisperParams {
    fn thread_count(&self) -> i32 {
        let count = if self.threads == 0 {
            std::thread::available_parallelism().map_or(4, |n| n.get())
        } else {
            self.threads
        };
        i32::try_from(count).unwrap_or(i32::MAX).max(1)
    }
}

/// One decoded transcript with source-relative timing.
#[derive(Debug, Clone, PartialEq)]
pub struct Transcription {
    pub text: String,
    pub language: Option<Language>,
    /// Offset of the first decoded word inside the fed audio.
    pub start: std::time::Duration,
    pub end: std::time::Duration,
    /// Mean per-segment confidence in `0.0..=1.0`, when the model reports it.
    pub confidence: Option<f32>,
}

/// whisper.cpp engine holding at most one loaded model.
pub struct WhisperEngine {
    context: Option<WhisperContext>,
    model_path: Option<PathBuf>,
    params: WhisperParams,
    /// Reused inference state: creating one allocates ~180 MB of compute
    /// buffers, so it is kept across windows and dropped with the model.
    state: Option<WhisperState>,
}

impl std::fmt::Debug for WhisperEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WhisperEngine")
            .field("model_path", &self.model_path)
            .field("params", &self.params)
            .finish_non_exhaustive()
    }
}

impl Default for WhisperEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl WhisperEngine {
    pub fn new() -> Self {
        Self {
            context: None,
            model_path: None,
            params: WhisperParams::default(),
            state: None,
        }
    }

    /// Load a ggml whisper model, replacing any previously loaded one.
    pub fn load_model(&mut self, path: impl AsRef<Path>) -> Result<(), SttError> {
        let path = path.as_ref();
        if !path.is_file() {
            return Err(SttError::InvalidModel(path.display().to_string()));
        }
        // Release the previous model first so two models never coexist.
        self.unload_model();
        let context = WhisperContext::new_with_params(path, WhisperContextParameters::default())
            .map_err(|error| SttError::InvalidModel(error.to_string()))?;
        self.context = Some(context);
        self.model_path = Some(path.to_path_buf());
        Ok(())
    }

    /// True when a model is loaded.
    pub fn is_loaded(&self) -> bool {
        self.context.is_some()
    }

    pub fn loaded_model(&self) -> Option<&Path> {
        self.model_path.as_deref()
    }

    /// Release the model and every inference state derived from it.
    pub fn unload_model(&mut self) {
        // The state holds the context alive, so drop it first.
        self.state = None;
        // Dropping the context happens only when no state holds it alive;
        // states are created per call and dropped before returning.
        self.context = None;
        self.model_path = None;
    }

    pub fn params(&self) -> &WhisperParams {
        &self.params
    }

    pub fn set_params(&mut self, params: WhisperParams) {
        self.params = params;
    }

    fn state(&mut self) -> Result<&mut WhisperState, SttError> {
        if self.state.is_none() {
            let state = self
                .context
                .as_ref()
                .ok_or(SttError::NoModelLoaded)?
                .create_state()
                .map_err(|error| SttError::Inference(error.to_string()))?;
            self.state = Some(state);
        }
        self.state.as_mut().ok_or(SttError::NoModelLoaded)
    }

    /// Transcribe a complete speech segment.
    ///
    /// `language` overrides the configured hint for this call.
    pub fn transcribe(
        &mut self,
        audio: &AudioFrame,
        language: Option<Language>,
    ) -> Result<Transcription, SttError> {
        self.transcribe_samples(audio.samples(), language)
    }

    /// Transcribe raw 16 kHz mono samples.
    pub fn transcribe_samples(
        &mut self,
        samples: &[f32],
        language: Option<Language>,
    ) -> Result<Transcription, SttError> {
        if !self.is_loaded() {
            return Err(SttError::NoModelLoaded);
        }
        if samples.is_empty() {
            return Err(SttError::EmptyAudio);
        }
        // whisper.cpp needs at least a short window; very short inputs are
        // still valid and simply yield no words.
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let language = language.or_else(|| self.params.language.clone());
        params.set_language(language_code(language.clone()));
        // An explicit hint switches detection off in whisper.cpp; keeping the
        // two in sync is what makes Auto Detect actually detect.
        params.set_detect_language(language_code(language.clone()).is_none());
        params.set_translate(self.params.translate);
        params.set_n_threads(self.params.thread_count());
        let state = self.state()?;
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_no_context(true);
        params.set_suppress_blank(true);

        state
            .full(params, samples)
            .map_err(|error| SttError::Inference(error.to_string()))?;

        let detected = language_from_id(state.full_lang_id_from_state());
        let mut text = String::new();
        let mut first = None;
        let mut last = 0i64;
        let mut confidence = None::<f32>;
        for index in 0..state.full_n_segments() {
            let Some(segment) = state.get_segment(index) else {
                continue;
            };
            let start = segment.start_timestamp();
            let end = segment.end_timestamp();
            let piece = segment
                .to_str_lossy()
                .map_err(|e| SttError::Inference(e.to_string()))?;
            let piece = piece.trim();
            if piece.is_empty() {
                continue;
            }
            first.get_or_insert(start);
            last = last.max(end);
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(piece);
            if let Some(probability) = segment_confidence(&segment) {
                confidence = Some(match confidence {
                    Some(previous) => (previous + probability) / 2.0,
                    None => probability,
                });
            }
        }

        // Whisper timestamps are in centiseconds.
        let to_duration = |value: i64| std::time::Duration::from_millis(value.max(0) as u64 * 10);
        Ok(Transcription {
            text,
            language: detected.or(language),
            start: first.map_or(std::time::Duration::ZERO, to_duration),
            end: to_duration(last),
            confidence,
        })
    }

    /// Transcribe as a provisional [`SpeechSegment`].
    pub fn transcribe_partial(
        &mut self,
        segment_id: SegmentId,
        audio: &AudioFrame,
        language: Option<Language>,
    ) -> Result<SpeechSegment, SttError> {
        let result = self.transcribe(audio, language)?;
        Ok(segment_from(
            segment_id,
            audio,
            SpeechSegmentKind::Partial,
            result,
        ))
    }

    /// Transcribe as a finalized [`SpeechSegment`].
    pub fn transcribe_final(
        &mut self,
        segment_id: SegmentId,
        audio: &AudioFrame,
        language: Option<Language>,
    ) -> Result<SpeechSegment, SttError> {
        let result = self.transcribe(audio, language)?;
        Ok(segment_from(
            segment_id,
            audio,
            SpeechSegmentKind::Final,
            result,
        ))
    }
}

fn segment_confidence(segment: &whisper_rs::WhisperSegment<'_>) -> Option<f32> {
    let mut sum = 0.0f32;
    let mut count = 0u32;
    for index in 0..segment.n_tokens().max(0) {
        if let Some(token) = segment.get_token(index) {
            sum += token.token_probability();
            count += 1;
        }
    }
    (count > 0).then(|| sum / count as f32)
}

fn segment_from(
    segment_id: SegmentId,
    audio: &AudioFrame,
    kind: SpeechSegmentKind,
    result: Transcription,
) -> SpeechSegment {
    // Keep the VAD-provided boundaries: they describe the speech itself,
    // while whisper's offsets are relative to the trimmed window.
    SpeechSegment {
        segment_id,
        kind,
        start: audio.start(),
        end: audio.end(),
        language: result.language,
        text: result.text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_mapping_roundtrips_supported_languages() {
        for language in SUPPORTED_LANGUAGES {
            let code = language_code(Some(language.clone())).expect("code");
            let id = whisper_rs::get_lang_id(code).expect("id");
            assert_eq!(language_from_id(id), Some(language));
        }
        assert_eq!(language_code(None), None);
        // Vietnamese is never a recognition input.
        assert_eq!(language_code(Some(Language::Vietnamese)), None);
    }

    #[test]
    fn recognizable_languages_match_the_initial_product_set() {
        assert!(is_recognizable(&Language::English));
        assert!(is_recognizable(&Language::Japanese));
        assert!(is_recognizable(&Language::Chinese));
        assert!(!is_recognizable(&Language::Vietnamese));
        assert!(!is_recognizable(&Language::Other("ko".to_owned())));
    }

    #[test]
    fn engine_without_model_reports_it() {
        let mut engine = WhisperEngine::new();
        assert!(!engine.is_loaded());
        assert_eq!(
            engine.transcribe_samples(&[0.1; 160], None).unwrap_err(),
            SttError::NoModelLoaded
        );
    }

    #[test]
    fn missing_model_file_is_rejected() {
        let mut engine = WhisperEngine::new();
        assert!(matches!(
            engine.load_model("/nonexistent/ggml.bin"),
            Err(SttError::InvalidModel(_))
        ));
        assert!(!engine.is_loaded());
    }
}
