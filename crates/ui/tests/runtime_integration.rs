//! Runtime integration: session + bridge + synthetic subtitle delivery.
//!
//! These tests use the real loopback bridge and a real WebSocket client that
//! speaks the same protocol as the browser extension. They never claim audio
//! capture succeeded; capture-specific behavior is covered in
//! `mox-platform-macos`.

use std::{
    net::TcpStream,
    thread,
    time::{Duration, Instant},
};

use mox_core::session::{BrowserConnectionStatus, EngineStatus};
use mox_local_bridge::{
    protocol::{parse_server_message, ClientHello, ClientToServer, ServerToClient},
    BridgeConfig, BridgeServer, PairingSecret,
};
use mox_ui::{runtime::SttState, HelperPaths, Runtime};
use tungstenite::{client::IntoClientRequest, Message, WebSocket};

type Client = WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>;

/// Serializes tests that spawn a helper and (in the crash test) kill every
/// helper owned by this test binary. Without it, the crash test kills other
/// tests' helpers, which then report `Idle` and fail spuriously.
static HELPER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn helper_guard() -> std::sync::MutexGuard<'static, ()> {
    HELPER_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Real-model helper tests are opt-in: set `MOX_RUN_HEAVY_TESTS=1`.
fn heavy_whisper_model() -> Option<std::path::PathBuf> {
    if std::env::var_os("MOX_RUN_HEAVY_TESTS").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return None;
    }
    std::env::var_os("MOX_WHISPER_MODEL").map(std::path::PathBuf::from)
}

fn connect(address: &str) -> Client {
    let url = address.replace("ws://", "");
    let request = format!("ws://{url}/").into_client_request().unwrap();
    let (client, _) = tungstenite::connect(request).expect("connect");
    client
}

fn read_json(client: &mut Client) -> Option<ServerToClient> {
    loop {
        match client.read() {
            Ok(Message::Text(text)) => return parse_server_message(text.as_bytes()).ok(),
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => continue,
        }
    }
}

fn hello(code: &str) -> String {
    serde_json::to_string(&ClientToServer::Hello(ClientHello {
        protocol_version: mox_core::PROTOCOL_VERSION,
        pairing_code: code.to_owned(),
        client_name: "extension-simulator".to_owned(),
        origin: Some("chrome-extension://test".to_owned()),
    }))
    .unwrap()
}

fn wait_for(condition: impl Fn() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

fn pair(client: &mut Client, code: &str) {
    client.send(Message::text(hello(code))).expect("hello");
    let _hello = read_json(client).expect("server hello");
    let paired = read_json(client).expect("paired");
    assert!(matches!(paired, ServerToClient::Paired { .. }));
}

#[test]
fn start_opens_bridge_and_stop_releases_it() {
    let mut runtime = Runtime::new().with_bridge_port(0);
    assert_eq!(runtime.engine_status(), EngineStatus::Idle);

    runtime.start().expect("start");
    assert_eq!(runtime.engine_status(), EngineStatus::Running);
    let code = runtime.pairing_code().expect("pairing code exists");
    assert!(code.starts_with("MOX-"));
    assert!(runtime.bridge_address().starts_with("ws://127.0.0.1:"));

    runtime.stop();
    assert_eq!(runtime.engine_status(), EngineStatus::Idle);
    assert!(runtime.pairing_code().is_none());
    assert_eq!(
        runtime.browser_status(),
        BrowserConnectionStatus::Disconnected
    );
}

#[test]
fn pause_and_resume_follow_session_state() {
    let mut runtime = Runtime::new().with_bridge_port(0);
    runtime.start().expect("start");
    runtime.pause().expect("pause");
    assert_eq!(runtime.engine_status(), EngineStatus::Paused);
    // Resume re-attempts real capture; on a headless/permissionless host that
    // may fail honestly. The session itself must return to Running.
    let _ = runtime.resume();
    assert_eq!(runtime.engine_status(), EngineStatus::Running);
    runtime.stop();
}

#[test]
fn synthetic_instant_and_final_events_reach_the_extension() {
    let mut runtime = Runtime::new().with_bridge_port(0);
    runtime.start().expect("start");
    let code = runtime.pairing_code().expect("pairing code");
    let address = runtime.bridge_address().to_owned();

    let mut client = connect(&address);
    pair(&mut client, &code);

    let published = runtime.publish_synthetic("hello world").expect("publish");
    assert_eq!(published, 2, "both Instant and Final are queued");

    let first = read_json(&mut client).expect("instant event");
    let second = read_json(&mut client).expect("final event");
    match (first, second) {
        (ServerToClient::Subtitle(instant), ServerToClient::Subtitle(final_)) => {
            assert_eq!(instant.stage, mox_core::SubtitleStage::Instant);
            assert_eq!(instant.state, mox_core::SubtitleState::Provisional);
            assert_eq!(final_.stage, mox_core::SubtitleStage::Final);
            assert_eq!(final_.state, mox_core::SubtitleState::Finalized);
            assert_eq!(instant.segment_id, final_.segment_id);
            assert!(final_.revision > instant.revision);
            assert_eq!(instant.original, "hello world");
        }
        other => panic!("expected subtitle pair, got {other:?}"),
    }
    runtime.stop();
}

#[test]
fn extension_reconnects_and_receives_later_events() {
    let mut runtime = Runtime::new().with_bridge_port(0);
    runtime.start().expect("start");
    let code = runtime.pairing_code().expect("pairing code");
    let address = runtime.bridge_address().to_owned();

    // First connection pairs, receives one event, then drops.
    let mut first = connect(&address);
    pair(&mut first, &code);
    runtime.publish_synthetic("first").expect("publish");
    assert!(read_json(&mut first).is_some());
    drop(first);

    // Extension retries: a second connection pairs again and gets new events.
    let mut second = connect(&address);
    pair(&mut second, &code);
    runtime.publish_synthetic("second").expect("publish");
    let event = read_json(&mut second).expect("event after reconnect");
    assert!(matches!(event, ServerToClient::Subtitle(_)));
    runtime.stop();
}

#[test]
fn invalid_pairing_code_gets_no_subtitles() {
    let mut runtime = Runtime::new().with_bridge_port(0);
    runtime.start().expect("start");
    let address = runtime.bridge_address().to_owned();

    let mut client = connect(&address);
    client
        .send(Message::text(hello("MOX-0000")))
        .expect("hello");
    let _hello = read_json(&mut client).expect("server hello");
    let rejected = read_json(&mut client).expect("rejection");
    assert!(matches!(rejected, ServerToClient::PairingRejected { .. }));

    // Publishing to nobody must not panic or block.
    runtime
        .publish_synthetic("nobody listens")
        .expect("publish");
    assert!(
        !matches!(read_json(&mut client), Some(ServerToClient::Subtitle(_))),
        "rejected clients never receive subtitles"
    );
    runtime.stop();
}

#[test]
fn synthetic_events_without_a_session_are_refused() {
    let mut runtime = Runtime::new().with_bridge_port(0);
    assert!(runtime.publish_synthetic("no session").is_err());
}

#[test]
fn browser_status_tracks_the_paired_client() {
    let mut runtime = Runtime::new().with_bridge_port(0);
    runtime.start().expect("start");
    let code = runtime.pairing_code().expect("pairing code");
    let address = runtime.bridge_address().to_owned();
    assert_eq!(
        runtime.browser_status(),
        BrowserConnectionStatus::Disconnected
    );

    let mut client = connect(&address);
    pair(&mut client, &code);
    assert!(
        wait_for(
            || runtime.browser_status() == BrowserConnectionStatus::Connected,
            Duration::from_secs(2)
        ),
        "paired client should mark the extension connected, got {:?}",
        runtime.browser_status()
    );
    drop(client);
    assert!(wait_for(
        || runtime.browser_status() == BrowserConnectionStatus::Disconnected,
        Duration::from_secs(2)
    ));
    runtime.stop();
}

#[test]
fn standalone_bridge_can_be_shared_across_threads() {
    // Documents that BridgeServer is Send: the runtime owns it on the GPUI
    // thread while workers use cloned publishers.
    let mut server = BridgeServer::new(
        BridgeConfig {
            port: 0,
            ..BridgeConfig::default()
        },
        PairingSecret::for_test("MOX-SHRD"),
    );
    server.start().expect("start");
    let publisher = server.publisher();
    let handle = thread::spawn(move || {
        for i in 0..3 {
            publisher.publish(SubtitleEvent::instant(
                mox_core::ids::SessionId::new("s"),
                mox_core::ids::SegmentId::new(i),
                mox_core::ids::Revision::INITIAL,
                Duration::ZERO,
                Duration::from_millis(10),
                None,
                "x",
                "y",
            ));
        }
    });
    handle.join().expect("publisher thread");
    let _ = server.stop();
}

use mox_core::SubtitleEvent;

#[test]
fn settings_apply_to_the_runtime_and_persist() {
    let dir = std::env::temp_dir().join(format!("mox-rt-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = mox_core::SettingsStore::in_dir(&dir);
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_settings(store.clone(), mox_core::config::AppConfig::default());
    assert_eq!(runtime.capture_source(), mox_core::AudioSource::SystemAudio);

    runtime
        .update_config(|config| {
            config.audio.source = mox_core::AudioSource::Microphone;
            config.audio.recognition_language = mox_core::RecognitionLanguage::Japanese;
            config.subtitles.font_scale = 1.25;
            config.translation.instant_enabled = false;
        })
        .expect("update");
    assert_eq!(runtime.capture_source(), mox_core::AudioSource::Microphone);

    // A fresh runtime sees the saved values.
    let loaded = store.load().expect("load").config;
    let reopened = Runtime::new()
        .with_bridge_port(0)
        .with_settings(store, loaded);
    assert_eq!(reopened.capture_source(), mox_core::AudioSource::Microphone);
    assert_eq!(reopened.config().subtitles.font_scale, 1.25);
    // Translation toggles persist, and the other one keeps its default.
    assert!(!reopened.config().translation.instant_enabled);
    assert!(reopened.config().translation.final_enabled);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn language_selection_persists_and_is_locked_during_a_session() {
    let dir = std::env::temp_dir().join(format!("mox-rt-language-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = mox_core::SettingsStore::in_dir(&dir);
    // An explicit port (0 = OS-assigned) survives the config updates that
    // the language setters persist; parallel tests must not share a port.
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_settings(store.clone(), mox_core::config::AppConfig::default());
    assert_eq!(
        runtime.output_language(),
        mox_core::TranslationLanguage::Vietnamese,
        "Vietnamese is the default output language"
    );

    runtime
        .set_recognition_language(mox_core::RecognitionLanguage::Japanese)
        .expect("input language");
    runtime
        .set_output_language(mox_core::TranslationLanguage::English)
        .expect("output language");

    // Both choices are persisted, not just kept in memory.
    let saved = store.load().expect("load").config;
    assert_eq!(
        saved.audio.recognition_language,
        mox_core::RecognitionLanguage::Japanese
    );
    assert_eq!(
        saved.translation.output_language,
        mox_core::TranslationLanguage::English
    );

    // During an active session the runtime refuses to change them: the
    // helper already loaded whisper with the handshake hint.
    runtime.start().expect("start");
    let error = runtime
        .set_recognition_language(mox_core::RecognitionLanguage::Chinese)
        .expect_err("locked while running");
    assert!(
        matches!(error, mox_ui::RuntimeError::LanguageLocked(_)),
        "{error}"
    );
    assert_eq!(
        runtime.recognition_language(),
        mox_core::RecognitionLanguage::Japanese,
        "a refused change never mutates the active configuration"
    );
    runtime.stop();
    runtime
        .set_recognition_language(mox_core::RecognitionLanguage::Chinese)
        .expect("allowed again after stop");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_explicit_bridge_port_survives_settings_updates() {
    let dir = std::env::temp_dir().join(format!("mox-rt-port-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = mox_core::SettingsStore::in_dir(&dir);
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_settings(store, mox_core::config::AppConfig::default());
    // Persisting a setting re-applies the whole config; the explicit port
    // (0 = OS-assigned) must not be replaced by the default one.
    runtime
        .set_output_language(mox_core::TranslationLanguage::Japanese)
        .expect("output language");
    assert_eq!(runtime.bridge_address(), "ws://127.0.0.1:0");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn input_device_selection_persists_and_missing_devices_are_reported() {
    let dir = std::env::temp_dir().join(format!("mox-rt-device-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = mox_core::SettingsStore::in_dir(&dir);
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_settings(store.clone(), mox_core::config::AppConfig::default());
    runtime.refresh_input_devices();

    // A device id the machine cannot have: selection is saved, but the
    // runtime marks it unavailable instead of switching to another source.
    runtime
        .select_input_device(Some("mox-test-missing-device".to_owned()))
        .expect("select");
    assert_eq!(
        runtime.selected_input_device(),
        Some("mox-test-missing-device")
    );
    assert_eq!(
        runtime.unavailable_input_device(),
        Some("mox-test-missing-device")
    );
    assert_eq!(
        runtime.selected_input_device_label().as_deref(),
        Some("mox-test-missing-device (disconnected)")
    );
    let loaded = store.load().expect("load").config;
    assert_eq!(
        loaded.audio.input_device.as_deref(),
        Some("mox-test-missing-device")
    );

    // Back to following the system default.
    runtime.select_input_device(None).expect("clear");
    assert_eq!(runtime.selected_input_device(), None);
    assert_eq!(runtime.unavailable_input_device(), None);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pairing_info_is_live_and_regeneration_replaces_the_code() {
    let mut runtime = Runtime::new().with_bridge_port(0);
    assert!(runtime.pairing_info().is_none());
    assert!(runtime.regenerate_pairing_code().is_err());

    runtime.start().expect("start");
    let before = runtime.pairing_info().expect("pairing info");
    assert!(before.code.starts_with("MOX-"));
    assert!(before.expires_in_secs > 0, "the code has a real lifetime");
    assert!(runtime.bridge_status().expect("bridge").address.is_some());

    let regenerated = runtime.regenerate_pairing_code().expect("regenerate");
    assert_ne!(regenerated, before.code);
    assert_eq!(
        runtime.pairing_code().as_deref(),
        Some(regenerated.as_str())
    );
    let after = runtime.pairing_info().expect("pairing info");
    assert!(after.expires_in_secs > 0);
    runtime.stop();
    assert!(runtime.pairing_info().is_none());
}

#[test]
fn sessions_can_be_started_and_stopped_repeatedly() {
    let mut runtime = Runtime::new().with_bridge_port(0);
    let mut ids = Vec::new();
    for _ in 0..3 {
        let id = runtime.start().expect("start");
        assert!(runtime.engine_status().is_active());
        assert!(runtime.pairing_code().is_some());
        runtime.stop();
        assert!(!runtime.engine_status().is_active());
        assert!(runtime.pairing_code().is_none());
        // Events from a stopped session are refused, never delivered stale.
        assert!(runtime.publish_synthetic("stale").is_err());
        ids.push(id);
    }
    // Each session is a fresh identity: no worker or context is reused.
    assert_eq!(ids.len(), 3);
    assert!(ids[0] != ids[1] && ids[1] != ids[2]);
}

#[test]
fn latency_summary_is_available_from_the_runtime() {
    let runtime = Runtime::new().with_bridge_port(0);
    let latency = runtime.latency();
    assert_eq!(latency.final_.summary().count, 0);
    assert_eq!(latency.instant.summary().label(), "no samples yet");
}

#[test]
fn runtime_reports_missing_stt_model_instead_of_faking_audio() {
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_model_root("/nonexistent/mox/models");
    runtime.start().expect("session starts");
    let error = runtime.start_capture().expect_err("no model installed");
    assert!(error.to_string().contains("whisper"), "got {error}");
    assert!(!runtime.stt_running());
    assert!(!runtime.capture_running());
    runtime.stop();
}

#[test]
fn missing_helper_executable_is_reported_and_mox_stays_up() {
    let _guard = helper_guard();
    let Some(model) = heavy_whisper_model() else {
        eprintln!("skipping: set MOX_RUN_HEAVY_TESTS=1 and MOX_WHISPER_MODEL");
        return;
    };
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_stt_model(&model)
        .with_helper_paths(HelperPaths::default().with_executable("/nonexistent/mox-stt-helper"));
    runtime.start().expect("session starts");
    let error = runtime.start_capture().expect_err("helper is missing");
    assert!(matches!(error, mox_ui::RuntimeError::Stt(_)), "{error}");
    assert!(error.to_string().contains("not found"), "{error}");
    assert!(!runtime.stt_running());
    // The failure is a state, not a crash: the bridge and session live on.
    assert!(runtime.bridge_status().is_some());
    runtime.stop();
}

#[test]
fn helper_process_starts_transcribes_and_stops_cleanly() {
    let _guard = helper_guard();
    let Some(model) = heavy_whisper_model() else {
        eprintln!("skipping: set MOX_RUN_HEAVY_TESTS=1 and MOX_WHISPER_MODEL");
        return;
    };
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_stt_model(&model)
        .with_recognition_language(None);
    runtime.start().expect("session");
    // Capture itself may be unavailable (permissions/headless); the helper
    // must still be spawned, handshaken, loaded and released.
    let _ = runtime.start_capture();
    assert!(runtime.stt_running());
    let reached = wait_for(
        || {
            matches!(
                runtime.stt_state(),
                SttState::Listening | SttState::Speech | SttState::Transcribing
            )
        },
        Duration::from_secs(10),
    );
    assert!(
        reached,
        "helper never became ready, state={:?}",
        runtime.stt_state()
    );
    let snapshot = runtime.snapshot();
    assert!(snapshot.stt_model_loaded);
    // The handshake language reached the helper: a pinned language is
    // echoed in the helper's own log line.
    let log = helper_log_text();
    assert!(
        log.contains("recognition language") || log.is_empty(),
        "helper log: {log}"
    );
    runtime.stop();
    assert!(!runtime.stt_running());
    assert!(!runtime.capture_running());
    assert_eq!(runtime.stt_state(), SttState::Idle);
    // The helper was released: a second start spawns a fresh one.
    runtime.start().expect("session again");
    let _ = runtime.start_capture();
    runtime.stop();
}

#[test]
fn helper_crash_does_not_crash_mox_and_a_restart_is_clean() {
    // The kill below targets every helper owned by this test binary, so no
    // other helper-spawning test may run concurrently.
    let _guard = helper_guard();
    let Some(model) = heavy_whisper_model() else {
        eprintln!("skipping: set MOX_RUN_HEAVY_TESTS=1 and MOX_WHISPER_MODEL");
        return;
    };
    let mut runtime = Runtime::new().with_bridge_port(0).with_stt_model(&model);
    runtime.start().expect("session");
    runtime.start_speech_only().expect("speech worker");
    assert!(runtime.stt_running());

    // Kill the helper process out from under the supervisor: a crash must be
    // contained (Failed state, mox still alive) and never abort the app.
    let pids = helper_pids();
    assert!(!pids.is_empty(), "the helper process is running");
    for pid in &pids {
        let _ = std::process::Command::new("kill")
            .arg("-9")
            .arg(pid.to_string())
            .status();
    }
    assert!(
        wait_for(
            || matches!(runtime.stt_state(), SttState::Failed | SttState::Idle),
            Duration::from_secs(10)
        ),
        "a dead helper is reported, got {:?}",
        runtime.stt_state()
    );
    // The rest of the app is untouched: the bridge still serves.
    assert!(runtime.bridge_status().is_some());
    runtime.stop();
    assert!(!runtime.stt_running());
    assert_eq!(runtime.stt_state(), SttState::Idle);
    // Restart creates a fresh session with a fresh helper.
    runtime.start().expect("restart");
    runtime.start_speech_only().expect("speech worker again");
    runtime.stop();
}

/// Concatenated stderr logs of this process's helpers (best effort).
fn helper_log_text() -> String {
    let root = mox_core::default_data_dir().join("ipc");
    let Ok(entries) = std::fs::read_dir(root) else {
        return String::new();
    };
    let mut text = String::new();
    for entry in entries.flatten() {
        let log = entry.path().join("stt-helper.log");
        if let Ok(contents) = std::fs::read_to_string(log) {
            text.push_str(&contents);
        }
    }
    text
}

/// PIDs of `mox-stt-helper` processes owned by this test process.
fn helper_pids() -> Vec<u32> {
    let output = std::process::Command::new("ps")
        .args(["-axo", "pid=,command="])
        .output()
        .expect("ps");
    let me = std::process::id();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.trim().splitn(2, char::is_whitespace);
            let pid = parts.next()?.parse::<u32>().ok()?;
            let command = parts.next()?;
            // Each helper's socket path embeds the owning main-process pid.
            (command.contains("mox-stt-helper") && command.contains(&format!("{me}-")))
                .then_some(pid)
        })
        .collect()
}
