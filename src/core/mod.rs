//! Core business logic: platform-independent, UI-independent, testable.

pub mod analyzer;
pub mod cleaner;
pub mod fan;
pub mod monitor;
pub mod safety;
pub mod uninstaller;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MoxError {
    #[error("Mox only supports macOS (unavailable on {0})")]
    UnsupportedPlatform(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("refused unsafe operation: {0}")]
    UnsafeOperation(String),
    #[error("operation declined")]
    Declined,
    #[error("operation cancelled")]
    Cancelled,
    #[error("not found: {0}")]
    NotFound(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, MoxError>;

/// Suggested process exit code for an error.
pub fn exit_code(err: &MoxError) -> i32 {
    match err {
        MoxError::Cancelled => 130,
        MoxError::UnsafeOperation(_) | MoxError::Declined | MoxError::UnsupportedPlatform(_) => 2,
        _ => 1,
    }
}

/// The user's home directory.
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Human-readable byte size, e.g. `12 B`, `1.5 GB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// Human-readable uptime, e.g. `2d 4h 12m`.
pub fn human_duration(secs: u64) -> String {
    let d = secs / 86_400;
    let h = (secs % 86_400) / 3_600;
    let m = (secs % 3_600) / 60;
    let s = secs % 60;
    if d > 0 {
        format!("{d}d {h}h {m}m")
    } else if h > 0 {
        format!("{h}h {m}m {s}s")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}

/// Lowercase alphanumeric form of an identifier, used for fuzzy app matching.
pub fn normalize_identifier(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

/// True when a name looks like a reverse-DNS bundle identifier (`com.foo.Bar`).
pub fn is_bundle_id_like(s: &str) -> bool {
    let s = s.trim();
    s.len() >= 3
        && s.contains('.')
        && s.split('.').all(|part| !part.is_empty())
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
}

/// Cooperative cancellation flag shared with background workers.
#[derive(Debug, Default)]
pub struct Cancel(AtomicBool);

impl Cancel {
    pub fn new() -> Self {
        Self(AtomicBool::new(false))
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Live progress counters shared with background workers.
#[derive(Debug, Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
}

impl Progress {
    pub fn add_file(&self, size: u64) {
        self.files.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(size, Ordering::Relaxed);
    }
    /// `(files, bytes)` snapshot.
    pub fn snapshot(&self) -> (u64, u64) {
        (
            self.files.load(Ordering::Relaxed),
            self.bytes.load(Ordering::Relaxed),
        )
    }
}
