//! Model Manager state: catalog browsing, background downloads with
//! progress and cancellation, selection, and deletion.
//!
//! Downloads run on a worker thread so the GPUI thread only reads a shared
//! state map. The map is the single source of truth for the overlay.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
};

use mox_core::{
    ids::ModelId,
    models::{format_size, ModelRole},
    ModelError,
};
use mox_models::{
    catalog::{self, CatalogEntry},
    download::{self, CancelFlag, DownloadError, DownloadProgress, Integrity, ProgressSink},
    store::{ModelStore, Selection},
};

/// State of one download job.
#[derive(Debug, Clone, PartialEq)]
pub enum JobState {
    Downloading(DownloadProgress),
    /// Bytes were received; the checksum is being verified / finalized.
    Verifying,
    Failed(String),
    /// Stopped by the user; the partial file is kept for a retry.
    Cancelled,
    /// Finished this run; the file is installed.
    Done,
}

impl JobState {
    pub fn is_active(&self) -> bool {
        matches!(self, JobState::Downloading(_) | JobState::Verifying)
    }
}

/// Shared job map written by download threads and read by the UI.
type Jobs = Arc<Mutex<BTreeMap<String, JobState>>>;

/// A row in the Model Manager overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRow {
    pub id: ModelId,
    pub display_name: String,
    pub role: ModelRole,
    pub size: Option<u64>,
    pub license: Option<String>,
    pub source: Option<String>,
    /// Installed file size on disk.
    pub installed_size: Option<u64>,
    pub integrity: Option<Integrity>,
    pub active: bool,
    pub job: Option<JobState>,
}

impl ModelRow {
    pub fn is_installed(&self) -> bool {
        self.installed_size.is_some()
    }

    /// Right-hand status text for the row.
    pub fn status_label(&self) -> String {
        if let Some(job) = &self.job {
            match job {
                JobState::Downloading(progress) => match progress.fraction() {
                    Some(fraction) => format!("{:.0}%", fraction * 100.0),
                    None => format!("{} received", format_size(progress.downloaded)),
                },
                JobState::Verifying => "Verifying…".to_owned(),
                JobState::Failed(error) => format!("Failed: {error}"),
                JobState::Cancelled => "Cancelled · retry".to_owned(),
                JobState::Done => "Installed".to_owned(),
            }
        } else if let Some(size) = self.installed_size {
            let corrupt = matches!(self.integrity, Some(Integrity::Corrupt { .. }));
            if corrupt {
                format!("Corrupt · {} · re-download", format_size(size))
            } else if self.active {
                format!("Active · {}", format_size(size))
            } else {
                format!("Installed · {}", format_size(size))
            }
        } else {
            self.size.map_or("Not installed".to_owned(), |size| {
                format!("Download · {}", format_size(size))
            })
        }
    }

    /// Progress fraction for the bar, when a download is running.
    pub fn progress_fraction(&self) -> Option<f32> {
        match &self.job {
            Some(JobState::Downloading(progress)) => progress.fraction(),
            Some(JobState::Verifying) => Some(1.0),
            _ => None,
        }
    }
}

/// Model Manager owned by the Setup window.
pub struct ModelManager {
    store: ModelStore,
    jobs: Jobs,
    cancels: Mutex<BTreeMap<String, CancelFlag>>,
}

impl ModelManager {
    /// Scan the model directory.
    pub fn discover(root: impl Into<PathBuf>) -> Self {
        let store = ModelStore::discover(root);
        Self {
            store,
            jobs: Arc::new(Mutex::new(BTreeMap::new())),
            cancels: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn store(&self) -> &ModelStore {
        &self.store
    }

    pub fn selection(&self) -> &Selection {
        self.store.selection()
    }

    /// Total installed bytes.
    pub fn installed_bytes(&self) -> u64 {
        self.store.installed_bytes()
    }

    /// Path of the active model for a role (used to start the runtime).
    pub fn active_path(&self, role: ModelRole) -> Option<PathBuf> {
        self.store.active(role).map(|model| model.path.clone())
    }

    /// Every catalog entry plus any installed models outside the catalog.
    pub fn rows(&self) -> Vec<ModelRow> {
        let jobs = self
            .jobs
            .lock()
            .map(|jobs| jobs.clone())
            .unwrap_or_default();
        let mut rows = Vec::new();
        for entry in catalog::CATALOG {
            let id = entry.model_id();
            let installed = self.store.get(&id);
            rows.push(ModelRow {
                display_name: entry.display_name.to_owned(),
                role: entry.role,
                size: Some(entry.size),
                license: Some(entry.license.to_owned()),
                source: Some(entry.source_url.to_owned()),
                installed_size: installed.map(|model| model.size),
                integrity: installed.and_then(|model| model.integrity.clone()),
                active: self
                    .store
                    .active(entry.role)
                    .is_some_and(|model| model.descriptor.model_id == id),
                job: jobs.get(entry.id).cloned(),
                id,
            });
        }
        for model in self.store.installed() {
            let id = model.descriptor.model_id.clone();
            if catalog::entry(id.as_str()).is_some() {
                continue;
            }
            rows.push(ModelRow {
                display_name: model.descriptor.display_name.clone(),
                role: model.descriptor.model_role,
                size: None,
                license: None,
                source: None,
                installed_size: Some(model.size),
                integrity: Some(Integrity::Verified),
                active: self
                    .store
                    .active(model.descriptor.model_role)
                    .is_some_and(|active| active.descriptor.model_id == id),
                job: None,
                id,
            });
        }
        rows
    }

    /// Re-read the model directory (after a download or deletion).
    pub fn refresh(&mut self) {
        self.store = ModelStore::discover(self.store.root().to_path_buf());
    }

    /// Start downloading a catalog entry on a worker thread.
    ///
    /// Returns `false` when a job for the same model is already running.
    pub fn start_download(&self, id: &str) -> bool {
        let Some(entry) = catalog::entry(id) else {
            return false;
        };
        let Ok(mut jobs) = self.jobs.lock() else {
            return false;
        };
        if jobs.get(id).is_some_and(JobState::is_active) {
            return false;
        }
        jobs.insert(
            id.to_owned(),
            JobState::Downloading(DownloadProgress {
                downloaded: 0,
                total: Some(entry.size),
                elapsed: std::time::Duration::ZERO,
            }),
        );
        drop(jobs);

        let cancel = CancelFlag::new();
        if let Ok(mut cancels) = self.cancels.lock() {
            cancels.insert(id.to_owned(), cancel.clone());
        }
        let jobs = Arc::clone(&self.jobs);
        let directory = self.store.root().join(entry.directory());
        let id = id.to_owned();
        thread::Builder::new()
            .name(format!("mox-download-{id}"))
            .spawn(move || {
                let mut progress = JobSink {
                    jobs: Arc::clone(&jobs),
                    id: id.clone(),
                };
                let result = download::download(entry, &directory, &cancel, &mut progress);
                let state = match result {
                    Ok(_) => JobState::Done,
                    Err(DownloadError::Cancelled) => JobState::Cancelled,
                    Err(DownloadError::Failed(error)) => JobState::Failed(error),
                };
                if let Ok(mut jobs) = jobs.lock() {
                    jobs.insert(id, state);
                }
            })
            .map(|_| true)
            .unwrap_or(false)
    }

    /// Request cancellation of a running download.
    pub fn cancel_download(&self, id: &str) {
        if let Ok(cancels) = self.cancels.lock() {
            if let Some(cancel) = cancels.get(id) {
                cancel.cancel();
            }
        }
    }

    /// Delete an installed model and refresh.
    pub fn remove(&mut self, id: &ModelId) -> Result<(), ModelError> {
        let result = self.store.remove(id);
        self.refresh();
        result
    }

    /// Make a model the active one for its role.
    pub fn select(&mut self, role: ModelRole, id: ModelId) -> Result<(), ModelError> {
        self.store.select(role, id)
    }

    /// Clear a finished/failed job marker so the row shows its file state.
    pub fn clear_job(&self, id: &str) {
        if let Ok(mut jobs) = self.jobs.lock() {
            if jobs.get(id).is_some_and(|job| !job.is_active()) {
                jobs.remove(id);
            }
        }
    }
}

/// Progress sink that writes into the shared job map.
struct JobSink {
    jobs: Jobs,
    id: String,
}

impl ProgressSink for JobSink {
    fn on_progress(&mut self, progress: DownloadProgress) {
        if let Ok(mut jobs) = self.jobs.lock() {
            let state = if progress
                .total
                .is_some_and(|total| progress.downloaded >= total)
            {
                JobState::Verifying
            } else {
                JobState::Downloading(progress)
            };
            jobs.insert(self.id.clone(), state);
        }
    }
}

/// Hands a row's id to a click handler.
pub fn entry_by_id(id: &str) -> Option<&'static CatalogEntry> {
    catalog::entry(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("mox-manager-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("mkdir");
        root
    }

    #[test]
    fn rows_cover_the_whole_catalog_with_status() {
        let root = temp_root("rows");
        let manager = ModelManager::discover(&root);
        let rows = manager.rows();
        assert_eq!(rows.len(), catalog::CATALOG.len());
        let tiny = rows
            .iter()
            .find(|row| row.id == ModelId::new("ggml-tiny"))
            .expect("tiny");
        assert!(!tiny.is_installed());
        assert!(tiny.status_label().starts_with("Download"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn installed_models_are_active_and_deletable() {
        let root = temp_root("installed");
        std::fs::create_dir_all(root.join("stt")).expect("mkdir");
        std::fs::write(root.join("stt/ggml-tiny.bin"), b"abc").expect("write");
        let mut manager = ModelManager::discover(&root);
        let row = manager
            .rows()
            .into_iter()
            .find(|row| row.id == ModelId::new("ggml-tiny"))
            .expect("tiny");
        assert!(row.is_installed());
        assert!(row.active);
        assert!(
            row.status_label().contains("Corrupt"),
            "{}",
            row.status_label()
        );
        manager.remove(&ModelId::new("ggml-tiny")).expect("remove");
        assert!(manager.rows().iter().all(|row| !row.is_installed()));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn cancelled_jobs_are_distinct_from_failures() {
        let root = temp_root("cancelled");
        let manager = ModelManager::discover(&root);
        let mut row = manager
            .rows()
            .into_iter()
            .find(|row| row.id == ModelId::new("ggml-tiny"))
            .expect("tiny");
        row.job = Some(JobState::Cancelled);
        assert_eq!(row.status_label(), "Cancelled · retry");
        assert!(!row.job.as_ref().is_some_and(JobState::is_active));
        row.job = Some(JobState::Failed("network error".to_owned()));
        assert!(row.status_label().starts_with("Failed:"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn unknown_download_ids_are_refused() {
        let root = temp_root("unknown");
        let manager = ModelManager::discover(&root);
        assert!(!manager.start_download("not-a-model"));
        std::fs::remove_dir_all(&root).ok();
    }
}
