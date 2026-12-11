//! Safety module tests: path validation, protected paths, Trash moves.

use std::path::{Path, PathBuf};

use mox::core::safety::{
    clear_directory, dir_size, is_protected_path, move_to_trash, validate_cleanup_target,
    validate_removal_target, DestructiveGuard,
};
use mox::core::MoxError;
use tempfile::TempDir;

fn roots_for(home: &Path) -> Vec<PathBuf> {
    vec![home.join("Library/Caches"), home.join("Library/Logs")]
}

#[test]
fn protected_paths_are_detected() {
    for path in [
        "/System",
        "/System/Library/CoreServices",
        "/usr/bin",
        "/etc/hosts",
        "/private/etc",
        "/private/var/db/diagnostics",
        "/",
    ] {
        assert!(
            is_protected_path(Path::new(path)),
            "{path} must be protected"
        );
    }
}

#[test]
fn user_paths_are_not_protected() {
    for path in [
        "/Applications/Foo.app",
        "/Users/alice/Library/Caches",
        "/Users/alice/Downloads",
    ] {
        assert!(
            !is_protected_path(Path::new(path)),
            "{path} is not protected"
        );
    }
}

#[test]
fn traversal_is_rejected() {
    assert!(is_protected_path(Path::new("/Users/alice/../etc/passwd")));
}

#[test]
fn cleanup_target_must_be_inside_approved_roots() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let cache = home.join("Library/Caches/app");
    std::fs::create_dir_all(&cache).unwrap();

    let roots = roots_for(&home);
    assert!(validate_cleanup_target(&cache, &roots).is_ok());

    // Outside any approved root.
    let docs = home.join("Documents/report.txt");
    std::fs::create_dir_all(docs.parent().unwrap()).unwrap();
    std::fs::write(&docs, "data").unwrap();
    let err = validate_cleanup_target(&docs, &roots).unwrap_err();
    assert!(matches!(err, MoxError::UnsafeOperation(_)));

    // The approved root itself is not a valid target.
    let root = home.join("Library/Caches");
    let err = validate_cleanup_target(&root, &roots).unwrap_err();
    assert!(matches!(err, MoxError::UnsafeOperation(_)));
}

#[test]
fn cleanup_target_rejects_symlinks() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let cache = home.join("Library/Caches/app");
    std::fs::create_dir_all(&cache).unwrap();
    let link = home.join("Library/Caches/link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&cache, &link).unwrap();

    let err = validate_cleanup_target(&link, &roots_for(&home)).unwrap_err();
    assert!(matches!(err, MoxError::UnsafeOperation(_)));
}

#[test]
fn cleanup_target_rejects_protected_resolution() {
    // A path *under home* that resolves into a protected directory.
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let escape = home.join("Library/Caches/escape");
    std::fs::create_dir_all(&escape).unwrap();
    let roots = roots_for(&home);

    // Symlink pointing into a protected dir: resolved canonical path is protected.
    #[cfg(unix)]
    {
        let target_link = escape.join("system");
        std::os::unix::fs::symlink("/System/Library", &target_link).unwrap();
        let inner = target_link.join("something");
        // The inner path does not exist, so validation reports NotFound; the
        // important guarantee is it never validates as safe.
        let result = validate_cleanup_target(&inner, &roots);
        assert!(result.is_err());
    }
}

#[test]
fn removal_target_allows_applications_only() {
    let tmp = TempDir::new().unwrap();
    let app = tmp.path().join("Foo.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();

    // Outside known app folders → refused.
    let err = validate_removal_target(&app, &[]).unwrap_err();
    assert!(matches!(err, MoxError::UnsafeOperation(_)));

    // /Applications-like layout via extra roots is accepted.
    let apps_dir = tmp.path().join("Applications");
    let app2 = apps_dir.join("Bar.app");
    std::fs::create_dir_all(app2.join("Contents")).unwrap();
    assert!(validate_removal_target(&app2, std::slice::from_ref(&apps_dir)).is_ok());

    // Symlinked bundles are refused (aliases must never be deletion targets).
    #[cfg(unix)]
    {
        let alias = tmp.path().join("alias.app");
        std::os::unix::fs::symlink(&app2, &alias).unwrap();
        let err = validate_removal_target(&alias, &[apps_dir]).unwrap_err();
        assert!(matches!(err, MoxError::UnsafeOperation(_)));
    }
}

#[test]
fn move_to_trash_moves_and_renames_on_collision() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let cache = home.join("Library/Caches/app");
    std::fs::create_dir_all(cache.join("data")).unwrap();
    std::fs::write(cache.join("data/blob.bin"), vec![0u8; 1000]).unwrap();
    let trash = home.join(".Trash");
    std::fs::create_dir_all(&trash).unwrap();

    // Pre-existing Trash entry with the same name.
    std::fs::create_dir_all(trash.join("app")).unwrap();

    let bytes = move_to_trash(&cache, &trash).unwrap();
    assert_eq!(bytes, 1000);
    assert!(!cache.exists());
    assert!(trash.join("app 2").exists());
}

#[test]
fn move_to_trash_refuses_symlinks() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(home.join("Library/Caches")).unwrap();
    let target = home.join("Library/Caches/real");
    std::fs::create_dir_all(&target).unwrap();
    let link = home.join("Library/Caches/alias");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let trash = home.join(".Trash");

    let err = move_to_trash(&link, &trash).unwrap_err();
    assert!(matches!(err, MoxError::UnsafeOperation(_)));
}

#[test]
fn clear_directory_removes_contents_not_the_dir() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("trash");
    std::fs::create_dir_all(dir.join("a/b")).unwrap();
    std::fs::write(dir.join("a/b/deep.txt"), "x").unwrap();
    std::fs::write(dir.join("top.txt"), "y").unwrap();

    let (removed, bytes, failures) = clear_directory(&dir).unwrap();
    assert_eq!(removed, 2);
    assert_eq!(bytes, 2);
    assert!(failures.is_empty());
    assert!(dir.is_dir());
    let remaining: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert!(remaining.is_empty());
}

#[test]
fn dir_size_sums_files_and_skips_symlinks() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("data");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("a"), vec![0u8; 10]).unwrap();
    std::fs::write(dir.join("sub/b"), vec![0u8; 25]).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/hosts", dir.join("link")).unwrap();

    assert_eq!(dir_size(&dir), 35);
}

#[test]
fn destructive_guard_is_exclusive() {
    let guard = DestructiveGuard::acquire().unwrap();
    let second = DestructiveGuard::acquire();
    assert!(second.is_err());
    drop(guard);
    let third = DestructiveGuard::acquire();
    assert!(third.is_ok());
}
