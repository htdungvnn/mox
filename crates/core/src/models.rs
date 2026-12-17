//! Model manifest metadata shared by the repository and the UI.
//!
//! Metadata is descriptive only: real download URLs, sizes, and checksums
//! are provided by the repository at runtime and must never be invented.

use serde::{Deserialize, Serialize};

use crate::ids::ModelId;

/// What a model is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    /// whisper.cpp speech recognition model.
    SpeechRecognition,
    /// llama.cpp GGUF translation model.
    Translation,
}

/// Serialized form of a model file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFormat {
    Ggml,
    Gguf,
}

/// Metadata describing one model (SPEC §14.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDescriptor {
    pub model_id: ModelId,
    pub display_name: String,
    pub model_role: ModelRole,
    /// Where the model can be downloaded from, when known.
    pub source_url: Option<String>,
    pub file_format: ModelFormat,
    pub quantization: Option<String>,
    /// Expected file size in bytes, when known.
    pub expected_size: Option<u64>,
    /// Expected content checksum, when known.
    pub checksum: Option<String>,
    pub license: Option<String>,
}

impl ModelDescriptor {
    /// A descriptor with only verified fields filled in.
    pub fn new(
        model_id: ModelId,
        display_name: impl Into<String>,
        model_role: ModelRole,
        file_format: ModelFormat,
    ) -> Self {
        Self {
            model_id,
            display_name: display_name.into(),
            model_role,
            source_url: None,
            file_format,
            quantization: None,
            expected_size: None,
            checksum: None,
            license: None,
        }
    }

    /// Human-readable size, e.g. `466 MB`, when the size is known.
    pub fn size_label(&self) -> Option<String> {
        self.expected_size.map(format_size)
    }
}

/// Format a byte count as `B`, `KB`, `MB`, or `GB` (base 1000, matching the
/// labels used in the product design).
pub fn format_size(bytes: u64) -> String {
    const KB: u64 = 1_000;
    const MB: u64 = 1_000 * KB;
    const GB: u64 = 1_000 * MB;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{} MB", bytes / MB)
    } else if bytes >= KB {
        format!("{} KB", bytes / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_labels_match_design_units() {
        assert_eq!(format_size(75_000_000), "75 MB");
        assert_eq!(format_size(1_100_000_000), "1.1 GB");
        assert_eq!(format_size(512), "512 B");
    }

    #[test]
    fn descriptor_without_size_has_no_label() {
        let descriptor = ModelDescriptor::new(
            ModelId::new("whisper-small"),
            "Whisper Small",
            ModelRole::SpeechRecognition,
            ModelFormat::Ggml,
        );
        assert_eq!(descriptor.size_label(), None);
    }
}
