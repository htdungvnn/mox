//! Deterministic probe of the speech stream over a real speech WAV (no
//! capture): Silero VAD -> SpeechStream, printing every update so a missing
//! Final is visible instead of silent.
//!
//! Gated on `MOX_SPEECH_WAV`.

use std::{fs, time::Duration};

use mox_core::{pipeline::SpeechStream, AudioFrame, SampleRate};
use mox_stt::SileroVad;

fn read_wav(path: &std::path::Path) -> Vec<f32> {
    let bytes = fs::read(path).expect("read wav");
    assert!(bytes.len() > 44, "wav too short");
    bytes[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32_768.0)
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
fn speech_wav_produces_a_final() {
    // Heavy real-model probe: opt in with MOX_RUN_HEAVY_TESTS=1.
    if std::env::var_os("MOX_RUN_HEAVY_TESTS").as_deref() != Some(std::ffi::OsStr::new("1")) {
        eprintln!("skipping: set MOX_RUN_HEAVY_TESTS=1 and MOX_SPEECH_WAV");
        return;
    }
    let Some(wav) = std::env::var_os("MOX_SPEECH_WAV").map(std::path::PathBuf::from) else {
        eprintln!("skipping: set MOX_SPEECH_WAV");
        return;
    };
    let samples = read_wav(&wav);
    let mut vad = SileroVad::new().expect("vad");
    let mut stream = SpeechStream::new(Default::default());
    let mut finals = 0;
    let mut partials = 0;
    for frame in frames(&samples, 512) {
        let decisions = vad.process(frame.samples()).expect("vad");
        for update in stream.push(&frame, &decisions) {
            eprintln!(
                "update {:?} seg={} speech={:?}..{:?} samples={}",
                update.kind,
                update.segment_id,
                update.speech_start,
                update.speech_end,
                update.audio.len()
            );
            match update.kind {
                mox_core::SpeechSegmentKind::Partial => partials += 1,
                mox_core::SpeechSegmentKind::Final => finals += 1,
            }
        }
    }
    for update in stream.finish() {
        eprintln!("flush {:?} seg={}", update.kind, update.segment_id);
        if update.kind == mox_core::SpeechSegmentKind::Final {
            finals += 1;
        }
    }
    eprintln!("summary: partials={partials} finals={finals}");
    assert!(partials > 0, "speech produces partials");
    assert!(finals > 0, "speech produces a final");
}
