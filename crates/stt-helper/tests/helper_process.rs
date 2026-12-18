//! End-to-end helper process test: spawn the real `mox-stt-helper` binary,
//! handshake over the real local socket, load a real whisper model, stream a
//! real speech WAV, and check the partial/final transcript contract.
//!
//! Gated on `MOX_WHISPER_MODEL` and `MOX_SPEECH_WAV`; claims nothing when they
//! are absent (the test is skipped and says so).

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use mox_stt_ipc::{
    transport, AudioFrameMsg, ClientMessage, Envelope, Hello, HelperMessage, PROTOCOL_VERSION,
};

/// Heavy real-model tests are opt-in: set `MOX_RUN_HEAVY_TESTS=1`.
fn heavy_tests_enabled() -> bool {
    std::env::var_os("MOX_RUN_HEAVY_TESTS").is_some_and(|v| v == "1")
}

fn env_path(name: &str) -> Option<PathBuf> {
    if !heavy_tests_enabled() {
        return None;
    }
    std::env::var_os(name).map(PathBuf::from)
}

fn helper_binary() -> PathBuf {
    // cargo sets CARGO_BIN_EXE_<name> for integration tests of a crate with a
    // binary target.
    PathBuf::from(env!("CARGO_BIN_EXE_mox-stt-helper"))
}

fn read_wav(path: &Path) -> Vec<f32> {
    let bytes = fs::read(path).expect("read wav");
    assert!(bytes.len() > 44, "wav too short");
    bytes[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32_768.0)
        .collect()
}

/// Temporary socket directory unique to this test process.
///
/// Kept short: a Unix domain socket path is limited to ~104 bytes, and the
/// macOS temp dir is already long.
fn socket_dir() -> PathBuf {
    std::env::temp_dir().join(format!(
        "mox-e2e-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or_default()
    ))
}

#[test]
fn helper_process_handshakes_loads_a_model_and_transcribes() {
    let (Some(model), Some(wav)) = (env_path("MOX_WHISPER_MODEL"), env_path("MOX_SPEECH_WAV"))
    else {
        eprintln!("skipping: set MOX_WHISPER_MODEL and MOX_SPEECH_WAV");
        return;
    };
    let dir = socket_dir();
    transport::prepare_socket_dir(&dir).expect("socket dir");
    let socket = transport::socket_path(&dir, std::process::id());
    let token = transport::random_token().expect("token");

    let mut child = std::process::Command::new(helper_binary())
        .arg("--socket")
        .arg(&socket)
        .arg("--token")
        .arg(&token)
        .arg("--idle-timeout-ms")
        .arg("10000")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .expect("spawn helper");

    let stream = transport::connect(&socket, Duration::from_secs(10)).expect("connect");
    transport::set_read_timeout(&stream, Some(Duration::from_secs(30))).expect("timeout");
    let mut stream = stream;
    transport::write_envelope(
        &mut stream,
        &Envelope::client(ClientMessage::Hello(Hello {
            protocol_version: PROTOCOL_VERSION,
            auth_token: token,
            language: None,
            heartbeat_ms: 2000,
        })),
    )
    .expect("hello");
    let ack = transport::read_envelope(&mut stream).expect("ack");
    assert!(matches!(
        ack,
        Envelope::Helper(HelperMessage::HelloAck { .. })
    ));

    transport::write_envelope(
        &mut stream,
        &Envelope::client(ClientMessage::InitializeModel {
            model_path: model.to_string_lossy().into_owned(),
        }),
    )
    .expect("initialize");
    let ready = transport::read_envelope(&mut stream).expect("ready");
    assert!(
        matches!(ready, Envelope::Helper(HelperMessage::ModelReady { .. })),
        "got {ready:?}"
    );

    let samples = read_wav(&wav);
    let started = Instant::now();
    let mut partials = 0u32;
    let mut finals = Vec::new();
    for (index, chunk) in samples.chunks(1_600).enumerate() {
        let frame = AudioFrameMsg {
            sequence: index as u64,
            start_ms: (index * 1_600 * 1000 / 16_000) as u64,
            sample_rate: 16_000,
            samples: chunk.to_vec(),
        };
        transport::write_envelope(&mut stream, &Envelope::client(ClientMessage::Audio(frame)))
            .expect("audio");
        // Drain whatever the helper produced so far (non-blocking enough: the
        // helper answers each block synchronously).
        transport::set_read_timeout(&stream, Some(Duration::from_millis(50))).ok();
        while let Ok(envelope) = transport::read_envelope(&mut stream) {
            match envelope {
                Envelope::Helper(HelperMessage::Partial(_)) => partials += 1,
                Envelope::Helper(HelperMessage::Final(final_)) => finals.push(final_),
                Envelope::Helper(HelperMessage::Error { message, fatal, .. }) => {
                    panic!("helper error: {message} (fatal={fatal})")
                }
                _ => {}
            }
        }
        transport::set_read_timeout(&stream, Some(Duration::from_secs(30))).ok();
    }
    transport::write_envelope(&mut stream, &Envelope::client(ClientMessage::Stop)).expect("stop");
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        match transport::read_envelope(&mut stream) {
            Ok(Envelope::Helper(HelperMessage::Final(final_))) => finals.push(final_),
            Ok(Envelope::Helper(HelperMessage::Stopped)) => break,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    transport::write_envelope(&mut stream, &Envelope::client(ClientMessage::Shutdown))
        .expect("shutdown");
    drop(stream);
    let status = child.wait().expect("helper exits");
    assert!(status.success(), "helper exits cleanly: {status}");

    eprintln!(
        "helper e2e: partials={partials} finals={} elapsed={:?}",
        finals.len(),
        started.elapsed()
    );
    assert!(
        !finals.is_empty(),
        "real speech produces a final transcript"
    );
    assert!(
        finals.iter().all(|final_| !final_.text.trim().is_empty()),
        "finals carry text"
    );
    // Monotonic revisions per segment.
    let mut seen = std::collections::HashMap::new();
    for final_ in &finals {
        let last = seen.insert(final_.segment_id, final_.revision);
        assert!(last.is_none_or(|previous| final_.revision > previous));
    }
    fs::remove_dir_all(&dir).ok();
}
