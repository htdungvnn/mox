//! Streaming voice activity detection backed by Silero VAD.
//!
//! The ONNX model (bundled with the `silero` crate) is stateful: it consumes
//! fixed 512-sample windows at 16 kHz and carries recurrent memory between
//! windows. [`SileroVad`] owns one session and one stream state, feeds
//! arbitrary-length PCM through it, and reports one probability per model
//! frame plus the open speech state.
//!
//! No energy heuristic stands in for the model: when the ONNX backend cannot
//! run, construction fails and the error is reported.

use mox_core::{SpeechRun, SpeechSegmenter, VadConfig, VadFrame};
use silero::{
    SampleRate, Session, SpeechOptions, SpeechSegmenter as RunSegmenter, StreamState,
};

use crate::{SttError, VAD_FRAME_SAMPLES, VAD_SAMPLE_RATE};

/// Streaming Silero VAD over 16 kHz mono PCM.
pub struct SileroVad {
    session: Session,
    stream: StreamState,
    config: VadConfig,
    in_speech: bool,
    frames_processed: u64,
}

impl std::fmt::Debug for SileroVad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SileroVad")
            .field("config", &self.config)
            .field("in_speech", &self.in_speech)
            .field("frames_processed", &self.frames_processed)
            .finish_non_exhaustive()
    }
}

impl SileroVad {
    /// Load the bundled Silero VAD model with the default tuning.
    pub fn new() -> Result<Self, SttError> {
        Self::with_config(VadConfig::default())
    }

    pub fn with_config(config: VadConfig) -> Result<Self, SttError> {
        let session = Session::bundled().map_err(|error| SttError::Vad(error.to_string()))?;
        let stream = StreamState::new(SampleRate::Rate16k);
        Ok(Self {
            session,
            stream,
            config: config.sanitized(),
            in_speech: false,
            frames_processed: 0,
        })
    }

    pub fn config(&self) -> VadConfig {
        self.config
    }

    pub fn set_config(&mut self, config: VadConfig) {
        self.config = config.sanitized();
    }

    /// True while the model considers the stream to contain speech.
    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    pub fn frames_processed(&self) -> u64 {
        self.frames_processed
    }

    fn decide(&mut self, probability: f32) -> VadFrame {
        self.frames_processed += 1;
        if probability >= self.config.start_threshold {
            self.in_speech = true;
        } else if probability < self.config.end_threshold {
            self.in_speech = false;
        }
        VadFrame {
            probability,
            in_speech: self.in_speech,
        }
    }

    /// Feed 16 kHz mono PCM. Any pending samples shorter than one model frame
    /// are retained internally, so callers may pass arbitrary chunk sizes.
    ///
    /// Returns one [`VadFrame`] per completed model window, in order.
    pub fn process(&mut self, samples: &[f32]) -> Result<Vec<VadFrame>, SttError> {
        let probabilities = self
            .session
            .process_stream(&mut self.stream, samples)
            .map_err(|error| SttError::Vad(error.to_string()))?
            .to_vec();
        Ok(probabilities
            .into_iter()
            .map(|probability| self.decide(probability))
            .collect())
    }

    /// Flush the leftover tail of the stream (zero-padded to one model frame).
    pub fn finish(&mut self) -> Result<Option<VadFrame>, SttError> {
        let probability = self
            .session
            .flush_stream(&mut self.stream)
            .map_err(|error| SttError::Vad(error.to_string()))?;
        Ok(probability.map(|probability| self.decide(probability)))
    }

    /// Drop recurrent state so the next `process` starts a fresh stream.
    pub fn reset(&mut self) {
        self.stream.reset();
        self.in_speech = false;
    }

    /// Segmenter tuned with this detector's configuration.
    pub fn segmenter(&self) -> SpeechSegmenter {
        SpeechSegmenter::new(self.config, VAD_FRAME_SAMPLES, VAD_SAMPLE_RATE)
    }
}

/// The Silero run-segmenter options matching a [`VadConfig`].
pub fn speech_options(config: VadConfig) -> SpeechOptions {
    let config = config.sanitized();
    let mut options = SpeechOptions::default();
    options.set_sample_rate(SampleRate::Rate16k);
    options.set_start_threshold(config.start_threshold);
    options.set_end_threshold(config.end_threshold);
    options.set_min_run_duration(config.min_speech);
    options.set_min_gap_duration(config.min_silence);
    options.set_max_run_duration(config.max_speech);
    options.set_pad(config.speech_pad);
    options
}

fn to_run(run: silero::zuoer::Run) -> SpeechRun {
    SpeechRun {
        start: std::time::Duration::from_secs_f64(run.start_seconds()),
        end: std::time::Duration::from_secs_f64(run.end_seconds()),
        cut: false,
    }
}

/// One-shot segmentation of a complete buffer with the Silero backend.
///
/// Used by offline verification; the streaming path uses [`SileroVad`] and
/// [`mox_core::SpeechSegmenter`].
pub fn detect_runs(samples: &[f32], config: VadConfig) -> Result<Vec<SpeechRun>, SttError> {
    let mut session = Session::bundled().map_err(|error| SttError::Vad(error.to_string()))?;
    let mut stream = StreamState::new(SampleRate::Rate16k);
    let mut segmenter = RunSegmenter::new(speech_options(config));
    segmenter.set_frame_hop(VAD_FRAME_SAMPLES);

    let mut runs = Vec::new();
    let probabilities = session
        .process_stream(&mut stream, samples)
        .map_err(|error| SttError::Vad(error.to_string()))?
        .to_vec();
    segmenter.push_probabilities(&probabilities);
    while let Some(run) = segmenter.pop_pending() {
        runs.push(to_run(run));
    }
    if let Some(probability) = session
        .flush_stream(&mut stream)
        .map_err(|error| SttError::Vad(error.to_string()))?
    {
        segmenter.push_probabilities(&[probability]);
    }
    while let Some(run) = segmenter.pop_pending() {
        runs.push(to_run(run));
    }
    if let Some(run) = segmenter.finish() {
        runs.push(to_run(run));
    }
    Ok(runs)
}
