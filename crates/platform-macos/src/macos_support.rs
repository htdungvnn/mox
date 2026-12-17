//! Safe wrappers over the macOS frameworks used by the capture backends.
//!
//! Only thin, documented C entry points are called; every `unsafe` block
//! states its invariant. No native pointer escapes this module.

use std::{ffi::c_void, ptr, time::Duration};

use mox_core::{
    audio::{AudioSource, SampleRate},
    AudioCaptureError,
};

use crate::{
    capture::CapturePermission,
    native::{device_info, BackendAvailability},
};

type OSStatus = i32;
type CFStringRef = *const c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct AudioObjectPropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

const SYSTEM_OBJECT: u32 = 1;
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
const SCOPE_INPUT: u32 = fourcc(b"inpt");
const ELEMENT_MAIN: u32 = 0;
const PROPERTY_DEFAULT_INPUT: u32 = fourcc(b"dIn ");
const PROPERTY_DEVICES: u32 = fourcc(b"dev#");
const PROPERTY_OBJECT_NAME: u32 = fourcc(b"lnam");
const PROPERTY_NOMINAL_RATE: u32 = fourcc(b"nsrt");
const PROPERTY_INPUT_STREAMS: u32 = fourcc(b"inpc");

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyData(
        object_id: u32,
        address: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        data_size: *mut u32,
        data: *mut c_void,
    ) -> OSStatus;

    fn AudioObjectHasProperty(object_id: u32, address: *const AudioObjectPropertyAddress) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringGetLength(string: CFStringRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(string: CFStringRef, buffer: *mut u8, size: isize, encoding: u32)
        -> bool;
    fn CFRelease(cf: *const c_void);
}

const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

/// Whether the process may capture system audio.
///
/// Screen recording permission is required by ScreenCaptureKit. When it is
/// undecided this triggers the macOS prompt at most once.
pub fn screen_capture_permission() -> CapturePermission {
    // SAFETY: both functions only read/request process-wide TCC state and take
    // no pointers.
    let granted = unsafe { CGPreflightScreenCaptureAccess() };
    if granted {
        return CapturePermission::Granted;
    }
    // SAFETY: see above; requesting shows the system prompt when undecided.
    let requested = unsafe { CGRequestScreenCaptureAccess() };
    if requested {
        CapturePermission::Granted
    } else {
        // Undecided, or declined in System Settings.
        CapturePermission::Pending
    }
}

/// Microphone permission state.
///
/// macOS has no public API to read TCC state ahead of time, so the prompt is
/// triggered by CoreAudio when the input unit starts. The UI stays honest and
/// reports that the answer is not known yet.
pub fn microphone_permission() -> CapturePermission {
    CapturePermission::Pending
}

fn property_address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        selector,
        scope,
        element: ELEMENT_MAIN,
    }
}

fn get_u32(object: u32, selector: u32, scope: u32) -> Option<u32> {
    let address = property_address(selector, scope);
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `address` is a valid struct, `size` matches `value`'s type, and
    // CoreAudio writes at most `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            ptr::null(),
            &mut size,
            (&mut value as *mut u32).cast(),
        )
    };
    (status == 0).then_some(value)
}

fn get_f64(object: u32, selector: u32, scope: u32) -> Option<f64> {
    let address = property_address(selector, scope);
    let mut value: f64 = 0.0;
    let mut size = std::mem::size_of::<f64>() as u32;
    // SAFETY: the property is documented as Float64 and `size` matches.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            ptr::null(),
            &mut size,
            (&mut value as *mut f64).cast(),
        )
    };
    (status == 0).then_some(value)
}

fn has_property(object: u32, selector: u32, scope: u32) -> bool {
    let address = property_address(selector, scope);
    // SAFETY: reads a boolean; no pointers retained.
    unsafe { AudioObjectHasProperty(object, &address) }
}

/// Raw device ids from the system object.
fn raw_device_ids() -> Vec<u32> {
    let address = property_address(PROPERTY_DEVICES, SCOPE_GLOBAL);
    let mut size: u32 = 0;
    // SAFETY: size-only query with null data is the documented pattern.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &address,
            0,
            ptr::null(),
            &mut size,
            ptr::null_mut(),
        )
    };
    if status != 0 || size == 0 {
        return Vec::new();
    }
    let mut ids = vec![0u32; size as usize / std::mem::size_of::<u32>()];
    // SAFETY: `ids` is exactly `size` bytes long.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &address,
            0,
            ptr::null(),
            &mut size,
            ids.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    ids
}

/// Default input device id.
pub fn default_input_device() -> Option<u32> {
    get_u32(SYSTEM_OBJECT, PROPERTY_DEFAULT_INPUT, SCOPE_GLOBAL).filter(|id| *id != 0)
}

/// All devices that expose at least one input stream.
///
/// Falls back to the default input device when the system hides the device
/// list (some hosts gate it behind privacy state) but still exposes a usable
/// default.
pub fn input_devices() -> Vec<mox_core::audio::AudioDeviceInfo> {
    let mut ids = raw_device_ids();
    let default = default_input_device();
    // The default device is always offered, even when the system hides it
    // from the device list, so `is_default` stays accurate and the UI can
    // never show a list with no default marked.
    if let Some(default) = default {
        if !ids.contains(&default) {
            ids.push(default);
        }
    }
    ids.into_iter()
        .filter(|id| has_property(*id, PROPERTY_INPUT_STREAMS, SCOPE_INPUT) || Some(*id) == default)
        .map(|id| {
            let name = device_name(id).unwrap_or_else(|| format!("Audio device {id}"));
            let rate = get_f64(id, PROPERTY_NOMINAL_RATE, SCOPE_GLOBAL)
                .filter(|rate| *rate > 0.0)
                .map(|rate| SampleRate::new(rate.round() as u32));
            device_info(
                id.to_string(),
                name,
                AudioSource::Microphone,
                rate,
                Some(id) == default,
            )
        })
        .collect()
}

fn device_name(device: u32) -> Option<String> {
    let address = property_address(PROPERTY_OBJECT_NAME, SCOPE_GLOBAL);
    let mut name: CFStringRef = ptr::null();
    let mut size = std::mem::size_of::<CFStringRef>() as u32;
    // SAFETY: CoreAudio returns an owned CFStringRef for this property.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &address,
            0,
            ptr::null(),
            &mut size,
            (&mut name as *mut CFStringRef).cast(),
        )
    };
    if status != 0 || name.is_null() {
        return None;
    }
    // SAFETY: `name` is a live CFString owned by us; copy it out then release.
    let text = unsafe { cf_string_to_string(name) };
    // SAFETY: we own exactly one reference from the GetPropertyData call.
    unsafe { CFRelease(name.cast()) };
    text
}

/// # Safety
/// `string` must be a valid, non-null `CFStringRef`.
unsafe fn cf_string_to_string(string: CFStringRef) -> Option<String> {
    let length = CFStringGetLength(string);
    let max = CFStringGetMaximumSizeForEncoding(length, CF_STRING_ENCODING_UTF8) + 1;
    if max <= 1 {
        return None;
    }
    let mut buffer = vec![0u8; max as usize];
    let ok = CFStringGetCString(string, buffer.as_mut_ptr(), max, CF_STRING_ENCODING_UTF8);
    if !ok {
        return None;
    }
    let nul = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
    String::from_utf8(buffer[..nul].to_vec()).ok()
}

/// Nominal sample rate of a device, falling back to 48 kHz.
pub fn device_sample_rate(device: Option<u32>) -> SampleRate {
    device
        .and_then(|id| get_f64(id, PROPERTY_NOMINAL_RATE, SCOPE_GLOBAL))
        .filter(|rate| *rate > 0.0)
        .map(|rate| SampleRate::new(rate.round() as u32))
        .unwrap_or_else(|| SampleRate::new(48_000))
}

/// ScreenCaptureKit availability. The crate enforces its minimum macOS
/// version at compile time, so a built binary can always link SCK.
pub fn screencapturekit_availability() -> BackendAvailability {
    BackendAvailability::Available
}

/// Convert a `CMTime`-style timestamp to a duration.
pub fn cm_time_to_duration(value: f64, timescale: f64) -> Duration {
    if timescale <= 0.0 || !value.is_finite() {
        return Duration::ZERO;
    }
    Duration::from_secs_f64((value / timescale).max(0.0))
}

/// Error used when a native callback slot was never installed.
pub fn missing_callback_error() -> AudioCaptureError {
    AudioCaptureError::Backend("capture callback was not installed".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fourcc_matches_os_constants() {
        // 'dIn ' is the documented selector for the default input device.
        assert_eq!(PROPERTY_DEFAULT_INPUT, 0x6449_6E20);
        assert_eq!(fourcc(b"glob"), 0x676C_6F62);
    }

    #[test]
    fn cm_time_converts_to_duration() {
        assert_eq!(cm_time_to_duration(1.5, 1.0), Duration::from_millis(1500));
        assert_eq!(
            cm_time_to_duration(480_000.0, 48_000.0),
            Duration::from_secs(10)
        );
        assert_eq!(cm_time_to_duration(1.0, 0.0), Duration::ZERO);
        assert_eq!(cm_time_to_duration(f64::NAN, 1.0), Duration::ZERO);
    }

    #[test]
    fn fallback_rate_is_sane() {
        let rate = device_sample_rate(None);
        assert!(rate.hz() >= 8_000);
    }
}
