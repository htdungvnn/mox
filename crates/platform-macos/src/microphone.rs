//! Microphone capture through a CoreAudio input audio unit.
//!
//! The input unit is configured for 32-bit float, non-interleaved mono at the
//! device's native rate. The render callback only converts and forwards to the
//! non-blocking pipeline callback; it never allocates unbounded memory or runs
//! inference.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use coreaudio::audio_unit::{
    audio_format::LinearPcmFlags,
    macos_helpers::{audio_unit_from_device_id, get_default_device_id},
    render_callback::{self, data},
    AudioUnit, Element, SampleFormat, Scope, StreamFormat,
};
use mox_core::{
    audio::{AudioDeviceInfo, AudioSource},
    AudioCaptureError,
};

use crate::{
    capture::{CapturePermission, CapturedBuffer, NativeAudioBackend},
    dsp::PcmFormat,
    macos_support::{
        default_input_device, device_sample_rate, input_devices, microphone_permission,
    },
    native::{BackendAvailability, CallbackSlot},
};

type Sample = f32;

/// Microphone backend.
pub struct MicrophoneBackend {
    unit: Option<AudioUnit>,
    callback: Arc<CallbackSlot<Box<dyn FnMut(CapturedBuffer) + Send>>>,
    running: Arc<AtomicBool>,
}

impl std::fmt::Debug for MicrophoneBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicrophoneBackend")
            .field("running", &self.running.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl Default for MicrophoneBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MicrophoneBackend {
    pub fn new() -> Self {
        Self {
            unit: None,
            callback: Arc::new(CallbackSlot::new()),
            running: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn availability(&self) -> BackendAvailability {
        BackendAvailability::Available
    }
}

fn parse_device_id(device: Option<&str>) -> Option<u32> {
    device.and_then(|raw| raw.parse::<u32>().ok())
}

impl NativeAudioBackend for MicrophoneBackend {
    fn source(&self) -> AudioSource {
        AudioSource::Microphone
    }

    fn permission(&self) -> CapturePermission {
        microphone_permission()
    }

    fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioCaptureError> {
        Ok(input_devices())
    }

    fn start(
        &mut self,
        device: Option<&str>,
        callback: Box<dyn FnMut(CapturedBuffer) + Send>,
    ) -> Result<(), AudioCaptureError> {
        if self.unit.is_some() {
            return Err(AudioCaptureError::AlreadyRunning);
        }
        let device_id = parse_device_id(device)
            .or_else(default_input_device)
            .or_else(|| get_default_device_id(true))
            .ok_or_else(|| {
                AudioCaptureError::DeviceUnavailable("no default microphone".to_owned())
            })?;

        self.callback.set(callback);
        let mut unit = audio_unit_from_device_id(device_id, true).map_err(|error| {
            // A denied TCC prompt surfaces here as an OS error.
            AudioCaptureError::Backend(format!("input audio unit: {error}"))
        })?;

        let stream_format = StreamFormat {
            sample_rate: f64::from(device_sample_rate(Some(device_id)).hz()),
            sample_format: SampleFormat::F32,
            flags: LinearPcmFlags::IS_FLOAT
                | LinearPcmFlags::IS_PACKED
                | LinearPcmFlags::IS_NON_INTERLEAVED,
            channels: 1,
        };
        let asbd = stream_format.to_asbd();
        unit.set_property(
            8, // kAudioUnitProperty_StreamFormat
            Scope::Output,
            Element::Input,
            Some(&asbd),
        )
        .map_err(|error| AudioCaptureError::Backend(format!("stream format: {error}")))?;

        let callback_slot = Arc::clone(&self.callback);
        let sample_rate = device_sample_rate(Some(device_id));
        let started = Instant::now();
        unit.set_input_callback(
            move |args: render_callback::Args<data::NonInterleaved<Sample>>| {
                let render_callback::Args { mut data, .. } = args;
                // Non-interleaved mono: one channel slice.
                let Some(channel) = data.channels_mut().next() else {
                    return Ok(());
                };
                let samples: Vec<f32> = channel.iter().copied().collect();
                let timestamp = started.elapsed();
                callback_slot.call(CapturedBuffer {
                    samples,
                    channels: 1,
                    sample_rate,
                    timestamp: timestamp.max(Duration::ZERO),
                    format: PcmFormat::F32,
                });
                Ok(())
            },
        )
        .map_err(|error| AudioCaptureError::Backend(format!("input callback: {error}")))?;

        unit.start()
            .map_err(|error| AudioCaptureError::Backend(format!("start input: {error}")))?;

        self.unit = Some(unit);
        self.running.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), AudioCaptureError> {
        self.running.store(false, Ordering::SeqCst);
        if let Some(mut unit) = self.unit.take() {
            unit.stop()
                .map_err(|error| AudioCaptureError::Backend(format!("stop input: {error}")))?;
        }
        self.callback.take();
        Ok(())
    }
}

impl Drop for MicrophoneBackend {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
