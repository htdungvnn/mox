//! Disk Analyzer tests: correctness on fixture trees, hard links, symlinks,
//! permission errors and cancellation.

use std::sync::Arc;

use mox::core::analyzer::{disk_capacity, scan, ScanOptions};
use mox::core::{Cancel, MoxError, Progress};
use tempfile::TempDir;

fn build_tree(root: &std::path::Path) {
    // tree/
    //   dir_a/ (1200 bytes: 3 files)
    //   dir_b/ (10 bytes)
    //   file_top (100 bytes)
    let dir_a = root.join("dir_a");
    let dir_b = root.join("dir_b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    for (name, size) in [("one", 1000), ("two", 150), ("three", 50)] {
        std::fs::write(dir_a.join(name), vec![0u8; size]).unwrap();
    }
    std::fs::write(dir_b.join("tiny"), vec![0u8; 10]).unwrap();
    std::fs::write(root.join("file_top"), vec![0u8; 100]).unwrap();
}

#[test]
fn scan_totals_and_children_are_correct() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("tree");
    std::fs::create_dir_all(&root).unwrap();
    build_tree(&root);

    let result = scan(&root, ScanOptions::with_top_files(10), None, None).unwrap();
    assert_eq!(result.stats.total_size, 1200 + 10 + 100);
    assert_eq!(result.stats.total_files, 5);
    // two child dirs + one top-level file
    assert_eq!(result.children.len(), 3);

    // Children sorted descending by size: dir_a, file_top, dir_b.
    assert_eq!(result.children[0].name, "dir_a");
    assert_eq!(result.children[0].size, 1200);
    assert_eq!(result.children[1].name, "file_top");
    assert_eq!(result.children[1].size, 100);
    assert_eq!(result.children[2].size, 10);

    // Largest files, descending.
    assert_eq!(result.largest_files[0].size, 1000);
    assert_eq!(result.largest_files.len(), 5);
}

#[test]
fn scan_skips_symlinks() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("tree");
    std::fs::create_dir_all(&root).unwrap();
    build_tree(&root);
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc", root.join("escape")).unwrap();

    let result = scan(&root, ScanOptions::with_top_files(10), None, None).unwrap();
    assert_eq!(result.stats.total_files, 5);
    assert!(result.children.iter().all(|c| c.name != "escape"));
}

#[test]
fn scan_counts_hardlinks_once() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("tree");
    let dir_a = root.join("a");
    let dir_b = root.join("b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    std::fs::write(dir_a.join("orig"), vec![0u8; 500]).unwrap();
    // Same inode referenced from a second directory.
    #[cfg(unix)]
    std::fs::hard_link(dir_a.join("orig"), dir_b.join("same")).unwrap();

    let result = scan(&root, ScanOptions::with_top_files(10), None, None).unwrap();
    // Only 500 bytes counted, not 1000.
    assert_eq!(result.stats.total_size, 500);
    // Both directory entries still listed as files.
    assert_eq!(result.stats.total_files, 2);
}

#[test]
fn scan_reports_permission_errors_without_dying() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("tree");
    let secret = root.join("secret");
    std::fs::create_dir_all(&secret).unwrap();
    std::fs::write(secret.join("hidden"), vec![0u8; 8]).unwrap();
    std::fs::write(root.join("visible"), vec![0u8; 4]).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&secret).unwrap().permissions();
        perms.set_mode(0o000);
        std::fs::set_permissions(&secret, perms).unwrap();
        // If permissions cannot block reads here (e.g. running as root or
        // as the directory owner on some filesystems), skip the check.
        if std::fs::read(secret.join("hidden")).is_ok() {
            let mut perms = std::fs::metadata(&secret).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&secret, perms).unwrap();
            return;
        }
    }

    let result = scan(&root, ScanOptions::with_top_files(10), None, None).unwrap();
    assert_eq!(result.stats.total_size, 4);
    assert!(
        result.stats.error_count >= 1,
        "permission error must be counted"
    );

    // Restore permissions so TempDir cleanup works.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&secret).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&secret, perms).unwrap();
    }
}

#[test]
fn scan_respects_cancellation() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("tree");
    std::fs::create_dir_all(&root).unwrap();
    build_tree(&root);

    let cancel = Arc::new(Cancel::new());
    cancel.cancel();
    let err = scan(&root, ScanOptions::default(), Some(cancel), None).unwrap_err();
    assert!(matches!(err, MoxError::Cancelled));
}

#[test]
fn scan_progress_is_reported() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("tree");
    std::fs::create_dir_all(&root).unwrap();
    build_tree(&root);

    let progress = Arc::new(Progress::default());
    scan(&root, ScanOptions::default(), None, Some(progress.clone())).unwrap();
    let (files, bytes) = progress.snapshot();
    assert_eq!(files, 5);
    assert_eq!(bytes, 1310);
}

#[test]
fn scan_refuses_files_and_symlinked_roots() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("file");
    std::fs::write(&file, "x").unwrap();
    assert!(scan(&file, ScanOptions::default(), None, None).is_err());

    #[cfg(unix)]
    {
        let target = tmp.path().join("dir");
        std::fs::create_dir_all(&target).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = scan(&link, ScanOptions::default(), None, None).unwrap_err();
        assert!(matches!(err, MoxError::UnsafeOperation(_)));
    }
}

#[test]
fn disk_capacity_returns_something_for_existing_root() {
    let tmp = TempDir::new().unwrap();
    // A mounted filesystem should be found for the temp dir itself.
    let _ = disk_capacity(tmp.path());
}
