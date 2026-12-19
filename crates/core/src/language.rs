//! Language metadata.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A language tag relevant to speech recognition or translation.
///
/// The set is intentionally small: English, Japanese, and Chinese are the
/// initial recognition languages; Vietnamese remains the default translation
/// target but is no longer the only one. `Other` keeps the type forward
/// compatible without inventing behavior.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind", content = "tag")]
pub enum Language {
    English,
    Japanese,
    Chinese,
    Vietnamese,
    Other(String),
}

impl Language {
    /// Short display tag used by the UI (`EN`, `JP`, `ZH`, `VI`).
    pub fn short_tag(&self) -> &str {
        match self {
            Language::English => "EN",
            Language::Japanese => "JP",
            Language::Chinese => "ZH",
            Language::Vietnamese => "VI",
            Language::Other(tag) => tag.as_str(),
        }
    }

    /// True when whisper.cpp can be asked to recognize this language
    /// explicitly. Vietnamese is an output language for the MVP, and an
    /// unknown `Other` tag has no verified whisper mapping.
    pub fn is_recognizable(&self) -> bool {
        matches!(
            self,
            Language::English | Language::Japanese | Language::Chinese
        )
    }

    /// BCP-47-style tag, when it is known.
    pub fn as_tag(&self) -> Option<&str> {
        match self {
            Language::English => Some("en"),
            Language::Japanese => Some("ja"),
            Language::Chinese => Some("zh"),
            Language::Vietnamese => Some("vi"),
            Language::Other(_) => None,
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.short_tag())
    }
}

/// Recognition language preference configured by the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecognitionLanguage {
    /// Detect the language with the speech recognition model.
    #[default]
    Auto,
    English,
    Japanese,
    Chinese,
}

impl RecognitionLanguage {
    pub const ALL: [RecognitionLanguage; 4] = [
        RecognitionLanguage::Auto,
        RecognitionLanguage::English,
        RecognitionLanguage::Japanese,
        RecognitionLanguage::Chinese,
    ];

    /// The concrete language hint, or `None` when detection should be used.
    pub fn hint(self) -> Option<Language> {
        match self {
            RecognitionLanguage::Auto => None,
            RecognitionLanguage::English => Some(Language::English),
            RecognitionLanguage::Japanese => Some(Language::Japanese),
            RecognitionLanguage::Chinese => Some(Language::Chinese),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RecognitionLanguage::Auto => "Auto Detect",
            RecognitionLanguage::English => "English",
            RecognitionLanguage::Japanese => "Japanese",
            RecognitionLanguage::Chinese => "Chinese",
        }
    }

    /// Short label for compact controls (`Auto`, `EN`, `JP`, `ZH`).
    pub fn short_label(self) -> &'static str {
        match self {
            RecognitionLanguage::Auto => "Auto",
            RecognitionLanguage::English => "EN",
            RecognitionLanguage::Japanese => "JP",
            RecognitionLanguage::Chinese => "ZH",
        }
    }
}

/// Languages the translator can produce, in selector order.
///
/// Vietnamese is the default: the product is built around Vietnamese
/// subtitles for English/Japanese/Chinese speech.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationLanguage {
    #[default]
    Vietnamese,
    English,
    Japanese,
    Chinese,
}

impl TranslationLanguage {
    pub const ALL: [TranslationLanguage; 4] = [
        TranslationLanguage::Vietnamese,
        TranslationLanguage::English,
        TranslationLanguage::Japanese,
        TranslationLanguage::Chinese,
    ];

    /// The domain language this selector value denotes.
    pub fn language(self) -> Language {
        match self {
            TranslationLanguage::Vietnamese => Language::Vietnamese,
            TranslationLanguage::English => Language::English,
            TranslationLanguage::Japanese => Language::Japanese,
            TranslationLanguage::Chinese => Language::Chinese,
        }
    }

    /// English name, used by the UI and by prompt construction.
    pub fn label(self) -> &'static str {
        match self {
            TranslationLanguage::Vietnamese => "Vietnamese",
            TranslationLanguage::English => "English",
            TranslationLanguage::Japanese => "Japanese",
            TranslationLanguage::Chinese => "Chinese",
        }
    }

    /// True when whisper.cpp can also recognize this language, i.e. it is a
    /// valid *input* language. Vietnamese is output-only for the MVP.
    pub fn is_recognizable(self) -> bool {
        !matches!(self, TranslationLanguage::Vietnamese)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_has_no_hint() {
        assert_eq!(RecognitionLanguage::Auto.hint(), None);
        assert_eq!(
            RecognitionLanguage::Japanese.hint(),
            Some(Language::Japanese)
        );
    }

    #[test]
    fn short_tags_cover_initial_languages() {
        assert_eq!(Language::English.short_tag(), "EN");
        assert_eq!(Language::Japanese.short_tag(), "JP");
        assert_eq!(Language::Chinese.short_tag(), "ZH");
        assert_eq!(Language::Vietnamese.short_tag(), "VI");
    }

    #[test]
    fn translation_language_defaults_to_vietnamese() {
        assert_eq!(
            TranslationLanguage::default(),
            TranslationLanguage::Vietnamese
        );
        assert_eq!(
            TranslationLanguage::default().language(),
            Language::Vietnamese
        );
        assert_eq!(TranslationLanguage::ALL[0], TranslationLanguage::Vietnamese);
    }

    #[test]
    fn only_non_vietnamese_outputs_are_recognizable_inputs() {
        assert!(!TranslationLanguage::Vietnamese.is_recognizable());
        for language in [
            TranslationLanguage::English,
            TranslationLanguage::Japanese,
            TranslationLanguage::Chinese,
        ] {
            assert!(language.is_recognizable(), "{language:?}");
        }
    }

    #[test]
    fn translation_language_roundtrips_through_json() {
        for language in TranslationLanguage::ALL {
            let json = serde_json::to_string(&language).expect("serialize");
            assert_eq!(
                serde_json::from_str::<TranslationLanguage>(&json).expect("deserialize"),
                language
            );
        }
    }
}
