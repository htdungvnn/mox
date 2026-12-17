//! Language metadata.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A language tag relevant to speech recognition or translation.
///
/// The set is intentionally small: English, Japanese, and Chinese are the
/// initial recognition languages and Vietnamese is the (fixed) target for the
/// MVP. `Other` keeps the type forward compatible without inventing behavior.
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
            RecognitionLanguage::Auto => "Auto (EN / JP / ZH)",
            RecognitionLanguage::English => "English",
            RecognitionLanguage::Japanese => "Japanese",
            RecognitionLanguage::Chinese => "Chinese",
        }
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
}
