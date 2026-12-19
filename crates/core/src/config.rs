//! User-facing configuration contracts.
//!
//! Defaults mirror the product design. Persistence is owned by the
//! application layer; this crate only defines the shape and defaults.

use serde::{Deserialize, Serialize};

use crate::{
    audio::AudioSource,
    ids::ModelId,
    language::{RecognitionLanguage, TranslationLanguage},
    session::BrowserConnectionStatus,
};

/// Audio-related configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    pub source: AudioSource,
    /// Selected input device id, if the user picked one explicitly.
    pub input_device: Option<String>,
    pub recognition_language: RecognitionLanguage,
    /// Voice activity threshold in `0.0..=1.0`.
    pub vad_threshold: f32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            source: AudioSource::SystemAudio,
            input_device: None,
            recognition_language: RecognitionLanguage::Auto,
            vad_threshold: 0.5,
        }
    }
}

/// Translation-related configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslationConfig {
    /// Language the translated subtitles are written in (default: Vietnamese).
    pub output_language: TranslationLanguage,
    pub instant_enabled: bool,
    pub final_enabled: bool,
    /// Previous finalized segments included as Final context.
    pub context_segments: usize,
    pub stt_model: Option<ModelId>,
    pub translation_model: Option<ModelId>,
    /// Whether optional BYOK cloud translation is enabled.
    pub byok_enabled: bool,
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            output_language: TranslationLanguage::Vietnamese,
            instant_enabled: true,
            final_enabled: true,
            context_segments: 2,
            stt_model: None,
            translation_model: None,
            byok_enabled: false,
        }
    }
}

/// Browser bridge configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserConnectionConfig {
    /// TCP port for the loopback WebSocket server.
    pub port: u16,
    pub status: BrowserConnectionStatus,
}

impl Default for BrowserConnectionConfig {
    fn default() -> Self {
        Self {
            port: 9420,
            status: BrowserConnectionStatus::Disconnected,
        }
    }
}

/// Subtitle presentation preferences (mirrored to the extension).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleAppearance {
    pub instant_visible: bool,
    pub final_visible: bool,
    pub font_scale: f32,
    /// Background opacity in `0.0..=1.0`.
    pub background_opacity: f32,
    pub final_panel_collapsed: bool,
}

impl Default for SubtitleAppearance {
    fn default() -> Self {
        Self {
            instant_visible: true,
            final_visible: true,
            font_scale: 1.0,
            background_opacity: 0.8,
            final_panel_collapsed: false,
        }
    }
}

/// Root configuration object.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub audio: AudioConfig,
    pub translation: TranslationConfig,
    pub browser: BrowserConnectionConfig,
    pub subtitles: SubtitleAppearance,
    /// First-run onboarding has been completed or dismissed.
    pub onboarding_completed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_product_design() {
        let config = AppConfig::default();
        assert_eq!(config.audio.source, AudioSource::SystemAudio);
        assert_eq!(config.audio.recognition_language, RecognitionLanguage::Auto);
        assert_eq!(
            config.translation.output_language,
            TranslationLanguage::Vietnamese
        );
        assert!(config.translation.instant_enabled);
        assert!(config.translation.final_enabled);
        assert_eq!(config.translation.context_segments, 2);
        assert!(!config.translation.byok_enabled);
        assert_eq!(config.browser.port, 9420);
        assert!(config.subtitles.instant_visible && config.subtitles.final_visible);
    }

    #[test]
    fn partial_json_keeps_defaults_for_missing_fields() {
        let config: AppConfig =
            serde_json::from_str(r#"{"browser":{"port":9500}}"#).expect("parse");
        assert_eq!(config.browser.port, 9500);
        assert_eq!(config.audio.source, AudioSource::SystemAudio);
    }
}
