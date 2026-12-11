//! macOS-specific integrations, isolated from portable code.
//!
//! Everything in this module is `#[cfg(target_os = "macos")]`; the portable
//! core compiles and tests unchanged on other platforms, while the
//! macOS-only features surface `MoxError::UnsupportedPlatform` elsewhere.

#[cfg(target_os = "macos")]
pub mod applications;
#[cfg(target_os = "macos")]
pub mod filesystem;
#[cfg(target_os = "macos")]
pub mod hardware;
#[cfg(target_os = "macos")]
pub mod smc;
