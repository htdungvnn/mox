//! Manual probe: starts real audio capture for a few seconds and reports
//! what actually happened. Run with:
//!
//! ```sh
//! cargo run -p mox-platform-macos --example capture_probe -- [system|mic]
//! ```
//!
//! This is a diagnostic tool, not a test: it never asserts that audio was
//! captured, it only prints the observed frames.

use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use mox_core::{audio::AudioSource, AudioCapture, AudioFrame, AudioFrameSink};
use mox_platform_macos::MacAudioCapture;

struct Probe(mpsc::Sender<AudioFrame>);

impl AudioFrameSink for Probe {
    fn on_frame(&mut self, frame: AudioFrame) {
        let _ = self.0.send(frame);
    }
}

fn main() {
    let source = match std::env::args().nth(1).as_deref() {
        Some("mic") => AudioSource::Microphone,
        _ => AudioSource::SystemAudio,
    };
    let mut capture = MacAudioCapture::new();
    println!("source: {source:?}");
    println!("availability: {:?}", capture.availability(source));
    println!("permission: {:?}", capture.permission(source));
    println!("devices: {:?}", capture.devices_for(source));

    let (tx, rx) = mpsc::channel();
    match capture.start(source, None, Box::new(Probe(tx))) {
        Ok(()) => println!("capture started"),
        Err(error) => {
            println!("capture refused honestly: {error}");
            return;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut frames = 0usize;
    let mut samples = 0usize;
    let mut peak = 0f32;
    while Instant::now() < deadline {
        if let Ok(frame) = rx.recv_timeout(Duration::from_millis(250)) {
            frames += 1;
            samples += frame.len();
            peak = peak.max(frame.rms());
        }
    }
    let _ = capture.stop();
    println!("frames={frames} samples={samples} peak_rms={peak:.4}");
    if frames == 0 {
        println!("no audio frames arrived (silence, or permission not granted)");
    }
}
