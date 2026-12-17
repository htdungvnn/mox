//! System-audio capture through ScreenCaptureKit.
//!
//! Captures the mixed system output (what the browser is playing) of the main
//! display's audio stream. Per-application capture is a future capability
//! (SPEC §6.5); when several apps play audio at once, all of them are mixed.
//!
//! The SCK callback runs on a dispatch queue owned by the framework. It only
//! decodes, interleaves, and forwards to the non-blocking pipeline callback.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use mox_core::{
    audio::{AudioDeviceInfo, AudioSource, SampleRate},
    AudioCaptureError,
};
use screencapturekit::{
    cm::CMSampleBuffer,
    prelude::*,
    stream::{configuration::SCStreamConfiguration, content_filter::SCContentFilter},
};

use crate::{
    capture::{CapturePermission, CapturedBuffer, NativeAudioBackend},
    dsp::PcmFormat,
    macos_support::{
        cm_time_to_duration, missing_callback_error, screen_capture_permission,
        screencapturekit_availability,
    },
    native::{captured_from_channels, BackendAvailability, CallbackSlot},
};

/// Preferred capture sample rate; the pipeline resamples to 16 kHz.
const CAPTURE_SAMPLE_RATE: u32 = 48_000;
const CAPTURE_CHANNELS: i32 = 2;

/// SCK output handler forwarding audio buffers into the pipeline.
struct AudioHandler {
    callback: Arc<CallbackSlot<Box<dyn FnMut(CapturedBuffer) + Send>>>,
    sample_rate: SampleRate,
}

impl AudioHandler {
    fn handle(&self, sample: &CMSampleBuffer) {
        let Ok(list) = sample.audio_buffer_list() else {
            return;
        };
        let channels: Vec<&[u8]> = list.iter().map(|buffer| buffer.data()).collect();
        if channels.iter().all(|data| data.is_empty()) {
            return;
        }
        // SCK delivers float32 audio. Timestamps come from the presentation
        // time when available; the pipeline falls back to wall clock.
        let time = sample.presentation_timestamp();
        let timestamp = cm_time_to_duration(time.value as f64, f64::from(time.timescale));
        let buffer = captured_from_channels(&channels, PcmFormat::F32, self.sample_rate, timestamp);
        self.callback.call(buffer);
    }
}

impl SCStreamOutputTrait for AudioHandler {
    fn did_output_sample_buffer(&self, sample: CMSampleBuffer, of_type: SCStreamOutputType) {
        if of_type == SCStreamOutputType::Audio {
            self.handle(&sample);
        }
    }
}

/// ScreenCaptureKit system-audio backend.
pub struct SystemAudioBackend {
    stream: Option<SCStream>,
    callback: Arc<CallbackSlot<Box<dyn FnMut(CapturedBuffer) + Send>>>,
    running: Arc<AtomicBool>,
    sample_rate: SampleRate,
}

impl std::fmt::Debug for SystemAudioBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemAudioBackend")
            .field("running", &self.running.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl Default for SystemAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemAudioBackend {
    pub fn new() -> Self {
        Self {
            stream: None,
            callback: Arc::new(CallbackSlot::new()),
            running: Arc::new(AtomicBool::new(false)),
            sample_rate: SampleRate::new(CAPTURE_SAMPLE_RATE),
        }
    }

    pub fn availability(&self) -> BackendAvailability {
        screencapturekit_availability()
    }
}

impl NativeAudioBackend for SystemAudioBackend {
    fn source(&self) -> AudioSource {
        AudioSource::SystemAudio
    }

    fn permission(&self) -> CapturePermission {
        screen_capture_permission()
    }

    fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioCaptureError> {
        // System audio is not per-device: it is the mixed output of the
        // process's audio session. The only "device" is the system mix.
        Ok(vec![AudioDeviceInfo {
            id: "system-output".to_owned(),
            name: "System Audio Output".to_owned(),
            source: AudioSource::SystemAudio,
            sample_rate: Some(self.sample_rate),
            is_default: true,
        }])
    }

    fn start(
        &mut self,
        _device: Option<&str>,
        callback: Box<dyn FnMut(CapturedBuffer) + Send>,
    ) -> Result<(), AudioCaptureError> {
        if self.stream.is_some() {
            return Err(AudioCaptureError::AlreadyRunning);
        }
        if !self.availability().is_available() {
            return Err(crate::native::unavailable_error(self.availability()));
        }
        self.callback.set(callback);

        let content = SCShareableContent::get()
            .map_err(|error| AudioCaptureError::Backend(format!("SCShareableContent: {error}")))?;
        let display =
            content.displays().into_iter().next().ok_or_else(|| {
                AudioCaptureError::DeviceUnavailable("no display found".to_owned())
            })?;
        let filter = SCContentFilter::create()
            .with_display(&display)
            .with_excluding_windows(&[])
            .build()
            .map_err(|error| AudioCaptureError::Backend(format!("content filter: {error}")))?;

        let mut configuration = SCStreamConfiguration::new()
            .with_width(2)
            .with_height(2)
            .with_shows_cursor(false)
            .with_captures_audio(true)
            .with_sample_rate(CAPTURE_SAMPLE_RATE as i32)
            .with_channel_count(CAPTURE_CHANNELS);
        // Do not capture mox's own output (e.g. TTS) to avoid feedback.
        configuration.set_excludes_current_process_audio(true);

        let mut stream = SCStream::new(&filter, &configuration)
            .map_err(|error| AudioCaptureError::Backend(format!("stream: {error}")))?;
        let handler = AudioHandler {
            callback: Arc::clone(&self.callback),
            sample_rate: self.sample_rate,
        };
        stream
            .add_output_handler(handler, SCStreamOutputType::Audio)
            .map_err(|error| AudioCaptureError::Backend(format!("output handler: {error}")))?;
        stream
            .start_capture()
            .map_err(|error| AudioCaptureError::Backend(format!("start capture: {error}")))?;

        self.stream = Some(stream);
        self.running.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioCaptureError> {
        self.running.store(false, Ordering::SeqCst);
        if let Some(stream) = self.stream.take() {
            stream
                .stop_capture()
                .map_err(|error| AudioCaptureError::Backend(format!("stop capture: {error}")))?;
        }
        // Drop the callback so the pipeline's sender is released.
        self.callback.take();
        Ok(())
    }
}

impl Drop for SystemAudioBackend {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

// Keep `missing_callback_error` referenced: it documents the failure mode for
// backends that start without installing a callback.
#[allow(dead_code)]
fn callback_guard(
    slot: &CallbackSlot<Box<dyn FnMut(CapturedBuffer) + Send>>,
) -> Result<(), AudioCaptureError> {
    if slot.take().is_some() {
        Ok(())
    } else {
        Err(missing_callback_error())
    }
}
