//! macOS native integration surface.
//!
//! Phase 1 exposes platform metadata and the capture backend boundary.
//! ScreenCaptureKit / CoreAudio capture is implemented in Phase 2.

#![forbid(unsafe_code)]

use mox_core::{
    audio::{AudioDeviceInfo, AudioSource},
    AudioCapture, AudioCaptureError, AudioFrameSink,
};

/// Human-readable name of the platform backend.
pub fn platform_name() -> &'static str {
    "macOS"
}

/// Native APIs this backend is planned to use (SPEC §6.2).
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

/// Capture backend whose native implementation arrives in Phase 2.
///
/// It reports no devices and refuses to start rather than pretending to
/// capture. Its presence fixes the crate boundary now so the pipeline can be
/// wired against [`AudioCapture`] without churn later.
#[derive(Debug, Default)]
pub struct MacAudioCapture {
    running: bool,
}

impl MacAudioCapture {
    pub fn new() -> Self {
        Self { running: false }
    }

    pub fn api_for(&self, source: AudioSource) -> MacAudioApi {
        match source {
            AudioSource::SystemAudio => MacAudioApi::ScreenCaptureKit,
            AudioSource::Microphone => MacAudioApi::CoreAudio,
        }
    }
}

impl AudioCapture for MacAudioCapture {
    fn available_devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioCaptureError> {
        Ok(Vec::new())
    }

    fn start(
        &mut self,
        _source: AudioSource,
        _device: Option<&str>,
        _sink: Box<dyn AudioFrameSink>,
    ) -> Result<(), AudioCaptureError> {
        Err(AudioCaptureError::Backend(
            "native macOS audio capture is implemented in Phase 2".to_owned(),
        ))
    }

    fn stop(&mut self) -> Result<(), AudioCaptureError> {
        self.running = false;
        Ok(())
    }

    fn is_running(&self) -> bool {
        self.running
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
    fn capture_refuses_to_start_without_native_backend() {
        struct NoopSink;
        impl AudioFrameSink for NoopSink {
            fn on_frame(&mut self, _frame: mox_core::AudioFrame) {}
        }
        let mut capture = MacAudioCapture::new();
        assert!(capture
            .start(AudioSource::SystemAudio, None, Box::new(NoopSink))
            .is_err());
        assert!(!capture.is_running());
        assert!(capture.stop().is_ok());
    }
}
