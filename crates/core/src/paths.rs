//! Per-user application directories, shared by models, settings and history.

use std::path::{Path, PathBuf};

/// Environment variable overriding the application data directory.
pub const DATA_DIR_ENV: &str = "MOX_DATA_DIR";

/// Per-user application data directory.
///
/// `$MOX_DATA_DIR` wins (tests, portable installs); otherwise
/// `~/Library/Application Support/mox` on macOS and `~/.local/share/mox`
/// elsewhere. Falls back to `./mox-data` when no home directory is known.
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(DATA_DIR_ENV) {
        return PathBuf::from(dir);
    }
    match home_dir() {
        Some(home) if cfg!(target_os = "macos") => home.join("Library/Application Support/mox"),
        Some(home) => home.join(".local/share/mox"),
        None => Path::new("mox-data").to_path_buf(),
    }
}

/// Directory holding downloaded model files.
pub fn default_model_dir() -> PathBuf {
    default_data_dir().join("models")
}

/// Directory holding transcript history files.
pub fn default_history_dir() -> PathBuf {
    default_data_dir().join("history")
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subdirectories_live_under_the_data_dir() {
        let data = default_data_dir();
        assert_eq!(default_model_dir(), data.join("models"));
        assert_eq!(default_history_dir(), data.join("history"));
    }
}
