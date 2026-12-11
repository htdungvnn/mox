//! Smart Cleaner: reviewed rules for reclaiming disk space safely.
//!
//! A file is never considered deletable just because it lives inside a cache
//! directory. Every category uses explicit, reviewed rules, and every target
//! is re-validated immediately before it is moved to the Trash.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::safety::{self, dir_size};
use super::uninstaller::InstalledIndex;
use super::{Cancel, MoxError, Progress, Result};

/// Logs older than this are eligible for cleanup.
pub const LOG_MIN_AGE: Duration = Duration::from_secs(7 * 86_400);
/// Temporary files older than this are eligible for cleanup.
pub const TEMP_MIN_AGE: Duration = Duration::from_secs(3 * 86_400);
/// Leftover candidates modified within the last day are skipped (an app may
/// still be installing or updating).
pub const LEFTOVER_MIN_AGE: Duration = Duration::from_secs(86_400);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    AppCache,
    UserLogs,
    TempFiles,
    AppLeftovers,
    Trash,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::AppCache,
        Category::UserLogs,
        Category::TempFiles,
        Category::AppLeftovers,
        Category::Trash,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::AppCache => "Application Cache",
            Category::UserLogs => "User Logs",
            Category::TempFiles => "Temporary Files",
            Category::AppLeftovers => "App Leftovers",
            Category::Trash => "Trash",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupItem {
    pub path: PathBuf,
    pub category: Category,
    pub size: u64,
    pub note: String,
    pub confidence: Confidence,
    pub selected: bool,
}

/// Filesystem roots the cleaner operates on. Platform-independent so tests
/// can inject fixture trees.
#[derive(Debug, Clone)]
pub struct CleanupRoots {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub home: PathBuf,
    pub caches: PathBuf,
    pub logs: PathBuf,
    pub app_support: PathBuf,
    pub preferences: PathBuf,
    pub containers: PathBuf,
    pub group_containers: PathBuf,
    pub saved_state: PathBuf,
    pub http_storages: PathBuf,
    pub developer: PathBuf,
    pub temp: PathBuf,
    pub trash: PathBuf,
}

impl CleanupRoots {
    pub fn for_home(home: &Path) -> Self {
        let library = home.join("Library");
        Self {
            home: home.to_path_buf(),
            caches: library.join("Caches"),
            logs: library.join("Logs"),
            app_support: library.join("Application Support"),
            preferences: library.join("Preferences"),
            containers: library.join("Containers"),
            group_containers: library.join("Group Containers"),
            saved_state: library.join("Saved Application State"),
            http_storages: library.join("HTTPStorages"),
            developer: library.join("Developer"),
            temp: std::env::temp_dir(),
            trash: home.join(".Trash"),
        }
    }

    /// The only directories the cleaner may ever delete from.
    pub fn approved_roots(&self) -> Vec<PathBuf> {
        vec![
            self.caches.clone(),
            self.logs.clone(),
            self.app_support.clone(),
            self.preferences.clone(),
            self.containers.clone(),
            self.group_containers.clone(),
            self.saved_state.clone(),
            self.http_storages.clone(),
            self.developer.clone(),
            self.temp.clone(),
            self.trash.clone(),
        ]
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ScanOutcome {
    pub items: Vec<CleanupItem>,
    pub trash_size: u64,
    pub errors: Vec<String>,
    pub duration_ms: u128,
}

impl ScanOutcome {
    pub fn total_reclaimable(&self) -> u64 {
        self.items
            .iter()
            .filter(|item| item.category != Category::Trash)
            .map(|item| item.size)
            .sum()
    }

    pub fn selected_reclaimable(&self) -> u64 {
        self.items
            .iter()
            .filter(|item| item.selected && item.category != Category::Trash)
            .map(|item| item.size)
            .sum()
    }

    /// Items grouped by category, preserving canonical category order.
    pub fn grouped(&self) -> Vec<(Category, Vec<&CleanupItem>)> {
        Category::ALL
            .iter()
            .map(|cat| {
                (
                    *cat,
                    self.items
                        .iter()
                        .filter(|item| item.category == *cat)
                        .collect::<Vec<&CleanupItem>>(),
                )
            })
            .filter(|(_, items)| !items.is_empty())
            .collect()
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct CleanupReport {
    pub moved: usize,
    pub failed: usize,
    pub bytes_reclaimed: u64,
    pub failures: Vec<String>,
}

struct Collector<'a> {
    roots: &'a CleanupRoots,
    cancel: Option<Arc<Cancel>>,
    progress: Option<Arc<Progress>>,
    items: Vec<CleanupItem>,
    errors: Vec<String>,
}

impl<'a> Collector<'a> {
    fn cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.is_cancelled())
    }

    fn push(&mut self, item: CleanupItem) {
        if self.items.len() < 20_000 {
            self.items.push(item);
        }
    }

    fn push_dir(
        &mut self,
        path: PathBuf,
        category: Category,
        note: String,
        confidence: Confidence,
    ) {
        let size = dir_size(&path);
        if let Some(p) = &self.progress {
            p.add_file(size);
        }
        self.push(CleanupItem {
            path,
            category,
            size,
            note,
            confidence,
            selected: confidence == Confidence::High,
        });
    }

    fn age(&self, path: &Path) -> Option<Duration> {
        let modified = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
        SystemTime::now().duration_since(modified).ok()
    }
}

fn read_entries(collector: &mut Collector, dir: &Path) -> Vec<std::fs::DirEntry> {
    match std::fs::read_dir(dir) {
        Ok(read) => read.flatten().collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Roots that do not exist on this machine (e.g. Xcode dirs) are
            // simply empty, not an error.
            Vec::new()
        }
        Err(err) => {
            collector.errors.push(format!("{}: {err}", dir.display()));
            Vec::new()
        }
    }
}

fn entry_name(entry: &std::fs::DirEntry) -> String {
    entry.file_name().to_string_lossy().into_owned()
}

/// Curated, reviewed cache locations that are safe to remove wholesale.
const SAFE_CACHE_DIRS: &[&str] = &["Homebrew", "pip", "pnpm", "yarn", "ms-playwright"];

/// Reviewed subdirectory names inside per-app cache bundles that hold
/// disposable HTTP/GPU/shader caches.
const SAFE_CACHE_SUBDIRS: &[&str] = &[
    "cache",
    "code cache",
    "gpucache",
    "cacheddata",
    "shadercache",
    "dawncache",
    "grshadercache",
    "fscacheddata",
    "crashpad",
];

fn scan_caches(collector: &mut Collector) {
    let roots = collector.roots;
    // Xcode / simulator caches (reviewed, regenerable).
    let derived = roots.developer.join("Xcode/DerivedData");
    for entry in read_entries(collector, &derived) {
        collector.push_dir(
            entry.path(),
            Category::AppCache,
            "Xcode DerivedData".into(),
            Confidence::High,
        );
    }
    let sim_caches = roots.developer.join("CoreSimulator/Caches");
    for entry in read_entries(collector, &sim_caches) {
        collector.push_dir(
            entry.path(),
            Category::AppCache,
            "Simulator cache".into(),
            Confidence::High,
        );
    }
    // Per-app caches under ~/Library/Caches.
    for entry in read_entries(collector, &roots.caches) {
        let name = entry_name(&entry);
        let path = entry.path();
        if name == ".DS_Store" || name == "TemporaryItems" {
            continue;
        }
        let meta = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if !meta.is_dir() {
            continue;
        }
        if SAFE_CACHE_DIRS
            .iter()
            .any(|safe| safe.eq_ignore_ascii_case(&name))
        {
            collector.push_dir(
                path,
                Category::AppCache,
                "known safe cache".into(),
                Confidence::High,
            );
            continue;
        }
        // Reviewed subdirectories of third-party app caches (e.g.
        // Google/Chrome/Default/Cache). Bounded-depth search by directory
        // name so nested app bundles are covered too.
        scan_cache_subdirs(collector, &path, &name, 0);
    }
}

/// Maximum depth below an app cache directory to look for reviewed
/// disposable-cache directory names.
const CACHE_SUBDIR_MAX_DEPTH: usize = 4;

fn scan_cache_subdirs(collector: &mut Collector, dir: &Path, app_name: &str, depth: usize) {
    if depth > CACHE_SUBDIR_MAX_DEPTH || collector.cancelled() {
        return;
    }
    for sub in read_entries(collector, dir) {
        let sub_name = entry_name(&sub);
        let sub_path = sub.path();
        let sub_meta = match sub.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if !sub_meta.is_dir() {
            continue;
        }
        if SAFE_CACHE_SUBDIRS
            .iter()
            .any(|safe| safe.eq_ignore_ascii_case(&sub_name))
        {
            collector.push_dir(
                sub_path,
                Category::AppCache,
                format!("{app_name} cache data"),
                Confidence::High,
            );
        } else {
            scan_cache_subdirs(collector, &sub_path, app_name, depth + 1);
        }
    }
}

fn scan_logs(collector: &mut Collector) {
    let logs = collector.roots.logs.clone();
    for entry in read_entries(collector, &logs) {
        if collector.cancelled() {
            return;
        }
        let path = entry.path();
        let meta = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if meta.is_dir() {
            let mut files = Vec::new();
            let mut all_old = true;
            for file in walkdir::WalkDir::new(&path)
                .follow_links(false)
                .into_iter()
                .flatten()
            {
                if collector.cancelled() {
                    return;
                }
                if !file.file_type().is_file() {
                    continue;
                }
                let size = file.metadata().map(|m| m.len()).unwrap_or(0);
                let age_ok = collector
                    .age(file.path())
                    .is_some_and(|age| age >= LOG_MIN_AGE);
                all_old &= age_ok;
                if age_ok {
                    files.push((file.path().to_path_buf(), size));
                }
            }
            if all_old && !files.is_empty() {
                collector.push_dir(
                    path,
                    Category::UserLogs,
                    "all log files are old".into(),
                    Confidence::High,
                );
            } else {
                for (file, size) in files {
                    collector.push(CleanupItem {
                        path: file,
                        category: Category::UserLogs,
                        size,
                        note: "old log file".into(),
                        confidence: Confidence::High,
                        selected: true,
                    });
                }
            }
        } else if meta.is_file() && collector.age(&path).is_some_and(|age| age >= LOG_MIN_AGE) {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            collector.push(CleanupItem {
                path,
                category: Category::UserLogs,
                size,
                note: "old log file".into(),
                confidence: Confidence::High,
                selected: true,
            });
        }
    }
}

fn scan_temp_files(collector: &mut Collector) {
    let roots = collector.roots;
    for temp_dir in [roots.temp.clone(), roots.caches.join("TemporaryItems")] {
        for entry in read_entries(collector, &temp_dir) {
            if collector.cancelled() {
                return;
            }
            let path = entry.path();
            let meta = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            // Only regular files and directories; sockets/fifos are skipped.
            if !(meta.is_file() || meta.is_dir()) {
                continue;
            }
            if collector.age(&path).is_some_and(|age| age >= TEMP_MIN_AGE) {
                collector.push_dir(
                    path,
                    Category::TempFiles,
                    "old temporary file".into(),
                    Confidence::High,
                );
            }
        }
    }
}

/// Generic names that must never be treated as app leftovers.
const GENERIC_NAMES: &[&str] = &[
    "tmp", "temp", "cache", "caches", "logs", "data", "local", "saved",
];

fn scan_leftovers(collector: &mut Collector, installed: &InstalledIndex) {
    let roots = collector.roots;
    type Location = (&'static str, PathBuf);
    let locations: Vec<Location> = vec![
        ("Application Support", roots.app_support.clone()),
        ("Caches", roots.caches.clone()),
        ("Preferences", roots.preferences.clone()),
        ("Containers", roots.containers.clone()),
        ("Group Containers", roots.group_containers.clone()),
        ("Logs", roots.logs.clone()),
        ("Saved Application State", roots.saved_state.clone()),
        ("HTTPStorages", roots.http_storages.clone()),
    ];

    for (label, dir) in locations {
        for entry in read_entries(collector, &dir) {
            if collector.cancelled() {
                return;
            }
            let path = entry.path();
            let name = entry_name(&entry);
            if name.starts_with('.') || name.starts_with("com.apple") {
                continue;
            }
            // Group Containers use `group.<id>`; compare the id part.
            let token = name
                .strip_prefix("group.")
                .unwrap_or(&name)
                .trim_end_matches(".plist")
                .trim_end_matches(".savedState")
                .to_string();
            if token.is_empty()
                || GENERIC_NAMES.contains(&super::normalize_identifier(&token).as_str())
            {
                continue;
            }
            if installed.matches_id(&token) || installed.matches_name(&token) {
                continue;
            }
            // Skip very recent entries: an app may be mid-install.
            if collector
                .age(&path)
                .is_some_and(|age| age < LEFTOVER_MIN_AGE)
            {
                continue;
            }
            let confidence = if super::is_bundle_id_like(&token) {
                Confidence::Medium
            } else {
                Confidence::Low
            };
            let meta = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if !(meta.is_dir() || meta.is_file()) {
                continue;
            }
            let size = if meta.is_dir() {
                dir_size(&path)
            } else {
                entry.metadata().map(|m| m.len()).unwrap_or(0)
            };
            if size == 0 {
                continue;
            }
            collector.push(CleanupItem {
                path,
                category: Category::AppLeftovers,
                size,
                note: format!("no installed app matches ({label})"),
                confidence,
                selected: confidence == Confidence::High,
            });
        }
    }
}

/// Scan all cleanup categories and classify the results.
///
/// `installed` describes the applications currently installed, so that data
/// belonging to live apps is never proposed as a leftover.
pub fn scan(
    roots: &CleanupRoots,
    installed: &InstalledIndex,
    cancel: Option<Arc<Cancel>>,
    progress: Option<Arc<Progress>>,
) -> Result<ScanOutcome> {
    let started = std::time::Instant::now();
    let cancelled =
        |cancel: &Option<Arc<Cancel>>| cancel.as_ref().is_some_and(|c| c.is_cancelled());
    if cancelled(&cancel) {
        return Err(MoxError::Cancelled);
    }
    let mut collector = Collector {
        roots,
        cancel,
        progress,
        items: Vec::new(),
        errors: Vec::new(),
    };

    scan_caches(&mut collector);
    if collector.cancelled() {
        return Err(MoxError::Cancelled);
    }
    scan_logs(&mut collector);
    if collector.cancelled() {
        return Err(MoxError::Cancelled);
    }
    scan_temp_files(&mut collector);
    if collector.cancelled() {
        return Err(MoxError::Cancelled);
    }
    scan_leftovers(&mut collector, installed);
    if collector.cancelled() {
        return Err(MoxError::Cancelled);
    }

    // Trash usage + explicit empty action.
    let trash_size = if roots.trash.is_dir() {
        dir_size(&roots.trash)
    } else {
        0
    };
    collector.push(CleanupItem {
        path: roots.trash.clone(),
        category: Category::Trash,
        size: trash_size,
        note: "empty the Trash".into(),
        confidence: Confidence::High,
        selected: false,
    });

    collector.items.sort_by(|a, b| {
        let cat = |c: Category| Category::ALL.iter().position(|x| *x == c).unwrap_or(99);
        cat(a.category)
            .cmp(&cat(b.category))
            .then(b.size.cmp(&a.size))
            .then(a.path.cmp(&b.path))
    });

    Ok(ScanOutcome {
        items: collector.items,
        trash_size,
        errors: collector.errors,
        duration_ms: started.elapsed().as_millis(),
    })
}

/// Execute a confirmed cleanup: move every selected item to the Trash
/// (or empty the Trash for the Trash pseudo-item). Failures are collected
/// and reported; execution never aborts the whole batch because one path
/// went missing.
pub fn execute(items: &[CleanupItem], roots: &CleanupRoots) -> Result<CleanupReport> {
    let _guard = safety::DestructiveGuard::acquire()?;
    let approved = roots.approved_roots();
    let mut report = CleanupReport::default();
    for item in items {
        let result: Result<(usize, u64)> = if item.path == roots.trash {
            safety::clear_directory(&roots.trash).map(|(removed, bytes, _)| (removed, bytes))
        } else {
            safety::validate_cleanup_target(&item.path, &approved)
                .and_then(|_| safety::move_to_trash(&item.path, &roots.trash))
                .map(|bytes| (1, bytes))
        };
        match result {
            Ok((moved, bytes)) => {
                report.moved += moved;
                report.bytes_reclaimed += bytes;
            }
            Err(err) => {
                report.failed += 1;
                report
                    .failures
                    .push(format!("{}: {err}", item.path.display()));
            }
        }
    }
    Ok(report)
}
