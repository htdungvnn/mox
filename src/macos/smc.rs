//! Read-only access to the Apple System Management Controller (SMC).
//!
//! This module implements the classic AppleSMC user-client protocol through
//! IOKit, strictly for **reading**: fan speeds, limits and temperature
//! sensors. It follows the public, widely documented interface (selector 2,
//! command byte 5 = read bytes, 9 = read key info) as used by the open-source
//! `smc-command` tool. No write command is ever issued: fan speed is always
//! managed by macOS.

use std::ffi::{c_char, c_void, CString};

use crate::core::fan::{self, decode, FanInfo, FanMode, FanStatus, TempInfo};
use crate::core::{MoxError, Result};

const KERNEL_INDEX_SMC: u32 = 2;
const SMC_CMD_READ_BYTES: u8 = 5;
const SMC_CMD_READ_KEYINFO: u8 = 9;
const K_IO_RETURN_SUCCESS: i32 = 0;
const MAX_FANS: usize = 12;

type IoService = u32;
type IoConnect = u32;
type KernReturn = i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct SmcVersion {
    major: u8,
    minor: u8,
    build: u8,
    reserved: u8,
    release: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SmcPLimitData {
    version: u16,
    length: u16,
    cpu_plimit: u32,
    gpu_plimit: u32,
    mem_plimit: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SmcKeyInfoData {
    data_size: u32,
    data_type: u32,
    data_attributes: u8,
}

/// Mirrors the kernel's `SMCParamStruct` (80 bytes, 4-byte aligned).
#[repr(C)]
struct SmcParamStruct {
    key: u32,
    vers: SmcVersion,
    plimit: SmcPLimitData,
    key_info: SmcKeyInfoData,
    result: u8,
    status: u8,
    data8: u8,
    data32: u32,
    bytes: [u8; 32],
}

impl SmcParamStruct {
    fn zeroed() -> Self {
        // SAFETY: all-zero bytes are a valid representation of this POD struct.
        unsafe { std::mem::zeroed() }
    }
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> IoService;
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceOpen(
        device: IoService,
        owning_task: u32,
        kind: u32,
        connect: *mut IoConnect,
    ) -> KernReturn;
    fn IOServiceClose(connect: IoConnect) -> KernReturn;
    fn IOObjectRelease(object: IoService) -> KernReturn;
    fn IOConnectCallStructMethod(
        connect: IoConnect,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> KernReturn;
    static mach_task_self_: u32;
}

struct SmcValue {
    data_type: u32,
    bytes: Vec<u8>,
}

/// A live, read-only connection to the SMC user client.
pub struct SmcConnection {
    connect: IoConnect,
}

impl SmcConnection {
    pub fn open() -> Result<Self> {
        // SAFETY: IOKit calls with correctly formed arguments; the matching
        // dictionary returned by IOServiceMatching is consumed by
        // IOServiceGetMatchingService, and the service object is released.
        unsafe {
            let name = CString::new("AppleSMC").expect("valid CString");
            let service = IOServiceGetMatchingService(
                0, /* kIOMasterPortDefault */
                IOServiceMatching(name.as_ptr()),
            );
            if service == 0 {
                return Err(MoxError::Other(
                    "Apple SMC not found on this machine".into(),
                ));
            }
            let mut connect: IoConnect = 0;
            let kr = IOServiceOpen(service, mach_task_self_, 0, &mut connect);
            IOObjectRelease(service);
            if kr != K_IO_RETURN_SUCCESS {
                return Err(MoxError::Other(format!(
                    "IOServiceOpen(AppleSMC) failed: 0x{kr:08x}"
                )));
            }
            Ok(Self { connect })
        }
    }

    /// Read a 4-character SMC key. Returns `Ok(None)` when the key does not
    /// exist on this machine (SMC layouts differ between Mac models).
    fn read_key(&self, key: &[u8; 4]) -> Result<Option<SmcValue>> {
        // SAFETY: input/output pointers point at a single POD struct whose
        // size is passed explicitly, per the IOKit struct-method contract.
        unsafe {
            let struct_size = std::mem::size_of::<SmcParamStruct>();

            let mut input = SmcParamStruct::zeroed();
            input.key = u32::from_be_bytes(*key);
            input.data8 = SMC_CMD_READ_KEYINFO;
            let mut output = SmcParamStruct::zeroed();
            let mut output_size = struct_size;
            let kr = IOConnectCallStructMethod(
                self.connect,
                KERNEL_INDEX_SMC,
                &input,
                struct_size,
                &mut output,
                &mut output_size,
            );
            if kr != K_IO_RETURN_SUCCESS || output.result != 0 {
                return Ok(None); // missing key on this model
            }
            let data_size = output.key_info.data_size as usize;
            let data_type = output.key_info.data_type;
            if data_size == 0 || data_size > 32 {
                return Ok(None);
            }

            let mut input = SmcParamStruct::zeroed();
            input.key = u32::from_be_bytes(*key);
            input.key_info.data_size = data_size as u32;
            input.data8 = SMC_CMD_READ_BYTES;
            let mut output = SmcParamStruct::zeroed();
            let mut output_size = struct_size;
            let kr = IOConnectCallStructMethod(
                self.connect,
                KERNEL_INDEX_SMC,
                &input,
                struct_size,
                &mut output,
                &mut output_size,
            );
            if kr != K_IO_RETURN_SUCCESS || output.result != 0 {
                return Ok(None);
            }
            Ok(Some(SmcValue {
                data_type,
                bytes: output.bytes[..data_size].to_vec(),
            }))
        }
    }

    fn read_f64(&self, key: &[u8; 4], decoder: fn(&[u8]) -> f64) -> Option<f64> {
        self.read_key(key).ok().flatten().map(|v| decoder(&v.bytes))
    }

    fn read_label(&self, key: &[u8; 4]) -> Option<String> {
        self.read_key(key)
            .ok()
            .flatten()
            .map(|v| decode::chars(&v.bytes))
            .filter(|s| !s.is_empty())
    }
}

impl Drop for SmcConnection {
    fn drop(&mut self) {
        // SAFETY: closing the connection opened in `open`.
        unsafe {
            IOServiceClose(self.connect);
        }
    }
}

/// Read the full fan/temperature status from the SMC.
pub fn read_status() -> Result<FanStatus> {
    let conn = SmcConnection::open()?;

    let mut fans = Vec::new();
    if let Some(value) = conn.read_key(b"FNum")? {
        let count = decode::ui8(&value.bytes) as usize;
        for index in 0..count.min(MAX_FANS) {
            let rpm = conn
                .read_f64(&fan_key_bytes(index, b"Ac"), decode::fpe2)
                .unwrap_or(0.0);
            let min_rpm = conn
                .read_f64(&fan_key_bytes(index, b"Mn"), decode::fpe2)
                .unwrap_or(0.0);
            let max_rpm = conn.read_f64(&fan_key_bytes(index, b"Mx"), decode::fpe2);
            let label = conn
                .read_label(&fan_key_bytes(index, b"ID"))
                .unwrap_or_else(|| format!("Fan {index}"));
            fans.push(FanInfo {
                index,
                label,
                rpm,
                min_rpm,
                max_rpm,
            });
        }
    }

    let mut temps = Vec::new();
    for (key, label) in fan::TEMPERATURE_SENSORS {
        if let Some(celsius) = conn.read_f64(key.as_bytes(), decode::sp78) {
            temps.push(TempInfo {
                key: key.to_string(),
                label: label.to_string(),
                celsius,
            });
        }
    }

    let mode = match conn.read_key(b"FS! ")? {
        Some(value) => match decode::ui8(&value.bytes) {
            0 => FanMode::Auto,
            _ => FanMode::Forced,
        },
        None => FanMode::Unknown,
    };

    Ok(FanStatus {
        source: "AppleSMC".into(),
        fans,
        temps,
        mode,
    })
}

/// Compose a 4-byte fan key such as `F0Ac` from a fan index and 2-char suffix.
fn fan_key_bytes(index: usize, suffix: &[u8; 2]) -> [u8; 4] {
    [
        b'F',
        b'0' + (index / 10) as u8,
        b'0' + (index % 10) as u8,
        suffix[0],
    ]
}
