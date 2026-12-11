//! Disk Analyzer: streaming, bounded, cancellable parallel filesystem scan.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rayon::prelude::*;

use super::{Cancel, MoxError, Progress, Result};

#[derive(Debug, Clone, Copy, Default)]
pub struct ScanOptions {
    /// Keep the N largest files (0 disables the largest-file list).
    pub top_files: usize,
}

impl ScanOptions {
    pub fn with_top_files(top_files: usize) -> Self {
        Self { top_files }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ChildEntry {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub files: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ScanStats {
    pub root: PathBuf,
    pub total_size: u64,
    pub total_files: u64,
    pub total_dirs: u64,
    pub error_count: u64,
    pub error_samples: Vec<String>,
    pub duration_ms: u128,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ScanResult {
    pub stats: ScanStats,
    /// Largest files, descending by size.
    pub largest_files: Vec<FileEntry>,
    /// Direct children of the scanned root, descending by size.
    pub children: Vec<ChildEntry>,
}

#[derive(Debug, Default, Clone, Copy)]
struct DirStats {
    size: u64,
    files: u64,
    dirs: u64,
}

struct Shared {
    cancel: Option<Arc<Cancel>>,
    progress: Option<Arc<Progress>>,
    top: Mutex<BinaryHeap<Reverse<(u64, PathBuf)>>>,
    top_files: usize,
    error_count: AtomicU64,
    dir_count: AtomicU64,
    error_samples: Mutex<Vec<String>>,
    hardlinks: Mutex<HashSet<(u64, u64)>>,
}

impl Shared {
    fn cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.is_cancelled())
    }

    fn tick(&self) -> Result<()> {
        if self.cancelled() {
            Err(MoxError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn record_error(&self, path: &Path, err: &std::io::Error) {
        self.error_count.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut samples) = self.error_samples.lock() {
            if samples.len() < 20 {
                samples.push(format!("{}: {}", path.display(), err));
            }
        }
    }

    /// Register a regular file. Returns `false` for a duplicate hard link
    /// (each physical file is counted once); the caller then skips the size
    /// but still counts the directory entry.
    fn count_file(&self, path: &Path, size: u64, meta: &std::fs::Metadata) -> bool {
        // Hard links: count each physical file once (only consult the shared
        // set when nlink > 1, which is rare, keeping memory bounded).
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() > 1 {
                let key = (meta.dev(), meta.ino());
                let duplicate = self
                    .hardlinks
                    .lock()
                    .map(|mut set| !set.insert(key))
                    .unwrap_or(false);
                if duplicate {
                    return false;
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
        }
        if let Some(p) = &self.progress {
            p.add_file(size);
        }
        if self.top_files > 0 {
            if let Ok(mut heap) = self.top.lock() {
                if heap.len() < self.top_files {
                    heap.push(Reverse((size, path.to_path_buf())));
                } else if let Some(Reverse((min_size, _))) = heap.peek() {
                    if size > *min_size {
                        heap.pop();
                        heap.push(Reverse((size, path.to_path_buf())));
                    }
                }
            }
        }
        true
    }
}

fn scan_dir(dir: &Path, shared: &Shared, out: &mut DirStats) -> Result<()> {
    shared.dir_count.fetch_add(1, Ordering::Relaxed);
    shared.tick()?;
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) => {
            shared.record_error(dir, &e);
            return Ok(());
        }
    };
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in read.flatten() {
        if shared.cancelled() {
            return Err(MoxError::Cancelled);
        }
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                shared.record_error(&entry.path(), &e);
                continue;
            }
        };
        let path = entry.path();
        if file_type.is_symlink() {
            // Never follow symbolic links.
            continue;
        }
        if file_type.is_dir() {
            subdirs.push(path);
        } else if file_type.is_file() {
            match entry.metadata() {
                Ok(meta) => {
                    let size = meta.len();
                    if shared.count_file(&path, size, &meta) {
                        out.size += size;
                    }
                    out.files += 1;
                }
                Err(e) => {
                    shared.record_error(&path, &e);
                    out.files += 1;
                }
            }
        }
    }
    // Bounded parallel recursion: rayon's pool limits actual concurrency; the
    // recursion depth is bounded by the filesystem depth.
    let child_stats: Vec<DirStats> = subdirs
        .par_iter()
        .map(|sub| {
            let mut stats = DirStats::default();
            let _ = scan_dir(sub, shared, &mut stats);
            stats
        })
        .collect();
    for stats in child_stats {
        out.size += stats.size;
        out.files += stats.files;
        out.dirs += stats.dirs + 1;
    }
    Ok(())
}

/// Scan `root` recursively. Returns per-child aggregates for navigation,
/// the largest files, and cumulative stats. Never follows symlinks.
pub fn scan(
    root: &Path,
    opts: ScanOptions,
    cancel: Option<Arc<Cancel>>,
    progress: Option<Arc<Progress>>,
) -> Result<ScanResult> {
    let meta = std::fs::symlink_metadata(root)
        .map_err(|e| MoxError::NotFound(format!("{}: {e}", root.display())))?;
    if meta.is_symlink() {
        return Err(MoxError::UnsafeOperation(format!(
            "refusing to scan a symbolic link: {}",
            root.display()
        )));
    }
    if !meta.is_dir() {
        return Err(MoxError::Other(format!(
            "not a directory: {}",
            root.display()
        )));
    }
    if let Some(cancel) = &cancel {
        if cancel.is_cancelled() {
            return Err(MoxError::Cancelled);
        }
    }
    let started = Instant::now();
    let shared = Arc::new(Shared {
        cancel,
        progress,
        top: Mutex::new(BinaryHeap::new()),
        top_files: opts.top_files.min(10_000),
        error_count: AtomicU64::new(0),
        dir_count: AtomicU64::new(1), // the root itself
        error_samples: Mutex::new(Vec::new()),
        hardlinks: Mutex::new(HashSet::new()),
    });

    let mut root_files: Vec<ChildEntry> = Vec::new();
    let mut subdirs: Vec<PathBuf> = Vec::new();
    let read = std::fs::read_dir(root).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            MoxError::PermissionDenied(root.display().to_string())
        }
        _ => MoxError::Io(e),
    })?;
    for entry in read.flatten() {
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                shared.record_error(&entry.path(), &e);
                continue;
            }
        };
        let path = entry.path();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            subdirs.push(path);
        } else if file_type.is_file() {
            let size = match entry.metadata() {
                Ok(m) => {
                    let size = m.len();
                    if !shared.count_file(&path, size, &m) {
                        continue; // duplicate hard link: entry listed, size skipped
                    }
                    size
                }
                Err(e) => {
                    shared.record_error(&path, &e);
                    0
                }
            };
            root_files.push(ChildEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                path,
                size,
                files: 1,
                is_dir: false,
            });
        }
    }
    shared.tick()?;

    let dir_children: Vec<ChildEntry> = subdirs
        .par_iter()
        .map(|dir| {
            let mut stats = DirStats::default();
            let _ = scan_dir(dir, &shared, &mut stats);
            ChildEntry {
                path: dir.clone(),
                name: dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dir.display().to_string()),
                size: stats.size,
                files: stats.files,
                is_dir: true,
            }
        })
        .collect();
    shared.tick()?;

    let mut total_size = 0u64;
    let mut total_files = 0u64;
    for child in &dir_children {
        total_size += child.size;
        total_files += child.files;
    }
    for child in &root_files {
        total_size += child.size;
        total_files += child.files;
    }
    // Every directory entered during the walk (the root itself included) is
    // counted once by scan_dir / the root loop.
    let total_dirs = shared.dir_count.load(Ordering::Relaxed);

    let mut largest_files: Vec<FileEntry> = {
        let heap = shared.top.lock().map(|mut h| {
            h.drain()
                .map(|Reverse((size, path))| FileEntry { path, size })
                .collect::<Vec<_>>()
        });
        heap.unwrap_or_default()
    };
    largest_files.sort_by(|a, b| b.size.cmp(&a.size).then(a.path.cmp(&b.path)));

    let mut children = dir_children;
    children.extend(root_files);
    children.sort_by(|a, b| b.size.cmp(&a.size).then(a.name.cmp(&b.name)));

    let error_count = shared.error_count.load(Ordering::Relaxed);
    let error_samples = shared
        .error_samples
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();

    Ok(ScanResult {
        stats: ScanStats {
            root: root.to_path_buf(),
            total_size,
            total_files,
            total_dirs,
            error_count,
            error_samples,
            duration_ms: started.elapsed().as_millis(),
        },
        largest_files,
        children,
    })
}

/// `(total, available)` bytes for the filesystem containing `path`.
pub fn disk_capacity(path: &Path) -> Option<(u64, u64)> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut best: Option<(usize, u64, u64)> = None;
    for disk in disks.list() {
        let mount = disk.mount_point();
        if path.starts_with(mount) {
            let depth = mount.components().count();
            if best.is_none() || depth > best.unwrap().0 {
                best = Some((depth, disk.total_space(), disk.available_space()));
            }
        }
    }
    best.map(|(_, total, available)| (total, available))
}
