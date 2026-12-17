//! macOS native integration surface.
//!
//! - [`dsp`]: pure-Rust decoding, down-mixing, resampling, bounded pipes.
//! - [`capture`]: capture pipeline, lifecycle, and the backend trait.
//! - [`native`]: backend selection per source.
//! - [`system_audio`]: ScreenCaptureKit system-audio capture.
//! - [`microphone`]: CoreAudio input capture.
//!
//! Platform-specific code (Objective-C/C frameworks) is confined to this crate.

// FFI against Apple frameworks intrinsically requires `unsafe`; the workspace
// warns on it, which `-D warnings` in CI would otherwise turn into an error.
#![allow(unsafe_code)]

use mox_core::{
    audio::{AudioDeviceInfo, AudioSource},
    AudioCapture, AudioCaptureError, AudioFrameSink,
};

pub mod capture;
pub mod dsp;
pub mod native;

#[cfg(target_os = "macos")]
pub mod macos_support;
#[cfg(target_os = "macos")]
pub mod microphone;
#[cfg(target_os = "macos")]
pub mod system_audio;
pub use capture::{
    start_capture, ActiveCapture, CapturePermission, CapturePipeline, CapturedBuffer,
    NativeAudioBackend,
};
pub use dsp::{
    bounded_audio_pipe, decode_pcm, downmix_to_mono, BoundedAudioReceiver, BoundedAudioSender,
    CaptureStats, CaptureStatsSnapshot, LinearResampler, PcmFormat,
};
pub use native::{availability, backend_for, BackendAvailability};

/// Human-readable name of the platform backend.
pub fn platform_name() -> &'static str {
    "macOS"
}

/// Native APIs this backend uses (SPEC §6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacAudioApi {
    /// ScreenCaptureKit audio stream for system audio.
    ScreenCaptureKit,
    /// CoreAudio input units for the microphone.
    CoreAudio,
}

impl MacAudioApi {
    pub fn name(self) -> &'static str {
        match self {
            MacAudioApi::ScreenCaptureKit => "ScreenCaptureKit",
            MacAudioApi::CoreAudio => "CoreAudio",
        }
    }
}

/// [`AudioCapture`] implementation that owns the native capture lifecycle.
///
/// Frames are delivered to the sink on a dedicated worker thread; the audio
/// callback only does cheap DSP and a bounded, non-blocking send.
#[derive(Debug, Default)]
pub struct MacAudioCapture {
    active: Option<ActiveCapture>,
    source: Option<AudioSource>,
}

impl MacAudioCapture {
    pub fn new() -> Self {
        Self {
            active: None,
            source: None,
        }
    }

    pub fn api_for(&self, source: AudioSource) -> MacAudioApi {
        match source {
            AudioSource::SystemAudio => MacAudioApi::ScreenCaptureKit,
            AudioSource::Microphone => MacAudioApi::CoreAudio,
        }
    }

    /// Availability of the native backend for `source`.
    pub fn availability(&self, source: AudioSource) -> BackendAvailability {
        availability(source)
    }

    /// Latest capture counters, when a capture is running.
    pub fn stats(&self) -> Option<CaptureStatsSnapshot> {
        self.active.as_ref().map(ActiveCapture::stats)
    }

    /// Devices for a specific source, regardless of what is running.
    pub fn devices_for(
        &self,
        source: AudioSource,
    ) -> Result<Vec<AudioDeviceInfo>, AudioCaptureError> {
        backend_for(source).devices()
    }

    /// Permission state for `source` without starting capture.
    pub fn permission(&self, source: AudioSource) -> CapturePermission {
        let backend = backend_for(source);
        backend.permission()
    }
}

impl AudioCapture for MacAudioCapture {
    fn available_devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioCaptureError> {
        let source = self.source.unwrap_or_default();
        backend_for(source).devices()
    }

    fn start(
        &mut self,
        source: AudioSource,
        device: Option<&str>,
        sink: Box<dyn AudioFrameSink>,
    ) -> Result<(), AudioCaptureError> {
        if self.active.is_some() {
            return Err(AudioCaptureError::AlreadyRunning);
        }
        let backend = backend_for(source);
        let active = start_capture(backend, source, device, sink)?;
        self.source = Some(source);
        self.active = Some(active);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioCaptureError> {
        if let Some(active) = self.active.take() {
            active.stop()?;
        }
        Ok(())
    }

    fn is_running(&self) -> bool {
        self.active.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_maps_sources_to_native_apis() {
        let capture = MacAudioCapture::new();
        assert_eq!(
            capture.api_for(AudioSource::SystemAudio),
            MacAudioApi::ScreenCaptureKit
        );
        assert_eq!(
            capture.api_for(AudioSource::Microphone),
            MacAudioApi::CoreAudio
        );
    }

    #[test]
    fn idle_capture_is_not_running_and_stop_is_idempotent() {
        let mut capture = MacAudioCapture::new();
        assert!(!capture.is_running());
        assert!(capture.stop().is_ok());
        assert!(!capture.is_running());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn devices_are_enumerated_without_starting_capture() {
        // System audio is always describable; the microphone list may be empty
        // on machines without input devices, but must not error.
        let capture = MacAudioCapture::new();
        let devices = capture.available_devices().expect("device enumeration");
        assert!(devices.iter().all(|device| !device.name.is_empty()));
    }
}
