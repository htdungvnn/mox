//! Capture-level probe: does native capture deliver non-silent audio?
//!
//! Gated on `MOX_CAPTURE_WAV` (a WAV played during the probe). Reports peak
//! amplitude per capture source; asserts only that at least one source
//! delivers audio, so a headless or muted host fails visibly instead of
//! pretending to capture.

use std::{
    path::PathBuf,
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

use mox_core::{AudioFrame, AudioFrameSink, AudioSource};
use mox_platform_macos::{backend_for, start_capture};

#[derive(Default)]
struct PeakSink {
    peak_bits: Arc<AtomicU64>,
}

/// Keep the largest observed peak, without newer-than-MSRV atomics.
fn raise_peak(slot: &AtomicU64, peak: f32) {
    let mut current = slot.load(Ordering::Relaxed);
    while f32::from_bits(current as u32) < peak {
        match slot.compare_exchange_weak(
            current,
            peak.to_bits() as u64,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return,
            Err(actual) => current = actual,
        }
    }
}

impl AudioFrameSink for PeakSink {
    fn on_frame(&mut self, frame: AudioFrame) {
        let peak = frame
            .samples()
            .iter()
            .fold(0.0f32, |max, s| max.max(s.abs()));
        raise_peak(&self.peak_bits, peak);
    }
}

/// Replays captured audio through the runtime's exact front-end (resample to
/// 16 kHz, then Silero VAD) and counts speech frames.
struct VadSink {
    resampler: mox_platform_macos::LinearResampler,
    vad: mox_stt::SileroVad,
    speech_frames: Arc<AtomicU64>,
    peak_bits: Arc<AtomicU64>,
}

impl AudioFrameSink for VadSink {
    fn on_frame(&mut self, frame: AudioFrame) {
        let samples = if frame.sample_rate() == mox_core::SampleRate::STT_INPUT {
            frame.samples().to_vec()
        } else {
            self.resampler = mox_platform_macos::LinearResampler::new(
                frame.sample_rate(),
                mox_core::SampleRate::STT_INPUT,
            );
            self.resampler.process(frame.samples())
        };
        let peak = samples.iter().fold(0.0f32, |max, s| max.max(s.abs()));
        raise_peak(&self.peak_bits, peak);
        match self.vad.process(&samples) {
            Ok(frames) => {
                let speech = frames.iter().filter(|f| f.in_speech).count() as u64;
                self.speech_frames.fetch_add(speech, Ordering::Relaxed);
            }
            Err(error) => eprintln!("vad error: {error}"),
        }
    }
}

fn probe(source: AudioSource, wav: &PathBuf) -> f32 {
    let peak = Arc::new(AtomicU64::new(0));
    let sink = Box::new(PeakSink {
        peak_bits: Arc::clone(&peak),
    });
    let capture = match start_capture(backend_for(source), source, None, sink) {
        Ok(capture) => capture,
        Err(error) => {
            eprintln!("{source:?}: capture failed: {error}");
            return 0.0;
        }
    };
    let mut player = Command::new("afplay").arg(wav).spawn().expect("afplay");
    player.wait().ok();
    thread::sleep(Duration::from_millis(500));
    capture.stop().ok();
    f32::from_bits(peak.load(Ordering::Relaxed) as u32)
}

#[test]
fn capture_delivers_nonsilent_audio() {
    let Some(wav) = std::env::var_os("MOX_CAPTURE_WAV").map(PathBuf::from) else {
        eprintln!("skipping: set MOX_CAPTURE_WAV");
        return;
    };
    let system = probe(AudioSource::SystemAudio, &wav);
    let microphone = probe(AudioSource::Microphone, &wav);
    eprintln!("peak system={system:.4} microphone={microphone:.4}");
    assert!(
        system > 0.01 || microphone > 0.01,
        "no source delivered audio (system {system:.4}, microphone {microphone:.4})"
    );
}

#[test]
fn runtime_capture_produces_translated_subtitles_when_permitted() {
    let Some(wav) = std::env::var_os("MOX_CAPTURE_WAV").map(PathBuf::from) else {
        eprintln!("skipping: set MOX_CAPTURE_WAV");
        return;
    };
    let Some(root) = std::env::var_os("MOX_MODEL_DIR").map(PathBuf::from) else {
        eprintln!("skipping: set MOX_MODEL_DIR for the runtime capture test");
        return;
    };
    let mut runtime = mox_ui::Runtime::new()
        .with_bridge_port(0)
        .with_model_root(&root)
        .with_history(mox_core::HistoryStore::new(
            std::env::temp_dir().join(format!("mox-probe-history-{}", std::process::id())),
        ));
    runtime.start().expect("session");
    runtime.start_capture().expect("capture");
    let started = std::time::Instant::now();
    let mut player = Command::new("afplay").arg(&wav).spawn().expect("afplay");
    // Latency of the first Final, measured from playback start.
    let mut first_final = None;
    let deadline = started + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        let metrics = runtime.metrics();
        if metrics.finals > 0 {
            first_final = Some(started.elapsed());
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    player.wait().ok();
    runtime.stop();
    let metrics = runtime.metrics();
    let latency = runtime.latency();
    let history_dir =
        std::env::temp_dir().join(format!("mox-probe-history-{}", std::process::id()));
    let persisted: usize = mox_core::HistoryStore::new(&history_dir)
        .sessions()
        .map(|sessions| sessions.iter().map(|s| s.entries).sum())
        .unwrap_or(0);
    let rss_kb = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(0);
    eprintln!(
        "runtime: metrics={metrics:?} first_final={first_final:?} peak_rss={} MiB \
         final_p50={:?} final_p95={:?} persisted_entries={persisted}",
        rss_kb / 1024,
        latency.final_.summary().p50,
        latency.final_.summary().p95
    );
    assert!(metrics.partials > 0, "Instant subtitles are produced");
    assert!(metrics.finals > 0, "a Final subtitle is produced");
    assert_eq!(
        latency.final_.summary().count as u64,
        metrics.finals,
        "every published Final is recorded in the latency tracker"
    );
    assert!(persisted >= 1, "finalized entries are persisted to history");
    std::fs::remove_dir_all(&history_dir).ok();
}

#[test]
fn captured_system_audio_reaches_vad_as_speech() {
    let Some(wav) = std::env::var_os("MOX_CAPTURE_WAV").map(PathBuf::from) else {
        eprintln!("skipping: set MOX_CAPTURE_WAV");
        return;
    };
    let speech_frames = Arc::new(AtomicU64::new(0));
    let peak_bits = Arc::new(AtomicU64::new(0));
    let sink = Box::new(VadSink {
        resampler: mox_platform_macos::LinearResampler::new(
            mox_core::SampleRate::new(48_000),
            mox_core::SampleRate::STT_INPUT,
        ),
        vad: mox_stt::SileroVad::new().expect("vad"),
        speech_frames: Arc::clone(&speech_frames),
        peak_bits: Arc::clone(&peak_bits),
    });
    let Ok(capture) = start_capture(
        backend_for(AudioSource::SystemAudio),
        AudioSource::SystemAudio,
        None,
        sink,
    ) else {
        eprintln!("system audio capture unavailable");
        return;
    };
    let mut player = Command::new("afplay").arg(&wav).spawn().expect("afplay");
    player.wait().ok();
    thread::sleep(Duration::from_millis(800));
    capture.stop().ok();
    let speech = speech_frames.load(Ordering::Relaxed);
    let peak = f32::from_bits(peak_bits.load(Ordering::Relaxed) as u32);
    eprintln!("vad: peak={peak:.4} speech_frames={speech}");
    assert!(peak > 0.01, "captured audio is not silent");
    assert!(
        speech > 0,
        "Silero VAD must detect speech in captured speech"
    );
}
