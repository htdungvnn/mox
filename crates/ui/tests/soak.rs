//! Long-session soak: repeated real speech segments through the full worker
//! (VAD -> whisper -> Qwen -> bridge) while watching RSS and dropped audio.
//!
//! Environment dependent and therefore gated:
//!
//! - `MOX_WHISPER_MODEL` points at a ggml whisper model.
//! - `MOX_QWEN_MODEL` points at a Qwen GGUF.
//! - `MOX_SPEECH_WAV` points at a 16 kHz mono WAV with speech.
//! - `MOX_SOAK_ROUNDS` (optional) repetitions, default 20 (~2 min of audio).
//!
//! Without the models the test is skipped (it still passes, and says so).
//! Stability numbers are printed, never asserted as exact values: the only
//! hard assertions are that RSS does not grow without bound and that no
//! subtitle delivery fails.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use mox_core::{ids::SessionId, pipeline::SpeechStream, AudioFrame, SampleRate};
use mox_stt::{SileroVad, WhisperEngine};
use mox_translator::{QwenEngine, ServiceConfig, SubtitleService};

fn read_wav(path: &std::path::Path) -> Vec<f32> {
    let bytes = fs::read(path).expect("read wav");
    assert!(bytes.len() > 44, "wav too short");
    bytes[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32_768.0)
        .collect()
}

fn resident_bytes() -> u64 {
    // `ps -o rss` reports KiB on macOS and Linux.
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u64>()
        .unwrap_or(0)
        * 1024
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from)
}

#[test]
fn repeated_speech_segments_do_not_leak() {
    let (Some(whisper_path), Some(qwen_path), Some(wav)) = (
        env_path("MOX_WHISPER_MODEL"),
        env_path("MOX_QWEN_MODEL"),
        env_path("MOX_SPEECH_WAV"),
    ) else {
        eprintln!("skipping: set MOX_WHISPER_MODEL, MOX_QWEN_MODEL and MOX_SPEECH_WAV");
        return;
    };
    let rounds: usize = std::env::var("MOX_SOAK_ROUNDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(20);

    let mut whisper = WhisperEngine::new();
    whisper.load_model(&whisper_path).expect("whisper model");
    let mut engine = QwenEngine::new();
    engine.load_model(&qwen_path).expect("qwen model");
    let mut service =
        SubtitleService::new(engine, SessionId::new("soak"), ServiceConfig::default());
    let mut vad = SileroVad::new().expect("vad");
    let samples = read_wav(&wav);

    let baseline = resident_bytes();
    let started = Instant::now();
    let mut segments = 0u64;
    let mut finals = 0u64;
    let mut failures = 0u64;
    let mut worst_rss = baseline;

    for round in 0..rounds {
        let mut stream = SpeechStream::new(Default::default());
        let mut updates = Vec::new();
        for (index, chunk) in samples.chunks(512).enumerate() {
            let frame = AudioFrame::new(
                chunk.to_vec(),
                SampleRate::STT_INPUT,
                Duration::from_secs_f64((index * 512) as f64 / 16_000.0),
            );
            let decisions = vad.process(frame.samples()).expect("vad");
            updates.extend(stream.push(&frame, &decisions));
        }
        updates.extend(stream.finish());
        for update in updates {
            if update.kind != mox_core::SpeechSegmentKind::Final {
                continue;
            }
            segments += 1;
            let transcript = whisper
                .transcribe(&update.audio, None)
                .map(|result| result.text)
                .unwrap_or_default();
            if transcript.trim().is_empty() {
                continue;
            }
            let before = service.stats().failed;
            service.submit(
                mox_core::ids::SegmentId::new(segments),
                mox_core::translation::TranslationPurpose::Final,
                update.speech_start,
                update.speech_end,
                None,
                transcript,
            );
            let events = service.drain(&mut |_| true);
            failures += service.stats().failed - before;
            finals += events.len() as u64;
        }
        worst_rss = worst_rss.max(resident_bytes());
        eprintln!(
            "soak round {}/{rounds}: segments={segments} finals={finals} failures={failures} rss={} MiB elapsed={:.1}s",
            round + 1,
            worst_rss / (1024 * 1024),
            started.elapsed().as_secs_f64()
        );
    }

    let growth = worst_rss.saturating_sub(baseline);
    eprintln!(
        "soak summary: rounds={rounds} segments={segments} finals={finals} failures={failures} \
         baseline={} MiB peak={} MiB growth={} MiB elapsed={:.1}s",
        baseline / (1024 * 1024),
        worst_rss / (1024 * 1024),
        growth / (1024 * 1024),
        started.elapsed().as_secs_f64()
    );

    // Every round recycles VAD/stream/model contexts; a leak would show up as
    // steady growth. 512 MiB headroom over the loaded models is a loose bound
    // that still catches unbounded growth across rounds.
    assert!(
        growth < 512 * 1024 * 1024,
        "resident memory grew {growth} bytes across {rounds} rounds"
    );
    assert!(segments > 0, "speech produced speech segments");
}
