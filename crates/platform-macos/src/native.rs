//! Native capture backends.
//!
//! - System audio: ScreenCaptureKit audio stream.
//! - Microphone: CoreAudio input unit.
//!
//! Both backends convert native buffers into [`CapturedBuffer`] and hand them
//! to the pipeline callback, which is non-blocking. On a non-macOS host (or a
//! macOS version without the frameworks) the backends refuse to start rather
//! than pretending to capture.

/// Callback the native audio thread invokes for every captured buffer.
///
/// Must return quickly: it runs on an OS-owned real-time thread.
pub type BufferCallback = Box<dyn FnMut(super::capture::CapturedBuffer) + Send>;

use mox_core::{
    audio::{AudioDeviceInfo, AudioSource, SampleRate},
    AudioCaptureError,
};

use crate::{
    capture::{CapturedBuffer, NativeAudioBackend},
    dsp::PcmFormat,
};

/// Honest availability of a backend on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendAvailability {
    /// Native frameworks are linked and the OS version supports capture.
    Available,
    /// The OS is too old for the API.
    UnsupportedOs,
    /// Built for a different platform.
    WrongPlatform,
}

impl BackendAvailability {
    pub fn is_available(self) -> bool {
        matches!(self, BackendAvailability::Available)
    }

    pub fn describe(self) -> &'static str {
        match self {
            BackendAvailability::Available => "available",
            BackendAvailability::UnsupportedOs => "requires a newer macOS version",
            BackendAvailability::WrongPlatform => "only available on macOS",
        }
    }
}

/// Construct the backend for `source`.
pub fn backend_for(source: AudioSource) -> Box<dyn NativeAudioBackend> {
    match source {
        AudioSource::SystemAudio => Box::new(crate::system_audio::SystemAudioBackend::new()),
        AudioSource::Microphone => Box::new(crate::microphone::MicrophoneBackend::new()),
    }
}

/// Availability of the native capture stack for `source`.
pub fn availability(source: AudioSource) -> BackendAvailability {
    match source {
        AudioSource::SystemAudio => crate::system_audio::SystemAudioBackend::new().availability(),
        AudioSource::Microphone => crate::microphone::MicrophoneBackend::new().availability(),
    }
}

/// Convert per-channel native buffers into interleaved `f32` samples.
///
/// ScreenCaptureKit delivers one buffer per channel for float formats, while
/// CoreAudio may deliver a single interleaved buffer. Returns the samples and
/// the channel count.
pub fn interleave_buffers(channels: &[&[u8]], format: PcmFormat) -> (Vec<f32>, usize) {
    use crate::dsp::decode_pcm;
    if channels.is_empty() {
        return (Vec::new(), 1);
    }
    if channels.len() == 1 {
        // One buffer: treated as already interleaved.
        return (decode_pcm(channels[0], format), 1);
    }
    // Several buffers: each holds one channel's samples.
    let decoded: Vec<Vec<f32>> = channels
        .iter()
        .map(|bytes| decode_pcm(bytes, format))
        .collect();
    let frames = decoded.iter().map(Vec::len).min().unwrap_or(0);
    let mut interleaved = Vec::with_capacity(frames * decoded.len());
    for frame in 0..frames {
        for channel in &decoded {
            interleaved.push(channel[frame]);
        }
    }
    (interleaved, decoded.len())
}

/// Build device metadata with a stable string id.
pub fn device_info(
    id: impl Into<String>,
    name: impl Into<String>,
    source: AudioSource,
    sample_rate: Option<SampleRate>,
    is_default: bool,
) -> AudioDeviceInfo {
    AudioDeviceInfo {
        id: id.into(),
        name: name.into(),
        source,
        sample_rate,
        is_default,
    }
}

/// Holds the pipeline callback between `start` and `stop` so an OS-owned
/// thread can invoke it without borrowing the backend.
pub(crate) struct CallbackSlot<T> {
    inner: std::sync::Mutex<Option<T>>,
}

impl<T> CallbackSlot<T> {
    pub(crate) fn new() -> Self {
        Self {
            inner: std::sync::Mutex::new(None),
        }
    }

    pub(crate) fn set(&self, value: T) {
        *crate::capture::lock(&self.inner) = Some(value);
    }

    pub(crate) fn take(&self) -> Option<T> {
        crate::capture::lock(&self.inner).take()
    }

    /// Invoke the stored callback, if any.
    pub(crate) fn call(&self, buffer: CapturedBuffer)
    where
        T: FnMut(CapturedBuffer),
    {
        let mut slot = crate::capture::lock(&self.inner);
        if let Some(callback) = slot.as_mut() {
            callback(buffer);
        }
    }
}

impl<T> Default for CallbackSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> std::fmt::Debug for CallbackSlot<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CallbackSlot(..)")
    }
}

/// Assemble a [`CapturedBuffer`] from per-channel byte slices.
pub(crate) fn captured_from_channels(
    channels: &[&[u8]],
    format: PcmFormat,
    sample_rate: SampleRate,
    timestamp: std::time::Duration,
) -> CapturedBuffer {
    let (samples, channel_count) = interleave_buffers(channels, format);
    CapturedBuffer {
        samples,
        channels: channel_count,
        sample_rate,
        timestamp,
        format,
    }
}

/// Error used when a backend is unavailable on this build.
pub(crate) fn unavailable_error(availability: BackendAvailability) -> AudioCaptureError {
    AudioCaptureError::Backend(format!(
        "native audio capture is not available: {}",
        availability.describe()
    ))
}

/// Fallback backends for non-macOS hosts: they report the platform
/// limitation and refuse to start rather than pretending to capture.
#[cfg(not(target_os = "macos"))]
mod unsupported {

    use mox_core::{
        audio::{AudioDeviceInfo, AudioSource},
        AudioCaptureError,
    };

    use crate::{
        capture::{CapturedBuffer, NativeAudioBackend},
        native::{BackendAvailability, CallbackSlot},
    };

    pub struct UnsupportedBackend {
        source: AudioSource,
    }

    impl UnsupportedBackend {
        pub fn new(source: AudioSource) -> Self {
            Self { source }
        }

        pub fn availability(&self) -> BackendAvailability {
            BackendAvailability::WrongPlatform
        }
    }

    impl NativeAudioBackend for UnsupportedBackend {
        fn source(&self) -> AudioSource {
            self.source
        }

        fn permission(&self) -> CapturePermission {
            CapturePermission::Denied
        }

        fn devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioCaptureError> {
            Ok(Vec::new())
        }

        fn start(
            &mut self,
            _device: Option<&str>,
            callback: Box<dyn FnMut(CapturedBuffer) + Send>,
        ) -> Result<(), AudioCaptureError> {
            // Keep the callback type in the signature honest without using it.
            let _slot: CallbackSlot<Box<dyn FnMut(CapturedBuffer) + Send>> = CallbackSlot::new();
            drop(callback);
            Err(crate::native::unavailable_error(self.availability()))
        }

        fn stop(&mut self) -> Result<(), AudioCaptureError> {
            Ok(())
        }
    }

    /// System-audio backend on non-macOS hosts.
    pub mod system_audio {
        pub type SystemAudioBackend = super::UnsupportedBackend;

        impl SystemAudioBackend {
            pub fn new() -> Self {
                Self::new(mox_core::audio::AudioSource::SystemAudio)
            }
        }
    }
    /// Microphone backend on non-macOS hosts.
    pub mod microphone {
        pub type MicrophoneBackend = super::UnsupportedBackend;

        impl MicrophoneBackend {
            pub fn new() -> Self {
                Self::new(mox_core::audio::AudioSource::Microphone)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaves_per_channel_buffers() {
        let mut left = Vec::new();
        let mut right = Vec::new();
        for value in [0.0f32, 1.0, 0.5] {
            left.extend_from_slice(&value.to_le_bytes());
            right.extend_from_slice(&(-value).to_le_bytes());
        }
        let (samples, channels) = interleave_buffers(&[&left, &right], PcmFormat::F32);
        assert_eq!(channels, 2);
        assert_eq!(samples, vec![0.0, 0.0, 1.0, -1.0, 0.5, -0.5]);
    }

    #[test]
    fn single_buffer_is_passed_through() {
        let bytes: Vec<u8> = [0.25f32, -0.25]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let (samples, channels) = interleave_buffers(&[&bytes], PcmFormat::F32);
        assert_eq!(channels, 1);
        assert_eq!(samples, vec![0.25, -0.25]);
    }

    #[test]
    fn empty_input_is_empty() {
        assert_eq!(interleave_buffers(&[], PcmFormat::F32), (Vec::new(), 1));
    }
}
