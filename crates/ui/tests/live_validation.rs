//! Live end-to-end validation: real system-audio capture -> Silero VAD ->
//! whisper.cpp -> Qwen translation -> authenticated WebSocket.
//!
//! Environment dependent and therefore gated:
//!
//! - `MOX_MODEL_DIR` points at a model root with `stt/<model>.bin` and
//!   `translation/<model>.gguf`.
//! - `MOX_LIVE_AUDIO_WAV` points at a speech WAV played through the system
//!   output while system audio is captured (macOS, with Screen Recording
//!   permission for the test process).
//!
//! Without them the test is skipped (it still passes, and says so). Metrics
//! are printed; nothing is asserted about exact latency because it depends on
//! the machine.

use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

use mox_core::SubtitleStage;
use mox_local_bridge::protocol::{
    parse_server_message, ClientHello, ClientToServer, ServerToClient,
};
use mox_ui::Runtime;
use tungstenite::{client::IntoClientRequest, Message};

#[test]
fn live_capture_produces_translated_subtitles() {
    // Heavy end-to-end validation: opt in with MOX_RUN_HEAVY_TESTS=1.
    if std::env::var_os("MOX_RUN_HEAVY_TESTS").as_deref() != Some(std::ffi::OsStr::new("1")) {
        eprintln!("skipping: set MOX_RUN_HEAVY_TESTS=1, MOX_MODEL_DIR and MOX_LIVE_AUDIO_WAV");
        return;
    }
    let (Some(root), Some(wav)) = (
        std::env::var_os("MOX_MODEL_DIR").map(PathBuf::from),
        std::env::var_os("MOX_LIVE_AUDIO_WAV").map(PathBuf::from),
    ) else {
        eprintln!("skipping: set MOX_MODEL_DIR and MOX_LIVE_AUDIO_WAV");
        return;
    };

    let mut runtime = Runtime::new().with_bridge_port(0).with_model_root(&root);
    runtime.start().expect("session starts");
    runtime.start_capture().expect("capture starts");
    let code = runtime.pairing_code().expect("pairing code").to_owned();
    let address = runtime.bridge_address().to_owned();

    // Real browser-protocol client.
    let request = format!("ws://{}/", address.replace("ws://", ""))
        .into_client_request()
        .expect("request");
    let (mut client, _) = tungstenite::connect(request).expect("connect");
    // A bounded read timeout keeps the event loop responsive when the audio
    // goes quiet instead of blocking forever inside `read`.
    match client.get_mut() {
        tungstenite::stream::MaybeTlsStream::Plain(stream) => {
            stream
                .set_read_timeout(Some(Duration::from_millis(500)))
                .expect("read timeout");
        }
        _ => panic!("plain loopback connection expected"),
    }
    client
        .send(Message::text(
            serde_json::to_string(&ClientToServer::Hello(ClientHello {
                protocol_version: mox_core::PROTOCOL_VERSION,
                pairing_code: code,
                client_name: "live-validation".to_owned(),
                origin: Some("chrome-extension://test".to_owned()),
            }))
            .expect("hello"),
        ))
        .expect("send hello");
    let mut paired = false;
    for _ in 0..3 {
        match client.read() {
            Ok(Message::Text(text)) => {
                if matches!(
                    parse_server_message(text.as_bytes()),
                    Ok(ServerToClient::Paired { .. })
                ) {
                    paired = true;
                    break;
                }
            }
            _ => break,
        }
    }
    assert!(paired, "client pairs with the bridge");

    // Play real speech through the system output while capturing it.
    let playback_started = Instant::now();
    let mut player = Command::new("afplay").arg(&wav).spawn().expect("afplay");

    let deadline = Instant::now() + Duration::from_secs(90);
    let mut instant = 0u64;
    let mut finals = 0u64;
    let mut latencies: Vec<Duration> = Vec::new();
    let mut last_final: Option<mox_core::ids::SegmentId> = None;
    while Instant::now() < deadline {
        match client.read() {
            Ok(Message::Text(text)) => {
                if let Ok(ServerToClient::Subtitle(event)) = parse_server_message(text.as_bytes()) {
                    let at = playback_started.elapsed();
                    eprintln!(
                        "live [{:>6.2}s] {:?} seg={} rev={} orig={:?} vi={:?}",
                        at.as_secs_f64(),
                        event.stage,
                        event.segment_id,
                        event.revision,
                        event.original,
                        event.vietnamese
                    );
                    match event.stage {
                        SubtitleStage::Instant => instant += 1,
                        SubtitleStage::Final => {
                            assert!(
                                !event.vietnamese.trim().is_empty(),
                                "a final subtitle always carries text"
                            );
                            if let Some(previous) = last_final {
                                assert!(
                                    event.segment_id > previous,
                                    "final segment order is chronological"
                                );
                            }
                            last_final = Some(event.segment_id);
                            finals += 1;
                            latencies.push(at);
                        }
                    }
                    if finals >= 1 {
                        break;
                    }
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => {
                eprintln!("live: client read stopped: {error}");
                break;
            }
        }
    }
    let _ = player.wait();
    let metrics = runtime.metrics();
    let state = runtime.stt_state();
    let bot = runtime.browser_status();
    runtime.stop();
    assert!(!runtime.stt_running());
    eprintln!(
        "live: runtime metrics {metrics:?} level={:.3} stt={state:?} browser={bot:?}",
        runtime.audio_level()
    );

    eprintln!("live: {instant} instant events, {finals} final events");
    if let Some(first_final) = latencies.first() {
        eprintln!(
            "live: first final received {:?} after playback started",
            first_final
        );
    }
    assert!(instant > 0, "partial subtitles are produced while speaking");
    assert!(finals > 0, "speech produces at least one final subtitle");
}
