//! App Uninstaller: application discovery, related-file matching and safe
//! removal planning/execution.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::cleaner::{CleanupRoots, Confidence};
use super::safety::{self, dir_size};
use super::{home_dir, normalize_identifier, MoxError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AppSource {
    User,
    Homebrew,
    MacAppStore,
    System,
}

impl AppSource {
    pub fn label(self) -> &'static str {
        match self {
            AppSource::User => "App",
            AppSource::Homebrew => "Homebrew",
            AppSource::MacAppStore => "App Store",
            AppSource::System => "System",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AppInfo {
    pub name: String,
    pub bundle_id: Option<String>,
    pub version: Option<String>,
    pub path: PathBuf,
    pub size: u64,
    pub source: AppSource,
    pub protected: bool,
    pub is_running: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RelatedFile {
    pub path: PathBuf,
    pub size: u64,
    pub confidence: Confidence,
    pub matched_by: String,
    pub selected: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RemovalPlan {
    pub app: AppInfo,
    /// High-confidence items are selected by default; uncertain ones are not.
    pub related: Vec<RelatedFile>,
}

impl RemovalPlan {
    pub fn total_bytes(&self, include_uncertain: bool) -> u64 {
        self.app.size
            + self
                .related
                .iter()
                .filter(|r| include_uncertain || r.selected)
                .map(|r| r.size)
                .sum::<u64>()
    }

    pub fn uncertain_count(&self) -> usize {
        self.related.iter().filter(|r| !r.selected).count()
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct UninstallReport {
    pub removed: usize,
    pub failed: usize,
    pub bytes_reclaimed: u64,
    pub failures: Vec<String>,
}

/// Snapshot of running processes used to refuse uninstalling live apps.
#[derive(Debug, Clone, Default)]
pub struct RunningApps {
    exe_paths: Vec<PathBuf>,
}

impl RunningApps {
    pub fn none() -> Self {
        Self::default()
    }

    /// Detect running applications from the live process table.
    pub fn detect() -> Self {
        let mut sys = sysinfo::System::new();
        sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
        let mut exe_paths: Vec<PathBuf> = sys
            .processes()
            .values()
            .filter_map(|p| p.exe().map(Path::to_path_buf))
            .collect();
        exe_paths.sort();
        exe_paths.dedup();
        Self { exe_paths }
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn from_paths(paths: Vec<PathBuf>) -> Self {
        Self { exe_paths: paths }
    }

    pub fn is_running_path(&self, path: &Path) -> bool {
        self.exe_paths.iter().any(|exe| exe.starts_with(path))
    }

    pub fn is_running(&self, app: &AppInfo) -> bool {
        self.is_running_path(&app.path)
    }
}

/// Identity index of installed applications, used to avoid proposing data of
/// live applications as leftovers.
#[derive(Debug, Clone, Default)]
pub struct InstalledIndex {
    bundle_ids: HashSet<String>,
    names: HashSet<String>,
}

impl InstalledIndex {
    pub fn from_apps(apps: &[AppInfo]) -> Self {
        let mut index = Self::default();
        for app in apps {
            if let Some(id) = &app.bundle_id {
                index.bundle_ids.insert(id.clone());
            }
            index.names.insert(normalize_identifier(&app.name));
        }
        index
    }

    /// True when `candidate` plausibly belongs to an installed application.
    /// Also matches identifier prefixes so `com.foo` data is kept while
    /// `com.foo.Bar` is installed.
    pub fn matches_id(&self, candidate: &str) -> bool {
        let candidate = candidate
            .trim()
            .strip_prefix("group.")
            .unwrap_or(candidate.trim());
        if candidate.is_empty() {
            return false;
        }
        self.bundle_ids.iter().any(|id| {
            id == candidate
                || id.starts_with(&format!("{candidate}."))
                || candidate.starts_with(&format!("{id}."))
        })
    }

    pub fn matches_name(&self, candidate: &str) -> bool {
        self.names.contains(&normalize_identifier(candidate))
    }
}

/// Default application directories. `/System/Applications` is listed for
/// discovery but its contents are always protected.
pub fn default_app_dirs() -> Vec<PathBuf> {
    #[allow(unused_mut)]
    let mut dirs = vec![
        PathBuf::from("/Applications"),
        home_dir().join("Applications"),
    ];
    #[cfg(target_os = "macos")]
    dirs.push(PathBuf::from("/System/Applications"));
    dirs
}

fn classify_source(path: &Path) -> AppSource {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let canonical = canonical.to_string_lossy();
    let literal = path.to_string_lossy();
    if canonical.contains("/Caskroom/") || literal.contains("/Caskroom/") {
        return AppSource::Homebrew;
    }
    if path.join("Contents/_MASReceipt/receipt").is_file() {
        return AppSource::MacAppStore;
    }
    if canonical.starts_with("/System/") || literal.starts_with("/System/") {
        return AppSource::System;
    }
    AppSource::User
}

fn read_info_plist(bundle: &Path) -> Option<(Option<String>, Option<String>, Option<String>)> {
    let file = std::fs::File::open(bundle.join("Contents/Info.plist")).ok()?;
    let value = plist::Value::from_reader(std::io::BufReader::new(file)).ok()?;
    let dict = value.as_dictionary()?;
    let bundle_id = dict
        .get("CFBundleIdentifier")
        .and_then(plist::Value::as_string)
        .map(str::to_string);
    let name = dict
        .get("CFBundleName")
        .or_else(|| dict.get("CFBundleDisplayName"))
        .or_else(|| dict.get("CFBundleExecutable"))
        .and_then(plist::Value::as_string)
        .map(str::to_string);
    let version = dict
        .get("CFBundleShortVersionString")
        .and_then(plist::Value::as_string)
        .map(str::to_string);
    Some((name, bundle_id, version))
}

/// Discover installed applications in `dirs`.
///
/// `with_sizes` walks each bundle to compute its size (slower).
pub fn discover_apps_ex(dirs: &[PathBuf], running: &RunningApps, with_sizes: bool) -> Vec<AppInfo> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        let entries = match std::fs::read_dir(dir) {
            Ok(read) => read,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.to_ascii_lowercase().ends_with(".app") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_dir() && !meta.is_symlink() {
                continue;
            }
            let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen.insert(canonical) {
                continue;
            }
            let (plist_name, bundle_id, version) =
                read_info_plist(&path).unwrap_or((None, None, None));
            let display_name = plist_name
                .or_else(|| {
                    Path::new(&name)
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                })
                .unwrap_or(name);
            let source = classify_source(&path);
            let protected = source == AppSource::System
                || bundle_id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("com.apple."));
            let size = if with_sizes { dir_size(&path) } else { 0 };
            apps.push(AppInfo {
                is_running: running.is_running_path(&path),
                name: display_name,
                bundle_id,
                version,
                path,
                size,
                source,
                protected,
            });
        }
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

pub fn discover_apps(dirs: &[PathBuf], running: &RunningApps) -> Vec<AppInfo> {
    discover_apps_ex(dirs, running, true)
}

/// Lightweight identity index (no bundle size walks) for the cleaner.
pub fn installed_identity() -> InstalledIndex {
    let apps = discover_apps_ex(&default_app_dirs(), &RunningApps::none(), false);
    InstalledIndex::from_apps(&apps)
}

fn read_dir_entries(dir: &Path) -> Vec<std::fs::DirEntry> {
    std::fs::read_dir(dir)
        .map(|read| read.flatten().collect())
        .unwrap_or_default()
}

fn push_related(
    out: &mut Vec<RelatedFile>,
    path: PathBuf,
    confidence: Confidence,
    matched_by: &str,
) {
    if out.len() >= 5_000 {
        return;
    }
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    let size = if meta.is_dir() {
        dir_size(&path)
    } else {
        meta.len()
    };
    // Empty matches are kept: removing leftover empty directories of an
    // uninstalled app is part of a clean uninstall.
    out.push(RelatedFile {
        path,
        size,
        confidence,
        matched_by: matched_by.to_string(),
        selected: confidence == Confidence::High,
    });
}

/// Find files related to `app` across the standard Library locations.
///
/// Matching is evidence-based: exact bundle-identifier matches are
/// high-confidence, fuzzy application-name matches are uncertain and are
/// never selected by default.
pub fn related_files(app: &AppInfo, roots: &CleanupRoots) -> Vec<RelatedFile> {
    let mut out = Vec::new();
    let id = app.bundle_id.clone().unwrap_or_default();
    let name_norm = normalize_identifier(&app.name);
    if id.is_empty() && name_norm.is_empty() {
        return out;
    }

    let id_matches = |component: &str| -> bool {
        if id.is_empty() {
            return false;
        }
        component == id
            || component.starts_with(&format!("{id}."))
            || component.starts_with(&format!("group.{id}"))
            || component == format!("group.{id}")
    };
    let name_matches = |component: &str| -> bool {
        if name_norm.is_empty() {
            return false;
        }
        normalize_identifier(component) == name_norm
    };

    // Directory-style locations: Application Support, Caches, Logs.
    for dir in [&roots.app_support, &roots.caches, &roots.logs] {
        for entry in read_dir_entries(dir) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.starts_with("com.apple") {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            if id_matches(&name) {
                push_related(
                    &mut out,
                    entry.path(),
                    Confidence::High,
                    "bundle identifier",
                );
            } else if name_matches(&name) {
                push_related(&mut out, entry.path(), Confidence::Low, "application name");
            }
        }
    }

    // Preferences: `<id>.plist` files.
    for entry in read_dir_entries(&roots.preferences) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with("com.apple") || !name.ends_with(".plist") {
            continue;
        }
        let stem = name.trim_end_matches(".plist");
        if id_matches(stem) {
            push_related(
                &mut out,
                entry.path(),
                Confidence::High,
                "bundle identifier",
            );
        } else if name_matches(stem) {
            push_related(&mut out, entry.path(), Confidence::Low, "application name");
        }
    }

    // Containers: `<id>` directories.
    for entry in read_dir_entries(&roots.containers) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with("com.apple") {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        if id_matches(&name) {
            push_related(
                &mut out,
                entry.path(),
                Confidence::High,
                "bundle identifier",
            );
        } else if name_matches(&name) {
            push_related(&mut out, entry.path(), Confidence::Low, "application name");
        }
    }

    // Group Containers: `group.<id>` directories.
    for entry in read_dir_entries(&roots.group_containers) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with("group.com.apple") {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        if id_matches(&name) {
            push_related(&mut out, entry.path(), Confidence::High, "group container");
        }
    }

    // Saved Application State: `<id>.savedState` directories.
    for entry in read_dir_entries(&roots.saved_state) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with("com.apple") {
            continue;
        }
        if let Some(stem) = name.strip_suffix(".savedState") {
            if id_matches(stem) {
                push_related(&mut out, entry.path(), Confidence::High, "saved state");
            } else if name_matches(stem) {
                push_related(&mut out, entry.path(), Confidence::Low, "application name");
            }
        }
    }

    // HTTPStorages: `<id>` / `<id>.binarycookies` entries.
    for entry in read_dir_entries(&roots.http_storages) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with("com.apple") {
            continue;
        }
        let stem = name.trim_end_matches(".binarycookies");
        if id_matches(stem) {
            push_related(&mut out, entry.path(), Confidence::High, "HTTP storage");
        }
    }

    out
}

/// Build a removal plan for `app`. Refuses protected, Homebrew-managed, or
/// currently running applications.
pub fn build_plan(
    app: &AppInfo,
    roots: &CleanupRoots,
    running: &RunningApps,
) -> Result<RemovalPlan> {
    if app.protected {
        return Err(MoxError::UnsafeOperation(format!(
            "{} is a protected system application",
            app.name
        )));
    }
    if app.source == AppSource::Homebrew {
        let cask = app
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| app.name.clone());
        return Err(MoxError::UnsafeOperation(format!(
            "{} is managed by Homebrew; remove it with: brew uninstall --cask {cask}",
            app.name
        )));
    }
    if running.is_running(app) {
        return Err(MoxError::UnsafeOperation(format!(
            "{} is currently running; quit it first",
            app.name
        )));
    }
    Ok(RemovalPlan {
        app: app.clone(),
        related: related_files(app, roots),
    })
}

/// Execute a confirmed removal plan. The application bundle and every
/// selected related file are re-validated immediately before being moved to
/// the Trash; failures are reported, never silent.
pub fn execute_plan(
    plan: &RemovalPlan,
    roots: &CleanupRoots,
    running: &RunningApps,
) -> Result<UninstallReport> {
    let _guard = safety::DestructiveGuard::acquire()?;
    if running.is_running(&plan.app) {
        return Err(MoxError::UnsafeOperation(format!(
            "{} started running; aborting removal",
            plan.app.name
        )));
    }
    let approved = roots.approved_roots();
    let trash = &roots.trash;
    let mut report = UninstallReport::default();

    // 1. The application bundle itself. Its discovery folder counts as an
    // allowed location (e.g. a user-chosen applications directory).
    let discovery_dir = plan
        .app
        .path
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .collect::<Vec<_>>();
    let app_result = safety::validate_removal_target(&plan.app.path, &discovery_dir)
        .and_then(|_| safety::move_to_trash(&plan.app.path, trash));
    match app_result {
        Ok(bytes) => {
            report.removed += 1;
            report.bytes_reclaimed += bytes;
        }
        Err(err) => {
            report.failed += 1;
            report
                .failures
                .push(format!("{}: {err}", plan.app.path.display()));
            // Without the bundle removed, still attempt selected related files.
        }
    }

    // 2. Selected related files.
    for related in plan.related.iter().filter(|r| r.selected) {
        let result = safety::validate_cleanup_target(&related.path, &approved)
            .and_then(|_| safety::move_to_trash(&related.path, trash));
        match result {
            Ok(bytes) => {
                report.removed += 1;
                report.bytes_reclaimed += bytes;
            }
            Err(err) => {
                report.failed += 1;
                report
                    .failures
                    .push(format!("{}: {err}", related.path.display()));
            }
        }
    }
    Ok(report)
}

/// Find an installed app by (case-insensitive) name or bundle identifier.
pub fn find_app<'a>(apps: &'a [AppInfo], query: &str) -> Option<&'a AppInfo> {
    let query = query.trim();
    apps.iter()
        .find(|app| app.name.eq_ignore_ascii_case(query) || app.bundle_id.as_deref() == Some(query))
        .or_else(|| {
            let matches: Vec<&AppInfo> = apps
                .iter()
                .filter(|app| app.name.to_lowercase().contains(&query.to_lowercase()))
                .collect();
            if matches.len() == 1 {
                matches.into_iter().next()
            } else {
                None
            }
        })
}
