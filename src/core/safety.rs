//! Centralized safety rules for every destructive filesystem operation.
//!
//! Every deletion performed by Mox must pass through one of the validation
//! helpers in this module, immediately before execution (re-validation rule).

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use walkdir::WalkDir;

use super::{MoxError, Result};

/// Absolute system prefixes Mox never touches, regardless of any other rule.
/// `/Applications` is intentionally not listed: uninstalling third-party apps
/// there is legitimate. The per-user temp location (`/var/folders/...` on
/// macOS, reached via `/private/var`) is governed by the approved-roots
/// allowlist instead, so it is deliberately absent here.
const PROTECTED_PREFIXES: &[&str] = &[
    "/System",
    "/Library",
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/private/etc",
    "/private/var/db",
    "/dev",
    "/Volumes",
    "/cores",
    "/opt",
    "/home",
    "/net",
    "/srv",
    "/boot",
];

/// True when `path` resolves into (or is) a protected system location.
///
/// Paths containing `..` components are always treated as unsafe.
pub fn is_protected_path(path: &Path) -> bool {
    if path == Path::new("/") {
        return true;
    }
    let mut prefix = String::new();
    for component in path.components() {
        match component {
            Component::RootDir => prefix.push('/'),
            Component::Normal(seg) => {
                if prefix.len() > 1 {
                    prefix.push('/');
                }
                prefix.push_str(&seg.to_string_lossy());
            }
            Component::CurDir => continue,
            Component::ParentDir | Component::Prefix(_) => return true,
        }
        if PROTECTED_PREFIXES.contains(&prefix.as_str()) {
            return true;
        }
    }
    false
}

/// True when `child` is strictly below `ancestor` (lexically).
fn strictly_inside(child: &Path, ancestor: &Path) -> bool {
    child
        .strip_prefix(ancestor)
        .is_ok_and(|rest| !rest.as_os_str().is_empty())
}

fn symlink_meta(path: &Path) -> Result<std::fs::Metadata> {
    std::fs::symlink_metadata(path).map_err(|e| match e.kind() {
        ErrorKind::NotFound => MoxError::NotFound(path.display().to_string()),
        ErrorKind::PermissionDenied => MoxError::PermissionDenied(path.display().to_string()),
        _ => MoxError::Io(e),
    })
}

/// Validate a candidate cleanup target immediately before moving it to Trash.
///
/// The target must be an absolute, existing, non-symlink path strictly inside
/// one of the approved cleanup roots, and must not resolve to a protected
/// system location.
pub fn validate_cleanup_target(path: &Path, approved_roots: &[PathBuf]) -> Result<()> {
    if !path.is_absolute() {
        return Err(MoxError::UnsafeOperation(format!(
            "not an absolute path: {}",
            path.display()
        )));
    }
    let meta = symlink_meta(path)?;
    if meta.file_type().is_symlink() {
        return Err(MoxError::UnsafeOperation(format!(
            "refusing symbolic link target: {}",
            path.display()
        )));
    }
    let canonical = std::fs::canonicalize(path)?;
    if is_protected_path(path) || is_protected_path(&canonical) {
        return Err(MoxError::UnsafeOperation(format!(
            "refusing protected path: {}",
            path.display()
        )));
    }
    for root in approved_roots {
        let root_canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if strictly_inside(&canonical, &root_canonical) || strictly_inside(path, root) {
            return Ok(());
        }
    }
    Err(MoxError::UnsafeOperation(format!(
        "path is outside the approved cleanup roots: {}",
        path.display()
    )))
}

/// Validate an application bundle target immediately before uninstalling.
pub fn validate_removal_target(path: &Path, extra_roots: &[PathBuf]) -> Result<()> {
    if !path.is_absolute() {
        return Err(MoxError::UnsafeOperation(format!(
            "not an absolute path: {}",
            path.display()
        )));
    }
    let meta = symlink_meta(path)?;
    if meta.file_type().is_symlink() {
        return Err(MoxError::UnsafeOperation(format!(
            "refusing symbolic link target: {}",
            path.display()
        )));
    }
    if !meta.is_dir() {
        return Err(MoxError::Other(format!(
            "not an application bundle: {}",
            path.display()
        )));
    }
    let canonical = std::fs::canonicalize(path)?;
    if is_protected_path(path) || is_protected_path(&canonical) {
        return Err(MoxError::UnsafeOperation(format!(
            "refusing protected path: {}",
            path.display()
        )));
    }
    let home = super::home_dir();
    let mut allowed = vec![PathBuf::from("/Applications"), home.join("Applications")];
    allowed.extend(extra_roots.iter().cloned());
    for root in &allowed {
        if strictly_inside(&canonical, root) || strictly_inside(path, root) {
            return Ok(());
        }
    }
    Err(MoxError::UnsafeOperation(format!(
        "application bundle is outside known application folders: {}",
        path.display()
    )))
}

/// Total size of a file or directory (symlinks are never followed).
pub fn dir_size(path: &Path) -> u64 {
    WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

fn unique_trash_destination(trash_root: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let mut candidate = trash_root.join(name);
    let base = name.to_string_lossy().into_owned();
    let mut n = 1u32;
    while candidate.symlink_metadata().is_ok() {
        n += 1;
        candidate = trash_root.join(format!("{base} {n}"));
    }
    candidate
}

/// Move an existing, validated path into the Trash. Returns the bytes moved.
///
/// The target is re-validated (exists, not a symlink) immediately before the
/// rename. Cross-filesystem moves are refused rather than copied silently.
pub fn move_to_trash(path: &Path, trash_root: &Path) -> Result<u64> {
    let meta = symlink_meta(path)?;
    if meta.file_type().is_symlink() {
        return Err(MoxError::UnsafeOperation(format!(
            "refusing symbolic link target: {}",
            path.display()
        )));
    }
    let size = if meta.is_dir() {
        dir_size(path)
    } else {
        meta.len()
    };
    std::fs::create_dir_all(trash_root)?;
    let name = path
        .file_name()
        .ok_or_else(|| MoxError::Other(format!("path has no file name: {}", path.display())))?
        .to_os_string();
    let destination = unique_trash_destination(trash_root, &name);
    std::fs::rename(path, &destination).map_err(|e| match e.kind() {
        ErrorKind::CrossesDevices => MoxError::Other(format!(
            "cannot move {} across filesystems into the Trash",
            path.display()
        )),
        ErrorKind::PermissionDenied => MoxError::PermissionDenied(path.display().to_string()),
        _ => MoxError::Io(e),
    })?;
    Ok(size)
}

/// Delete the *contents* of a directory (used for emptying the Trash).
/// Returns `(entries_removed, bytes_reclaimed, failures)`.
pub fn clear_directory(dir: &Path) -> Result<(usize, u64, Vec<String>)> {
    let mut removed = 0usize;
    let mut bytes = 0u64;
    let mut failures = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => MoxError::PermissionDenied(dir.display().to_string()),
        ErrorKind::NotFound => MoxError::NotFound(dir.display().to_string()),
        _ => MoxError::Io(e),
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path == dir {
            continue;
        }
        let size = if path.is_dir() {
            dir_size(&path)
        } else {
            entry.metadata().map(|m| m.len()).unwrap_or(0)
        };
        let meta = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                failures.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        let result = if meta.is_symlink() {
            std::fs::remove_file(&path)
        } else if meta.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match result {
            Ok(()) => {
                removed += 1;
                bytes += size;
            }
            Err(e) => failures.push(format!("{}: {e}", path.display())),
        }
    }
    Ok((removed, bytes, failures))
}

/// Process-wide guard preventing concurrent destructive operations.
static DESTRUCTIVE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// RAII guard: only one destructive operation may run at a time.
pub struct DestructiveGuard;

impl DestructiveGuard {
    pub fn acquire() -> Result<Self> {
        DESTRUCTIVE_IN_PROGRESS
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| {
                MoxError::Other("another destructive operation is already in progress".into())
            })?;
        Ok(DestructiveGuard)
    }
}

impl Drop for DestructiveGuard {
    fn drop(&mut self) {
        DESTRUCTIVE_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
}
