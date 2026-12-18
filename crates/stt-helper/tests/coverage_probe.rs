//! Coverage / backlog probe over the real helper: stream a long WAV at
//! real-time pace and report speech coverage, inference time and queue depth.
//!
//! Gated on `MOX_WHISPER_MODEL` and `MOX_SPEECH_WAV`.

use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use mox_core::AudioFrame;
use mox_stt::WhisperEngine;

fn read_wav(path: &std::path::Path) -> Vec<f32> {
    let bytes = fs::read(path).expect("read wav");
    bytes[44..]
        .chunks_exact(2)
        .map(|p| i16::from_le_bytes([p[0], p[1]]) as f32 / 32_768.0)
        .collect()
}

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

#[test]
fn continuous_speech_coverage() {
    let (Some(model), Some(wav)) = (env_path("MOX_WHISPER_MODEL"), env_path("MOX_SPEECH_WAV"))
    else {
        eprintln!("skipping: set MOX_WHISPER_MODEL and MOX_SPEECH_WAV");
        return;
    };
    let samples = read_wav(&wav);
    let mut vad = mox_stt::SileroVad::new().expect("vad");
    let mut whisper = WhisperEngine::new();
    whisper.load_model(&model).expect("model");

    let updates: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
    let finals = Arc::new(AtomicU64::new(0));
    let infer_ns = Arc::new(AtomicU64::new(0));
    let final_audio_ns = Arc::new(AtomicU64::new(0));
    let last_partial = Arc::new(std::sync::Mutex::new(Duration::ZERO));

    // The stream is fed on this thread; inference is synchronous like the
    // helper, so the update timestamps show the backlog we are looking for.
    let mut stream = mox_core::pipeline::SpeechStream::new(Default::default());
    let started = Instant::now();
    let mut speech_frames = 0u64;
    let mut total_frames = 0u64;
    for (index, chunk) in samples.chunks(512).enumerate() {
        let at = Duration::from_secs_f64((index * 512) as f64 / 16_000.0);
        let frame = AudioFrame::new(chunk.to_vec(), mox_core::SampleRate::STT_INPUT, at);
        let decisions = vad.process(frame.samples()).expect("vad");
        total_frames += decisions.len() as u64;
        speech_frames += decisions.iter().filter(|d| d.in_speech).count() as u64;
        let pending = stream.push(&frame, &decisions);
        let queued_at = started.elapsed();
        for update in pending {
            updates.fetch_add(1, Ordering::Relaxed);
            let t = Instant::now();
            let kind = update.kind;
            let len = update.audio.len();
            let _ = whisper.transcribe(&update.audio, None);
            let dt = t.elapsed();
            infer_ns.fetch_add(dt.as_nanos() as u64, Ordering::Relaxed);
            if kind == mox_core::SpeechSegmentKind::Final {
                finals.fetch_add(1, Ordering::Relaxed);
                final_audio_ns.fetch_add((len as u64) * 1_000_000_000 / 16_000, Ordering::Relaxed);
            } else {
                *last_partial.lock().unwrap() = queued_at;
            }
        }
    }
    for update in stream.finish() {
        let t = Instant::now();
        let _ = whisper.transcribe(&update.audio, None);
        infer_ns.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        final_audio_ns.fetch_add(
            (update.audio.len() as u64) * 1_000_000_000 / 16_000,
            Ordering::Relaxed,
        );
        finals.fetch_add(1, Ordering::Relaxed);
    }
    let wall = started.elapsed();
    let audio = Duration::from_secs_f64(samples.len() as f64 / 16_000.0);
    let infer = Duration::from_nanos(infer_ns.load(Ordering::Relaxed));
    let final_audio = Duration::from_nanos(final_audio_ns.load(Ordering::Relaxed));
    eprintln!(
        "coverage: audio={:.1}s wall={:.1}s RTF(wall)={:.2} infer={:.1}s RTF(infer)={:.2} \
         speech_ratio={:.2} updates={} finals={} final_audio={:.1}s final_audio_ratio={:.2} \
         last_partial_at={:?}",
        audio.as_secs_f64(),
        wall.as_secs_f64(),
        wall.as_secs_f64() / audio.as_secs_f64(),
        infer.as_secs_f64(),
        infer.as_secs_f64() / audio.as_secs_f64(),
        speech_frames as f64 / total_frames.max(1) as f64,
        updates.load(Ordering::Relaxed),
        finals.load(Ordering::Relaxed),
        final_audio.as_secs_f64(),
        final_audio.as_secs_f64() / audio.as_secs_f64(),
        *last_partial.lock().unwrap(),
    );
}
