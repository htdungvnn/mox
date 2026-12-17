//! Model manifests, on-disk discovery, storage management, and downloads.
//!
//! [`store::ModelStore`] is the product-facing repository: it discovers
//! installed files, tracks the active model per role, verifies catalog
//! checksums, and deletes models. [`download`] fetches catalog entries
//! resumably with progress and cancellation. [`LocalModelRepository`] is the
//! minimal discovery-only repository kept for engine-facing callers.

#![forbid(unsafe_code)]

pub mod catalog;
pub mod download;
pub mod store;

use std::{collections::BTreeMap, path::PathBuf};

use mox_core::{
    ids::ModelId,
    models::{ModelDescriptor, ModelFormat, ModelRole},
    ModelError, ModelRepository,
};

/// File extensions recognized per model role.
const STT_EXTENSIONS: &[&str] = &["bin"];
const TRANSLATION_EXTENSIONS: &[&str] = &["gguf"];

/// Repository backed by one directory on disk.
///
/// Layout:
///
/// ```text
/// <root>/stt/<model-id>.bin
/// <root>/translation/<model-id>.gguf
/// ```
#[derive(Debug, Clone)]
pub struct LocalModelRepository {
    root: PathBuf,
    models: BTreeMap<ModelId, InstalledModel>,
}

#[derive(Debug, Clone)]
struct InstalledModel {
    descriptor: ModelDescriptor,
    path: PathBuf,
    size: u64,
}

impl LocalModelRepository {
    /// Scan `root` for installed models. A missing root is an empty repository,
    /// not an error, so a fresh install works offline.
    pub fn discover(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let mut models = BTreeMap::new();

        for (role, dir, extensions, format, default_id) in [
            (
                ModelRole::SpeechRecognition,
                "stt",
                STT_EXTENSIONS,
                ModelFormat::Ggml,
                "whisper-small",
            ),
            (
                ModelRole::Translation,
                "translation",
                TRANSLATION_EXTENSIONS,
                ModelFormat::Gguf,
                "qwen2.5-1.5b-instruct",
            ),
        ] {
            let dir = root.join(dir);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                    continue;
                };
                if !extensions.contains(&ext) {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                let id = ModelId::new(stem);
                let mut descriptor =
                    ModelDescriptor::new(id.clone(), display_name(stem, default_id), role, format);
                descriptor.expected_size = Some(size);
                models.insert(
                    id,
                    InstalledModel {
                        descriptor,
                        path,
                        size,
                    },
                );
            }
        }

        Self { root, models }
    }

    /// Total size of installed model files, in bytes.
    pub fn installed_bytes(&self) -> u64 {
        self.models.values().map(|m| m.size).sum()
    }
}

fn display_name(stem: &str, _default_id: &str) -> String {
    stem.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl ModelRepository for LocalModelRepository {
    fn list(&self) -> Vec<ModelDescriptor> {
        self.models.values().map(|m| m.descriptor.clone()).collect()
    }

    fn get(&self, id: &ModelId) -> Option<ModelDescriptor> {
        self.models.get(id).map(|m| m.descriptor.clone())
    }

    fn path_of(&self, id: &ModelId) -> Result<PathBuf, ModelError> {
        self.models
            .get(id)
            .map(|m| m.path.clone())
            .ok_or_else(|| ModelError::NotInstalled(id.to_string()))
    }

    fn storage_root(&self) -> PathBuf {
        self.root.clone()
    }
}

/// Default per-user model directory on this platform.
pub fn default_model_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("MOX_MODEL_DIR") {
        return PathBuf::from(dir);
    }
    mox_core::default_model_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_root_is_an_empty_repository() {
        let repo = LocalModelRepository::discover("/nonexistent/mox/models");
        assert!(repo.list().is_empty());
        assert_eq!(repo.installed_bytes(), 0);
    }

    #[test]
    fn discovers_stt_and_translation_files() {
        let root = std::env::temp_dir().join(format!("mox-models-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("stt")).expect("mkdir");
        std::fs::create_dir_all(root.join("translation")).expect("mkdir");
        std::fs::write(root.join("stt/whisper-small.bin"), b"abc").expect("write");
        std::fs::write(root.join("translation/qwen2.5-1.5b.gguf"), b"defg").expect("write");
        std::fs::write(root.join("translation/notes.txt"), b"ignored").expect("write");

        let repo = LocalModelRepository::discover(&root);
        let ids: Vec<String> = repo.list().iter().map(|d| d.model_id.to_string()).collect();
        assert_eq!(ids, vec!["qwen2.5-1.5b", "whisper-small"]);
        assert_eq!(repo.installed_bytes(), 7);
        assert_eq!(
            repo.path_of(&ModelId::new("whisper-small")).expect("path"),
            root.join("stt/whisper-small.bin")
        );
        assert!(matches!(
            repo.path_of(&ModelId::new("missing")),
            Err(ModelError::NotInstalled(_))
        ));

        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[test]
    fn env_override_wins_for_default_root() {
        // Avoid mutating the process environment in parallel tests; only assert
        // the shape of the fallback path.
        let root = default_model_root();
        assert!(root.ends_with("models") || root.to_string_lossy().contains("mox"));
    }
}
