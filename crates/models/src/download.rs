//! Resumable, verifiable model downloads.
//!
//! A download writes to `<target>.part` and only renames it to the final file
//! after the size and SHA-256 match the catalog. An interrupted download keeps
//! the `.part` file, and the next attempt resumes with an HTTP `Range` request
//! when the server honors it (otherwise it restarts).

use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use mox_core::ModelError;
use sha2::{Digest, Sha256};

use crate::catalog::CatalogEntry;

/// Cancellation flag shared with the caller's UI.
#[derive(Debug, Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Progress of one download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded: u64,
    /// Total bytes, when the server reported a size.
    pub total: Option<u64>,
    /// Wall time since the transfer started.
    pub elapsed: Duration,
}

impl DownloadProgress {
    /// Fraction in `0.0..=1.0`, when the total is known.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total?;
        (total > 0).then(|| (self.downloaded as f32 / total as f32).clamp(0.0, 1.0))
    }

    /// Bytes per second over the elapsed time so far.
    pub fn bytes_per_second(&self) -> Option<f64> {
        let seconds = self.elapsed.as_secs_f64();
        (seconds > 0.0).then(|| self.downloaded as f64 / seconds)
    }
}

/// Receives progress updates on the downloading thread.
pub trait ProgressSink {
    fn on_progress(&mut self, progress: DownloadProgress);
}

impl<F: FnMut(DownloadProgress)> ProgressSink for F {
    fn on_progress(&mut self, progress: DownloadProgress) {
        self(progress)
    }
}

/// Ignores progress (tests, scripted downloads).
pub struct NoProgress;

impl ProgressSink for NoProgress {
    fn on_progress(&mut self, _progress: DownloadProgress) {}
}

/// SHA-256 of a file, lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String, ModelError> {
    let mut file = File::open(path).map_err(|error| ModelError::Storage(error.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| ModelError::Storage(error.to_string()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok(digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>())
}

/// Outcome of verifying one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Integrity {
    /// Size and checksum match the catalog.
    Verified,
    /// The file is missing.
    Missing,
    /// Size or checksum differ; the file must be re-downloaded.
    Corrupt {
        found_size: u64,
        found_sha256: String,
    },
}

impl Integrity {
    pub fn is_verified(&self) -> bool {
        matches!(self, Integrity::Verified)
    }
}

/// Verify a file against a catalog entry.
pub fn verify(path: &Path, entry: &CatalogEntry) -> Result<Integrity, ModelError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Integrity::Missing)
        }
        Err(error) => return Err(ModelError::Storage(error.to_string())),
    };
    let found_size = metadata.len();
    if found_size != entry.size {
        return Ok(Integrity::Corrupt {
            found_size,
            found_sha256: String::new(),
        });
    }
    let found_sha256 = sha256_file(path)?;
    if found_sha256.eq_ignore_ascii_case(entry.sha256) {
        Ok(Integrity::Verified)
    } else {
        Ok(Integrity::Corrupt {
            found_size,
            found_sha256,
        })
    }
}

/// Result of a completed download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    pub path: PathBuf,
    pub bytes: u64,
    /// True when an earlier partial file was continued.
    pub resumed_from: u64,
    pub elapsed: Duration,
}

/// Error surface for downloads: cancellation is distinct from failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownloadError::Cancelled => f.write_str("the download was cancelled"),
            DownloadError::Failed(message) => write!(f, "the download failed: {message}"),
        }
    }
}

impl std::error::Error for DownloadError {}

/// Partial file used while downloading `target`.
pub fn part_path(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// Open an HTTP GET, resuming from `offset` when it is non-zero.
fn open(entry: &CatalogEntry, offset: u64) -> Result<ureq::Body, DownloadError> {
    let mut request = ureq::get(entry.source_url);
    if offset > 0 {
        request = request.header("Range", format!("bytes={offset}-"));
    }
    let response = request
        .call()
        .map_err(|error| DownloadError::Failed(error.to_string()))?;
    Ok(response.into_body())
}

/// Download `entry` into `directory`, resuming a partial file and verifying
/// the result before finalizing it.
pub fn download(
    entry: &CatalogEntry,
    directory: &Path,
    cancel: &CancelFlag,
    progress: &mut dyn ProgressSink,
) -> Result<DownloadOutcome, DownloadError> {
    let started = Instant::now();
    std::fs::create_dir_all(directory).map_err(|error| DownloadError::Failed(error.to_string()))?;
    let target = directory.join(format!("{}.{}", entry.id, entry.extension()));
    let part = part_path(&target);

    // A complete file that verifies is reused instead of re-downloaded.
    if verify(&target, entry)
        .map_err(|e| DownloadError::Failed(e.to_string()))?
        .is_verified()
    {
        return Ok(DownloadOutcome {
            path: target,
            bytes: entry.size,
            resumed_from: 0,
            elapsed: started.elapsed(),
        });
    }

    let mut resumed_from = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if resumed_from > entry.size {
        // Stale partial from another file version: start over.
        let _ = std::fs::remove_file(&part);
        resumed_from = 0;
    }

    let body = open(entry, resumed_from)?;
    let total = body.content_length().or(Some(entry.size));
    let mut body = body.into_reader();
    // The server may ignore Range and send the whole file again.
    let restarted = resumed_from > 0 && total.is_some_and(|t| t == entry.size);
    if restarted {
        resumed_from = 0;
    }

    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed_from > 0)
        .truncate(resumed_from == 0)
        .open(&part)
        .map_err(|error| DownloadError::Failed(error.to_string()))?;
    if resumed_from > 0 {
        file.seek(SeekFrom::Start(resumed_from))
            .map_err(|error| DownloadError::Failed(error.to_string()))?;
    }

    let mut downloaded = resumed_from;
    let mut buffer = vec![0u8; 256 * 1024];
    let mut last_report = Instant::now();
    loop {
        if cancel.is_cancelled() {
            file.flush().ok();
            return Err(DownloadError::Cancelled);
        }
        let read = match body.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) => return Err(DownloadError::Failed(error.to_string())),
        };
        file.write_all(&buffer[..read])
            .map_err(|error| DownloadError::Failed(error.to_string()))?;
        downloaded += read as u64;
        if last_report.elapsed() >= Duration::from_millis(100) {
            last_report = Instant::now();
            progress.on_progress(DownloadProgress {
                downloaded,
                total,
                elapsed: started.elapsed(),
            });
        }
    }
    file.flush()
        .and_then(|_| file.sync_all())
        .map_err(|error| DownloadError::Failed(error.to_string()))?;
    drop(file);
    progress.on_progress(DownloadProgress {
        downloaded,
        total,
        elapsed: started.elapsed(),
    });

    if downloaded != entry.size {
        return Err(DownloadError::Failed(format!(
            "size mismatch: received {downloaded} bytes, expected {}",
            entry.size
        )));
    }

    // Verify before finalizing so a corrupt transfer never becomes the active
    // model file.
    let integrity = verify(&part, entry).map_err(|e| DownloadError::Failed(e.to_string()))?;
    if !integrity.is_verified() {
        let _ = std::fs::remove_file(&part);
        return Err(DownloadError::Failed(
            "checksum verification failed".to_owned(),
        ));
    }

    std::fs::rename(&part, &target).map_err(|error| DownloadError::Failed(error.to_string()))?;
    Ok(DownloadOutcome {
        path: target,
        bytes: downloaded,
        resumed_from,
        elapsed: started.elapsed(),
    })
}

/// Download synchronously with no progress reporting (tests, CLI helpers).
pub fn download_silent(
    entry: &CatalogEntry,
    directory: &Path,
    cancel: &CancelFlag,
) -> Result<DownloadOutcome, DownloadError> {
    download(entry, directory, cancel, &mut NoProgress)
}
