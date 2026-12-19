//! Supervises the STT helper process and speaks the local IPC protocol to
//! it.
//!
//! The main process links llama.cpp for translation and **must not** link
//! whisper.cpp; all speech recognition happens in `mox-stt-helper`, which
//! this module spawns, authenticates, feeds and reaps.
//!
//! Lifecycle: spawn -> connect -> Hello/HelloAck -> InitializeModel ->
//! ModelReady -> stream. A helper that stops heartbeating, crashes, or
//! exceeds the startup budget is killed and reported; it never takes `mox`
//! down with it.

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use mox_core::{
    ids::SegmentId,
    language::Language,
    speech::{SpeechSegment, SpeechSegmentKind},
    AudioFrame, SampleRate,
};
use mox_stt_ipc::{
    transport::{self, Connection, FrameWriter, TransportError},
    versions_compatible, AudioFrameMsg, ClientMessage, Envelope, Hello, HelperErrorKind,
    HelperMessage, TranscriptMsg, DEFAULT_HEARTBEAT, DEFAULT_HEARTBEAT_TIMEOUT,
    DEFAULT_SHUTDOWN_TIMEOUT, DEFAULT_STARTUP_TIMEOUT, MAX_AUDIO_SAMPLES, PROTOCOL_VERSION,
};

/// Longest a single audio block may take to reach the helper. The helper
/// reads continuously, so this only fires for a wedged peer.
const AUDIO_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Coarse lifecycle state of the helper, rendered by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperState {
    /// No helper process.
    Stopped,
    /// Spawned, connecting or handshaking.
    Starting,
    /// Model loading requested, waiting for `ModelReady`.
    LoadingModel,
    /// Model loaded; audio can be streamed.
    Ready,
    /// Model loaded and audio is being processed.
    Transcribing,
    /// The helper failed (see the error message).
    Failed,
}

impl HelperState {
    pub fn label(self) -> &'static str {
        match self {
            HelperState::Stopped => "Stopped",
            HelperState::Starting => "Starting",
            HelperState::LoadingModel => "Loading Model",
            HelperState::Ready => "Ready",
            HelperState::Transcribing => "Transcribing",
            HelperState::Failed => "Failed",
        }
    }
}

/// Errors from helper supervision.
#[derive(Debug, thiserror::Error)]
pub enum HelperError {
    #[error("the STT helper executable was not found at {0}")]
    MissingExecutable(PathBuf),
    #[error("the STT helper could not be started: {0}")]
    Spawn(String),
    #[error("the STT helper did not start within {0:?}")]
    StartupTimeout(Duration),
    #[error("the STT helper speaks protocol {peer}, expected {expected}")]
    VersionMismatch { peer: u32, expected: u32 },
    #[error("the STT helper rejected the handshake: {0}")]
    Handshake(String),
    #[error("the STT helper failed: {0}")]
    Helper(String),
    #[error("the STT helper exited unexpectedly")]
    Crashed,
    #[error("the STT helper connection failed: {0}")]
    Transport(String),
    #[error("the STT helper did not accept an audio block in time; it was dropped")]
    AudioDropped,
    #[error("no STT model path was provided")]
    NoModel,
}

/// Events delivered from the helper reader thread to the runtime.
#[derive(Debug, Clone)]
pub enum HelperEvent {
    State(HelperState),
    Partial(SpeechSegment),
    Final(SpeechSegment),
    SpeechActivity {
        active: bool,
    },
    Error {
        kind: HelperErrorKind,
        message: String,
        fatal: bool,
    },
    /// The helper closed the connection or exited.
    Exited,
}

/// One running helper process plus its IPC connection.
pub struct SttHelperProcess {
    child: Child,
    stream: Connection,
    /// Single serialized writer shared by the session and the heartbeat
    /// thread: concurrent `write_all`s on cloned handles would interleave
    /// frames and corrupt the stream.
    writer: FrameWriter<Connection>,
    socket: PathBuf,
    socket_dir: PathBuf,
    events: mpsc::Receiver<HelperEvent>,
    reader: Option<JoinHandle<()>>,
    heartbeat: Option<JoinHandle<()>>,
    closed: Arc<AtomicBool>,
    sequence: u64,
}

impl std::fmt::Debug for SttHelperProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SttHelperProcess")
            .field("pid", &self.child.id())
            .field("socket", &self.socket)
            .finish_non_exhaustive()
    }
}

/// Where the helper executable and the socket directory live.
#[derive(Debug, Clone)]
pub struct HelperPaths {
    pub executable: PathBuf,
    pub socket_dir: PathBuf,
}

impl HelperPaths {
    /// Resolve the helper next to the running executable and the socket
    /// directory under the per-user data directory.
    pub fn discover() -> Self {
        let executable = std::env::current_exe()
            .map(|exe| {
                mox_core::resolve_sibling_executable(
                    &exe,
                    &mox_core::executable_name(mox_core::STT_HELPER_NAME),
                )
            })
            .unwrap_or_else(|_| PathBuf::from(mox_core::STT_HELPER_NAME));
        Self {
            executable,
            socket_dir: mox_core::default_data_dir().join("ipc"),
        }
    }

    pub fn with_executable(mut self, executable: impl Into<PathBuf>) -> Self {
        self.executable = executable.into();
        self
    }

    pub fn with_socket_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.socket_dir = dir.into();
        self
    }
}

impl Default for HelperPaths {
    fn default() -> Self {
        Self::discover()
    }
}

impl SttHelperProcess {
    /// Spawn the helper, handshake, and load `model_path`.
    ///
    /// `language` is the recognition hint: `None` lets whisper detect the
    /// language, `Some` pins it. It is sent in the handshake, so the helper
    /// never has to guess from the environment.
    pub fn start(
        paths: &HelperPaths,
        model_path: &Path,
        language: Option<Language>,
    ) -> Result<Self, HelperError> {
        if !model_path.is_file() {
            return Err(HelperError::NoModel);
        }
        if !paths.executable.is_file() {
            return Err(HelperError::MissingExecutable(paths.executable.clone()));
        }
        if let Some(dir) = paths.socket_dir.parent() {
            std::fs::create_dir_all(dir).map_err(|error| HelperError::Spawn(error.to_string()))?;
        }
        let token = transport::random_token().map_err(HelperError::Spawn)?;
        // One socket per helper instance: parallel sessions (and parallel
        // tests) in the same process must never share a socket path.
        let instance_dir = paths
            .socket_dir
            .join(format!("{}-{}", std::process::id(), &token[..8]));
        transport::prepare_socket_dir(&instance_dir)
            .map_err(|error| HelperError::Spawn(error.to_string()))?;
        let socket = transport::socket_path(&instance_dir, std::process::id());
        transport::validate_socket_path(&socket)
            .map_err(|error| HelperError::Spawn(error.to_string()))?;

        // The helper's stderr carries the only witness to a crash (whisper
        // errors, RTF, panics). A packaged app's stderr goes to /dev/null, so
        // it is also tee'd into a log next to the socket.
        let helper_log = instance_dir.join("stt-helper.log");
        let stderr = std::fs::File::create(&helper_log)
            .map(Stdio::from)
            .unwrap_or_else(|_| Stdio::inherit());
        let mut child = Command::new(&paths.executable)
            .arg("--socket")
            .arg(&socket)
            .arg("--token")
            .arg(&token)
            .arg("--idle-timeout-ms")
            .arg("30000")
            .arg("--heartbeat-timeout-ms")
            .arg(DEFAULT_HEARTBEAT_TIMEOUT.as_millis().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(stderr)
            .spawn()
            .map_err(|error| {
                HelperError::Spawn(format!("{}: {error}", paths.executable.display()))
            })?;

        let deadline = Instant::now() + DEFAULT_STARTUP_TIMEOUT;
        let stream = match transport::connect(&socket, DEFAULT_STARTUP_TIMEOUT) {
            Ok(stream) => stream,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match error {
                    TransportError::Io(error) => HelperError::Spawn(error.to_string()),
                    other => HelperError::Transport(other.to_string()),
                });
            }
        };
        let writer = FrameWriter::new(
            stream
                .try_clone()
                .map_err(|error| HelperError::Transport(error.to_string()))?,
        );
        let mut process = Self {
            child,
            stream,
            writer,
            socket,
            socket_dir: paths.socket_dir.clone(),
            events: mpsc::channel().1,
            reader: None,
            heartbeat: None,
            closed: Arc::new(AtomicBool::new(false)),
            sequence: 0,
        };
        process.socket_dir = instance_dir;

        let handshake = |process: &mut Self| -> Result<(), HelperError> {
            transport::set_read_timeout(
                &process.stream,
                Some(
                    deadline
                        .saturating_duration_since(Instant::now())
                        .max(Duration::from_millis(1)),
                ),
            )
            .map_err(|error| HelperError::Transport(error.to_string()))?;
            process
                .writer
                .write_envelope(&Envelope::client(ClientMessage::Hello(Hello {
                    protocol_version: PROTOCOL_VERSION,
                    auth_token: token,
                    language: recognition_language(language.clone()),
                    heartbeat_ms: DEFAULT_HEARTBEAT.as_millis() as u64,
                })))
                .map_err(|error| HelperError::Transport(error.to_string()))?;
            loop {
                match transport::read_envelope(&mut process.stream) {
                    Ok(Envelope::Helper(HelperMessage::HelloAck {
                        protocol_version, ..
                    })) => {
                        return if versions_compatible(protocol_version) {
                            Ok(())
                        } else {
                            Err(HelperError::VersionMismatch {
                                peer: protocol_version,
                                expected: PROTOCOL_VERSION,
                            })
                        };
                    }
                    Ok(Envelope::Helper(HelperMessage::Error { message, .. })) => {
                        return Err(HelperError::Handshake(message));
                    }
                    Ok(_) => continue,
                    Err(error) => {
                        return Err(if Instant::now() >= deadline {
                            HelperError::StartupTimeout(DEFAULT_STARTUP_TIMEOUT)
                        } else {
                            HelperError::Transport(error.to_string())
                        });
                    }
                }
            }
        };
        if let Err(error) = handshake(&mut process) {
            process.kill();
            return Err(error);
        }

        // Load the model and wait for ModelReady before streaming audio.
        process
            .writer
            .write_envelope(&Envelope::client(ClientMessage::InitializeModel {
                model_path: model_path.to_string_lossy().into_owned(),
            }))
            .map_err(|error| HelperError::Transport(error.to_string()))?;
        transport::set_read_timeout(
            &process.stream,
            Some(
                deadline
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1)),
            ),
        )
        .map_err(|error| HelperError::Transport(error.to_string()))?;
        loop {
            match transport::read_envelope(&mut process.stream) {
                Ok(Envelope::Helper(HelperMessage::ModelReady { .. })) => break,
                Ok(Envelope::Helper(HelperMessage::Error { message, .. })) => {
                    process.kill();
                    return Err(HelperError::Helper(message));
                }
                Ok(_) => continue,
                Err(_) if Instant::now() >= deadline => {
                    process.kill();
                    return Err(HelperError::StartupTimeout(DEFAULT_STARTUP_TIMEOUT));
                }
                Err(error) => {
                    process.kill();
                    return Err(HelperError::Transport(error.to_string()));
                }
            }
        }
        transport::set_read_timeout(&process.stream, None)
            .map_err(|error| HelperError::Transport(error.to_string()))?;
        // Bound the audio write: with the helper reading continuously this
        // never triggers in practice, but a wedged peer must not hang the
        // worker thread forever. A timed-out block is dropped and counted.
        transport::set_write_timeout(&process.stream, Some(AUDIO_WRITE_TIMEOUT))
            .map_err(|error| HelperError::Transport(error.to_string()))?;

        let (sender, events) = mpsc::channel();
        let reader_stream = process
            .stream
            .try_clone()
            .map_err(|error| HelperError::Transport(error.to_string()))?;
        process.reader = Some(
            thread::Builder::new()
                .name("mox-stt-helper-reader".into())
                .spawn(move || read_events(reader_stream, sender))
                .map_err(|error| HelperError::Spawn(error.to_string()))?,
        );
        // Heartbeats keep the helper's read timeout from expiring while the
        // main process is idle (e.g. capture paused). They share the one
        // serialized writer with the session, so a heartbeat can never land
        // inside an audio frame.
        let heartbeat_writer = process.writer.clone();
        let closed = Arc::clone(&process.closed);
        process.heartbeat = Some(
            thread::Builder::new()
                .name("mox-stt-helper-heartbeat".into())
                .spawn(move || heartbeat_loop(heartbeat_writer, closed))
                .map_err(|error| HelperError::Spawn(error.to_string()))?,
        );
        process.events = events;
        Ok(process)
    }

    /// Non-blocking pop of pending helper events.
    pub fn try_event(&self) -> Option<HelperEvent> {
        self.events.try_recv().ok()
    }

    /// Stream one 16 kHz audio block to the helper.
    ///
    /// A full write timeout means the helper is not consuming audio: the
    /// block is reported as dropped (the caller counts it) instead of
    /// stalling the worker, and the session keeps running.
    pub fn send_audio(&mut self, frame: &AudioFrame) -> Result<(), HelperError> {
        if frame.sample_rate() != SampleRate::STT_INPUT || frame.len() > MAX_AUDIO_SAMPLES {
            return Err(HelperError::Transport(
                "audio frame is not 16 kHz mono or is too large".to_owned(),
            ));
        }
        let message = ClientMessage::Audio(AudioFrameMsg {
            sequence: self.sequence,
            start_ms: frame.start().as_millis() as u64,
            sample_rate: frame.sample_rate().hz(),
            samples: frame.samples().to_vec(),
        });
        self.sequence += 1;
        match self.send(&message) {
            Err(HelperError::Transport(detail))
                if detail.contains("Resource temporarily unavailable")
                    || detail.contains("timed out")
                    || detail.contains("WouldBlock") =>
            {
                Err(HelperError::AudioDropped)
            }
            other => other,
        }
    }

    pub fn pause(&mut self) -> Result<(), HelperError> {
        self.send(&ClientMessage::Pause)
    }

    pub fn resume(&mut self) -> Result<(), HelperError> {
        self.send(&ClientMessage::Resume)
    }

    /// Ask the helper to flush the trailing segment.
    pub fn stop_stream(&mut self) -> Result<(), HelperError> {
        self.send(&ClientMessage::Stop)
    }

    fn send(&mut self, message: &ClientMessage) -> Result<(), HelperError> {
        self.writer
            .write_envelope(&Envelope::client(message.clone()))
            .map_err(|error| HelperError::Transport(error.to_string()))
    }

    /// True when the helper process is still running.
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Exit status once the helper has exited (`None` while it still runs).
    pub fn exit_status(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().unwrap_or_default()
    }

    fn kill(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.socket);
    }

    /// Graceful shutdown: ask the helper to exit, wait, then force-kill.
    pub fn shutdown(mut self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self
            .writer
            .write_envelope(&Envelope::client(ClientMessage::Shutdown));
        // Closing stdin also tells the helper its parent is gone.
        drop(self.child.stdin.take());
        let deadline = Instant::now() + DEFAULT_SHUTDOWN_TIMEOUT;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
            }
        }
        self.join_threads();
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_dir(&self.socket_dir);
    }

    fn join_threads(&mut self) {
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(heartbeat) = self.heartbeat.take() {
            let _ = heartbeat.join();
        }
    }
}

impl Drop for SttHelperProcess {
    fn drop(&mut self) {
        // Never leave an orphan behind, even on panic or early return.
        self.kill();
        self.join_threads();
        let _ = std::fs::remove_dir(&self.socket_dir);
    }
}

fn read_events(mut stream: Connection, sender: mpsc::Sender<HelperEvent>) {
    loop {
        match transport::read_envelope(&mut stream) {
            Ok(Envelope::Helper(message)) => {
                let events = translate(message);
                let mut stop = false;
                for event in events {
                    stop |= matches!(event, HelperEvent::Exited);
                    if sender.send(event).is_err() {
                        return;
                    }
                }
                if stop {
                    return;
                }
            }
            Ok(Envelope::Client(_)) => continue,
            Err(_) => {
                let _ = sender.send(HelperEvent::Exited);
                return;
            }
        }
    }
}

fn translate(message: HelperMessage) -> Vec<HelperEvent> {
    match message {
        HelperMessage::HelloAck { .. } => Vec::new(),
        HelperMessage::ModelReady { .. } => vec![HelperEvent::State(HelperState::Ready)],
        HelperMessage::Partial(transcript) => {
            vec![HelperEvent::Partial(segment(transcript))]
        }
        HelperMessage::Final(transcript) => vec![HelperEvent::Final(segment(transcript))],
        HelperMessage::SpeechActivity { active } => vec![HelperEvent::SpeechActivity { active }],
        HelperMessage::HeartbeatAck { .. } => Vec::new(),
        HelperMessage::Stopped => vec![HelperEvent::State(HelperState::Ready)],
        HelperMessage::Error {
            kind,
            message,
            fatal,
        } => {
            let mut events = vec![HelperEvent::Error {
                kind,
                message,
                fatal,
            }];
            if fatal {
                events.push(HelperEvent::Exited);
            }
            events
        }
        HelperMessage::Shutdown => vec![HelperEvent::Exited],
    }
}

fn segment(transcript: TranscriptMsg) -> SpeechSegment {
    SpeechSegment {
        segment_id: SegmentId::new(transcript.segment_id.get()),
        kind: match transcript.kind {
            SpeechSegmentKind::Partial => SpeechSegmentKind::Partial,
            SpeechSegmentKind::Final => SpeechSegmentKind::Final,
        },
        start: Duration::from_millis(transcript.start_ms),
        end: Duration::from_millis(transcript.end_ms),
        language: transcript.language,
        text: transcript.text,
    }
}

fn heartbeat_loop(writer: FrameWriter<Connection>, closed: Arc<AtomicBool>) {
    let mut sequence = 0u64;
    while !closed.load(Ordering::SeqCst) {
        thread::sleep(DEFAULT_HEARTBEAT);
        if closed.load(Ordering::SeqCst) {
            break;
        }
        sequence += 1;
        if writer
            .write_envelope(&Envelope::client(ClientMessage::Heartbeat { sequence }))
            .is_err()
        {
            break;
        }
    }
}

/// Backend label reported in logs; recognition runs in the helper process.
pub const HELPER_BACKEND_NAME: &str = "whisper.cpp (STT helper process)";

/// Language hint for the helper handshake (auto-detect when `None`).
///
/// Only languages whisper.cpp recognizes explicitly are forwarded; anything
/// else becomes `None` (= detect) instead of being silently ignored later.
pub fn recognition_language(language: Option<Language>) -> Option<Language> {
    language.filter(mox_core::Language::is_recognizable)
}
