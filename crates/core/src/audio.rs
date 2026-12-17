//! Audio domain types shared by native capture backends and the pipeline.

use std::{fmt, time::Duration};

use serde::{Deserialize, Serialize};

/// Sample rate in hertz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SampleRate(u32);

impl SampleRate {
    /// Sample rate expected by the speech recognition front-end.
    pub const STT_INPUT: SampleRate = SampleRate(16_000);

    pub const fn new(hz: u32) -> Self {
        Self(hz)
    }

    pub const fn hz(self) -> u32 {
        self.0
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for SampleRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} Hz", self.0)
    }
}

/// Where captured audio comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSource {
    /// Operating-system audio output (what the browser is playing).
    #[default]
    SystemAudio,
    /// Microphone input.
    Microphone,
}

impl AudioSource {
    pub fn label(self) -> &'static str {
        match self {
            AudioSource::SystemAudio => "System Audio",
            AudioSource::Microphone => "Microphone",
        }
    }
}

/// Metadata about a selectable capture device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub source: AudioSource,
    pub sample_rate: Option<SampleRate>,
    pub is_default: bool,
}

/// One block of mono `f32` PCM delivered by a native capture backend.
///
/// Samples are normalized to `[-1.0, 1.0]` and the frame carries a
/// source-relative timestamp so downstream stages never have to guess.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioFrame {
    samples: Vec<f32>,
    sample_rate: SampleRate,
    start: Duration,
}

impl AudioFrame {
    pub fn new(samples: Vec<f32>, sample_rate: SampleRate, start: Duration) -> Self {
        Self {
            samples,
            sample_rate,
            start,
        }
    }

    /// An empty frame at `start`; useful as a buffer to push into.
    pub fn silent(start: Duration, sample_rate: SampleRate) -> Self {
        Self::new(Vec::new(), sample_rate, start)
    }

    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    pub fn into_samples(self) -> Vec<f32> {
        self.samples
    }

    pub fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    /// Session-relative capture time of the first sample.
    pub fn start(&self) -> Duration {
        self.start
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Duration covered by this frame, or zero for an empty frame.
    pub fn duration(&self) -> Duration {
        if self.sample_rate.is_zero() {
            return Duration::ZERO;
        }
        Duration::from_secs_f64(self.samples.len() as f64 / f64::from(self.sample_rate.hz()))
    }

    /// Session-relative end time of the last sample.
    pub fn end(&self) -> Duration {
        self.start + self.duration()
    }

    /// Concatenate another contiguous frame.
    ///
    /// Returns `None` when the sample rate differs or the other frame does not
    /// start at (or after) the end of this one, so callers cannot silently
    /// assemble a corrupted timeline.
    pub fn extend(&mut self, next: AudioFrame) -> Option<()> {
        if next.sample_rate != self.sample_rate || next.start < self.end() {
            return None;
        }
        self.samples.extend(next.samples);
        Some(())
    }

    /// Root-mean-square level, used for the audio activity indicator.
    pub fn rms(&self) -> f32 {
        if self.samples.is_empty() {
            return 0.0;
        }
        let sum = self.samples.iter().map(|s| s * s).sum::<f32>();
        (sum / self.samples.len() as f32).sqrt()
    }

    /// True when every sample is finite and within the normalized range.
    pub fn is_valid(&self) -> bool {
        self.samples
            .iter()
            .all(|s| s.is_finite() && (-1.001..=1.001).contains(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_follows_sample_count() {
        let frame = AudioFrame::new(vec![0.0; 16_000], SampleRate::STT_INPUT, Duration::ZERO);
        assert_eq!(frame.duration(), Duration::from_secs(1));
        assert_eq!(frame.end(), Duration::from_secs(1));
    }

    #[test]
    fn empty_frame_has_zero_duration() {
        let frame = AudioFrame::silent(Duration::from_millis(5), SampleRate::new(48_000));
        assert!(frame.is_empty());
        assert_eq!(frame.duration(), Duration::ZERO);
        assert_eq!(frame.rms(), 0.0);
    }

    #[test]
    fn extend_rejects_overlapping_frames() {
        let mut first = AudioFrame::new(vec![0.0; 4], SampleRate::new(4), Duration::ZERO);
        let overlapping =
            AudioFrame::new(vec![0.0; 4], SampleRate::new(4), Duration::from_millis(10));
        assert_eq!(first.extend(overlapping), None);

        let contiguous = AudioFrame::new(vec![0.0; 4], SampleRate::new(4), Duration::from_secs(1));
        assert_eq!(first.extend(contiguous), Some(()));
        assert_eq!(first.len(), 8);
    }

    #[test]
    fn validation_rejects_out_of_range_samples() {
        let ok = AudioFrame::new(vec![-1.0, 0.0, 1.0], SampleRate::STT_INPUT, Duration::ZERO);
        assert!(ok.is_valid());
        let bad = AudioFrame::new(vec![2.0], SampleRate::STT_INPUT, Duration::ZERO);
        assert!(!bad.is_valid());
        let nan = AudioFrame::new(vec![f32::NAN], SampleRate::STT_INPUT, Duration::ZERO);
        assert!(!nan.is_valid());
    }

    #[test]
    fn rms_of_full_scale_square_is_one() {
        let frame = AudioFrame::new(vec![1.0, -1.0], SampleRate::STT_INPUT, Duration::ZERO);
        assert!((frame.rms() - 1.0).abs() < f32::EPSILON);
    }
}
