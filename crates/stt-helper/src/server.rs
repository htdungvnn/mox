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
    let mut session = Session::new(language);
    let result = serve(&mut stream, &mut session, &parent_gone);
    // Flush whatever speech was open so a crash of the client still yields
    // the trailing transcript on the wire (best effort).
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
    language: Option<Language>,
    paused: bool,
    /// Last revision emitted per segment (monotonic revisions).
    revisions: HashMap<SegmentId, u32>,
    speech_active: bool,
    audio_timeline_end: Option<Duration>,
}

impl Session {
    fn new(language: Option<Language>) -> Self {
        Self {
            vad: None,
            whisper: WhisperEngine::new(),
            stream: SpeechStream::new(StreamConfig::default()),
            language,
            paused: false,
            revisions: HashMap::new(),
            speech_active: false,
            audio_timeline_end: None,
        }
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

fn serve(
    stream: &mut Connection,
    session: &mut Session,
    parent_gone: &AtomicBool,
) -> Result<(), ServerError> {
    loop {
        if parent_gone.load(Ordering::SeqCst) {
            eprintln!("mox-stt-helper: parent process exited; shutting down");
            return Ok(());
        }
        let envelope = match transport::read_envelope(stream) {
            Ok(envelope) => envelope,
            Err(TransportError::Closed) => return Ok(()),
            Err(TransportError::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                eprintln!("mox-stt-helper: client heartbeat timed out; shutting down");
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let Envelope::Client(message) = envelope else {
            let _ = transport::write_envelope(
                stream,
                &Envelope::helper(HelperMessage::Error {
                    kind: HelperErrorKind::Protocol,
                    message: "the helper only accepts client messages".to_owned(),
                    fatal: false,
                }),
            );
            continue;
        };
        let reply = |messages: Vec<HelperMessage>, stream: &mut _| {
            for message in messages {
                transport::write_envelope(stream, &Envelope::helper(message))?;
            }
            Ok::<(), TransportError>(())
        };
        match message {
            ClientMessage::Hello(_) => {
                reply(
                    vec![HelperMessage::Error {
                        kind: HelperErrorKind::Protocol,
                        message: "already handshaken".to_owned(),
                        fatal: false,
                    }],
                    stream,
                )?;
            }
            ClientMessage::InitializeModel { model_path } => {
                let messages = session.load_model(&model_path);
                reply(messages, stream)?;
            }
            ClientMessage::Audio(frame) => {
                let messages = session.push_audio(frame);
                reply(messages, stream)?;
            }
            ClientMessage::Pause => session.pause(),
            ClientMessage::Resume => session.paused = false,
            ClientMessage::Stop => {
                let mut messages = session.finish();
                messages.push(HelperMessage::Stopped);
                reply(messages, stream)?;
            }
            ClientMessage::Heartbeat { sequence } => {
                reply(vec![HelperMessage::HeartbeatAck { sequence }], stream)?;
            }
            ClientMessage::Shutdown => {
                reply(vec![HelperMessage::Shutdown], stream)?;
                return Ok(());
            }
        }
    }
}
