//! Voice activity detection contracts and speech segmentation.
//!
//! The neural detector itself lives in `stt` (Silero VAD). This module owns
//! the platform-independent parts: tuning parameters, per-frame events, and
//! the [`SpeechSegmenter`] that turns frame probabilities into bounded speech
//! segments while preserving the original audio timeline.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Sample rate of the speech front-end (VAD and whisper both consume this).
pub const STT_SAMPLE_RATE: u32 = 16_000;

/// Silero VAD model window at [`STT_SAMPLE_RATE`] (32 ms).
pub const STT_FRAME_SAMPLES: usize = 512;

/// Tuning for the streaming voice activity detector.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VadConfig {
    /// Probability at or above which speech opens (hysteresis high mark).
    pub start_threshold: f32,
    /// Probability below which a speech run may close.
    pub end_threshold: f32,
    /// Shorter runs are discarded as noise.
    pub min_speech: Duration,
    /// Silence that must be observed before a run closes.
    pub min_silence: Duration,
    /// A run longer than this is force-split at a natural pause.
    pub max_speech: Duration,
    /// Extra audio kept before and after each run.
    pub speech_pad: Duration,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            start_threshold: 0.5,
            end_threshold: 0.35,
            min_speech: Duration::from_millis(250),
            min_silence: Duration::from_millis(300),
            max_speech: Duration::from_secs(15),
            speech_pad: Duration::from_millis(64),
        }
    }
}

impl VadConfig {
    /// Clamp thresholds into the probability range and keep `end` at or
    /// below `start` so the hysteresis window is never inverted.
    pub fn sanitized(self) -> Self {
        let start = if self.start_threshold.is_finite() {
            self.start_threshold.clamp(0.01, 1.0)
        } else {
            0.5
        };
        let end = if self.end_threshold.is_finite() {
            self.end_threshold.clamp(0.01, start)
        } else {
            start
        };
        let non_zero = |d: Duration| d.max(Duration::from_millis(1));
        let max_speech = non_zero(self.max_speech);
        let min_speech = non_zero(self.min_speech).min(max_speech);
        Self {
            start_threshold: start,
            end_threshold: end,
            min_speech,
            min_silence: non_zero(self.min_silence),
            max_speech,
            speech_pad: self.speech_pad,
        }
    }
}

/// One VAD decision emitted per model frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadFrame {
    /// Speech probability in `0.0..=1.0`.
    pub probability: f32,
    /// True while a speech run is open.
    pub in_speech: bool,
}

/// A closed speech run reported by the segmenter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechRun {
    /// Source-relative start (padding applied, clamped at zero).
    pub start: Duration,
    /// Source-relative end (padding applied).
    pub end: Duration,
    /// True when the run was cut at [`VadConfig::max_speech`].
    pub cut: bool,
}

impl SpeechRun {
    pub fn duration(&self) -> Duration {
        self.end.saturating_sub(self.start)
    }
}

/// Stateless-per-frame speech segmenter driven by Silero probabilities.
///
/// The caller feeds exactly one probability per model frame (512 samples at
/// 16 kHz) and receives closed [`SpeechRun`]s. Boundaries are always derived
/// from the sample timeline, so segment timestamps survive resampling and
/// frame drops unchanged.
#[derive(Debug, Clone)]
pub struct SpeechSegmenter {
    config: VadConfig,
    frame_samples: u64,
    sample_rate: u32,
    /// Total samples consumed so far.
    cursor: u64,
    /// Sample where the open run's raw speech began.
    raw_start: Option<u64>,
    /// Last sample that was still speech in the open run.
    last_speech: u64,
}

impl SpeechSegmenter {
    /// `frame_samples` is the model window size (512 at 16 kHz) and
    /// `sample_rate` the rate of the timeline in Hz.
    pub fn new(config: VadConfig, frame_samples: usize, sample_rate: u32) -> Self {
        Self {
            config: config.sanitized(),
            frame_samples: frame_samples.max(1) as u64,
            sample_rate: sample_rate.max(1),
            cursor: 0,
            raw_start: None,
            last_speech: 0,
        }
    }

    pub fn config(&self) -> VadConfig {
        self.config
    }

    /// Reconfigure mid-stream; the open run keeps its boundaries.
    pub fn set_config(&mut self, config: VadConfig) {
        self.config = config.sanitized();
    }

    /// True while a speech run is open.
    pub fn in_speech(&self) -> bool {
        self.raw_start.is_some()
    }

    /// Source-relative start of the open run's raw speech, if one is open.
    pub fn current_run_start(&self) -> Option<Duration> {
        self.raw_start.map(|start| self.samples_to_duration(start))
    }

    /// Source-relative time of the next sample to be consumed.
    pub fn position(&self) -> Duration {
        self.samples_to_duration(self.cursor)
    }

    fn samples_to_duration(&self, samples: u64) -> Duration {
        Duration::from_secs_f64(samples as f64 / f64::from(self.sample_rate))
    }

    fn duration_to_samples(&self, duration: Duration) -> u64 {
        (duration.as_secs_f64() * f64::from(self.sample_rate)).round() as u64
    }

    fn build_run(&self, raw_start: u64, raw_end: u64, cut: bool) -> Option<SpeechRun> {
        let pad = self.duration_to_samples(self.config.speech_pad);
        let start = raw_start.saturating_sub(pad);
        let end = raw_end.saturating_add(pad);
        let min_len = self.duration_to_samples(self.config.min_speech);
        if raw_end.saturating_sub(raw_start) < min_len {
            return None;
        }
        Some(SpeechRun {
            start: self.samples_to_duration(start),
            end: self.samples_to_duration(end),
            cut,
        })
    }

    /// Feed one frame probability. Returns a closed run when this frame ends
    /// one (or force-splits an over-long one).
    pub fn push(&mut self, probability: f32) -> Option<SpeechRun> {
        let probability = if probability.is_finite() {
            probability.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let frame_start = self.cursor;
        self.cursor += self.frame_samples;
        let frame_end = self.cursor;

        match self.raw_start {
            None => {
                if probability >= self.config.start_threshold {
                    self.raw_start = Some(frame_start);
                    self.last_speech = frame_end;
                }
                None
            }
            Some(raw_start) => {
                if probability >= self.config.end_threshold {
                    self.last_speech = frame_end;
                }
                let max = self.duration_to_samples(self.config.max_speech);
                if frame_end.saturating_sub(raw_start) >= max {
                    let run = self
                        .build_run(raw_start, self.last_speech.max(frame_start), true)
                        .or(Some(SpeechRun {
                            start: self.samples_to_duration(raw_start),
                            end: self.samples_to_duration(frame_end),
                            cut: true,
                        }));
                    self.raw_start = None;
                    return run;
                }
                let silence = frame_end.saturating_sub(self.last_speech);
                if probability < self.config.end_threshold
                    && silence >= self.duration_to_samples(self.config.min_silence)
                {
                    let run = self.build_run(raw_start, self.last_speech, false);
                    self.raw_start = None;
                    return run;
                }
                None
            }
        }
    }

    /// Close the open run at the end of the stream.
    pub fn finish(&mut self) -> Option<SpeechRun> {
        let raw_start = self.raw_start.take()?;
        self.build_run(raw_start, self.last_speech, false)
    }

    /// Forget the open run and timeline offset (used when a stream resets).
    pub fn reset(&mut self) {
        self.cursor = 0;
        self.raw_start = None;
        self.last_speech = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: usize = 512; // 32 ms at 16 kHz

    fn segmenter() -> SpeechSegmenter {
        SpeechSegmenter::new(VadConfig::default(), FRAME, 16_000)
    }

    #[test]
    fn silence_never_opens_a_run() {
        let mut seg = segmenter();
        for _ in 0..50 {
            assert_eq!(seg.push(0.01), None);
        }
        assert!(!seg.in_speech());
        assert_eq!(seg.finish(), None);
    }

    #[test]
    fn short_speech_is_discarded_by_min_speech() {
        let mut seg = segmenter();
        let mut run = None;
        // Two speech frames (~64 ms) are below the 250 ms minimum.
        run = run.or(seg.push(0.9));
        run = run.or(seg.push(0.9));
        for _ in 0..12 {
            run = run.or(seg.push(0.05));
        }
        assert_eq!(run, None);
    }

    #[test]
    fn sustained_speech_closes_after_silence_with_padding() {
        let mut seg = segmenter();
        let mut run = None;
        for i in 0..20 {
            // 20 speech frames = 640 ms.
            run = run.or(seg.push(if i == 0 { 0.9 } else { 0.8 }));
        }
        for _ in 0..12 {
            // ~384 ms of silence exceeds min_silence.
            run = run.or(seg.push(0.05));
        }
        let run = run.expect("run closed");
        assert!(!run.cut);
        assert!(run.duration() >= Duration::from_millis(640));
        assert_eq!(run.start, Duration::from_millis(0));
        assert!(!seg.in_speech());
    }

    #[test]
    fn over_long_speech_is_force_cut_at_max_speech() {
        let mut seg = SpeechSegmenter::new(
            VadConfig {
                max_speech: Duration::from_millis(640),
                ..VadConfig::default()
            },
            FRAME,
            16_000,
        );
        let mut cut = None;
        for _ in 0..40 {
            if let Some(run) = seg.push(0.95) {
                cut = Some(run);
                break;
            }
        }
        let run = cut.expect("force-split run");
        assert!(run.cut);
        assert!(run.duration() >= Duration::from_millis(640));
    }

    #[test]
    fn finish_emits_the_open_run() {
        let mut seg = segmenter();
        for _ in 0..20 {
            seg.push(0.9);
        }
        let run = seg.finish().expect("trailing run");
        assert!(!run.cut);
        assert!(run.duration() >= Duration::from_millis(640));
        assert_eq!(seg.finish(), None);
    }

    #[test]
    fn non_finite_and_out_of_range_probabilities_are_sanitized() {
        let mut seg = segmenter();
        assert_eq!(seg.push(f32::NAN), None);
        assert!(!seg.in_speech());
        for _ in 0..20 {
            seg.push(5.0);
        }
        assert!(seg.in_speech());
    }

    #[test]
    fn config_sanitization_keeps_hysteresis_ordered() {
        let config = VadConfig {
            start_threshold: 0.3,
            end_threshold: 0.9,
            max_speech: Duration::ZERO,
            ..VadConfig::default()
        }
        .sanitized();
        assert!(config.end_threshold <= config.start_threshold);
        assert!(config.max_speech > Duration::ZERO);
    }
}
