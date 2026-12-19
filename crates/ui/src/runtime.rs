//! Application runtime: owns the session, the loopback bridge, audio
//! capture, and the speech recognition pipeline, and keeps the GPUI view in
//! sync.
//!
//! ```text
//! AudioCapture -> SpeechWorker (Silero VAD -> segmenter -> whisper.cpp)
//!                      |  subtitle events
//!                      v
//!              LocalBridge -> Browser Extension
//!                      ^
//!              GPUI controls (Start/Pause/Resume/Stop)
//! ```
//!
//! Threading: the capture worker hands 16 kHz frames to the speech worker
//! through a bounded channel (dropping, never blocking). The speech worker
//! runs VAD and whisper off the GPUI thread and publishes subtitle events.
//! The runtime itself is independent of GPUI so integration tests can drive
//! it; [`crate::setup_window`] renders a snapshot of it.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use mox_core::{
    audio::AudioDeviceInfo,
    config::AppConfig,
    history::FinalTranscriptEntry,
    ids::{Revision, SegmentId, SessionId},
    metrics::PipelineLatency,
    pipeline::SubtitleAssembler,
    session::{BrowserConnectionStatus, EngineStatus, TranslationSession},
    settings::SettingsStore,
    speech::{SpeechSegment, SpeechSegmentKind},
    translation::TranslationPurpose,
    AudioFrame, AudioFrameSink, AudioSource, HistoryStore, Language, RecognitionLanguage,
    SampleRate, SttError, SubtitleEvent, SubtitleTiming, TranslationLanguage,
};
use mox_local_bridge::{BridgeConfig, BridgePublisher, BridgeServer, BridgeStatus, PairingSecret};
use mox_platform_macos::{
    backend_for, start_capture, ActiveCapture, BackendAvailability, CaptureStatsSnapshot,
    LinearResampler,
};
use mox_translator::{ServiceConfig, ServiceStats, SubtitleService};

use crate::{
    diagnostics::{Component, LogSink, Severity},
    stt_helper::{HelperError, HelperEvent, HelperPaths, HelperState, SttHelperProcess},
};

/// Capacity of the capture -> speech worker queue, in 16 kHz frames.
const SPEECH_QUEUE_CAPACITY: usize = 64;

/// How often the worker drains helper events while idle.
const WORKER_POLL: Duration = Duration::from_millis(20);

/// How often the worker checks that the helper is still alive.
const HELPER_LIVENESS_INTERVAL: Duration = Duration::from_secs(1);

/// After this many failed capture starts the runtime stops retrying and keeps
/// the error visible (permission denied will not fix itself).
const MAX_CAPTURE_RETRIES: u32 = 4;

/// Coarse state of the speech pipeline, rendered by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SttState {
    /// No helper running and no worker.
    Idle,
    /// The helper process is starting.
    Starting,
    /// The helper is loading the whisper model.
    LoadingModel,
    /// The helper is ready and VAD has not seen speech yet.
    Listening,
    /// VAD currently reports speech.
    Speech,
    /// whisper.cpp is decoding (in the helper).
    Transcribing,
    /// A transcript is being translated into the subtitle text.
    Translating,
    /// The helper stopped after an error.
    Failed,
}

impl SttState {
    pub fn label(self) -> &'static str {
        match self {
            SttState::Idle => "Idle",
            SttState::Starting => "Starting",
            SttState::LoadingModel => "Loading Model",
            SttState::Listening => "Listening",
            SttState::Speech => "Speech Detected",
            SttState::Transcribing => "Transcribing",
            SttState::Translating => "Translating",
            SttState::Failed => "STT Failed",
        }
    }

    /// True while speech is being processed (not merely listened to).
    pub fn is_processing(self) -> bool {
        matches!(self, SttState::Transcribing | SttState::Translating)
    }

    fn from_helper(state: HelperState) -> Self {
        match state {
            HelperState::Stopped => SttState::Idle,
            HelperState::Starting => SttState::Starting,
            HelperState::LoadingModel => SttState::LoadingModel,
            HelperState::Ready => SttState::Listening,
            HelperState::Transcribing => SttState::Transcribing,
            HelperState::Failed => SttState::Failed,
        }
    }
}

/// What the runtime is currently doing with the audio pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineMode {
    /// Real capture from the selected source.
    Capture,
    /// Synthetic events for verifying delivery without audio (no capture is
    /// claimed to be running in this mode).
    Synthetic,
}

/// Counters exposed to the UI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuntimeMetrics {
    pub audio_frames: u64,
    pub audio_frames_dropped: u64,
    /// Audio blocks queued but not yet handed to the helper: a growing value
    /// means inference is not keeping up with live audio.
    pub audio_backlog: u64,
    pub subtitles_published: u64,
    pub speech_segments: u64,
    pub partials: u64,
    pub finals: u64,
}

/// Snapshot of everything the Setup window renders.
#[derive(Debug, Clone)]
pub struct RuntimeSnapshot {
    pub engine: EngineStatus,
    pub browser: BrowserConnectionStatus,
    pub audio_level: f32,
    pub pairing_code: Option<String>,
    pub bridge_address: String,
    pub capture_running: bool,
    pub capture_source: AudioSource,
    pub capture_availability: BackendAvailability,
    pub metrics: RuntimeMetrics,
    pub last_subtitle: Option<String>,
    pub last_error: Option<String>,
    pub stt: SttState,
    pub vad_active: bool,
    pub stt_model: Option<String>,
    pub stt_model_loaded: bool,
    /// Translation model file stem, when one is installed.
    pub translation_model: Option<String>,
    pub translation_model_loaded: bool,
}

/// Errors from runtime control operations.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("the bridge failed: {0}")]
    Bridge(String),
    #[error("the session transition failed: {0}")]
    Session(String),
    #[error("audio capture failed: {0}")]
    Capture(String),
    #[error("speech recognition failed: {0}")]
    Stt(String),
    #[error("translation failed: {0}")]
    Translation(String),
    #[error("no session is active")]
    NoSession,
    #[error("languages cannot change while a session is {0}; stop it first")]
    LanguageLocked(&'static str),
    #[error("settings could not be saved: {0}")]
    Settings(String),
}

/// Shared state written by the speech worker and read by the UI.
#[derive(Debug, Default)]
struct Metrics {
    audio_frames: AtomicU64,
    /// Blocks the helper refused in time (audio lost after the write bound).
    audio_dropped: AtomicU64,
    /// Audio blocks queued but not yet forwarded to the helper.
    audio_backlog: AtomicU64,
    subtitles: AtomicU64,
    partials: AtomicU64,
    finals: AtomicU64,
    segments: AtomicU64,
}

/// Mutex-guarded latency trackers (a Mutex, not atomics, because percentiles
/// need the full sample window).
#[derive(Debug, Default)]
struct Latencies {
    pipeline: PipelineLatency,
}

/// Timeline of one speech segment, filled in as it moves through the worker.
#[derive(Debug, Clone, Copy, Default)]
struct StageTiming {
    capture: Duration,
    vad: Duration,
    stt: Duration,
}

impl StageTiming {
    /// Session-relative milliseconds for the wire format.
    fn millis(&self) -> SubtitleTiming {
        SubtitleTiming {
            capture_ms: self.capture.as_millis() as u64,
            vad_ms: self.vad.as_millis() as u64,
            stt_ms: self.stt.as_millis() as u64,
            ..SubtitleTiming::default()
        }
    }
}

#[derive(Debug)]
struct Level {
    /// Peak amplitude in `0.0..=1.0`, stored as bits of an f32.
    peak_bits: AtomicU64,
}

impl Level {
    fn new() -> Self {
        Self {
            peak_bits: AtomicU64::new(0.0f32.to_bits() as u64),
        }
    }

    fn store(&self, value: f32) {
        self.peak_bits
            .store(value.to_bits() as u64, Ordering::Relaxed);
    }

    fn load(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed) as u32)
    }
}

/// Lock-free view of the speech worker state.
#[derive(Debug)]
struct SttStatus {
    /// `SttState::Idle as u8`, etc.
    state: AtomicU64,
    vad_speech: AtomicBool,
}

impl SttStatus {
    fn new() -> Self {
        Self {
            state: AtomicU64::new(SttState::Idle as u64),
            vad_speech: AtomicBool::new(false),
        }
    }

    fn set(&self, state: SttState) {
        self.state.store(state as u64, Ordering::Relaxed);
    }

    fn set_speech(&self, active: bool) {
        self.vad_speech.store(active, Ordering::Relaxed);
    }

    fn get(&self) -> SttState {
        match self.state.load(Ordering::Relaxed) {
            0 => SttState::Idle,
            1 => SttState::Starting,
            2 => SttState::LoadingModel,
            3 => SttState::Listening,
            4 => SttState::Speech,
            5 => SttState::Transcribing,
            6 => SttState::Translating,
            _ => SttState::Failed,
        }
    }

    fn speech(&self) -> bool {
        self.vad_speech.load(Ordering::Relaxed)
    }
}

/// Capture-side sink: resamples to 16 kHz and hands frames to the worker.
struct CaptureSink {
    sender: mpsc::SyncSender<AudioFrame>,
    resampler: LinearResampler,
    /// Start of the next resampled frame on the delivered 16 kHz timeline.
    ///
    /// Resampling changes the sample count per chunk, so the input frame's
    /// timestamp no longer matches the output timeline. Reusing it would
    /// make consecutive frames look non-contiguous (a gap or overlap) and
    /// the segment buffer would silently reject all of them. The timeline
    /// also only advances for frames that were actually queued: a dropped
    /// frame must not leave a gap the worker would reject forever.
    next_start: Option<Duration>,
    metrics: Arc<Metrics>,
    level: Arc<Level>,
    dropped: Arc<AtomicU64>,
}

impl AudioFrameSink for CaptureSink {
    fn on_frame(&mut self, frame: AudioFrame) {
        self.metrics.audio_frames.fetch_add(1, Ordering::Relaxed);
        self.level.store(frame.rms().min(1.0));
        let samples = if frame.sample_rate() == SampleRate::STT_INPUT {
            frame.samples().to_vec()
        } else {
            self.resampler = LinearResampler::new(frame.sample_rate(), SampleRate::STT_INPUT);
            self.resampler.process(frame.samples())
        };
        if samples.is_empty() {
            return;
        }
        // Anchor the timeline at zero: the VAD segmenter counts positions
        // from the first frame it sees, while capture frames carry an
        // absolute (system uptime) timestamp. Mixing the two makes the
        // segment buffer reject every frame and slice empty finals.
        let start = *self.next_start.get_or_insert(Duration::ZERO);
        let duration =
            Duration::from_secs_f64(samples.len() as f64 / f64::from(SampleRate::STT_INPUT.hz()));
        let frame = AudioFrame::new(samples, SampleRate::STT_INPUT, start);
        match self.sender.try_send(frame) {
            Ok(()) => self.next_start = Some(start + duration),
            Err(mpsc::TrySendError::Full(_)) | Err(mpsc::TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Owns the running STT worker thread.
struct SpeechWorker {
    sender: Option<mpsc::SyncSender<AudioFrame>>,
    control: mpsc::Sender<WorkerControl>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    dropped: Arc<AtomicU64>,
    /// Shared with the worker context: why the thread exited.
    exit_reason: Arc<std::sync::Mutex<Option<String>>>,
}

/// Out-of-band commands from the runtime to the worker thread.
enum WorkerControl {
    Pause,
    Resume,
    /// Flush the trailing segment; the worker keeps running.
    Flush,
}

impl WorkerControl {
    /// The flush command exists for hosts that want to close the current
    /// utterance without stopping capture.
    #[allow(dead_code)]
    const ALL: [WorkerControl; 3] = [
        WorkerControl::Pause,
        WorkerControl::Resume,
        WorkerControl::Flush,
    ];
}

impl SpeechWorker {
    fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Dropping the sender disconnects the queue so the worker exits even
        // if it is mid-wait.
        self.sender = None;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    fn send_control(&self, control: WorkerControl) {
        let _ = self.control.send(control);
    }

    /// True once the worker thread has exited (helper gone, error, or stop).
    fn is_finished(&self) -> bool {
        self.handle.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Why the worker exited, or a generic reason when it recorded none.
    fn exit_reason(&self) -> String {
        self.exit_reason
            .lock()
            .ok()
            .and_then(|reason| reason.clone())
            .unwrap_or_else(|| "the speech worker stopped".to_owned())
    }
}

/// Everything one speech worker needs.
///
/// The worker no longer runs VAD or whisper itself: it forwards audio to the
/// STT helper process over IPC and turns the helper's transcripts into
/// subtitle events (translation still happens in this process).
struct WorkerContext {
    helper: SttHelperProcess,
    /// Translation of recognized text; `None` when no Qwen model is installed
    /// (the worker then passes source text through and reports it).
    translator: Option<SubtitleService>,
    assembler: SubtitleAssembler,
    publisher: BridgePublisher,
    status: Arc<SttStatus>,
    metrics: Arc<Metrics>,
    last_subtitle: Arc<std::sync::Mutex<Option<String>>>,
    translation_stats: Arc<std::sync::Mutex<ServiceStats>>,
    latencies: Arc<std::sync::Mutex<Latencies>>,
    history: Option<HistoryStore>,
    origin: Instant,
    /// Output language for translation, fixed for the worker's lifetime.
    target_language: TranslationLanguage,
    /// Whether Instant (partial) subtitles are produced at all.
    instant_enabled: bool,
    /// Whether Final subtitles are produced at all.
    final_enabled: bool,
    /// Timeline per open segment, keyed by segment id.
    stage_timings: std::collections::HashMap<SegmentId, StageTiming>,
    /// Segment ids already counted, so `speech_segments` counts utterances
    /// (a partial and its final share one id) rather than messages.
    seen_segments: std::collections::HashSet<SegmentId>,
    /// Why the worker exited, for an actionable error instead of a generic
    /// "the speech worker stopped".
    exit_reason: Arc<std::sync::Mutex<Option<String>>>,
    /// Structured event log shared with the UI.
    logs: LogSink,
}

impl WorkerContext {
    /// Run one recognized segment into subtitle events.
    fn transcribe(&mut self, segment: SpeechSegment) {
        self.status.set(SttState::Transcribing);
        // Audio capture and VAD timestamps for this segment (session-relative).
        let timing = self.stage_timings.entry(segment.segment_id).or_default();
        timing.capture = segment.start;
        timing.vad = self.origin.elapsed();
        timing.stt = self.origin.elapsed();
        if self.seen_segments.insert(segment.segment_id) {
            self.metrics.segments.fetch_add(1, Ordering::Relaxed);
        }
        self.logs.log(
            Severity::Info,
            Component::Stt,
            Some(segment.segment_id.get()),
            format!(
                "transcript {} ({} chars)",
                match segment.kind {
                    SpeechSegmentKind::Partial => "partial",
                    SpeechSegmentKind::Final => "final",
                },
                segment.text.chars().count()
            ),
        );
        if segment.text.is_empty() {
            self.logs.log(
                Severity::Warning,
                Component::Stt,
                Some(segment.segment_id.get()),
                "whisper returned empty text; nothing to publish",
            );
            self.status.set(SttState::Listening);
            return;
        }
        let language = segment.language.clone();
        let kind = segment.kind;
        // The Instant / Final switches disable one layer without muting the
        // other: a disabled Instant still lets the Final through, and a
        // disabled Final still shows instant text while speech is in flight.
        let enabled = match kind {
            SpeechSegmentKind::Partial => self.instant_enabled,
            SpeechSegmentKind::Final => self.final_enabled,
        };
        if !enabled {
            self.status.set(SttState::Listening);
            return;
        }
        let purpose = match kind {
            SpeechSegmentKind::Partial => TranslationPurpose::Instant,
            SpeechSegmentKind::Final => TranslationPurpose::Final,
        };

        let Some(translator) = self.translator.as_mut() else {
            // No translation model: publish the source text unchanged. The
            // Vietnamese field never claims to be a translation.
            let event = match kind {
                SpeechSegmentKind::Partial => self.assembler.instant_text(
                    segment.segment_id,
                    segment.start,
                    segment.end,
                    language,
                    &segment.text,
                    &segment.text,
                ),
                SpeechSegmentKind::Final => self.assembler.final_text(
                    segment.segment_id,
                    segment.start,
                    segment.end,
                    language,
                    &segment.text,
                    &segment.text,
                ),
            };
            if let Some(event) = event {
                self.publish(event);
            }
            self.status.set(SttState::Listening);
            return;
        };

        // Queue the transcript, then translate everything ready. Final work
        // is served first by the coordinator, so a pending Final is never
        // delayed by Instant revisions.
        translator.submit(
            segment.segment_id,
            purpose,
            segment.start,
            segment.end,
            language,
            self.target_language,
            segment.text,
        );
        self.status.set(SttState::Translating);
        let mut published = Vec::new();
        let mut publisher = |event: SubtitleEvent| {
            published.push(event);
            true
        };
        translator.drain(&mut publisher);
        if let Ok(mut stats) = self.translation_stats.lock() {
            *stats = translator.stats();
        }
        if published.is_empty() {
            // The queued work was skipped (stale or failed) and drain()
            // reports neither: surface it instead of silently losing a final.
            let stats = translator.stats();
            self.logs.log(
                Severity::Warning,
                Component::Qwen,
                Some(segment.segment_id.get()),
                format!(
                    "{} produced no subtitle (stale={} failed={})",
                    match kind {
                        SpeechSegmentKind::Partial => "instant translation",
                        SpeechSegmentKind::Final => "final translation",
                    },
                    stats.stale_rejected,
                    stats.failed,
                ),
            );
        }
        for event in published {
            self.logs.log(
                Severity::Info,
                Component::Qwen,
                Some(event.segment_id.get()),
                format!(
                    "translation {} ({} chars)",
                    match event.stage {
                        mox_core::SubtitleStage::Instant => "instant",
                        mox_core::SubtitleStage::Final => "final",
                    },
                    event.vietnamese.chars().count()
                ),
            );
            self.publish(event);
        }
        self.status.set(SttState::Listening);
    }

    fn publish(&mut self, mut event: SubtitleEvent) {
        // Stamp the processing timeline before delivery. Translation time is
        // now; bridge delivery happens immediately after.
        let now = self.origin.elapsed();
        let base = self
            .stage_timings
            .get(&event.segment_id)
            .copied()
            .unwrap_or_default();
        let timing = SubtitleTiming {
            translation_ms: now.as_millis() as u64,
            delivered_ms: now.as_millis() as u64,
            ..base.millis()
        };
        SubtitleAssembler::with_timing(&mut event, timing);
        if let Some(history) = self.history.as_ref() {
            if let Some(entry) = FinalTranscriptEntry::from_event(&event) {
                if let Err(error) = history.append(&entry) {
                    eprintln!("[mox-speech] history append failed: {error}");
                    self.logs.log(
                        Severity::Error,
                        Component::System,
                        Some(event.segment_id.get()),
                        format!("transcript history append failed: {error}"),
                    );
                }
            }
        }
        if event.stage == mox_core::SubtitleStage::Final {
            self.stage_timings.remove(&event.segment_id);
        }
        if let Ok(mut latencies) = self.latencies.lock() {
            latencies.pipeline.record(event.stage, timing.end_to_end());
        }
        if self.publisher.publish(event.clone()) {
            self.metrics.subtitles.fetch_add(1, Ordering::Relaxed);
            match event.stage {
                mox_core::SubtitleStage::Instant => {
                    self.metrics.partials.fetch_add(1, Ordering::Relaxed);
                }
                mox_core::SubtitleStage::Final => {
                    self.metrics.finals.fetch_add(1, Ordering::Relaxed);
                }
            }
            // Final events supersede provisional text; only keep the latest
            // for the UI preview.
            if let Ok(mut slot) = self.last_subtitle.lock() {
                *slot = Some(event.original);
            }
        }
    }

    /// Worker loop: forward audio to the helper, drain its transcripts, and
    /// detect helper death without ever blocking the runtime thread.
    fn run(
        mut self,
        receiver: mpsc::Receiver<AudioFrame>,
        control: mpsc::Receiver<WorkerControl>,
        stop: Arc<AtomicBool>,
    ) {
        // The helper has already handshaken and loaded its model by the time
        // this thread starts; its state is owned by helper events from here.
        let mut last_liveness = Instant::now();
        // A Flush requested while audio is still queued must run after it,
        // otherwise Stop overtakes the audio and the trailing run reopens and
        // never closes.
        let mut flush_pending = false;
        while !stop.load(Ordering::SeqCst) {
            // Control messages take priority so Pause/Stop are prompt.
            while let Ok(control) = control.try_recv() {
                match control {
                    WorkerControl::Pause => {
                        let _ = self.helper.pause();
                    }
                    WorkerControl::Resume => {
                        let _ = self.helper.resume();
                    }
                    WorkerControl::Flush => {
                        flush_pending = true;
                    }
                }
            }
            let drained = match receiver.recv_timeout(WORKER_POLL) {
                Ok(frame) => {
                    self.metrics.audio_backlog.fetch_add(1, Ordering::Relaxed);
                    let result = self.helper.send_audio(&frame);
                    self.metrics.audio_backlog.fetch_sub(1, Ordering::Relaxed);
                    match result {
                        Ok(()) => {
                            // One line per ~2 s of audio: enough to see the
                            // pipeline moving without flooding the console.
                            let frames = self
                                .metrics
                                .audio_frames
                                .fetch_add(1, Ordering::Relaxed)
                                + 1;
                            if frames % 25 == 0 {
                                self.logs.log(
                                    Severity::Info,
                                    Component::Ipc,
                                    None,
                                    format!("forwarded {frames} audio frames to STT helper"),
                                );
                            }
                        }
                        Err(HelperError::AudioDropped) => {
                            // The helper is not keeping up with this block;
                            // the audio is lost, so it is counted, not retried.
                            self.metrics.audio_dropped.fetch_add(1, Ordering::Relaxed);
                            self.logs.log(
                                Severity::Warning,
                                Component::Ipc,
                                None,
                                "audio block dropped: STT helper is not keeping up",
                            );
                        }
                        Err(error) => {
                            self.logs.log(
                                Severity::Error,
                                Component::Ipc,
                                None,
                                format!("sending audio to STT helper failed: {error}"),
                            );
                            self.fail(&error.to_string());
                            break;
                        }
                    }
                    false
                }
                Err(mpsc::RecvTimeoutError::Timeout) => true,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            // Only flush once the queue has drained, so Stop never overtakes
            // queued audio (which would reopen a run that never closes).
            if flush_pending && drained {
                flush_pending = false;
                let _ = self.helper.stop_stream();
            }
            while let Some(event) = self.helper.try_event() {
                if !self.handle_event(event) {
                    self.record_exit_reason();
                    self.status.set_speech(false);
                    self.status.set(SttState::Idle);
                    return;
                }
            }
            if last_liveness.elapsed() >= HELPER_LIVENESS_INTERVAL {
                last_liveness = Instant::now();
                if !self.helper.is_alive() {
                    self.logs.log(
                        Severity::Error,
                        Component::Ipc,
                        None,
                        "STT helper process is gone",
                    );
                    self.record_exit_reason();
                    self.fail("the STT helper process exited unexpectedly");
                    break;
                }
            }
        }
        // Flush the trailing speech run so a Stop does not lose it, then let
        // the supervisor shut the helper down.
        let _ = self.helper.stop_stream();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            match self.helper.try_event() {
                Some(event) => {
                    if !self.handle_event(event) {
                        break;
                    }
                }
                None => thread::sleep(Duration::from_millis(10)),
            }
        }
        self.status.set_speech(false);
        self.status.set(SttState::Idle);
    }

    /// Apply one helper event. Returns `false` when the helper is gone.
    fn handle_event(&mut self, event: HelperEvent) -> bool {
        match event {
            HelperEvent::State(state) => {
                let stt = SttState::from_helper(state);
                self.status.set(stt);
                true
            }
            HelperEvent::Partial(segment) | HelperEvent::Final(segment) => {
                self.transcribe(segment);
                true
            }
            HelperEvent::SpeechActivity { active } => {
                self.status.set_speech(active);
                self.logs.log(
                    Severity::Info,
                    Component::Vad,
                    None,
                    if active {
                        "speech detected"
                    } else {
                        "speech ended"
                    },
                );
                if active {
                    self.status.set(SttState::Speech);
                } else if matches!(self.status.get(), SttState::Speech | SttState::Transcribing) {
                    self.status.set(SttState::Listening);
                }
                true
            }
            HelperEvent::Error { message, fatal, .. } => {
                self.logs.log(
                    if fatal { Severity::Error } else { Severity::Warning },
                    Component::Stt,
                    None,
                    format!("STT helper error: {message}"),
                );
                if fatal {
                    self.fail(&message);
                    false
                } else {
                    eprintln!("[mox-speech] STT helper error: {message}");
                    true
                }
            }
            HelperEvent::Exited => {
                self.logs.log(
                    Severity::Error,
                    Component::Ipc,
                    None,
                    "STT helper closed the connection",
                );
                false
            }
        }
    }

    fn fail(&mut self, message: &str) {
        eprintln!("[mox-speech] {message}");
        if let Ok(mut reason) = self.exit_reason.lock() {
            if reason.is_none() {
                *reason = Some(message.to_owned());
            }
        }
        if let Ok(mut slot) = self.last_subtitle.lock() {
            *slot = None;
        }
        self.status.set(SttState::Failed);
    }

    /// Record the helper's real exit status (code or signal) when it is gone.
    fn record_exit_reason(&mut self) {
        let Ok(mut reason) = self.exit_reason.lock() else {
            return;
        };
        if reason.is_some() {
            return;
        }
        *reason = Some(match self.helper.exit_status() {
            Some(status) => match status.code() {
                Some(code) => format!("the STT helper exited with code {code}"),
                #[cfg(unix)]
                None => format!(
                    "the STT helper was killed by signal {}",
                    std::os::unix::process::ExitStatusExt::signal(&status).unwrap_or_default()
                ),
                #[cfg(not(unix))]
                None => format!("the STT helper exited ({status})"),
            },
            None => "the STT helper connection closed".to_owned(),
        });
    }
}

/// The application runtime. One instance is owned by the GPUI window.
pub struct Runtime {
    session: Option<TranslationSession>,
    bridge: Option<BridgeServer>,
    active_capture: Option<ActiveCapture>,
    worker: Option<SpeechWorker>,
    stt_status: Arc<SttStatus>,
    capture_source: AudioSource,
    last_capture_stats: Option<CaptureStatsSnapshot>,
    metrics: Arc<Metrics>,
    level: Arc<Level>,
    segment: Arc<AtomicU64>,
    origin: Instant,
    last_subtitle: Arc<std::sync::Mutex<Option<String>>>,
    last_error: Option<String>,
    bridge_address: String,
    bridge_port: u16,
    /// `with_bridge_port` was called explicitly; later config updates must
    /// not clobber it (tests use port 0 for an OS-assigned port).
    bridge_port_explicit: bool,
    model_root: Option<PathBuf>,
    /// Explicit whisper model path; `None` resolves from the model root.
    stt_model_path: Option<PathBuf>,
    /// Where the STT helper executable and its socket live.
    helper_paths: HelperPaths,
    /// Explicit Qwen GGUF path; `None` resolves from the model root.
    translation_model_path: Option<PathBuf>,
    recognition_language: Option<Language>,
    translation_stats: Arc<std::sync::Mutex<ServiceStats>>,
    latencies: Arc<std::sync::Mutex<Latencies>>,
    config: AppConfig,
    settings: Option<SettingsStore>,
    history: Option<HistoryStore>,
    /// Input devices seen the last time the list was refreshed.
    input_devices: Vec<AudioDeviceInfo>,
    /// Configured input device is not present right now; capture refuses to
    /// silently fall back to another source.
    input_device_unavailable: Option<String>,
    /// When to retry starting capture after a transient failure.
    capture_retry_at: Option<Instant>,
    /// Consecutive capture start failures, for a bounded backoff.
    capture_failures: u32,
    /// Structured event log shared with the Live Diagnostics screen.
    logs: LogSink,
    /// Current session id, for tagging log entries.
    session_tag: Option<String>,
    /// Last browser status logged, so transitions are logged once.
    last_browser_logged: Option<u8>,
    /// Last (paired clients, dropped events) logged for the bridge.
    last_bridge_logged: Option<(u8, u8)>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("engine", &self.engine_status())
            .field("browser", &self.browser_status())
            .field("capture_running", &self.active_capture.is_some())
            .field("stt", &self.stt_state())
            .finish_non_exhaustive()
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    pub fn new() -> Self {
        Self {
            session: None,
            bridge: None,
            active_capture: None,
            worker: None,
            stt_status: Arc::new(SttStatus::new()),
            capture_source: AudioSource::SystemAudio,
            last_capture_stats: None,
            metrics: Arc::new(Metrics::default()),
            level: Arc::new(Level::new()),
            segment: Arc::new(AtomicU64::new(0)),
            origin: Instant::now(),
            last_subtitle: Arc::new(std::sync::Mutex::new(None)),
            last_error: None,
            bridge_address: format!("ws://127.0.0.1:{}", mox_local_bridge::DEFAULT_PORT),
            bridge_port: mox_local_bridge::DEFAULT_PORT,
            bridge_port_explicit: false,
            model_root: None,
            stt_model_path: None,
            helper_paths: HelperPaths::discover(),
            translation_model_path: None,
            recognition_language: None,
            translation_stats: Arc::new(std::sync::Mutex::new(ServiceStats::default())),
            latencies: Arc::new(std::sync::Mutex::new(Latencies::default())),
            config: AppConfig::default(),
            settings: None,
            history: None,
            input_devices: Vec::new(),
            input_device_unavailable: None,
            capture_retry_at: None,
            capture_failures: 0,
            logs: LogSink::new(),
            session_tag: None,
            last_browser_logged: None,
            last_bridge_logged: None,
        }
    }

    /// The structured event log (shared with the Live Diagnostics screen).
    pub fn logs(&self) -> &LogSink {
        &self.logs
    }

    /// Apply persisted settings (audio source, languages, model choices) and
    /// remember the store so later changes can be saved.
    pub fn with_settings(mut self, store: SettingsStore, config: AppConfig) -> Self {
        self.apply_config(&config);
        self.settings = Some(store);
        self
    }

    /// Persist finalized transcripts to `store`.
    pub fn with_history(mut self, store: HistoryStore) -> Self {
        self.history = Some(store);
        self
    }

    /// Current configuration.
    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    /// Copy user-facing settings into the runtime's operating state.
    pub fn apply_config(&mut self, config: &AppConfig) {
        self.config = config.clone();
        self.capture_source = config.audio.source;
        self.recognition_language = config.audio.recognition_language.hint();
        if config.browser.port != 0 && !self.bridge_port_explicit {
            self.bridge_port = config.browser.port;
            self.bridge_address = format!("ws://127.0.0.1:{}", config.browser.port);
        }
    }

    /// Change one setting and save it when a store is attached.
    pub fn update_config(
        &mut self,
        change: impl FnOnce(&mut AppConfig),
    ) -> Result<(), RuntimeError> {
        let mut config = self.config.clone();
        change(&mut config);
        self.apply_config(&config);
        if let Some(store) = &self.settings {
            store
                .save(&self.config)
                .map_err(|error| RuntimeError::Settings(error.to_string()))?;
        }
        Ok(())
    }

    /// Latency statistics for the UI (p50/p95 per subtitle stage).
    pub fn latency(&self) -> PipelineLatency {
        self.latencies
            .lock()
            .map(|latencies| latencies.pipeline.clone())
            .unwrap_or_default()
    }

    /// Override the loopback bridge port (configuration or tests). `0` lets the
    /// OS pick a free port.
    pub fn with_bridge_port(mut self, port: u16) -> Self {
        self.bridge_port = port;
        self.bridge_port_explicit = true;
        self.bridge_address = format!("ws://127.0.0.1:{port}");
        self
    }

    /// Point the runtime at the on-disk model directory.
    pub fn with_model_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.model_root = Some(root.into());
        self
    }

    /// Use a specific whisper ggml model file.
    pub fn with_stt_model(mut self, path: impl Into<PathBuf>) -> Self {
        self.stt_model_path = Some(path.into());
        self
    }

    /// Override where the helper executable and its IPC socket are found
    /// (tests and non-bundled layouts).
    pub fn with_helper_paths(mut self, paths: HelperPaths) -> Self {
        self.helper_paths = paths;
        self
    }

    /// Use a specific Qwen GGUF translation model file.
    pub fn with_translation_model(mut self, path: impl Into<PathBuf>) -> Self {
        self.translation_model_path = Some(path.into());
        self
    }

    /// Recognition language hint (`None` = auto-detect).
    pub fn with_recognition_language(mut self, language: Option<Language>) -> Self {
        self.recognition_language = language;
        self
    }

    /// Input (speech recognition) language selected by the user.
    pub fn recognition_language(&self) -> RecognitionLanguage {
        self.config.audio.recognition_language
    }

    /// Output (subtitle translation) language selected by the user.
    pub fn output_language(&self) -> TranslationLanguage {
        self.config.translation.output_language
    }

    /// True while a session owns the inference configuration.
    fn session_locks_languages(&self) -> Option<&'static str> {
        match self.engine_status() {
            EngineStatus::Starting => Some("starting"),
            EngineStatus::Running => Some("running"),
            EngineStatus::Paused => Some("paused"),
            EngineStatus::Stopping => Some("stopping"),
            _ => None,
        }
    }

    /// Change the input language and persist it.
    ///
    /// Refused during an active session: whisper is loaded in the helper with
    /// the hint from the handshake, so changing it mid-session would silently
    /// not apply. The UI turns this error into a "restart required" message.
    pub fn set_recognition_language(
        &mut self,
        language: RecognitionLanguage,
    ) -> Result<(), RuntimeError> {
        if let Some(state) = self.session_locks_languages() {
            return Err(RuntimeError::LanguageLocked(state));
        }
        self.update_config(|config| config.audio.recognition_language = language)?;
        self.recognition_language = language.hint();
        Ok(())
    }

    /// Change the output language and persist it.
    ///
    /// Refused during an active session for the same reason as
    /// [`Self::set_recognition_language`]: translation prompts are built per
    /// request, but a mid-session switch would mix two languages in one
    /// session's subtitle history and context.
    pub fn set_output_language(
        &mut self,
        language: TranslationLanguage,
    ) -> Result<(), RuntimeError> {
        if let Some(state) = self.session_locks_languages() {
            return Err(RuntimeError::LanguageLocked(state));
        }
        self.update_config(|config| config.translation.output_language = language)?;
        Ok(())
    }

    /// Choose the model files to load (active selections from the Model
    /// Manager). `None` keeps the current resolution from the model root.
    pub fn set_models(&mut self, stt: Option<PathBuf>, translation: Option<PathBuf>) {
        if stt.is_some() {
            self.stt_model_path = stt;
        }
        if translation.is_some() {
            self.translation_model_path = translation;
        }
    }

    pub fn model_root(&self) -> Option<&std::path::Path> {
        self.model_root.as_deref()
    }

    /// Resolve the whisper model to load: the explicit path, else the first
    /// `stt/*.bin` file under the model root.
    pub fn resolve_stt_model(&self) -> Option<PathBuf> {
        if let Some(path) = &self.stt_model_path {
            return Some(path.clone());
        }
        let root = self.model_root.as_ref()?;
        let entries = std::fs::read_dir(root.join("stt")).ok()?;
        entries
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "bin"))
    }

    /// Resolve the Qwen model to load: the explicit path, else the first
    /// `translation/*.gguf` file under the model root.
    pub fn resolve_translation_model(&self) -> Option<PathBuf> {
        if let Some(path) = &self.translation_model_path {
            return Some(path.clone());
        }
        let root = self.model_root.as_ref()?;
        let entries = std::fs::read_dir(root.join("translation")).ok()?;
        entries
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "gguf"))
    }

    /// Translation counters, or `None` when no translation model is loaded.
    pub fn translation_stats(&self) -> ServiceStats {
        self.translation_stats
            .lock()
            .map_or(ServiceStats::default(), |stats| *stats)
    }

    pub fn engine_status(&self) -> EngineStatus {
        self.session
            .as_ref()
            .map_or(EngineStatus::Idle, TranslationSession::status)
    }

    pub fn browser_status(&self) -> BrowserConnectionStatus {
        if let Some(bridge) = self.bridge.as_ref() {
            bridge.status().browser
        } else if let Some(session) = self.session.as_ref() {
            session.browser()
        } else {
            BrowserConnectionStatus::Disconnected
        }
    }

    pub fn bridge_status(&self) -> Option<BridgeStatus> {
        self.bridge.as_ref().map(BridgeServer::status)
    }

    /// Log bridge/extension transitions exactly once (called from the UI
    /// tick, which runs while a session is live).
    pub fn log_connection_changes(&mut self) {
        let browser = self.browser_status();
        let bridge = self.bridge_status();
        let (browser_key, bridge_key) = (
            browser as u8,
            bridge.as_ref().map(|status| {
                (
                    status.paired_clients.min(u8::MAX as usize) as u8,
                    status.dropped_events.min(u64::from(u8::MAX)) as u8,
                )
            }),
        );
        if let Some(previous) = self.last_browser_logged {
            if previous != browser_key {
                self.logs.log(
                    if browser.is_connected() {
                        Severity::Info
                    } else {
                        Severity::Warning
                    },
                    Component::Extension,
                    None,
                    format!("extension connection: {}", browser.label()),
                );
            }
        }
        self.last_browser_logged = Some(browser_key);
        if let Some((clients, dropped)) = bridge_key {
            if let Some((last_clients, last_dropped)) = self.last_bridge_logged {
                if clients != last_clients {
                    self.logs.log(
                        Severity::Info,
                        Component::Bridge,
                        None,
                        format!("bridge clients: {clients} paired"),
                    );
                }
                if dropped != last_dropped {
                    self.logs.log(
                        Severity::Warning,
                        Component::Bridge,
                        None,
                        format!(
                            "{} subtitle events dropped (slow or disconnected extension)",
                            u64::from(dropped) - u64::from(last_dropped)
                        ),
                    );
                }
            }
            self.last_bridge_logged = Some((clients, dropped));
        }
    }

    pub fn pairing_code(&self) -> Option<String> {
        self.bridge.as_ref().map(BridgeServer::pairing_code)
    }

    /// Pairing code and remaining lifetime, while the bridge is running.
    pub fn pairing_info(&self) -> Option<mox_local_bridge::PairingInfo> {
        self.bridge.as_ref().map(BridgeServer::pairing_info)
    }

    /// Replace the pairing code with a freshly generated one. Returns the
    /// new code; the previous code stops being accepted immediately.
    pub fn regenerate_pairing_code(&mut self) -> Result<String, RuntimeError> {
        let bridge = self
            .bridge
            .as_mut()
            .ok_or_else(|| RuntimeError::Bridge("bridge is not running".to_owned()))?;
        bridge
            .regenerate_pairing()
            .map_err(|error| RuntimeError::Bridge(error.to_string()))
    }

    pub fn bridge_address(&self) -> &str {
        &self.bridge_address
    }

    pub fn capture_source(&self) -> AudioSource {
        self.capture_source
    }

    pub fn capture_running(&self) -> bool {
        self.active_capture.is_some()
    }

    pub fn capture_availability(&self) -> BackendAvailability {
        mox_platform_macos::availability(self.capture_source)
    }

    /// Refresh the microphone list from CoreAudio and reconcile it with the
    /// configured selection.
    ///
    /// Never switches to another device silently: an explicitly selected
    /// device that disappeared is remembered as unavailable and reported,
    /// so capture refuses to start instead of using an unintended source.
    pub fn refresh_input_devices(&mut self) {
        self.input_devices = backend_for(AudioSource::Microphone)
            .devices()
            .unwrap_or_default();
        let selected = self.config.audio.input_device.as_deref();
        self.input_device_unavailable = match selected {
            Some(id) if !self.input_devices.iter().any(|device| device.id == id) => {
                Some(id.to_owned())
            }
            _ => None,
        };
    }

    /// Input devices from the last refresh (see [`Self::refresh_input_devices`]).
    pub fn input_devices(&self) -> &[AudioDeviceInfo] {
        &self.input_devices
    }

    /// Configured input device id, if the user picked one.
    pub fn selected_input_device(&self) -> Option<&str> {
        self.config.audio.input_device.as_deref()
    }

    /// Configured device that is no longer connected, if any.
    pub fn unavailable_input_device(&self) -> Option<&str> {
        self.input_device_unavailable.as_deref()
    }

    /// Display name for the configured device, marking a disconnected one.
    pub fn selected_input_device_label(&self) -> Option<String> {
        let selected = self.selected_input_device()?;
        let name = self
            .input_devices
            .iter()
            .find(|device| device.id == selected)
            .map(|device| device.name.clone());
        Some(match name {
            Some(name) => name,
            None => format!("{selected} (disconnected)"),
        })
    }

    /// Pick the microphone by device id (`None` = follow the system default)
    /// and persist the choice.
    pub fn select_input_device(&mut self, device: Option<String>) -> Result<(), RuntimeError> {
        self.update_config(|config| config.audio.input_device = device)?;
        self.refresh_input_devices();
        Ok(())
    }

    pub fn audio_level(&self) -> f32 {
        self.level.load()
    }

    /// Coarse speech-recognition state.
    pub fn stt_state(&self) -> SttState {
        self.stt_status.get()
    }

    /// True while Silero VAD reports speech in the incoming audio.
    pub fn vad_active(&self) -> bool {
        self.stt_status.speech()
    }

    /// True when a speech worker is running.
    pub fn stt_running(&self) -> bool {
        self.worker.is_some()
    }

    pub fn metrics(&self) -> RuntimeMetrics {
        RuntimeMetrics {
            audio_frames: self.metrics.audio_frames.load(Ordering::Relaxed),
            audio_frames_dropped: self
                .last_capture_stats
                .map_or(0, |stats| stats.frames_dropped)
                + self
                    .worker
                    .as_ref()
                    .map_or(0, |worker| worker.dropped.load(Ordering::Relaxed))
                + self.metrics.audio_dropped.load(Ordering::Relaxed),
            audio_backlog: self.metrics.audio_backlog.load(Ordering::Relaxed),
            subtitles_published: self.metrics.subtitles.load(Ordering::Relaxed),
            speech_segments: self.metrics.segments.load(Ordering::Relaxed),
            partials: self.metrics.partials.load(Ordering::Relaxed),
            finals: self.metrics.finals.load(Ordering::Relaxed),
        }
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn last_subtitle(&self) -> Option<String> {
        self.last_subtitle.lock().ok().and_then(|slot| slot.clone())
    }

    /// Uptime of the runtime, used for session-relative timestamps.
    pub fn elapsed(&self) -> Duration {
        self.origin.elapsed()
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
        let model = self.resolve_stt_model();
        let translation = self.resolve_translation_model();
        RuntimeSnapshot {
            engine: self.engine_status(),
            browser: self.browser_status(),
            audio_level: self.audio_level(),
            pairing_code: self.pairing_code(),
            bridge_address: self.bridge_address.clone(),
            capture_running: self.capture_running(),
            capture_source: self.capture_source,
            capture_availability: self.capture_availability(),
            metrics: self.metrics(),
            last_subtitle: self.last_subtitle(),
            last_error: self.last_error.clone(),
            stt: self.stt_state(),
            vad_active: self.vad_active(),
            stt_model: model
                .as_ref()
                .and_then(|path| path.file_stem())
                .map(|stem| stem.to_string_lossy().into_owned()),
            stt_model_loaded: model.is_some_and(|path| path.is_file()),
            translation_model: translation
                .as_ref()
                .and_then(|path| path.file_stem())
                .map(|stem| stem.to_string_lossy().into_owned()),
            translation_model_loaded: translation.is_some_and(|path| path.is_file()),
        }
    }

    /// Start a session with the loopback bridge.
    pub fn start(&mut self) -> Result<SessionId, RuntimeError> {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.status().is_active())
        {
            return Ok(self
                .session
                .as_ref()
                .map(|s| s.id().clone())
                .expect("checked"));
        }
        self.last_error = None;
        let id = Self::new_session_id();
        self.session_tag = Some(id.as_str().to_owned());
        self.logs.begin_session(id.as_str());
        self.logs.log(
            Severity::Info,
            Component::System,
            None,
            "translation session starting",
        );
        let mut session = TranslationSession::start(id.clone())
            .map_err(|error| RuntimeError::Session(error.to_string()))?;

        // Bridge: bind loopback, generate a fresh pairing secret each session.
        let secret = PairingSecret::generate().map_err(RuntimeError::Bridge)?;
        let mut bridge = BridgeServer::new(
            BridgeConfig {
                port: self.bridge_port,
                ..BridgeConfig::default()
            },
            secret,
        );
        match bridge.start() {
            Ok(address) => {
                self.bridge_address = format!("ws://{address}");
                session.set_browser(BrowserConnectionStatus::Disconnected);
                let _ = session.mark_running();
                self.bridge = Some(bridge);
                self.logs.log(
                    Severity::Info,
                    Component::Bridge,
                    None,
                    format!("bridge listening on ws://{address}"),
                );
            }
            Err(error) => {
                self.logs.log(
                    Severity::Error,
                    Component::Bridge,
                    None,
                    format!("bridge failed to start: {error}"),
                );
                session.fail(error.to_string());
                self.session = Some(session);
                return Err(RuntimeError::Bridge(error.to_string()));
            }
        }

        self.session = Some(session);
        Ok(id)
    }

    /// Start speech recognition (STT helper process) and, where available,
    /// audio capture.
    ///
    /// Fails honestly when no whisper model is installed or the helper cannot
    /// start; capture errors are recorded but do not stop the session so the
    /// extension can still pair.
    pub fn start_capture(&mut self) -> Result<(), RuntimeError> {
        if self.worker.is_some() {
            return Ok(());
        }
        self.start_speech_worker()?;
        self.start_native_capture()
    }

    /// Start only the speech side (helper process + worker), without native
    /// capture. Used when audio is injected from elsewhere, e.g. tests that
    /// replay a WAV through the exact production pipeline.
    pub fn start_speech_only(&mut self) -> Result<(), RuntimeError> {
        if self.worker.is_some() {
            return Ok(());
        }
        self.start_speech_worker()
    }

    fn start_speech_worker(&mut self) -> Result<(), RuntimeError> {
        let session = self.session.as_ref().ok_or(RuntimeError::NoSession)?;
        let session_id = session.id().clone();
        let publisher = match self.bridge.as_ref() {
            Some(bridge) => bridge.publisher(),
            None => return Err(RuntimeError::Bridge("bridge is not running".to_owned())),
        };

        // Models and engines are built here, before any audio flows, so a
        // missing model is reported instead of silently producing nothing.
        let model_path = self.resolve_stt_model().ok_or_else(|| {
            RuntimeError::Stt("no whisper model found (expected stt/*.bin)".to_owned())
        })?;
        self.stt_status.set(SttState::Starting);
        self.logs.log(
            Severity::Info,
            Component::Stt,
            None,
            format!("loading whisper model {}", model_path.display()),
        );
        // Whisper inference lives in the helper process: this binary never
        // links whisper.cpp, so its ggml can never collide with llama.cpp's.
        let helper = match SttHelperProcess::start(
            &self.helper_paths,
            &model_path,
            self.recognition_language.clone(),
        ) {
            Ok(helper) => helper,
            Err(error) => {
                self.stt_status.set(SttState::Failed);
                self.last_error = Some(error.to_string());
                self.logs.log(
                    Severity::Error,
                    Component::Stt,
                    None,
                    format!("STT helper failed to start: {error}"),
                );
                return Err(RuntimeError::Stt(error.to_string()));
            }
        };
        self.stt_status.set(SttState::Listening);
        self.logs.log(
            Severity::Info,
            Component::Ipc,
            None,
            "STT helper connected and model ready",
        );

        // Translation is optional: without a Qwen GGUF the pipeline still
        // runs and publishes source text, and the snapshot reports the
        // missing model instead of pretending to translate.
        let translator = match self.resolve_translation_model() {
            Some(path) => {
                let mut service = SubtitleService::new(
                    mox_translator::QwenEngine::new(),
                    session_id.clone(),
                    ServiceConfig::default(),
                );
                service
                    .engine_mut()
                    .load_model(&path)
                    .map_err(|error| RuntimeError::Translation(error.to_string()))?;
                Some(service)
            }
            None => None,
        };

        // Bounded queues both ways: capture drops (never blocks) into the
        // worker, and the worker drops control messages it cannot deliver.
        let (sender, receiver) = mpsc::sync_channel(SPEECH_QUEUE_CAPACITY);
        let (control, control_receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let worker_exit_reason = Arc::new(std::sync::Mutex::new(None));

        let context = WorkerContext {
            helper,
            translator,
            assembler: SubtitleAssembler::new(session_id),
            publisher,
            status: Arc::clone(&self.stt_status),
            metrics: Arc::clone(&self.metrics),
            last_subtitle: Arc::clone(&self.last_subtitle),
            translation_stats: Arc::clone(&self.translation_stats),
            latencies: Arc::clone(&self.latencies),
            history: self.history.clone(),
            origin: self.origin,
            target_language: self.config.translation.output_language,
            instant_enabled: self.config.translation.instant_enabled,
            final_enabled: self.config.translation.final_enabled,
            stage_timings: std::collections::HashMap::new(),
            seen_segments: std::collections::HashSet::new(),
            exit_reason: Arc::clone(&worker_exit_reason),
            logs: self.logs.clone(),
        };
        let worker_stop = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("mox-speech".into())
            .spawn(move || context.run(receiver, control_receiver, worker_stop))
            .map_err(|error| RuntimeError::Stt(error.to_string()))?;
        self.worker = Some(SpeechWorker {
            sender: Some(sender),
            control,
            stop,
            handle: Some(handle),
            dropped,
            exit_reason: worker_exit_reason,
        });
        Ok(())
    }

    fn start_native_capture(&mut self) -> Result<(), RuntimeError> {
        let sender = match self
            .worker
            .as_ref()
            .and_then(|worker| worker.sender.as_ref())
        {
            Some(sender) => sender.clone(),
            None => return Ok(()),
        };
        let dropped = Arc::clone(
            &self
                .worker
                .as_ref()
                .map(|worker| Arc::clone(&worker.dropped))
                .expect("checked"),
        );
        let sink = Box::new(CaptureSink {
            sender,
            resampler: LinearResampler::new(SampleRate::new(48_000), SampleRate::STT_INPUT),
            next_start: None,
            metrics: Arc::clone(&self.metrics),
            level: Arc::clone(&self.level),
            dropped,
        });
        let backend = backend_for(self.capture_source);
        // Honor the saved device; refuse instead of silently capturing from a
        // different microphone when it is no longer connected.
        let device = self.config.audio.input_device.clone();
        if let Some(id) = device.as_deref() {
            if self.capture_source == AudioSource::Microphone
                && !self.input_devices.iter().any(|info| info.id == id)
            {
                // The list may simply be stale (device just plugged in).
                self.refresh_input_devices();
            }
            if self.capture_source == AudioSource::Microphone
                && !self.input_devices.iter().any(|info| info.id == id)
            {
                self.input_device_unavailable = Some(id.to_owned());
                let message = format!("selected input device {id} is not connected");
                self.last_error = Some(message.clone());
                return Err(RuntimeError::Capture(message));
            }
        }
        match start_capture(backend, self.capture_source, device.as_deref(), sink) {
            Ok(active) => {
                self.active_capture = Some(active);
                self.logs.log(
                    Severity::Info,
                    Component::Audio,
                    None,
                    format!(
                        "capture started ({} · {})",
                        self.capture_source.label(),
                        mox_platform_macos::platform_name()
                    ),
                );
                Ok(())
            }
            Err(error) => {
                self.last_error = Some(error.to_string());
                self.logs.log(
                    Severity::Error,
                    Component::Audio,
                    None,
                    format!("capture failed to start: {error}"),
                );
                // Keep the session Running and the worker alive: the failure
                // is usually transient (ScreenCaptureKit can report no display
                // right after launch), so retry with a bounded backoff instead
                // of pausing forever behind "Waiting for speech".
                if let Some(session) = self.session.as_mut() {
                    let _ = session.mark_running();
                }
                self.capture_failures = self.capture_failures.saturating_add(1);
                // 1s, 2s, 4s, then every 8s: SCK often reports no display right
                // after launch and succeeds a moment later.
                let delay = Duration::from_secs(1 << self.capture_failures.min(3));
                self.capture_retry_at = Some(Instant::now() + delay);
                Err(RuntimeError::Capture(error.to_string()))
            }
        }
    }

    /// Whether a capture retry is scheduled (keeps the UI tick alive).
    pub fn capture_retry_pending(&self) -> bool {
        self.capture_retry_at.is_some()
    }

    /// Whether speech recognition is running: keeps the tick alive so a dead
    /// helper/worker is noticed and the UI state stays honest.
    pub fn speech_active(&self) -> bool {
        self.worker.is_some()
    }

    /// Retry capture after a transient start failure, if the backoff elapsed.
    /// Called from the UI tick: SCK can report "no display found" right after
    /// launch, so a single failure must not leave the app sitting at
    /// "Waiting for speech" forever. Gives up after repeated failures and
    /// reports the last error instead of retrying silently.
    pub fn retry_capture_if_due(&mut self) {
        // Reap a worker whose thread exited (helper died or failed): keeping
        // the handle would make the next Start a no-op while the UI still
        // claimed "Listening".
        if self.worker.as_ref().is_some_and(SpeechWorker::is_finished) {
            if let Some(worker) = self.worker.take() {
                let reason = worker.exit_reason();
                worker.stop();
                self.last_error = Some(reason);
            }
            self.stop_capture();
            self.stt_status.set_speech(false);
            self.stt_status.set(SttState::Idle);
        }
        let Some(at) = self.capture_retry_at else {
            return;
        };
        if Instant::now() < at {
            return;
        }
        self.capture_retry_at = None;
        if self.active_capture.is_some() || self.worker.is_none() {
            return;
        }
        if self.capture_failures > MAX_CAPTURE_RETRIES {
            // Stop retrying: keep the honest error visible.
            return;
        }
        if let Ok(()) = self.start_native_capture() {
            self.capture_failures = 0;
            self.last_error = None;
        }
        // On failure start_native_capture already recorded the error and the
        // next retry time.
    }

    /// Stop audio capture, keeping the bridge and session alive.
    pub fn stop_capture(&mut self) {
        if let Some(active) = self.active_capture.take() {
            self.last_capture_stats = Some(active.stats());
            if let Err(error) = active.stop() {
                self.last_error = Some(error.to_string());
            }
            self.logs.log(
                Severity::Info,
                Component::Audio,
                None,
                "capture stopped",
            );
        }
        self.level.store(0.0);
    }

    /// Stop the speech worker, flushing the trailing segment first.
    pub fn stop_stt(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.logs.log(
                Severity::Info,
                Component::Ipc,
                None,
                "stopping STT worker and helper",
            );
            worker.stop();
        }
        self.stt_status.set_speech(false);
        self.stt_status.set(SttState::Idle);
    }

    pub fn pause(&mut self) -> Result<(), RuntimeError> {
        let session = self.session.as_mut().ok_or(RuntimeError::NoSession)?;
        if session.status() == EngineStatus::Running {
            session
                .pause()
                .map_err(|e| RuntimeError::Session(e.to_string()))?;
        }
        if let Some(worker) = self.worker.as_ref() {
            worker.send_control(WorkerControl::Pause);
        }
        self.stop_capture();
        Ok(())
    }

    pub fn resume(&mut self) -> Result<(), RuntimeError> {
        let session = self.session.as_mut().ok_or(RuntimeError::NoSession)?;
        if session.status() == EngineStatus::Paused {
            session
                .resume()
                .map_err(|e| RuntimeError::Session(e.to_string()))?;
        }
        if let Some(worker) = self.worker.as_ref() {
            worker.send_control(WorkerControl::Resume);
        }
        // Resume real capture; in a headless/permissionless host this reports
        // an honest error instead of faking audio.
        self.start_capture()
    }

    /// Stop capture, the speech worker, the bridge, and the session; releases
    /// every resource including the loaded whisper model.
    pub fn stop(&mut self) {
        self.capture_retry_at = None;
        self.capture_failures = 0;
        self.stop_capture();
        self.stop_stt();
        if let Some(mut bridge) = self.bridge.take() {
            if let Err(error) = bridge.stop() {
                self.last_error = Some(error.to_string());
            }
        }
        if let Some(session) = self.session.as_mut() {
            let _ = session.stop();
            session.set_browser(BrowserConnectionStatus::Disconnected);
        }
        self.logs.log(
            Severity::Info,
            Component::System,
            None,
            "translation session stopped",
        );
        self.logs.end_session();
        self.session_tag = None;
        self.session = None;
    }

    /// Feed audio into the running speech pipeline as if it came from the
    /// capture backend (test-only path; it does not claim capture ran).
    ///
    /// The samples go through the same resampling sink the native capture
    /// uses, so the helper sees exactly what it would see in production.
    pub fn feed_test_audio(
        &mut self,
        samples: &[f32],
        sample_rate: mox_core::SampleRate,
    ) -> Result<(), RuntimeError> {
        let worker = self
            .worker
            .as_mut()
            .ok_or_else(|| RuntimeError::Stt("no speech worker is running".to_owned()))?;
        let Some(sender) = worker.sender.as_ref() else {
            return Err(RuntimeError::Stt("no speech worker is running".to_owned()));
        };
        let mut sink = CaptureSink {
            sender: sender.clone(),
            resampler: LinearResampler::new(sample_rate, SampleRate::STT_INPUT),
            next_start: None,
            metrics: Arc::clone(&self.metrics),
            level: Arc::clone(&self.level),
            dropped: Arc::clone(&worker.dropped),
        };
        for (index, chunk) in samples.chunks(1_600).enumerate() {
            let frame = AudioFrame::new(
                chunk.to_vec(),
                sample_rate,
                Duration::from_secs_f64((index * 1_600) as f64 / f64::from(sample_rate.hz())),
            );
            sink.on_frame(frame);
        }
        // End of the provided audio: flush the open run so speech that stops
        // without trailing silence still produces its Final, exactly like a
        // capture stop does.
        worker.send_control(WorkerControl::Flush);
        Ok(())
    }

    /// Publish a synthetic Instant + Final pair to verify the pipeline
    /// end-to-end without audio.
    ///
    /// This is explicitly a test path: it does not start capture and reports
    /// nothing about audio.
    pub fn publish_synthetic(&mut self, text: &str) -> Result<u64, RuntimeError> {
        let session = self.session.as_ref().ok_or(RuntimeError::NoSession)?;
        let session_id = session.id().clone();
        let publisher = match self.bridge.as_ref() {
            Some(bridge) => bridge.publisher(),
            None => return Err(RuntimeError::Bridge("bridge is not running".to_owned())),
        };
        let segment = self.segment.fetch_add(1, Ordering::Relaxed) + 1;
        let start = self.origin.elapsed();
        let end = start + Duration::from_millis(800);

        let instant = SubtitleEvent::instant(
            session_id.clone(),
            SegmentId::new(segment),
            Revision::new(1),
            start,
            end,
            Some(Language::English),
            text,
            format!("{text} (instant)"),
        );
        let final_ = SubtitleEvent::final_(
            session_id,
            SegmentId::new(segment),
            Revision::new(2),
            start,
            end,
            Some(Language::English),
            text,
            format!("{text} (final)"),
        );
        let mut published = 0;
        if publisher.publish(instant) {
            published += 1;
        }
        if publisher.publish(final_) {
            published += 1;
        }
        self.metrics
            .subtitles
            .fetch_add(published, Ordering::Relaxed);
        if let Ok(mut slot) = self.last_subtitle.lock() {
            *slot = Some(text.to_owned());
        }
        Ok(published)
    }

    fn new_session_id() -> SessionId {
        // Milliseconds alone collide when sessions restart quickly, so a
        // process-wide counter keeps ids unique (history is keyed by id).
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
        SessionId::new(format!(
            "session-{}-{sequence}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or_default()
        ))
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop();
    }
}

/// True when `path` looks like a whisper ggml model (used by the UI).
pub fn is_stt_model(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "bin")
}

/// Re-exported for the UI's model manager.
pub fn stt_error_message(error: &SttError) -> String {
    error.to_string()
}
