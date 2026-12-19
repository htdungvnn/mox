//! GPUI Setup & Control window.
//!
//! Layout and visual tokens follow the Stitch design "1 · GPUI Setup &
//! Control" (project `mox`, screen `node_18408925469043494640`):
//!
//! - Header with title, backend status, extension status, settings.
//! - Audio source card.
//! - Two model rows (speech recognition, translation).
//! - Translation settings card (source language, Instant/Final).
//! - Primary action area (Start / Pause / Stop).
//! - Footer with transcript history, export, and settings entry points.
//!
//! This crate only owns presentation state; inference and capture live in
//! other crates and are wired in by `app`.

#![forbid(unsafe_code)]

pub mod assets;
pub mod components;
pub mod diagnostics;
pub mod models;
pub mod runtime;
pub mod setup_window;
pub mod stt_helper;
pub mod tokens;

pub use assets::{register_fonts, Assets, Icon};
pub use models::{JobState, ModelManager, ModelRow};
pub use runtime::{Runtime, RuntimeError, RuntimeSnapshot};
pub use setup_window::SetupWindow;
pub use stt_helper::{
    HelperError, HelperEvent, HelperPaths, HelperState, SttHelperProcess, HELPER_BACKEND_NAME,
};
