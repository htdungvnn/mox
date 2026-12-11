//! Hardware information: architecture, OS release and SMC availability.

use crate::core::fan;

/// One-line hardware/OS summary used by `mox fan` and the TUI.
pub fn summary() -> String {
    let arch = std::env::consts::ARCH;
    let os = sysinfo::System::os_version().unwrap_or_else(|| "unknown".into());
    let kind = if arch == "aarch64" {
        "Apple Silicon"
    } else {
        "Intel"
    };
    let smc = if smc_available() {
        "SMC available"
    } else {
        "SMC unavailable"
    };
    format!("{kind} ({arch}) · macOS {os} · {smc}")
}

/// True when the AppleSMC service can be opened (read-only connection).
pub fn smc_available() -> bool {
    matches!(fan::read_status(), Ok(_))
}
