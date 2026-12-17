//! Native macOS audio capture (SPEC §6).
//!
//! Architecture:
//!
//! ```text
//! ScreenCaptureKit / CoreAudio callback   (never blocks, never infers)
//!          |  decode -> downmix -> resample -> AudioFrame
//!          v
//!   BoundedAudioSender (try_send; drops when full)
//!          |
//!          v
//! CaptureWorker thread -> Box<dyn AudioFrameSink>  (pipeline)
//! ```
//!
//! The native callback only does cheap DSP and a non-blocking send. All
//! inference and downstream work happens on the worker thread, so the GPUI
//! thread and the audio callback are never blocked.

use mox_core::{
    audio::{AudioDeviceInfo, AudioSource, SampleRate},
    AudioCaptureError, AudioFrame, AudioFrameSink,
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::dsp::{
    bounded_audio_pipe, decode_pcm, downmix_to_mono, BoundedAudioReceiver, BoundedAudioSender,
    CaptureStats, CaptureStatsSnapshot, LinearResampler, PcmFormat,
};

/// Block of audio delivered to the callback by the native backend.
#[derive(Debug, Clone, PartialEq)]
pub struct CapturedBuffer {
    /// Interleaved samples already decoded to `f32`.
    pub samples: Vec<f32>,
    pub channels: usize,
    pub sample_rate: SampleRate,
    /// Presentation timestamp relative to capture start.
    pub timestamp: Duration,
    pub format: PcmFormat,
}

impl CapturedBuffer {
    /// Decode raw interleaved PCM bytes from a native callback.
    pub fn from_pcm_bytes(
        bytes: &[u8],
        channels: usize,
        sample_rate: SampleRate,
        format: PcmFormat,
        timestamp: Duration,
    ) -> Self {
        Self {
            samples: decode_pcm(bytes, format),
            channels: channels.max(1),
            sample_rate,
            timestamp,
            format,
        }
    }

    /// Convert to a mono 16 kHz frame (the STT input format).
    ///
    /// Returns an empty frame for empty input so the pipeline can ignore it.
    pub fn to_stt_frame(&self, resampler: &mut LinearResampler, start: Duration) -> AudioFrame {
        let mono = downmix_to_mono(&self.samples, self.channels);
        let resampled = resampler.process(&mono);
        AudioFrame::new(resampled, SampleRate::STT_INPUT, start)
    }
}

/// Permission state for a capture source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapturePermission {
    Granted,
    /// The OS asked the user; the answer is not known yet.
    Pending,
    Denied,
    /// The platform has no permission concept for this source.
    NotRequired,
}

impl CapturePermission {
    pub fn is_usable(self) -> bool {
        matches!(
            self,
            CapturePermission::Granted | CapturePermission::NotRequired
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            CapturePermission::Granted => "Granted",
            CapturePermission::Pending => "Pending",
            CapturePermission::Denied => "Denied",
            CapturePermission::NotRequired => "Not required",
        }
    }
}

/// Native capture backend interface (implemented per source).
///
/// Backends are responsible for the OS APIs and permissions; the
/// [`CapturePipeline`] handles buffering, conversion, and lifecycle.
pub trait NativeAudioBackend: Send {
    /// Which source this backend captures.
    fn source(&self) -> AudioSource;

    /// Query (and, where the OS supports it, request) permission.
    fn permission(&self) -> CapturePermission;

    /// Enumerate selectable devices. The default device is always listed
    /// first when available.
    fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioCaptureError>;

    /// Start delivering buffers to `on_buffer` until `stop` flips.
    ///
    /// `on_buffer` must return quickly; it is called from an OS-owned thread.
    fn start(
        &mut self,
        device: Option<&str>,
        on_buffer: Box<dyn FnMut(CapturedBuffer) + Send>,
    ) -> Result<(), AudioCaptureError>;

    /// Stop and release native resources.
    fn stop(&mut self) -> Result<(), AudioCaptureError>;
}

/// Conversion + delivery worker shared by all backends.
#[derive(Debug)]
pub struct CapturePipeline {
    sender: BoundedAudioSender,
    receiver: Option<BoundedAudioReceiver>,
    stats: Arc<CaptureStats>,
    resampler: LinearResampler,
    started_at: Instant,
    frames_seen: u64,
}

impl CapturePipeline {
    fn new(capacity: usize) -> Self {
        let (sender, receiver, stats) = bounded_audio_pipe(capacity);
        Self {
            sender,
            receiver: Some(receiver),
            stats,
            resampler: LinearResampler::new(SampleRate::new(48_000), SampleRate::STT_INPUT),
            started_at: Instant::now(),
            frames_seen: 0,
        }
    }

    /// Callback body: convert and enqueue without blocking.
    pub fn push(&mut self, buffer: CapturedBuffer) {
        self.stats.buffers_received.fetch_add(1, Ordering::Relaxed);
        if buffer.samples.is_empty() {
            return;
        }
        self.resampler = LinearResampler::new(buffer.sample_rate, SampleRate::STT_INPUT);
        let start = self.started_at.elapsed().max(buffer.timestamp);
        let frame = buffer.to_stt_frame(&mut self.resampler, start);
        self.frames_seen += 1;
        if !frame.is_empty() && self.sender.try_send(frame) {
            self.stats.frames_delivered.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn stats(&self) -> CaptureStatsSnapshot {
        self.stats.snapshot()
    }

    fn take_receiver(&mut self) -> Option<BoundedAudioReceiver> {
        self.receiver.take()
    }
}

/// Owns a running capture: native backend, conversion worker, and sink.
pub struct ActiveCapture {
    backend: Box<dyn NativeAudioBackend>,
    worker: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    stats: Arc<CaptureStats>,
    source: AudioSource,
}

impl std::fmt::Debug for ActiveCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveCapture")
            .field("source", &self.source)
            .field("stats", &self.stats.snapshot())
            .finish_non_exhaustive()
    }
}

impl ActiveCapture {
    pub fn source(&self) -> AudioSource {
        self.source
    }

    pub fn stats(&self) -> CaptureStatsSnapshot {
        self.stats.snapshot()
    }

    /// Stop capture, join the worker, and release native resources.
    pub fn stop(mut self) -> Result<(), AudioCaptureError> {
        self.stop.store(true, Ordering::SeqCst);
        let backend_result = self.backend.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        backend_result
    }
}

/// Start capturing `source` through `backend`, delivering frames to `sink`.
///
/// Returns an error (never a fake success) when permission is denied or the
/// native backend refuses to start.
pub fn start_capture(
    mut backend: Box<dyn NativeAudioBackend>,
    source: AudioSource,
    device: Option<&str>,
    sink: Box<dyn AudioFrameSink>,
) -> Result<ActiveCapture, AudioCaptureError> {
    match backend.permission() {
        CapturePermission::Denied => return Err(AudioCaptureError::PermissionDenied),
        // Undecided: attempt the start so the OS can prompt the user. If the
        // answer is "no", the native API fails and that error is surfaced
        // instead of being hidden behind a refusal.
        CapturePermission::Pending
        | CapturePermission::Granted
        | CapturePermission::NotRequired => {}
    }

    let mut pipeline = CapturePipeline::new(64);
    let receiver = pipeline.take_receiver().ok_or_else(|| {
        AudioCaptureError::Backend("capture pipeline already consumed".to_owned())
    })?;
    let stats = Arc::clone(&pipeline.stats);
    let callback = move |buffer: CapturedBuffer| pipeline.push(buffer);

    backend.start(device, Box::new(callback))?;

    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let worker = thread::Builder::new()
        .name("mox-audio-pipeline".into())
        .spawn(move || {
            let mut sink = sink;
            while !worker_stop.load(Ordering::SeqCst) {
                match receiver.recv_timeout(Duration::from_millis(100)) {
                    Some(frame) => sink.on_frame(frame),
                    None if receiver.is_disconnected() => break,
                    None => {}
                }
            }
        })
        .map_err(|error| AudioCaptureError::Backend(error.to_string()))?;

    Ok(ActiveCapture {
        backend,
        worker: Some(worker),
        stop,
        stats,
        source,
    })
}

/// Number of audio frames delivered since capture started.
pub fn frame_counter(stats: &CaptureStats) -> u64 {
    stats.frames_delivered.load(Ordering::Relaxed)
}

/// Shared mutex helper used by the backends.
// Only exercised by the macOS backends and by tests; unused in non-macOS lib builds.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Counter alias kept for readability in native backend code.
pub type FrameCounter = AtomicU64;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    struct CollectingSink {
        frames: mpsc::Sender<AudioFrame>,
    }

    impl AudioFrameSink for CollectingSink {
        fn on_frame(&mut self, frame: AudioFrame) {
            let _ = self.frames.send(frame);
        }
    }

    struct FakeBackend {
        permission: CapturePermission,
        running: Arc<AtomicBool>,
        captured: Arc<Mutex<Vec<CapturedBuffer>>>,
    }

    impl NativeAudioBackend for FakeBackend {
        fn source(&self) -> AudioSource {
            AudioSource::SystemAudio
        }
        fn permission(&self) -> CapturePermission {
            self.permission
        }
        fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioCaptureError> {
            Ok(Vec::new())
        }
        fn start(
            &mut self,
            _device: Option<&str>,
            mut on_buffer: Box<dyn FnMut(CapturedBuffer) + Send>,
        ) -> Result<(), AudioCaptureError> {
            self.running.store(true, Ordering::SeqCst);
            let captured = Arc::clone(&self.captured);
            let running = Arc::clone(&self.running);
            thread::spawn(move || {
                while running.load(Ordering::SeqCst) {
                    let mut pending = lock(&captured);
                    for buffer in pending.drain(..) {
                        on_buffer(buffer);
                    }
                    drop(pending);
                    thread::sleep(Duration::from_millis(5));
                }
            });
            Ok(())
        }
        fn stop(&mut self) -> Result<(), AudioCaptureError> {
            self.running.store(false, Ordering::SeqCst);
            Ok(())
        }
    }

    fn backend(permission: CapturePermission) -> (FakeBackend, Arc<Mutex<Vec<CapturedBuffer>>>) {
        let captured = Arc::new(Mutex::new(Vec::new()));
        (
            FakeBackend {
                permission,
                running: Arc::new(AtomicBool::new(false)),
                captured: Arc::clone(&captured),
            },
            captured,
        )
    }

    fn buffer(samples: Vec<f32>) -> CapturedBuffer {
        CapturedBuffer {
            samples,
            channels: 1,
            sample_rate: SampleRate::new(48_000),
            timestamp: Duration::ZERO,
            format: PcmFormat::F32,
        }
    }

    #[test]
    fn denied_permission_never_starts() {
        let (backend, _captured) = backend(CapturePermission::Denied);
        let (tx, _rx) = mpsc::channel();
        let result = start_capture(
            Box::new(backend),
            AudioSource::SystemAudio,
            None,
            Box::new(CollectingSink { frames: tx }),
        );
        assert!(matches!(result, Err(AudioCaptureError::PermissionDenied)));
    }

    #[test]
    fn frames_flow_from_callback_to_sink_and_stop_releases() {
        let (backend, captured) = backend(CapturePermission::Granted);
        let (tx, rx) = mpsc::channel();
        let active = start_capture(
            Box::new(backend),
            AudioSource::SystemAudio,
            None,
            Box::new(CollectingSink { frames: tx }),
        )
        .expect("capture starts");

        // 48000 stereo frames -> 16000 mono samples at 16 kHz.
        let stereo: Vec<f32> = (0..4_800).map(|i| ((i as f32) * 0.01).sin()).collect();
        lock(&captured).push(CapturedBuffer {
            samples: stereo,
            channels: 2,
            ..buffer(Vec::new())
        });

        let frame = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("frame delivered");
        assert_eq!(frame.sample_rate(), SampleRate::STT_INPUT);
        assert!(!frame.is_empty());
        assert!(frame.is_valid());

        active.stop().expect("stop");
    }

    #[test]
    fn dropping_buffers_when_sink_is_slow_is_counted_not_blocking() {
        let mut pipeline = CapturePipeline::new(1);
        pipeline.push(buffer(vec![0.1; 480]));
        pipeline.push(buffer(vec![0.1; 480]));
        pipeline.push(buffer(vec![0.1; 480]));
        let stats = pipeline.stats();
        assert!(stats.frames_dropped >= 1);
        assert_eq!(stats.frames_delivered + stats.frames_dropped, 3);
    }

    #[test]
    fn permission_labels_are_honest() {
        assert!(CapturePermission::Granted.is_usable());
        assert!(CapturePermission::NotRequired.is_usable());
        assert!(!CapturePermission::Denied.is_usable());
        assert!(!CapturePermission::Pending.is_usable());
    }
}
