//! macOS filesystem facts: cleanup roots and application directories.

use std::path::PathBuf;

use crate::core::cleaner::CleanupRoots;
use crate::core::home_dir;

/// Standard macOS cleanup roots for the current user.
pub fn cleanup_roots() -> CleanupRoots {
    CleanupRoots::for_home(&home_dir())
}

/// Application directories on macOS, including SIP-protected system apps
/// (listed for discovery, always protected from removal).
pub fn app_dirs() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/Applications"),
        home_dir().join("Applications"),
        PathBuf::from("/System/Applications"),
    ]
}
