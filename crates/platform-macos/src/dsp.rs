//! Pure-Rust audio processing shared by the native capture backends.
//!
//! Everything here is platform independent and unit tested on any host:
//! - PCM byte decoding for the common CoreAudio sample formats;
//! - channel down-mixing to mono;
//! - streaming linear resampling to the 16 kHz STT input rate;
//! - a bounded frame channel that never blocks the audio callback.

use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SendError, SyncSender, TrySendError},
        Arc, Mutex,
    },
    time::Duration,
};

use mox_core::{AudioFrame, SampleRate};

/// Sample encodings produced by CoreAudio / ScreenCaptureKit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcmFormat {
    /// 32-bit IEEE float (the usual SCK / CoreAudio output).
    F32,
    /// 16-bit signed integer.
    I16,
    /// 32-bit signed integer.
    I32,
}

impl PcmFormat {
    /// Bytes occupied by one sample (one channel value).
    pub const fn sample_size(self) -> usize {
        match self {
            PcmFormat::F32 => 4,
            PcmFormat::I16 => 2,
            PcmFormat::I32 => 4,
        }
    }
}

/// Decode interleaved PCM bytes into normalized `f32` samples in `[-1, 1]`.
///
/// Little-endian is assumed, matching every Apple platform. A trailing partial
/// sample is ignored rather than producing garbage.
pub fn decode_pcm(bytes: &[u8], format: PcmFormat) -> Vec<f32> {
    let size = format.sample_size();
    let count = bytes.len() / size;
    let mut out = Vec::with_capacity(count);
    for chunk in bytes.chunks_exact(size) {
        let value = match format {
            PcmFormat::F32 => f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
            PcmFormat::I16 => i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / i16::MAX as f32,
            PcmFormat::I32 => {
                let raw = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                raw as f32 / i32::MAX as f32
            }
        };
        // Never let a NaN or an out-of-range value reach the pipeline.
        out.push(if value.is_finite() {
            value.clamp(-1.0, 1.0)
        } else {
            0.0
        });
    }
    out
}

/// Average interleaved frames into mono.
///
/// `channels == 1` returns the input unchanged; `0` is treated as `1`.
pub fn downmix_to_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    let channels = channels.max(1);
    if channels == 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks(channels)
        .filter(|frame| frame.len() == channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Streaming linear-interpolation resampler.
///
/// State is carried between calls so chunk boundaries do not introduce
/// discontinuities. One source sample of lookahead is retained internally.
#[derive(Debug, Clone)]
pub struct LinearResampler {
    from: u32,
    to: u32,
    /// Fractional read position in source samples, relative to `buffer`.
    position: f64,
    buffer: Vec<f32>,
}

impl LinearResampler {
    pub fn new(from: SampleRate, to: SampleRate) -> Self {
        Self {
            from: from.hz().max(1),
            to: to.hz().max(1),
            position: 0.0,
            buffer: Vec::new(),
        }
    }

    /// Resample the next chunk of mono samples.
    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        if self.from == self.to {
            return input.to_vec();
        }
        self.buffer.extend_from_slice(input);
        let step = self.from as f64 / self.to as f64;
        let mut out = Vec::with_capacity((input.len() as f64 / step).ceil() as usize + 1);
        // Need the next sample for interpolation: keep one sample of lookahead.
        while self.position + 1.0 < self.buffer.len() as f64 {
            let index = self.position.floor() as usize;
            let frac = (self.position - index as f64) as f32;
            let a = self.buffer[index];
            let b = self.buffer[index + 1];
            out.push(a + (b - a) * frac);
            self.position += step;
        }
        // Drop fully consumed samples first, then rebase the fractional
        // position so it stays relative to the retained buffer. Keep the
        // sample at `floor(position)` for the next interpolation step, and
        // never drain past the buffer (with step > 1 the position can run
        // ahead of the available samples).
        let consumed = (self.position.floor() as usize).min(self.buffer.len().saturating_sub(1));
        if consumed > 0 {
            self.buffer.drain(..consumed);
            self.position -= consumed as f64;
        }
        out
    }

    /// Number of source samples currently buffered (diagnostics/tests).
    pub fn buffered(&self) -> usize {
        self.buffer.len()
    }
}

/// Counters shared with the capture worker and the UI.
#[derive(Debug, Default)]
pub struct CaptureStats {
    pub frames_delivered: AtomicU64,
    pub frames_dropped: AtomicU64,
    pub buffers_received: AtomicU64,
}

impl CaptureStats {
    pub fn snapshot(&self) -> CaptureStatsSnapshot {
        CaptureStatsSnapshot {
            frames_delivered: self.frames_delivered.load(Ordering::Relaxed),
            frames_dropped: self.frames_dropped.load(Ordering::Relaxed),
            buffers_received: self.buffers_received.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureStatsSnapshot {
    pub frames_delivered: u64,
    pub frames_dropped: u64,
    pub buffers_received: u64,
}

/// Bounded frame pipe between the audio callback and the pipeline.
///
/// The producer side is `try_send` only: an audio callback must never block
/// (SPEC §6.4). When the consumer is behind, the oldest-newest frame is
/// dropped and counted instead.
#[derive(Debug, Clone)]
pub struct BoundedAudioSender {
    sender: SyncSender<AudioFrame>,
    stats: Arc<CaptureStats>,
}

impl BoundedAudioSender {
    /// Deliver a frame without blocking. Returns whether it was queued.
    pub fn try_send(&self, frame: AudioFrame) -> bool {
        match self.sender.try_send(frame) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.stats.frames_dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    pub fn dropped(&self) -> u64 {
        self.stats.frames_dropped.load(Ordering::Relaxed)
    }
}

/// Consumer side of [`BoundedAudioSender`].
#[derive(Debug)]
pub struct BoundedAudioReceiver {
    receiver: Mutex<mpsc::Receiver<AudioFrame>>,
}

impl BoundedAudioReceiver {
    /// Blocking receive; `None` once every sender is gone.
    pub fn recv(&self) -> Option<AudioFrame> {
        let receiver = self
            .receiver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        receiver.recv().ok()
    }

    /// Non-blocking receive.
    pub fn try_recv(&self) -> Option<AudioFrame> {
        let receiver = self
            .receiver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        receiver.try_recv().ok()
    }

    /// Wait up to `timeout` for a frame.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<AudioFrame> {
        let receiver = self
            .receiver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        receiver.recv_timeout(timeout).ok()
    }

    /// True once every sender has been dropped.
    pub fn is_disconnected(&self) -> bool {
        match self.try_recv() {
            Some(_) => false,
            None => {
                let receiver = self
                    .receiver
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match receiver.try_recv() {
                    Ok(_) | Err(mpsc::TryRecvError::Empty) => false,
                    Err(mpsc::TryRecvError::Disconnected) => true,
                }
            }
        }
    }
}

/// Create a bounded audio pipe with room for `capacity` frames.
pub fn bounded_audio_pipe(
    capacity: usize,
) -> (BoundedAudioSender, BoundedAudioReceiver, Arc<CaptureStats>) {
    let (sender, receiver) = mpsc::sync_channel(capacity.max(1));
    let stats = Arc::new(CaptureStats::default());
    (
        BoundedAudioSender {
            sender,
            stats: Arc::clone(&stats),
        },
        BoundedAudioReceiver {
            receiver: Mutex::new(receiver),
        },
        stats,
    )
}

/// True when a send failed because every receiver has been dropped.
pub fn is_disconnected<T>(error: &SendError<T>) -> bool {
    matches!(error, SendError(_))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn decodes_f32_pcm() {
        let mut bytes = Vec::new();
        for sample in [0.0f32, 0.5, -0.5, 1.0] {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        assert_eq!(
            decode_pcm(&bytes, PcmFormat::F32),
            vec![0.0, 0.5, -0.5, 1.0]
        );
    }

    #[test]
    fn decodes_i16_and_i32_and_clamps() {
        let i16_bytes = [0u8, 0, 0xFF, 0x7F]; // 0, 32767
        let decoded = decode_pcm(&i16_bytes, PcmFormat::I16);
        assert_eq!(decoded[0], 0.0);
        assert!((decoded[1] - 1.0).abs() < 1e-4);

        let mut i32_bytes = Vec::new();
        i32_bytes.extend_from_slice(&i32::MIN.to_le_bytes());
        i32_bytes.extend_from_slice(&i32::MAX.to_le_bytes());
        let decoded = decode_pcm(&i32_bytes, PcmFormat::I32);
        assert!(decoded.iter().all(|s| (-1.0..=1.0).contains(s)));
    }

    #[test]
    fn nan_and_partial_samples_are_sanitized() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&f32::NAN.to_le_bytes());
        bytes.extend_from_slice(&[0x00, 0x01]); // incomplete f32 sample
        let decoded = decode_pcm(&bytes, PcmFormat::F32);
        assert_eq!(decoded, vec![0.0]);
    }

    #[test]
    fn downmix_averages_channels() {
        let stereo = [1.0, 0.0, 0.5, 0.5, -1.0, 1.0];
        assert_eq!(downmix_to_mono(&stereo, 2), vec![0.5, 0.5, 0.0]);
        assert_eq!(downmix_to_mono(&stereo, 1), stereo);
        // A dangling partial frame is dropped.
        assert_eq!(downmix_to_mono(&[1.0, 0.0, 1.0], 2), vec![0.5]);
    }

    #[test]
    fn resampler_changes_length_proportionally() {
        let input: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.01).sin()).collect();
        let mut resampler = LinearResampler::new(SampleRate::new(48_000), SampleRate::STT_INPUT);
        let output = resampler.process(&input);
        // 48000 -> 16000 is a factor of three.
        assert!(
            (output.len() as i64 - 16_000).abs() <= 2,
            "got {}",
            output.len()
        );
    }

    #[test]
    fn resampler_is_chunk_boundary_independent() {
        let input: Vec<f32> = (0..4_800).map(|i| (i as f32 * 0.05).sin()).collect();
        let mut whole = LinearResampler::new(SampleRate::new(48_000), SampleRate::STT_INPUT);
        let reference = whole.process(&input);
        // The stream keeps one sample of lookahead, so the tail appears on the
        // next call; flush with silence to compare complete output.
        let mut reference = reference;
        reference.extend(whole.process(&[0.0; 8]));

        let mut chunked = LinearResampler::new(SampleRate::new(48_000), SampleRate::STT_INPUT);
        let mut joined = Vec::new();
        for chunk in input.chunks(160) {
            joined.extend(chunked.process(chunk));
        }
        joined.extend(chunked.process(&[0.0; 8]));

        assert_eq!(reference.len(), joined.len());
        // Values agree closely; chunking must not shift the waveform.
        for (a, b) in reference.iter().zip(joined.iter()) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
    }

    #[test]
    fn resampler_passthrough_at_same_rate() {
        let mut resampler = LinearResampler::new(SampleRate::STT_INPUT, SampleRate::STT_INPUT);
        assert_eq!(resampler.process(&[0.1, 0.2, 0.3]), vec![0.1, 0.2, 0.3]);
    }

    #[test]
    fn bounded_pipe_drops_instead_of_blocking() {
        let (sender, receiver, stats) = bounded_audio_pipe(2);
        let frame = || AudioFrame::new(vec![0.0; 4], SampleRate::STT_INPUT, Duration::ZERO);
        assert!(sender.try_send(frame()));
        assert!(sender.try_send(frame()));
        // Queue is full: this must return immediately, not block.
        assert!(!sender.try_send(frame()));
        assert_eq!(stats.snapshot().frames_dropped, 1);
        assert!(receiver.try_recv().is_some());
        assert!(sender.try_send(frame()));
    }

    #[test]
    fn receiver_sees_frames_in_order() {
        let (sender, receiver, _stats) = bounded_audio_pipe(4);
        for i in 0..3u32 {
            sender.try_send(AudioFrame::new(
                vec![i as f32],
                SampleRate::STT_INPUT,
                Duration::from_millis(u64::from(i)),
            ));
        }
        for i in 0..3u32 {
            let frame = receiver.recv().expect("frame");
            assert_eq!(frame.start(), Duration::from_millis(u64::from(i)));
        }
    }
}
