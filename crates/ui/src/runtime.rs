//! Application runtime: owns the session, the loopback bridge, and audio
//! capture, and keeps the GPUI view in sync.
//!
//! ```text
//! AudioCapture -> SessionController -> LocalBridge -> Browser Extension
//!                       ^
//!                       |
//!                  GPUI controls (Start/Pause/Resume/Stop)
//! ```
//!
//! The runtime is deliberately independent of GPUI so it can be driven from
//! integration tests. [`crate::setup_window`] renders a snapshot of it.

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use mox_core::{
    ids::{Revision, SegmentId, SessionId},
    session::{BrowserConnectionStatus, EngineStatus, TranslationSession},
    AudioFrame, AudioFrameSink, AudioSource, Language, SubtitleEvent,
};
use mox_local_bridge::{BridgeConfig, BridgePublisher, BridgeServer, BridgeStatus, PairingSecret};
use mox_platform_macos::{
    backend_for, start_capture, ActiveCapture, BackendAvailability, CaptureStatsSnapshot,
};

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
    pub subtitles_published: u64,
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
    #[error("no session is active")]
    NoSession,
}

/// Receives capture frames and turns them into subtitle events.
///
/// Phase 2 has no STT yet, so the pipeline forwards frames as synthetic
/// subtitle events whose text describes the audio activity. The mode is always
/// reported honestly through [`PipelineMode`].
struct PipelineSink {
    publisher: BridgePublisher,
    session_id: SessionId,
    segment: Arc<AtomicU64>,
    metrics: Arc<Metrics>,
    level: Arc<Level>,
}

#[derive(Debug, Default)]
struct Metrics {
    audio_frames: AtomicU64,
    subtitles: AtomicU64,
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

impl AudioFrameSink for PipelineSink {
    fn on_frame(&mut self, frame: AudioFrame) {
        self.metrics.audio_frames.fetch_add(1, Ordering::Relaxed);
        self.level.store(frame.rms().min(1.0));
        let segment = self.segment.fetch_add(1, Ordering::Relaxed) + 1;
        let start = frame.start();
        let end = frame.end();
        let event = SubtitleEvent::instant(
            self.session_id.clone(),
            SegmentId::new(segment),
            Revision::INITIAL,
            start,
            end,
            Some(Language::English),
            format!("[audio {:.1}s]", start.as_secs_f32()),
            format!("Âm thanh {:.1}s", start.as_secs_f32()),
        );
        if self.publisher.publish(event) {
            self.metrics.subtitles.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The application runtime. One instance is owned by the GPUI window.
pub struct Runtime {
    session: Option<TranslationSession>,
    bridge: Option<BridgeServer>,
    active_capture: Option<ActiveCapture>,
    capture_source: AudioSource,
    last_capture_stats: Option<CaptureStatsSnapshot>,
    metrics: Arc<Metrics>,
    level: Arc<Level>,
    segment: Arc<AtomicU64>,
    origin: Instant,
    last_subtitle: Option<String>,
    last_error: Option<String>,
    bridge_address: String,
    bridge_port: u16,
    model_root: Option<PathBuf>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("engine", &self.engine_status())
            .field("browser", &self.browser_status())
            .field("capture_running", &self.active_capture.is_some())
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
            capture_source: AudioSource::SystemAudio,
            last_capture_stats: None,
            metrics: Arc::new(Metrics::default()),
            level: Arc::new(Level::new()),
            segment: Arc::new(AtomicU64::new(0)),
            origin: Instant::now(),
            last_subtitle: None,
            last_error: None,
            bridge_address: format!("ws://127.0.0.1:{}", mox_local_bridge::DEFAULT_PORT),
            bridge_port: mox_local_bridge::DEFAULT_PORT,
            model_root: None,
        }
    }

    /// Override the loopback bridge port (configuration or tests). `0` lets the
    /// OS pick a free port.
    pub fn with_bridge_port(mut self, port: u16) -> Self {
        self.bridge_port = port;
        self.bridge_address = format!("ws://127.0.0.1:{port}");
        self
    }

    /// Point the runtime at the on-disk model directory (used when models
    /// are wired in; the path is only reported for now).
    pub fn with_model_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.model_root = Some(root.into());
        self
    }

    pub fn model_root(&self) -> Option<&std::path::Path> {
        self.model_root.as_deref()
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

    pub fn pairing_code(&self) -> Option<String> {
        self.bridge
            .as_ref()
            .map(|bridge| bridge.pairing_code().to_owned())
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

    pub fn audio_level(&self) -> f32 {
        self.level.load()
    }

    pub fn metrics(&self) -> RuntimeMetrics {
        RuntimeMetrics {
            audio_frames: self.metrics.audio_frames.load(Ordering::Relaxed),
            audio_frames_dropped: self
                .last_capture_stats
                .map_or(0, |stats| stats.frames_dropped),
            subtitles_published: self.metrics.subtitles.load(Ordering::Relaxed),
        }
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn last_subtitle(&self) -> Option<&str> {
        self.last_subtitle.as_deref()
    }

    /// Uptime of the runtime, used for session-relative timestamps.
    pub fn elapsed(&self) -> Duration {
        self.origin.elapsed()
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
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
            last_subtitle: self.last_subtitle.clone(),
            last_error: self.last_error.clone(),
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
            }
            Err(error) => {
                session.fail(error.to_string());
                self.session = Some(session);
                return Err(RuntimeError::Bridge(error.to_string()));
            }
        }

        self.session = Some(session);
        Ok(id)
    }

    /// Start real audio capture and feed the bridge.
    pub fn start_capture(&mut self) -> Result<(), RuntimeError> {
        let session = self.session.as_ref().ok_or(RuntimeError::NoSession)?;
        let session_id = session.id().clone();
        let publisher = match self.bridge.as_ref() {
            Some(bridge) => bridge.publisher(),
            None => return Err(RuntimeError::Bridge("bridge is not running".to_owned())),
        };
        if self.active_capture.is_some() {
            return Ok(());
        }

        let sink = Box::new(PipelineSink {
            publisher,
            session_id,
            segment: Arc::clone(&self.segment),
            metrics: Arc::clone(&self.metrics),
            level: Arc::clone(&self.level),
        });
        let backend = backend_for(self.capture_source);
        match start_capture(backend, self.capture_source, None, sink) {
            Ok(active) => {
                self.active_capture = Some(active);
                Ok(())
            }
            Err(error) => {
                self.last_error = Some(error.to_string());
                if let Some(session) = self.session.as_mut() {
                    let _ = session.pause();
                }
                Err(RuntimeError::Capture(error.to_string()))
            }
        }
    }

    /// Stop audio capture, keeping the bridge and session alive.
    pub fn stop_capture(&mut self) {
        if let Some(active) = self.active_capture.take() {
            self.last_capture_stats = Some(active.stats());
            if let Err(error) = active.stop() {
                self.last_error = Some(error.to_string());
            }
        }
        self.level.store(0.0);
    }

    pub fn pause(&mut self) -> Result<(), RuntimeError> {
        let session = self.session.as_mut().ok_or(RuntimeError::NoSession)?;
        if session.status() == EngineStatus::Running {
            session
                .pause()
                .map_err(|e| RuntimeError::Session(e.to_string()))?;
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
        // Resume real capture; in a headless/permissionless host this reports
        // an honest error instead of faking audio.
        self.start_capture()
    }

    /// Stop capture, the bridge, and the session; releases every resource.
    pub fn stop(&mut self) {
        self.stop_capture();
        if let Some(mut bridge) = self.bridge.take() {
            if let Err(error) = bridge.stop() {
                self.last_error = Some(error.to_string());
            }
        }
        if let Some(session) = self.session.as_mut() {
            let _ = session.stop();
            session.set_browser(BrowserConnectionStatus::Disconnected);
        }
        self.session = None;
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
        self.last_subtitle = Some(text.to_owned());
        Ok(published)
    }

    fn new_session_id() -> SessionId {
        SessionId::new(format!(
            "session-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or_default()
        ))
    }
}
