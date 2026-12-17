//! Built-in model catalog.
//!
//! Every entry was verified against the real download: the file was fetched,
//! its size and SHA-256 were measured locally, and the source URL was checked
//! to serve exactly that file. Do not add an entry without doing the same
//! (SPEC §14.5: never invent unverified metadata).
//!
//! The catalog is only a *suggestion* list. The Model Manager treats the
//! catalog checksum as authoritative when it is present and marks a file whose
//! size or hash differs as corrupt instead of loading it.

use mox_core::{
    ids::ModelId,
    models::{ModelDescriptor, ModelFormat, ModelRole},
};

/// One downloadable model with verified metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogEntry {
    /// Stable id, also the installed file stem (`stt/<id>.bin`).
    pub id: &'static str,
    pub display_name: &'static str,
    pub role: ModelRole,
    pub format: ModelFormat,
    /// Where the file is downloaded from (HTTPS, redirects to a CDN).
    pub source_url: &'static str,
    /// Exact byte size of the verified file.
    pub size: u64,
    /// SHA-256 of the verified file, lowercase hex.
    pub sha256: &'static str,
    pub quantization: Option<&'static str>,
    pub license: &'static str,
}

impl CatalogEntry {
    pub fn model_id(&self) -> ModelId {
        ModelId::new(self.id)
    }

    pub fn descriptor(&self) -> ModelDescriptor {
        ModelDescriptor {
            model_id: self.model_id(),
            display_name: self.display_name.to_owned(),
            model_role: self.role,
            source_url: Some(self.source_url.to_owned()),
            file_format: self.format,
            quantization: self.quantization.map(str::to_owned),
            expected_size: Some(self.size),
            checksum: Some(self.sha256.to_owned()),
            license: Some(self.license.to_owned()),
        }
    }

    /// Subdirectory under the model root for this role.
    pub fn directory(&self) -> &'static str {
        match self.role {
            ModelRole::SpeechRecognition => "stt",
            ModelRole::Translation => "translation",
        }
    }

    pub fn extension(&self) -> &'static str {
        match self.format {
            ModelFormat::Ggml => "bin",
            ModelFormat::Gguf => "gguf",
        }
    }
}

/// Every model the app offers. Ordered smallest first per role.
pub const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        id: "ggml-tiny",
        display_name: "Whisper Tiny",
        role: ModelRole::SpeechRecognition,
        format: ModelFormat::Ggml,
        source_url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin",
        size: 77_691_713,
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
        quantization: Some("q5_1 / q8_0 mix"),
        license: "MIT (whisper.cpp) / MIT (OpenAI Whisper weights)",
    },
    CatalogEntry {
        id: "ggml-base",
        display_name: "Whisper Base",
        role: ModelRole::SpeechRecognition,
        format: ModelFormat::Ggml,
        source_url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
        size: 147_951_465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        quantization: Some("q5_1 / q8_0 mix"),
        license: "MIT (whisper.cpp) / MIT (OpenAI Whisper weights)",
    },
    CatalogEntry {
        id: "ggml-small",
        display_name: "Whisper Small",
        role: ModelRole::SpeechRecognition,
        format: ModelFormat::Ggml,
        source_url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin",
        size: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        quantization: Some("q5_1 / q8_0 mix"),
        license: "MIT (whisper.cpp) / MIT (OpenAI Whisper weights)",
    },
    CatalogEntry {
        id: "qwen2.5-1.5b-instruct-q4_k_m",
        display_name: "Qwen2.5-1.5B Instruct",
        role: ModelRole::Translation,
        format: ModelFormat::Gguf,
        source_url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf",
        size: 1_117_320_736,
        sha256: "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e",
        quantization: Some("Q4_K_M"),
        license: "Apache-2.0",
    },
    CatalogEntry {
        id: "qwen2.5-3b-instruct-q4_k_m",
        display_name: "Qwen2.5-3B Instruct",
        role: ModelRole::Translation,
        format: ModelFormat::Gguf,
        source_url: "https://huggingface.co/Qwen/Qwen2.5-3B-Instruct-GGUF/resolve/main/qwen2.5-3b-instruct-q4_k_m.gguf",
        size: 2_104_932_768,
        sha256: "626b4a6678b86442240e33df819e00132d3ba7dddfe1cdc4fbb18e0a9615c62d",
        quantization: Some("Q4_K_M"),
        license: "Apache-2.0",
    },
];

/// Look one entry up by id.
pub fn entry(id: &str) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|entry| entry.id == id)
}

/// Entries for one role, smallest first.
pub fn for_role(role: ModelRole) -> impl Iterator<Item = &'static CatalogEntry> {
    CATALOG.iter().filter(move |entry| entry.role == role)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_ids_are_unique_and_resolvable() {
        for (index, entry) in CATALOG.iter().enumerate() {
            assert!(entry.size > 0);
            assert_eq!(self::entry(entry.id).map(|e| e.size), Some(entry.size));
            assert!(
                !CATALOG[..index].iter().any(|other| other.id == entry.id),
                "duplicate id {}",
                entry.id
            );
        }
    }

    #[test]
    fn whisper_sources_share_one_host() {
        for entry in for_role(ModelRole::SpeechRecognition) {
            assert!(entry
                .source_url
                .starts_with("https://huggingface.co/ggerganov/whisper.cpp/"));
            assert_eq!(entry.directory(), "stt");
            assert_eq!(entry.extension(), "bin");
        }
    }

    #[test]
    fn qwen_sources_share_one_host() {
        for entry in for_role(ModelRole::Translation) {
            assert!(entry.source_url.starts_with("https://huggingface.co/Qwen/"));
            assert_eq!(entry.directory(), "translation");
            assert_eq!(entry.extension(), "gguf");
        }
    }

    #[test]
    fn descriptors_carry_verified_metadata() {
        let descriptor = entry("ggml-tiny").expect("entry").descriptor();
        assert_eq!(descriptor.expected_size, Some(77_691_713));
        assert_eq!(descriptor.checksum.as_deref().map(str::len), Some(64));
        assert!(descriptor.source_url.is_some());
        assert!(descriptor.size_label().is_some());
    }
}
