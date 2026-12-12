//! Fan Control: read-only fan and temperature monitoring.
//!
//! Manual RPM control is intentionally NOT implemented. Per the product
//! safety rules it is hardware-gated: it may only be introduced after
//! verified testing on the specific hardware family, and a process-exit
//! handler alone is not a sufficient failsafe. Mox therefore never writes to
//! the SMC; macOS always manages fan speed.

use std::time::Duration;

use super::{MoxError, Result};

/// Poll interval recommended for live fan monitoring.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, serde::Serialize)]
pub struct FanInfo {
    pub index: usize,
    pub label: String,
    pub rpm: f64,
    pub min_rpm: f64,
    pub max_rpm: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TempInfo {
    pub key: String,
    pub label: String,
    pub celsius: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum FanMode {
    Auto,
    Forced,
    Unknown,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct FanStatus {
    pub source: String,
    pub fans: Vec<FanInfo>,
    pub temps: Vec<TempInfo>,
    pub mode: FanMode,
}

/// Manual fan control is disabled for safety (hardware-gated enhancement).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MANUAL_CONTROL_SUPPORTED: bool = false;

/// SMC value decoders. Pure functions so they are testable on any platform;
/// the macOS SMC reader is their production caller.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub mod decode {
    /// `fpe2`: big-endian fixed point with 2 fractional bits (fan RPM).
    pub fn fpe2(bytes: &[u8]) -> f64 {
        let mut raw = 0u64;
        for byte in bytes {
            raw = (raw << 8) | u64::from(*byte);
        }
        raw as f64 / 4.0
    }

    /// `sp78`: signed 8.8 fixed point (temperature).
    pub fn sp78(bytes: &[u8]) -> f64 {
        match bytes {
            [a, b, ..] => f64::from(i16::from_be_bytes([*a, *b])) / 256.0,
            [a] => f64::from(*a as i8),
            _ => 0.0,
        }
    }

    /// `ui8`: single unsigned byte.
    pub fn ui8(bytes: &[u8]) -> u32 {
        bytes.first().copied().map(u32::from).unwrap_or(0)
    }

    /// Four-character code to string, e.g. `'fpe2'`.
    pub fn fourcc(code: u32) -> String {
        code.to_be_bytes()
            .iter()
            .map(|b| {
                if b.is_ascii_graphic() {
                    *b as char
                } else {
                    ' '
                }
            })
            .collect()
    }

    /// `ch8*`: NUL-terminated ASCII string (fan identifiers).
    pub fn chars(bytes: &[u8]) -> String {
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).trim().to_string()
    }
}

/// Common proximity/heatsink temperature sensors. Missing sensors are simply
/// omitted from the report — SMC layouts differ between Mac models.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const TEMPERATURE_SENSORS: [(&str, &str); 5] = [
    ("TC0P", "CPU proximity"),
    ("TC0H", "CPU heatsink"),
    ("TG0P", "GPU proximity"),
    ("Tm0P", "Memory controller"),
    ("Ts0S", "Palm rest"),
];

/// Read the current fan and temperature status.
pub fn read_status() -> Result<FanStatus> {
    #[cfg(target_os = "macos")]
    {
        crate::macos::smc::read_status()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(MoxError::UnsupportedPlatform(std::env::consts::OS.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn fpe2_decodes_rpm() {
        // 0x0FA0 = 4000 -> 4000/4 = 1000.0 RPM
        assert_eq!(decode::fpe2(&[0x0F, 0xA0]), 1000.0);
        assert_eq!(decode::fpe2(&[0x00, 0x08]), 2.0);
        assert_eq!(decode::fpe2(&[]), 0.0);
    }

    #[test]
    fn sp78_decodes_temperature() {
        // 0x19 0x40 = 6464 -> 25.25 C
        assert_eq!(decode::sp78(&[0x19, 0x40]), 25.25);
        // negative: 0xFF 0x00 = -1.0
        assert_eq!(decode::sp78(&[0xFF, 0x00]), -1.0);
        // 45.5 C = 0x2D 0x80
        assert_eq!(decode::sp78(&[0x2D, 0x80]), 45.5);
    }

    #[test]
    fn fourcc_and_chars() {
        assert_eq!(decode::fourcc(u32::from_be_bytes(*b"fpe2")), "fpe2");
        assert_eq!(decode::chars(b"iMac\0padding"), "iMac");
        assert_eq!(decode::ui8(&[7]), 7);
    }
}
