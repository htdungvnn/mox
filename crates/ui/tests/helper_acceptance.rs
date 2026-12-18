//! End-to-end acceptance over the real STT helper process and the real
//! loopback bridge:
//!
//! ```text
//! speech WAV -> Runtime (capture sink) -> mox-stt-helper (VAD + whisper)
//!             -> Qwen translation -> authenticated WebSocket client
//! ```
//!
//! System-audio capture itself needs Screen Recording permission and real
//! system output, so this test does not claim it: it drives the same
//! `Runtime` worker through the packaged helper with real speech audio, then
//! asserts the real transcript/translation reaches a real browser-protocol
//! client.
//!
//! Gated on `MOX_WHISPER_MODEL`, `MOX_QWEN_MODEL` and `MOX_SPEECH_WAV`.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use mox_core::SubtitleStage;
use mox_local_bridge::protocol::{
    parse_server_message, ClientHello, ClientToServer, ServerToClient,
};
use mox_ui::Runtime;
use tungstenite::{client::IntoClientRequest, Message};

/// Heavy real-model tests are opt-in: set `MOX_RUN_HEAVY_TESTS=1`.
fn env_path(name: &str) -> Option<PathBuf> {
    if std::env::var_os("MOX_RUN_HEAVY_TESTS").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return None;
    }
    std::env::var_os(name).map(PathBuf::from)
}

fn read_wav(path: &Path) -> Vec<f32> {
    let bytes = fs::read(path).expect("read wav");
    assert!(bytes.len() > 44, "wav too short");
    bytes[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32_768.0)
        .collect()
}

#[test]
fn real_speech_becomes_translated_subtitles_through_the_helper() {
    let (Some(whisper), Some(qwen), Some(wav)) = (
        env_path("MOX_WHISPER_MODEL"),
        env_path("MOX_QWEN_MODEL"),
        env_path("MOX_SPEECH_WAV"),
    ) else {
        eprintln!("skipping: set MOX_WHISPER_MODEL, MOX_QWEN_MODEL and MOX_SPEECH_WAV");
        return;
    };

    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_stt_model(&whisper)
        .with_translation_model(&qwen);
    runtime.start().expect("session");
    // Real system-audio capture needs Screen Recording permission and actual
    // system output, so this test starts only the speech side and replays the
    // WAV through the same capture sink the native backend feeds.
    runtime.start_speech_only().expect("speech worker");
    assert!(runtime.stt_running(), "the helper worker is running");

    let code = runtime.pairing_code().expect("pairing code");
    let address = runtime.bridge_address().to_owned();
    let request = format!("{address}/")
        .into_client_request()
        .expect("request");
    let (mut client, _) = tungstenite::connect(request).expect("connect");
    // A bounded read timeout keeps the loop responsive instead of blocking
    // forever when no subtitle arrives.
    if let tungstenite::stream::MaybeTlsStream::Plain(stream) = client.get_mut() {
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .expect("read timeout");
    }
    client
        .send(Message::text(
            serde_json::to_string(&ClientToServer::Hello(ClientHello {
                protocol_version: mox_core::PROTOCOL_VERSION,
                pairing_code: code,
                client_name: "helper-acceptance".to_owned(),
                origin: Some("chrome-extension://test".to_owned()),
            }))
            .expect("hello"),
        ))
        .expect("send hello");
    let mut paired = false;
    for _ in 0..3 {
        if let Ok(Message::Text(text)) = client.read() {
            if matches!(
                parse_server_message(text.as_bytes()),
                Ok(ServerToClient::Paired { .. })
            ) {
                paired = true;
                break;
            }
        }
    }
    assert!(paired, "client pairs with the bridge");

    // Feed real speech into the runtime's capture -> helper pipeline.
    let samples = read_wav(&wav);
    runtime
        .feed_test_audio(&samples, mox_core::SampleRate::STT_INPUT)
        .expect("feed audio");

    let deadline = Instant::now() + Duration::from_secs(120);
    let mut instant = 0u64;
    let mut finals = Vec::new();
    while Instant::now() < deadline && finals.is_empty() {
        match client.read() {
            Ok(Message::Text(text)) => {
                if let Ok(ServerToClient::Subtitle(event)) = parse_server_message(text.as_bytes()) {
                    match event.stage {
                        SubtitleStage::Instant => instant += 1,
                        SubtitleStage::Final => {
                            assert!(
                                !event.original.trim().is_empty(),
                                "final carries source text"
                            );
                            assert!(
                                !event.vietnamese.trim().is_empty(),
                                "final carries translated text"
                            );
                            finals.push(event);
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => panic!("client read stopped: {error}"),
        }
    }
    let metrics = runtime.metrics();
    runtime.stop();
    eprintln!(
        "acceptance: instant={instant} finals={} metrics={metrics:?}",
        finals.len()
    );
    assert!(!finals.is_empty(), "real speech produced a final subtitle");
}
