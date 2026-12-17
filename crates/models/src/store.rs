//! Model storage: discovery, selection, integrity and removal.
//!
//! Layout under the model root (one directory per role):
//!
//! ```text
//! <root>/stt/<model-id>.bin
//! <root>/translation/<model-id>.gguf
//! <root>/selected.json      active model ids per role
//! ```

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use mox_core::{
    ids::ModelId,
    models::{ModelDescriptor, ModelFormat, ModelRole},
    ModelError, ModelRepository,
};

use crate::{
    catalog::{self, CatalogEntry},
    download::{self, Integrity},
};

const ROLE_ORDER: [ModelRole; 2] = [ModelRole::SpeechRecognition, ModelRole::Translation];

fn role_dir(role: ModelRole) -> &'static str {
    match role {
        ModelRole::SpeechRecognition => "stt",
        ModelRole::Translation => "translation",
    }
}

fn role_extensions(role: ModelRole) -> &'static [&'static str] {
    match role {
        ModelRole::SpeechRecognition => &["bin"],
        ModelRole::Translation => &["gguf"],
    }
}

fn role_format(role: ModelRole) -> ModelFormat {
    match role {
        ModelRole::SpeechRecognition => ModelFormat::Ggml,
        ModelRole::Translation => ModelFormat::Gguf,
    }
}

/// One installed model file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledModel {
    pub descriptor: ModelDescriptor,
    pub path: PathBuf,
    pub size: u64,
    /// Catalog checksum status, when the model is a known catalog entry.
    pub integrity: Option<Integrity>,
}

/// The active model per role, persisted next to the model files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub speech: Option<ModelId>,
    pub translation: Option<ModelId>,
}

impl Selection {
    pub fn for_role(&self, role: ModelRole) -> Option<&ModelId> {
        match role {
            ModelRole::SpeechRecognition => self.speech.as_ref(),
            ModelRole::Translation => self.translation.as_ref(),
        }
    }

    pub fn set(&mut self, role: ModelRole, id: ModelId) {
        match role {
            ModelRole::SpeechRecognition => self.speech = Some(id),
            ModelRole::Translation => self.translation = Some(id),
        }
    }

    pub fn clear(&mut self, role: ModelRole) {
        match role {
            ModelRole::SpeechRecognition => self.speech = None,
            ModelRole::Translation => self.translation = None,
        }
    }
}

/// A downloaded transcript-free view of the on-disk model store.
#[derive(Debug, Clone)]
pub struct ModelStore {
    root: PathBuf,
    models: BTreeMap<ModelId, InstalledModel>,
    selection: Selection,
}

impl ModelStore {
    /// Scan `root`, reading `selected.json` if present. A missing root is an
    /// empty store, not an error, so a fresh install works offline.
    pub fn discover(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let mut models = BTreeMap::new();
        for role in ROLE_ORDER {
            let dir = root.join(role_dir(role));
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
                if !role_extensions(role).contains(&ext) {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                let id = ModelId::new(stem);
                let descriptor = match catalog::entry(stem) {
                    Some(known) => {
                        let mut descriptor = known.descriptor();
                        descriptor.expected_size = Some(size);
                        descriptor
                    }
                    None => {
                        let mut descriptor = ModelDescriptor::new(
                            id.clone(),
                            display_name(stem),
                            role,
                            role_format(role),
                        );
                        descriptor.expected_size = Some(size);
                        descriptor
                    }
                };
                let integrity = catalog::entry(stem).map(|known| {
                    // Cheap check first: the size is known without reading
                    // the whole file, the checksum is computed lazily by
                    // `ModelStore::verify`.
                    if size == known.size {
                        Integrity::Verified
                    } else {
                        Integrity::Corrupt {
                            found_size: size,
                            found_sha256: String::new(),
                        }
                    }
                });
                models.insert(
                    id,
                    InstalledModel {
                        descriptor,
                        path,
                        size,
                        integrity,
                    },
                );
            }
        }
        let selection = read_selection(&root.join("selected.json"));
        Self {
            root,
            models,
            selection,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn installed(&self) -> impl Iterator<Item = &InstalledModel> {
        self.models.values()
    }

    /// Installed models for one role, in id order.
    pub fn installed_for(&self, role: ModelRole) -> Vec<&InstalledModel> {
        self.models
            .values()
            .filter(|model| model.descriptor.model_role == role)
            .collect()
    }

    pub fn get(&self, id: &ModelId) -> Option<&InstalledModel> {
        self.models.get(id)
    }

    pub fn is_installed(&self, id: &ModelId) -> bool {
        self.models.contains_key(id)
    }

    /// Total size of installed model files.
    pub fn installed_bytes(&self) -> u64 {
        self.models.values().map(|model| model.size).sum()
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// The active model for a role: the persisted selection when it is still
    /// installed, otherwise the first installed model of that role.
    pub fn active(&self, role: ModelRole) -> Option<&InstalledModel> {
        if let Some(id) = self.selection.for_role(role) {
            if let Some(model) = self.models.get(id) {
                return Some(model);
            }
        }
        self.models
            .values()
            .find(|model| model.descriptor.model_role == role)
    }

    /// Persist the active model for a role.
    pub fn select(&mut self, role: ModelRole, id: ModelId) -> Result<(), ModelError> {
        if !self.models.contains_key(&id) {
            return Err(ModelError::NotInstalled(id.to_string()));
        }
        self.selection.set(role, id);
        self.save_selection()
    }

    /// Recompute the checksum of an installed model.
    pub fn verify(&self, id: &ModelId) -> Result<Integrity, ModelError> {
        let model = self
            .models
            .get(id)
            .ok_or_else(|| ModelError::NotInstalled(id.to_string()))?;
        match catalog::entry(id.as_str()) {
            Some(known) => download::verify(&model.path, known),
            None => Ok(Integrity::Verified),
        }
    }

    /// Delete an installed model file, clearing it from the selection.
    pub fn remove(&mut self, id: &ModelId) -> Result<(), ModelError> {
        let model = self
            .models
            .remove(id)
            .ok_or_else(|| ModelError::NotInstalled(id.to_string()))?;
        std::fs::remove_file(&model.path)
            .map_err(|error| ModelError::Storage(error.to_string()))?;
        // Remove a leftover partial file too, so storage is really freed.
        let _ = std::fs::remove_file(download::part_path(&model.path));
        if self.selection.speech.as_ref() == Some(id) {
            self.selection.speech = None;
        }
        if self.selection.translation.as_ref() == Some(id) {
            self.selection.translation = None;
        }
        self.save_selection()
    }

    /// Register a freshly downloaded model without rescanning the disk.
    pub fn register(&mut self, entry: &CatalogEntry, path: PathBuf, size: u64) {
        let id = entry.model_id();
        self.models.insert(
            id,
            InstalledModel {
                descriptor: entry.descriptor(),
                path,
                size,
                integrity: Some(Integrity::Verified),
            },
        );
    }

    fn selection_path(&self) -> PathBuf {
        self.root.join("selected.json")
    }

    fn save_selection(&self) -> Result<(), ModelError> {
        #[derive(serde::Serialize)]
        struct Stored<'a> {
            speech: Option<&'a ModelId>,
            translation: Option<&'a ModelId>,
        }
        let stored = Stored {
            speech: self.selection.speech.as_ref(),
            translation: self.selection.translation.as_ref(),
        };
        let json = serde_json::to_string_pretty(&stored)
            .map_err(|error| ModelError::Storage(error.to_string()))?;
        std::fs::create_dir_all(&self.root)
            .map_err(|error| ModelError::Storage(error.to_string()))?;
        let temp = self.selection_path().with_extension("json.tmp");
        std::fs::write(&temp, json).map_err(|error| ModelError::Storage(error.to_string()))?;
        std::fs::rename(&temp, self.selection_path())
            .map_err(|error| ModelError::Storage(error.to_string()))
    }
}

fn read_selection(path: &Path) -> Selection {
    #[derive(serde::Deserialize)]
    struct Stored {
        speech: Option<ModelId>,
        translation: Option<ModelId>,
    }
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Stored>(&text) {
            Ok(stored) => Selection {
                speech: stored.speech,
                translation: stored.translation,
            },
            Err(_) => Selection::default(),
        },
        Err(_) => Selection::default(),
    }
}

fn display_name(stem: &str) -> String {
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

impl ModelRepository for ModelStore {
    fn list(&self) -> Vec<ModelDescriptor> {
        self.models
            .values()
            .map(|model| model.descriptor.clone())
            .collect()
    }

    fn get(&self, id: &ModelId) -> Option<ModelDescriptor> {
        self.models.get(id).map(|model| model.descriptor.clone())
    }

    fn path_of(&self, id: &ModelId) -> Result<PathBuf, ModelError> {
        self.models
            .get(id)
            .map(|model| model.path.clone())
            .ok_or_else(|| ModelError::NotInstalled(id.to_string()))
    }

    fn storage_root(&self) -> PathBuf {
        self.root.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("mox-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("stt")).expect("mkdir");
        std::fs::create_dir_all(root.join("translation")).expect("mkdir");
        root
    }

    #[test]
    fn missing_root_is_an_empty_store() {
        let store = ModelStore::discover("/nonexistent/mox/models");
        assert_eq!(store.installed().count(), 0);
        assert_eq!(store.installed_bytes(), 0);
        assert!(store.active(ModelRole::SpeechRecognition).is_none());
    }

    #[test]
    fn discovers_files_and_reports_sizes() {
        let root = temp_root("discover");
        std::fs::write(root.join("stt/ggml-tiny.bin"), b"abc").expect("write");
        std::fs::write(
            root.join("translation/qwen2.5-1.5b-instruct-q4_k_m.gguf"),
            b"defg",
        )
        .expect("write");
        std::fs::write(root.join("translation/notes.txt"), b"ignored").expect("write");

        let store = ModelStore::discover(&root);
        assert_eq!(store.installed_bytes(), 7);
        let stt = store.installed_for(ModelRole::SpeechRecognition);
        assert_eq!(stt.len(), 1);
        assert_eq!(stt[0].descriptor.display_name, "Whisper Tiny");
        // A known catalog model with the wrong size is flagged as corrupt.
        assert!(matches!(stt[0].integrity, Some(Integrity::Corrupt { .. })));
        // An unknown GGUF is still usable, just not verified.
        let unknown = store.get(&ModelId::new("qwen2.5-1.5b-instruct-q4_k_m"));
        assert!(unknown.is_some());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn selection_persists_and_falls_back() {
        let root = temp_root("selection");
        std::fs::write(root.join("stt/ggml-tiny.bin"), b"abc").expect("write");
        std::fs::write(root.join("stt/ggml-base.bin"), b"abcd").expect("write");
        let mut store = ModelStore::discover(&root);
        // No selection: the first installed model is active.
        assert_eq!(
            store
                .active(ModelRole::SpeechRecognition)
                .map(|m| m.descriptor.model_id.clone()),
            Some(ModelId::new("ggml-base"))
        );
        store
            .select(ModelRole::SpeechRecognition, ModelId::new("ggml-tiny"))
            .expect("select");
        let reopened = ModelStore::discover(&root);
        assert_eq!(
            reopened
                .active(ModelRole::SpeechRecognition)
                .map(|m| m.descriptor.model_id.clone()),
            Some(ModelId::new("ggml-tiny"))
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn selecting_a_missing_model_fails() {
        let root = temp_root("missing-select");
        let mut store = ModelStore::discover(&root);
        assert!(matches!(
            store.select(ModelRole::SpeechRecognition, ModelId::new("nope")),
            Err(ModelError::NotInstalled(_))
        ));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn removal_frees_storage_and_clears_selection() {
        let root = temp_root("remove");
        std::fs::write(root.join("stt/ggml-tiny.bin"), b"abc").expect("write");
        let mut store = ModelStore::discover(&root);
        let id = ModelId::new("ggml-tiny");
        store
            .select(ModelRole::SpeechRecognition, id.clone())
            .expect("select");
        store.remove(&id).expect("remove");
        assert!(!root.join("stt/ggml-tiny.bin").exists());
        assert_eq!(store.installed_bytes(), 0);
        assert!(store.selection().speech.is_none());
        assert!(matches!(
            store.remove(&id),
            Err(ModelError::NotInstalled(_))
        ));
        std::fs::remove_dir_all(&root).ok();
    }
}
