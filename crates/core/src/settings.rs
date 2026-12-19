//! Persistence for [`AppConfig`].
//!
//! Settings live in one JSON file under the per-user application directory.
//! Writes are atomic (a temporary file is renamed over the target) so a crash
//! never leaves a half-written configuration, and an unreadable file is
//! reported once and replaced by defaults instead of blocking startup.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
};

use crate::config::AppConfig;

/// File name of the persisted configuration.
pub const CONFIG_FILE_NAME: &str = "settings.json";

/// Why a configuration could not be loaded or saved.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("the settings file could not be read: {0}")]
    Read(String),
    #[error("the settings file is not valid JSON: {0}")]
    Parse(String),
    #[error("the settings file could not be written: {0}")]
    Write(String),
}

/// Result of loading settings from disk.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedConfig {
    pub config: AppConfig,
    /// Set when an existing file was unreadable and defaults were used.
    pub warning: Option<String>,
}

/// JSON-backed settings store.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    /// Store at an explicit file path.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Store in `dir/settings.json`.
    pub fn in_dir(dir: impl AsRef<Path>) -> Self {
        Self::new(dir.as_ref().join(CONFIG_FILE_NAME))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load settings. A missing file is simply the defaults; a corrupt file
    /// yields defaults plus a warning so the user knows their file was reset.
    pub fn load(&self) -> Result<LoadedConfig, ConfigError> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => match serde_json::from_str::<AppConfig>(&text) {
                Ok(config) => Ok(LoadedConfig {
                    config,
                    warning: None,
                }),
                Err(error) => Ok(LoadedConfig {
                    config: AppConfig::default(),
                    warning: Some(format!(
                        "{} was unreadable ({error}) and was reset to defaults",
                        self.path.display()
                    )),
                }),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(LoadedConfig {
                config: AppConfig::default(),
                warning: None,
            }),
            Err(error) => Err(ConfigError::Read(error.to_string())),
        }
    }

    /// Persist settings atomically.
    pub fn save(&self, config: &AppConfig) -> Result<(), ConfigError> {
        let json = serde_json::to_string_pretty(config)
            .map_err(|error| ConfigError::Parse(error.to_string()))?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| ConfigError::Write(error.to_string()))?;
        }
        let temp = self.path.with_extension("json.tmp");
        {
            let mut file = std::fs::File::create(&temp)
                .map_err(|error| ConfigError::Write(error.to_string()))?;
            file.write_all(json.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|error| ConfigError::Write(error.to_string()))?;
        }
        std::fs::rename(&temp, &self.path).map_err(|error| ConfigError::Write(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::AudioSource,
        language::{RecognitionLanguage, TranslationLanguage},
    };

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mox-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn missing_file_loads_defaults() {
        let dir = temp_dir("missing");
        let loaded = SettingsStore::in_dir(&dir).load().expect("load");
        assert_eq!(loaded.config, AppConfig::default());
        assert!(loaded.warning.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn settings_round_trip_through_disk() {
        let dir = temp_dir("roundtrip");
        let store = SettingsStore::in_dir(&dir);
        let mut config = AppConfig::default();
        config.audio.source = AudioSource::Microphone;
        config.audio.recognition_language = RecognitionLanguage::Japanese;
        config.translation.output_language = TranslationLanguage::English;
        config.translation.instant_enabled = false;
        config.subtitles.font_scale = 1.4;
        store.save(&config).expect("save");
        let loaded = store.load().expect("load");
        assert_eq!(loaded.config, config);
        assert!(loaded.warning.is_none());
        // No temporary file is left behind.
        assert!(!store.path().with_extension("json.tmp").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupt_file_falls_back_to_defaults_with_a_warning() {
        let dir = temp_dir("corrupt");
        let store = SettingsStore::in_dir(&dir);
        std::fs::write(store.path(), b"{not json").expect("write");
        let loaded = store.load().expect("load");
        assert_eq!(loaded.config, AppConfig::default());
        assert!(loaded.warning.is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn partial_file_keeps_defaults_for_missing_fields() {
        let dir = temp_dir("partial");
        let store = SettingsStore::in_dir(&dir);
        std::fs::write(store.path(), br#"{"browser":{"port":9500}}"#).expect("write");
        let loaded = store.load().expect("load");
        assert_eq!(loaded.config.browser.port, 9500);
        assert_eq!(loaded.config.audio.source, AudioSource::SystemAudio);
        std::fs::remove_dir_all(&dir).ok();
    }
}
