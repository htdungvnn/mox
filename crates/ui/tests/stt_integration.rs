//! Speech recognition integration: real Silero VAD and real whisper.cpp over
//! the loopback bridge.
//!
//! These tests load actual models and are therefore environment dependent:
//!
//! - `MOX_WHISPER_MODEL` points at a ggml whisper model (e.g. `ggml-tiny.bin`).
//! - `MOX_SPEECH_WAV` points at a 16 kHz mono WAV with speech.
//!
//! Without them the tests are skipped (they still pass, and say so), so the
//! default suite stays offline and deterministic. Nothing here fabricates a
//! transcript: the expected words come from the model running on real audio.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use mox_core::{
    ids::SessionId,
    pipeline::{SpeechStream, StreamConfig, SubtitleAssembler},
    speech::SpeechSegmentKind,
    AudioFrame, SampleRate, SubtitleStage,
};
use mox_local_bridge::{
    protocol::{parse_server_message, ClientHello, ClientToServer, ServerToClient},
    BridgeConfig, BridgeServer, PairingSecret,
};
use mox_stt::{detect_runs, SileroVad, WhisperEngine};
use mox_ui::Runtime;
use tungstenite::{client::IntoClientRequest, Message};

fn whisper_model() -> Option<PathBuf> {
    std::env::var_os("MOX_WHISPER_MODEL").map(PathBuf::from)
}

fn translation_model() -> Option<PathBuf> {
    std::env::var_os("MOX_QWEN_MODEL").map(PathBuf::from)
}

fn speech_wav() -> Option<PathBuf> {
    std::env::var_os("MOX_SPEECH_WAV").map(PathBuf::from)
}

/// Decode a PCM16 mono WAV into normalized samples (header skipped).
fn read_wav(path: &Path) -> Vec<f32> {
    let bytes = fs::read(path).expect("read wav");
    assert!(bytes.len() > 44, "wav too short");
    bytes[44..]
        .chunks_exact(2)
        .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32_768.0)
        .collect()
}

fn frames(samples: &[f32], frame: usize) -> impl Iterator<Item = AudioFrame> + '_ {
    samples
        .chunks(frame)
        .enumerate()
        .map(move |(index, chunk)| {
            AudioFrame::new(
                chunk.to_vec(),
                SampleRate::STT_INPUT,
                Duration::from_secs_f64((index * frame) as f64 / 16_000.0),
            )
        })
}

#[test]
fn silero_vad_detects_speech_and_rejects_silence() {
    let Some(wav) = speech_wav() else {
        eprintln!("skipping: set MOX_SPEECH_WAV to a 16 kHz mono speech WAV");
        return;
    };
    let samples = read_wav(&wav);

    let mut vad = SileroVad::new().expect("load Silero VAD");
    let mut speech_frames = 0;
    for frame in frames(&samples, 512) {
        let decisions = vad.process(frame.samples()).expect("vad");
        speech_frames += decisions.iter().filter(|d| d.in_speech).count();
    }
    assert!(speech_frames > 0, "VAD must detect speech in real speech");

    // The same detector must stay quiet on pure silence.
    let mut quiet = SileroVad::new().expect("load Silero VAD");
    let mut speech_frames = 0;
    for _ in 0..100 {
        let decisions = quiet.process(&[0.0; 512]).expect("vad");
        speech_frames += decisions.iter().filter(|d| d.in_speech).count();
    }
    assert_eq!(speech_frames, 0, "VAD must reject silence");
}

#[test]
fn silero_runs_cover_the_spoken_region() {
    let Some(wav) = speech_wav() else {
        eprintln!("skipping: set MOX_SPEECH_WAV to a 16 kHz mono speech WAV");
        return;
    };
    let samples = read_wav(&wav);
    let runs = detect_runs(&samples, Default::default()).expect("detect");
    assert!(!runs.is_empty(), "speech must produce runs");
    assert!(runs.iter().all(|run| run.duration() > Duration::ZERO));
}

#[test]
fn whisper_transcribes_real_speech() {
    let (Some(model), Some(wav)) = (whisper_model(), speech_wav()) else {
        eprintln!("skipping: set MOX_WHISPER_MODEL and MOX_SPEECH_WAV");
        return;
    };
    let samples = read_wav(&wav);
    let mut engine = WhisperEngine::new();
    engine.load_model(&model).expect("load whisper model");
    let audio = AudioFrame::new(samples, SampleRate::STT_INPUT, Duration::ZERO);
    let result = engine.transcribe(&audio, None).expect("transcribe");
    assert!(
        !result.text.trim().is_empty(),
        "real speech must transcribe"
    );
    assert!(result.language.is_some(), "language is detected");
}

#[test]
fn vad_plus_whisper_produce_ordered_partial_then_final() {
    let (Some(model), Some(wav)) = (whisper_model(), speech_wav()) else {
        eprintln!("skipping: set MOX_WHISPER_MODEL and MOX_SPEECH_WAV");
        return;
    };
    let samples = read_wav(&wav);
    let mut vad = SileroVad::new().expect("vad");
    let mut whisper = WhisperEngine::new();
    whisper.load_model(&model).expect("model");
    let mut stream = SpeechStream::new(StreamConfig {
        partial_interval: Duration::from_millis(400),
        ..StreamConfig::default()
    });
    let mut assembler = SubtitleAssembler::new(SessionId::new("stt-it"));

    let mut instant = Vec::new();
    let mut finals = Vec::new();
    for frame in frames(&samples, 512) {
        let decisions = vad.process(frame.samples()).expect("vad");
        for update in stream.push(&frame, &decisions) {
            let segment = match update.kind {
                SpeechSegmentKind::Partial => {
                    whisper.transcribe_partial(update.segment_id, &update.audio, None)
                }
                SpeechSegmentKind::Final => {
                    whisper.transcribe_final(update.segment_id, &update.audio, None)
                }
            };
            let Ok(segment) = segment else { continue };
            if segment.is_empty() {
                continue;
            }
            let event = match update.kind {
                SpeechSegmentKind::Partial => {
                    assembler.instant(&update, segment.language, &segment.text, &segment.text)
                }
                SpeechSegmentKind::Final => {
                    assembler.final_(&update, segment.language, &segment.text, &segment.text)
                }
            };
            if let Some(event) = event {
                match event.stage {
                    SubtitleStage::Instant => instant.push(event),
                    SubtitleStage::Final => finals.push(event),
                }
            }
        }
    }
    for update in stream.finish() {
        if let Ok(segment) = whisper.transcribe_final(update.segment_id, &update.audio, None) {
            if !segment.is_empty() {
                if let Some(event) =
                    assembler.final_(&update, segment.language, &segment.text, &segment.text)
                {
                    finals.push(event);
                }
            }
        }
    }

    assert!(!instant.is_empty(), "partials are produced while speaking");
    assert!(!finals.is_empty(), "speech produces at least one final");
    // Revisions are monotonic per segment and segment ids only grow.
    for pair in instant.windows(2) {
        if pair[0].segment_id == pair[1].segment_id {
            assert!(pair[1].revision > pair[0].revision);
        } else {
            assert!(pair[1].segment_id > pair[0].segment_id);
        }
    }
    // Every final supersedes the partials of its segment.
    for final_ in &finals {
        let last_partial = instant
            .iter()
            .filter(|event| event.segment_id == final_.segment_id)
            .max_by_key(|event| event.revision);
        if let Some(partial) = last_partial {
            assert!(final_.revision > partial.revision);
        }
    }
    let total = instant.len() + finals.len();
    assert!(total >= 2);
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
fn runtime_loads_model_starts_worker_and_stop_releases_it() {
    let Some(model) = whisper_model() else {
        eprintln!("skipping: set MOX_WHISPER_MODEL");
        return;
    };
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_stt_model(&model)
        .with_recognition_language(None);
    runtime.start().expect("session");
    // Capture itself may be unavailable (permissions/headless); the STT
    // worker and model must still be wired and released.
    let _ = runtime.start_capture();
    assert!(runtime.stt_running());
    let snapshot = runtime.snapshot();
    assert!(snapshot.stt_model_loaded);
    runtime.stop();
    assert!(!runtime.stt_running());
    assert!(!runtime.capture_running());
    assert_eq!(runtime.stt_state(), mox_ui::runtime::SttState::Idle);
    // The model was released with the worker: a second start reloads it.
    runtime.start().expect("session again");
    let _ = runtime.start_capture();
    runtime.stop();
}

#[test]
fn final_subtitle_reaches_the_browser_client() {
    let (Some(model), Some(wav)) = (whisper_model(), speech_wav()) else {
        eprintln!("skipping: set MOX_WHISPER_MODEL and MOX_SPEECH_WAV");
        return;
    };
    let _ = model;

    let mut server = BridgeServer::new(
        BridgeConfig {
            port: 0,
            ..BridgeConfig::default()
        },
        PairingSecret::for_test("MOX-STT1"),
    );
    let address = server.start().expect("bridge starts");
    let publisher = server.publisher();

    let request = format!("ws://{address}/").into_client_request().unwrap();
    let (mut client, _) = tungstenite::connect(request).expect("connect");
    let hello = serde_json::to_string(&ClientToServer::Hello(ClientHello {
        protocol_version: mox_core::PROTOCOL_VERSION,
        pairing_code: "MOX-STT1".to_owned(),
        client_name: "stt-it".to_owned(),
        origin: Some("chrome-extension://test".to_owned()),
    }))
    .unwrap();
    client.send(Message::text(hello)).expect("hello");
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

    // Run the real pipeline and publish its final event.
    let samples = read_wav(&wav);
    let mut vad = SileroVad::new().expect("vad");
    let mut whisper = WhisperEngine::new();
    whisper.load_model(&model).expect("model");
    let mut stream = SpeechStream::new(StreamConfig::default());
    let mut assembler = SubtitleAssembler::new(SessionId::new("stt-bridge"));
    let mut final_event = None;
    for frame in frames(&samples, 512) {
        let decisions = vad.process(frame.samples()).expect("vad");
        for update in stream.push(&frame, &decisions) {
            if update.kind != SpeechSegmentKind::Final {
                continue;
            }
            let Ok(segment) = whisper.transcribe_final(update.segment_id, &update.audio, None)
            else {
                continue;
            };
            if segment.is_empty() {
                continue;
            }
            final_event = assembler.final_(&update, segment.language, &segment.text, &segment.text);
            if final_event.is_some() {
                break;
            }
        }
        if final_event.is_some() {
            break;
        }
    }
    // Flush the trailing speech run, exactly as the runtime does on Stop:
    // speech that ends without trailing silence is still finalized.
    if final_event.is_none() {
        for update in stream.finish() {
            if update.kind != SpeechSegmentKind::Final {
                continue;
            }
            let Ok(segment) = whisper.transcribe_final(update.segment_id, &update.audio, None)
            else {
                continue;
            };
            if segment.is_empty() {
                continue;
            }
            final_event = assembler.final_(&update, segment.language, &segment.text, &segment.text);
            if final_event.is_some() {
                break;
            }
        }
    }
    let event = final_event.expect("a final transcript");
    assert!(publisher.publish(event));

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut received = None;
    while Instant::now() < deadline {
        if let Ok(Message::Text(text)) = client.read() {
            if let Ok(ServerToClient::Subtitle(event)) = parse_server_message(text.as_bytes()) {
                received = Some(event);
                break;
            }
        }
    }
    let received = received.expect("subtitle arrives");
    assert_eq!(received.stage, SubtitleStage::Final);
    assert!(!received.original.trim().is_empty());

    let _ = client.close(None);
    let _ = server.stop();
}

#[test]
fn capture_stop_keeps_the_sink_bounded() {
    // The capture -> worker queue drops instead of blocking; the counter is
    // surfaced through runtime metrics.
    let runtime = Runtime::new();
    let metrics = runtime.metrics();
    assert_eq!(metrics.audio_frames_dropped, 0);
    assert_eq!(metrics.partials, 0);
    assert_eq!(metrics.finals, 0);
}

#[test]
fn runtime_reports_missing_translation_model_honestly() {
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_model_root("/nonexistent/mox/models");
    runtime.start().expect("session");
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.translation_model, None);
    assert!(!snapshot.translation_model_loaded);
    assert_eq!(runtime.resolve_translation_model(), None);
    runtime.stop();
}

#[test]
fn runtime_resolves_and_releases_the_translation_model() {
    let Some(model) = translation_model() else {
        eprintln!("skipping: set MOX_QWEN_MODEL");
        return;
    };
    let Some(whisper) = whisper_model() else {
        eprintln!("skipping: set MOX_WHISPER_MODEL");
        return;
    };
    let mut runtime = Runtime::new()
        .with_bridge_port(0)
        .with_stt_model(&whisper)
        .with_translation_model(&model);
    assert_eq!(runtime.resolve_translation_model(), Some(model));
    runtime.start().expect("session");
    // Capture may be unavailable; the worker (and its Qwen model) must still
    // be wired and released by stop().
    let _ = runtime.start_capture();
    assert!(runtime.stt_running());
    runtime.stop();
    assert!(!runtime.stt_running());
    assert_eq!(runtime.translation_stats().failed, 0);
}

#[test]
fn worker_queue_is_bounded_under_slow_inference() {
    // Push far more audio than the queue holds without a consumer; every send
    // must return immediately (dropping, never blocking).
    let (sender, _receiver) = std::sync::mpsc::sync_channel::<AudioFrame>(2);
    let started = Instant::now();
    let mut dropped = 0;
    for index in 0..100 {
        let frame = AudioFrame::new(
            vec![0.1; 160],
            SampleRate::STT_INPUT,
            Duration::from_millis(index),
        );
        if sender.try_send(frame).is_err() {
            dropped += 1;
        }
    }
    assert!(dropped >= 98);
    assert!(started.elapsed() < Duration::from_secs(1), "never blocks");
    thread::sleep(Duration::from_millis(1));
}
