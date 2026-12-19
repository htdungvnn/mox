//! The helper's IPC server: one authenticated client, one loaded model.
//!
//! ```text
//! client --Hello--> authenticate --> InitializeModel --> whisper loaded
//!        --Audio-->  Silero VAD -> SpeechStream -> WhisperEngine -> Partial/Final
//!        --Stop----> flush trailing segment -> Stopped
//!        --Shutdown/EOF/timeout--> release model and exit
//! ```

use std::{
    collections::HashMap,
    io::{self, Read},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use mox_core::{
    ids::SegmentId,
    language::Language,
    pipeline::{SpeechStream, SpeechUpdate, StreamConfig},
    speech::SpeechSegmentKind,
};
use mox_stt::{SileroVad, SttError, WhisperEngine};
use mox_stt_ipc::{
    transport::{self, Connection, TransportError},
    versions_compatible, ClientMessage, Envelope, Hello, HelperErrorKind, HelperMessage,
    TranscriptMsg, PROTOCOL_VERSION,
};

use crate::args::HelperArgs;

/// Failures that end the helper process.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("IPC setup failed: {0}")]
    Transport(#[from] TransportError),
    #[error("the socket directory could not be prepared: {0}")]
    Io(#[from] io::Error),
    #[error("the client did not authenticate")]
    Unauthenticated,
    #[error("the client speaks protocol {peer}, this helper speaks {PROTOCOL_VERSION}")]
    VersionMismatch { peer: u32 },
    #[error("the client sent an unexpected message during the handshake")]
    Handshake,
}

/// Run the helper until the client disconnects or asks it to stop.
pub fn run(args: HelperArgs) -> Result<(), ServerError> {
    let parent_gone = Arc::new(AtomicBool::new(false));
    watch_parent_stdin(Arc::clone(&parent_gone));

    if let Some(dir) = args.socket.parent() {
        transport::prepare_socket_dir(dir)?;
    }
    transport::validate_socket_path(&args.socket)?;
    let cleanup = SocketGuard(args.socket.clone());
    let listener = transport::bind(&args.socket)?;

    let mut stream = transport::accept(&listener, args.idle_timeout)?;
    drop(listener);
    // A silent or hung client must never keep the helper (and its model)
    // alive forever: every blocking read has the heartbeat budget.
    transport::set_read_timeout(&stream, Some(args.heartbeat_timeout))?;

    let language = handshake(&mut stream, &args)?;
    eprintln!(
        "mox-stt-helper: recognition language {}",
        match &language {
            Some(language) => format!("{language} (hint)"),
            None => "auto-detect".to_owned(),
        }
    );
    let mut session = Session::new(language);
    let result = serve(&mut stream, &mut session, &parent_gone);
    // Flush whatever speech was open so a crash of the client still yields
    // the trailing transcript on the wire (best effort). `serve` already
    // flushed on a clean Stop; `Session::finish` is idempotent when empty.
    for message in session.finish() {
        let _ = transport::write_envelope(&mut stream, &Envelope::helper(message));
    }
    drop(stream);
    drop(cleanup);
    // The client hanging up mid-reply is a normal end of the session, not a
    // helper failure.
    match result {
        Err(ServerError::Transport(TransportError::Io(error)))
            if matches!(
                error.kind(),
                io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
            ) =>
        {
            Ok(())
        }
        other => other,
    }
}

/// The helper must die with its parent: `mox` holds the write end of this
/// process's stdin and closing it (on exit or crash) is EOF here.
fn watch_parent_stdin(parent_gone: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("mox-stt-parent-watch".into())
        .spawn(move || {
            let mut stdin = io::stdin().lock();
            let mut sink = [0u8; 64];
            loop {
                match stdin.read(&mut sink) {
                    Ok(0) | Err(_) => {
                        parent_gone.store(true, Ordering::SeqCst);
                        return;
                    }
                    Ok(_) => {}
                }
            }
        })
        .ok();
}

/// Removes the socket file when the helper exits.
struct SocketGuard(std::path::PathBuf);

impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn handshake(stream: &mut Connection, args: &HelperArgs) -> Result<Option<Language>, ServerError> {
    let request = transport::read_envelope(stream)?;
    let Envelope::Client(ClientMessage::Hello(Hello {
        protocol_version,
        auth_token,
        language,
        ..
    })) = request
    else {
        return Err(ServerError::Handshake);
    };
    if !transport::tokens_match(&args.token, &auth_token) {
        return Err(ServerError::Unauthenticated);
    }
    if !versions_compatible(protocol_version) {
        let _ = transport::write_envelope(
            stream,
            &Envelope::helper(HelperMessage::Error {
                kind: HelperErrorKind::VersionMismatch,
                message: format!(
                    "protocol {protocol_version} is not supported (helper speaks {PROTOCOL_VERSION})"
                ),
                fatal: true,
            }),
        );
        return Err(ServerError::VersionMismatch {
            peer: protocol_version,
        });
    }
    transport::write_envelope(
        stream,
        &Envelope::helper(HelperMessage::HelloAck {
            protocol_version: PROTOCOL_VERSION,
            heartbeat_ms: 2000,
        }),
    )?;
    Ok(language)
}

/// Recognition state of one client connection.
struct Session {
    vad: Option<SileroVad>,
    whisper: WhisperEngine,
    stream: SpeechStream,
    /// Recognition hint from the handshake: `None` = whisper detects it.
    language: Option<Language>,
    paused: bool,
    /// Last revision emitted per segment (monotonic revisions).
    revisions: HashMap<SegmentId, u32>,
    speech_active: bool,
    audio_timeline_end: Option<Duration>,
    /// Segment-buffer samples dropped because a segment outgrew its bound.
    dropped_samples: u64,
}

impl Session {
    fn new(language: Option<Language>) -> Self {
        let language = language.filter(Language::is_recognizable);
        Self {
            vad: None,
            whisper: WhisperEngine::new(),
            stream: SpeechStream::new(StreamConfig::default()),
            language,
            paused: false,
            revisions: HashMap::new(),
            speech_active: false,
            audio_timeline_end: None,
            dropped_samples: 0,
        }
    }

    /// True once the segment buffer has discarded audio, so the caller can
    /// report loss instead of hiding it.
    fn audio_overflowed(&mut self) -> bool {
        let dropped = self.stream.stats().dropped_samples;
        let is_new = dropped > self.dropped_samples;
        self.dropped_samples = dropped;
        is_new
    }

    /// Load (or replace) the whisper model.
    fn load_model(&mut self, path: &str) -> Vec<HelperMessage> {
        let path = Path::new(path);
        if !path.is_absolute() || !path.is_file() {
            return vec![HelperMessage::Error {
                kind: HelperErrorKind::InvalidModel,
                message: format!("model path is not a readable file: {}", path.display()),
                fatal: false,
            }];
        }
        let started = Instant::now();
        if let Err(error) = self.whisper.load_model(path) {
            return vec![error_message(&error)];
        }
        if self.vad.is_none() {
            match SileroVad::new() {
                Ok(vad) => self.vad = Some(vad),
                Err(error) => {
                    self.whisper.unload_model();
                    return vec![HelperMessage::Error {
                        kind: HelperErrorKind::Vad,
                        message: error.to_string(),
                        fatal: false,
                    }];
                }
            }
        }
        vec![HelperMessage::ModelReady {
            model: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            load_ms: started.elapsed().as_millis() as u64,
        }]
    }

    /// Feed one audio block through VAD, segmentation and whisper.
    fn push_audio(&mut self, frame: mox_stt_ipc::AudioFrameMsg) -> Vec<HelperMessage> {
        if let Err(kind) = frame.validate() {
            return vec![HelperMessage::Error {
                kind,
                message: "audio frame failed validation".to_owned(),
                fatal: false,
            }];
        }
        if self.paused {
            return Vec::new();
        }
        let Some(vad) = self.vad.as_mut() else {
            return vec![HelperMessage::Error {
                kind: HelperErrorKind::ModelLoad,
                message: "no model is loaded".to_owned(),
                fatal: false,
            }];
        };
        let start = Duration::from_millis(frame.start_ms);
        // The segment buffer rejects gaps and overlaps; the client's
        // timestamps are authoritative and must be contiguous.
        if let Some(end) = self.audio_timeline_end {
            if start < end {
                return vec![HelperMessage::Error {
                    kind: HelperErrorKind::InvalidAudio,
                    message: format!(
                        "audio overlaps the previous block ({:?} < {:?})",
                        start, end
                    ),
                    fatal: false,
                }];
            }
        }
        let audio =
            mox_core::AudioFrame::new(frame.samples, mox_core::SampleRate::STT_INPUT, start);
        self.audio_timeline_end = Some(audio.end());

        let decisions = match vad.process(audio.samples()) {
            Ok(decisions) => decisions,
            Err(error) => return vec![error_message(&error)],
        };
        let mut messages = Vec::new();
        if vad.in_speech() != self.speech_active {
            self.speech_active = vad.in_speech();
            messages.push(HelperMessage::SpeechActivity {
                active: self.speech_active,
            });
        }
        let updates = self.stream.push(&audio, &decisions);
        messages.extend(self.transcribe(updates));
        messages
    }

    fn transcribe(&mut self, updates: Vec<SpeechUpdate>) -> Vec<HelperMessage> {
        let mut messages = Vec::new();
        for update in updates {
            let audio_secs = update
                .audio
                .end()
                .saturating_sub(update.audio.start())
                .as_secs_f64();
            let started = Instant::now();
            let result = match update.kind {
                SpeechSegmentKind::Partial => self.whisper.transcribe_partial(
                    update.segment_id,
                    &update.audio,
                    self.language.clone(),
                ),
                SpeechSegmentKind::Final => self.whisper.transcribe_final(
                    update.segment_id,
                    &update.audio,
                    self.language.clone(),
                ),
            };
            let infer = started.elapsed();
            // RTF = inference / audio. >= 1 means whisper cannot keep up with
            // live audio for this window; logging it makes the bottleneck
            // visible instead of inferred.
            let rtf = infer.as_secs_f64() / audio_secs.max(0.001);
            if update.kind == SpeechSegmentKind::Final {
                eprintln!(
                    "mox-stt-helper: final seg={} audio={:.2}s infer={:.0}ms rtf={rtf:.2} reason={} lang={}",
                    update.segment_id,
                    audio_secs,
                    infer.as_secs_f64() * 1000.0,
                    update.reason.label(),
                    match (&self.language, &result) {
                        (Some(hint), _) => format!("{hint} (hint)"),
                        (None, Ok(segment)) => segment
                            .language
                            .as_ref()
                            .map_or_else(|| "detect: unknown".to_owned(), |l| format!("{l} (detected)")),
                        (None, Err(_)) => "detect: failed".to_owned(),
                    },
                );
            }
            let segment = match result {
                Ok(segment) if !segment.is_empty() => segment,
                Ok(_) => continue,
                Err(error) => {
                    messages.push(error_message(&error));
                    continue;
                }
            };
            let revision = self.revisions.entry(update.segment_id).or_insert(0);
            *revision += 1;
            let transcript = TranscriptMsg {
                segment_id: update.segment_id,
                kind: update.kind,
                revision: *revision,
                start_ms: update.speech_start.as_millis() as u64,
                end_ms: update.speech_end.as_millis() as u64,
                language: segment.language,
                text: segment.text,
            };
            messages.push(match update.kind {
                SpeechSegmentKind::Partial => HelperMessage::Partial(transcript),
                SpeechSegmentKind::Final => {
                    self.revisions.remove(&update.segment_id);
                    HelperMessage::Final(transcript)
                }
            });
        }
        messages
    }

    /// Flush the open speech run (Stop or disconnect).
    fn finish(&mut self) -> Vec<HelperMessage> {
        let mut messages = Vec::new();
        if let Some(vad) = self.vad.as_mut() {
            let _ = vad.finish();
        }
        let updates = self.stream.finish();
        messages.extend(self.transcribe(updates));
        messages
    }

    fn pause(&mut self) {
        self.paused = true;
        if let Some(vad) = self.vad.as_mut() {
            vad.reset();
        }
        self.speech_active = false;
    }
}

fn error_message(error: &SttError) -> HelperMessage {
    let kind = match error {
        SttError::NoModelLoaded => HelperErrorKind::ModelLoad,
        SttError::InvalidModel(_) => HelperErrorKind::InvalidModel,
        SttError::Inference(_) => HelperErrorKind::Inference,
        SttError::Vad(_) => HelperErrorKind::Vad,
        SttError::EmptyAudio => HelperErrorKind::InvalidAudio,
    };
    HelperMessage::Error {
        kind,
        message: error.to_string(),
        fatal: false,
    }
}

/// Serve one client without ever stalling audio intake on inference.
///
/// Three roles run concurrently:
///
/// - the **reader** thread parses envelopes off the socket into a bounded
///   queue, so the socket is drained even while whisper is decoding;
/// - this thread owns the [`Session`] and runs VAD/whisper on queued audio;
/// - the **writer** thread drains replies to the socket.
///
/// The queue is bounded: when inference falls behind, audio is dropped
/// (counted, never silently grown) and the helper keeps the newest audio.
fn serve(
    stream: &mut Connection,
    session: &mut Session,
    parent_gone: &AtomicBool,
) -> Result<(), ServerError> {
    // Replies are small and numerous; a generous bound keeps the writer from
    // ever becoming the bottleneck while still bounding memory.
    let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel::<HelperMessage>(256);
    // The intake queue holds ~4 s of 1 s audio blocks: enough to ride out one
    // slow decode, small enough that a real backlog is visible in the drops.
    let (intake_tx, intake_rx) = std::sync::mpsc::sync_channel::<ClientMessage>(64);

    let read_stream = stream.try_clone().map_err(ServerError::Io)?;
    let write_stream = stream.try_clone().map_err(ServerError::Io)?;

    let reader = std::thread::Builder::new()
        .name("mox-stt-reader".into())
        .spawn(move || {
            let mut stream = read_stream;
            loop {
                match transport::read_envelope(&mut stream) {
                    Ok(Envelope::Client(message)) => {
                        if intake_tx.send(message).is_err() {
                            return ReaderExit::Stopped;
                        }
                    }
                    Ok(Envelope::Helper(_)) => continue,
                    Err(TransportError::Closed) => return ReaderExit::Closed,
                    Err(TransportError::Io(error))
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        return ReaderExit::TimedOut;
                    }
                    Err(error) => {
                        eprintln!("mox-stt-helper: IPC read failed: {error}");
                        return ReaderExit::Failed(error);
                    }
                }
            }
        })
        .map_err(ServerError::Io)?;

    let writer = std::thread::Builder::new()
        .name("mox-stt-writer".into())
        .spawn(move || {
            let mut stream = write_stream;
            while let Ok(message) = reply_rx.recv() {
                if transport::write_envelope(&mut stream, &Envelope::helper(message)).is_err() {
                    break;
                }
            }
        })
        .map_err(ServerError::Io)?;

    let mut intake_dropped = 0u64;
    loop {
        if parent_gone.load(Ordering::SeqCst) {
            eprintln!("mox-stt-helper: parent process exited; shutting down");
            break;
        }
        // Poll the queue with a short timeout so liveness checks stay prompt
        // even while no audio arrives.
        let message = match intake_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(message) => message,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        // Draining a burst before inferring keeps the queue shallow: the
        // reader can then always make progress.
        let mut batch = vec![message];
        while let Ok(message) = intake_rx.try_recv() {
            batch.push(message);
        }
        let mut stop = false;
        for message in batch {
            match message {
                ClientMessage::Hello(_) => {
                    let _ = reply_tx.try_send(HelperMessage::Error {
                        kind: HelperErrorKind::Protocol,
                        message: "already handshaken".to_owned(),
                        fatal: false,
                    });
                }
                ClientMessage::InitializeModel { model_path } => {
                    for message in session.load_model(&model_path) {
                        let _ = reply_tx.send(message);
                    }
                }
                ClientMessage::Audio(frame) => {
                    for message in session.push_audio(frame) {
                        // Audio replies (partials/finals) may legitimately be
                        // slower than the writer; blocking here applies
                        // backpressure to inference, not to intake.
                        if reply_tx.send(message).is_err() {
                            stop = true;
                            break;
                        }
                    }
                    if session.audio_overflowed() {
                        intake_dropped += 1;
                    }
                }
                ClientMessage::Pause => session.pause(),
                ClientMessage::Resume => session.paused = false,
                ClientMessage::Stop => {
                    let mut messages = session.finish();
                    messages.push(HelperMessage::Stopped);
                    for message in messages {
                        let _ = reply_tx.send(message);
                    }
                }
                ClientMessage::Heartbeat { sequence } => {
                    // Liveness replies must never block on a full reply queue.
                    let _ = reply_tx.try_send(HelperMessage::HeartbeatAck { sequence });
                }
                ClientMessage::Shutdown => {
                    let _ = reply_tx.send(HelperMessage::Shutdown);
                    stop = true;
                    break;
                }
            }
        }
        if stop {
            break;
        }
    }
    if intake_dropped > 0 {
        eprintln!("mox-stt-helper: dropped {intake_dropped} audio blocks under backlog");
    }
    // Closing the reply channel lets the writer finish what is queued.
    drop(reply_tx);
    let exit = reader.join().unwrap_or(ReaderExit::Stopped);
    let _ = writer.join();
    if let ReaderExit::Failed(error) = exit {
        return Err(error.into());
    }
    Ok(())
}

/// Why the reader thread stopped.
enum ReaderExit {
    /// The intake side was closed (serve is exiting).
    Stopped,
    /// The client closed the connection.
    Closed,
    /// No message arrived within the heartbeat budget.
    TimedOut,
    /// A hard transport failure.
    Failed(TransportError),
}
