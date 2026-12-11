//! Smart Cleaner tests: rule classification and safe execution on fixture
//! trees. Nothing outside the fixture roots is ever touched.

use std::time::Duration;

use filetime::{set_file_mtime, FileTime};
use tempfile::TempDir;

use mox::core::cleaner::{self, Category, CleanupRoots, Confidence};
use mox::core::uninstaller::{AppInfo, AppSource, InstalledIndex};
use mox::core::{human_size, Cancel, MoxError, Progress};

fn fixture_roots(home: &std::path::Path) -> CleanupRoots {
    let mut roots = CleanupRoots::for_home(home);
    // Point temp at a fixture dir so tests never scan the real temp dir.
    roots.temp = home.join("fixture-tmp");
    for dir in [
        roots.caches.clone(),
        roots.logs.clone(),
        roots.app_support.clone(),
        roots.preferences.clone(),
        roots.containers.clone(),
        roots.group_containers.clone(),
        roots.saved_state.clone(),
        roots.http_storages.clone(),
        roots.developer.clone(),
        roots.temp.clone(),
        roots.trash.clone(),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
    }
    roots
}

fn age_path(path: &std::path::Path, days: u64) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mtime = FileTime::from_unix_time(now - (days * 86_400) as i64, 0);
    set_file_mtime(path, mtime).unwrap();
}

fn app(name: &str, id: &str) -> AppInfo {
    AppInfo {
        name: name.into(),
        bundle_id: Some(id.into()),
        version: None,
        path: std::path::PathBuf::from(format!("/Applications/{name}.app")),
        size: 0,
        source: AppSource::User,
        protected: false,
        is_running: false,
    }
}

#[test]
fn human_size_formats() {
    assert_eq!(human_size(0), "0 B");
    assert_eq!(human_size(512), "512 B");
    assert_eq!(human_size(1024), "1.0 KB");
    assert_eq!(human_size(1536), "1.5 KB");
    assert_eq!(human_size(1024 * 1024 * 5), "5.0 MB");
}

#[test]
fn caches_are_classified_with_reviewed_rules() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);

    // Known-safe whole cache.
    let brew = roots.caches.join("Homebrew");
    std::fs::create_dir_all(brew.join("api")).unwrap();
    std::fs::write(brew.join("api/tap.json"), "{}").unwrap();

    // Reviewed subdir of a third-party app cache.
    let chrome = roots.caches.join("Google/Chrome/Default");
    std::fs::create_dir_all(chrome.join("Cache")).unwrap();
    std::fs::write(chrome.join("Cache/entry_1"), vec![0u8; 700]).unwrap();

    // Unreviewed data must NOT be proposed.
    let mystery = roots.caches.join("com.mystery.App");
    std::fs::create_dir_all(mystery.join("UserData")).unwrap();
    std::fs::write(mystery.join("UserData/db.sqlite"), vec![0u8; 4096]).unwrap();

    let outcome = cleaner::scan(&roots, &InstalledIndex::default(), None, None).unwrap();
    let cache_items: Vec<_> = outcome
        .items
        .iter()
        .filter(|item| item.category == Category::AppCache)
        .collect();
    let paths: Vec<_> = cache_items.iter().map(|item| &item.path).collect();
    assert!(paths.contains(&&brew), "Homebrew cache must be proposed");
    assert!(
        paths.contains(&&chrome.join("Cache")),
        "reviewed Chrome cache subdir must be proposed"
    );
    assert!(
        !paths.iter().any(|p| p.starts_with(&mystery)),
        "unreviewed app data must never be proposed"
    );
    assert!(cache_items
        .iter()
        .all(|item| item.confidence == Confidence::High));
    assert!(cache_items.iter().all(|item| item.selected));
}

#[test]
fn only_old_logs_are_eligible() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);

    let logs = roots.logs.join("SomeApp");
    std::fs::create_dir_all(&logs).unwrap();
    let old = logs.join("old.log");
    let fresh = logs.join("fresh.log");
    std::fs::write(&old, b"old").unwrap();
    std::fs::write(&fresh, b"fresh").unwrap();
    age_path(&old, 30);
    age_path(&fresh, 1);

    let outcome = cleaner::scan(&roots, &InstalledIndex::default(), None, None).unwrap();
    let log_paths: Vec<_> = outcome
        .items
        .iter()
        .filter(|item| item.category == Category::UserLogs)
        .map(|item| item.path.clone())
        .collect();
    assert!(log_paths.contains(&old), "old logs must be proposed");
    assert!(!log_paths.contains(&fresh), "recent logs must be kept");
}

#[test]
fn whole_log_dir_selected_when_everything_is_old() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);

    let logs = roots.logs.join("OldApp");
    std::fs::create_dir_all(&logs).unwrap();
    for name in ["a.log", "b.log"] {
        let path = logs.join(name);
        std::fs::write(&path, b"x").unwrap();
        age_path(&path, 40);
    }

    let outcome = cleaner::scan(&roots, &InstalledIndex::default(), None, None).unwrap();
    let dir_item = outcome
        .items
        .iter()
        .find(|item| item.path == logs)
        .expect("whole old log dir should be one item");
    assert_eq!(dir_item.category, Category::UserLogs);
    assert!(dir_item.selected);
}

#[test]
fn temp_files_require_age() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);

    let stale = roots.temp.join("stale.tmp");
    let active = roots.temp.join("active.tmp");
    std::fs::write(&stale, b"x").unwrap();
    std::fs::write(&active, b"y").unwrap();
    age_path(&stale, 10);

    let outcome = cleaner::scan(&roots, &InstalledIndex::default(), None, None).unwrap();
    let temp_paths: Vec<_> = outcome
        .items
        .iter()
        .filter(|item| item.category == Category::TempFiles)
        .map(|item| item.path.clone())
        .collect();
    assert!(temp_paths.contains(&stale));
    assert!(!temp_paths.contains(&active));
}

#[test]
fn leftovers_detect_uninstalled_apps_and_skip_installed() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);

    // Data for an installed app — must never be proposed.
    let installed_support = roots.app_support.join("com.installed.App");
    std::fs::create_dir_all(&installed_support).unwrap();
    std::fs::write(installed_support.join("data"), vec![0u8; 300]).unwrap();
    age_path(&installed_support, 90);

    // Data for a removed app — high confidence leftover.
    let removed_support = roots.app_support.join("com.removed.OldApp");
    std::fs::create_dir_all(&removed_support).unwrap();
    std::fs::write(removed_support.join("data"), vec![0u8; 500]).unwrap();
    age_path(&removed_support, 90);

    // Very recent orphan — skipped (install may be in progress).
    let fresh_support = roots.app_support.join("com.fresh.NewApp");
    std::fs::create_dir_all(&fresh_support).unwrap();
    std::fs::write(fresh_support.join("data"), vec![0u8; 200]).unwrap();

    // Apple's own data — never proposed.
    let apple_prefs = roots.preferences.join("com.apple.dock.plist");
    std::fs::write(&apple_prefs, b"plist").unwrap();

    let installed = InstalledIndex::from_apps(&[app("Installed", "com.installed.App")]);
    let outcome = cleaner::scan(&roots, &installed, None, None).unwrap();
    let leftovers: Vec<_> = outcome
        .items
        .iter()
        .filter(|item| item.category == Category::AppLeftovers)
        .collect();
    let paths: Vec<_> = leftovers.iter().map(|item| item.path.clone()).collect();

    assert!(
        paths.contains(&removed_support),
        "orphan data must be proposed"
    );
    assert!(
        !paths.contains(&installed_support),
        "installed app data must be kept"
    );
    assert!(
        !paths.contains(&fresh_support),
        "recent entries must be skipped"
    );
    assert!(
        !paths.contains(&apple_prefs),
        "com.apple data must never be a leftover"
    );
    assert!(
        leftovers.iter().all(|item| !item.selected),
        "leftovers default to unselected"
    );
}

#[test]
fn trash_is_reported_and_never_preselected() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);
    std::fs::create_dir_all(roots.trash.join("junk")).unwrap();
    std::fs::write(roots.trash.join("junk/f"), vec![0u8; 64]).unwrap();

    let outcome = cleaner::scan(&roots, &InstalledIndex::default(), None, None).unwrap();
    assert_eq!(outcome.trash_size, 64);
    let trash_item = outcome
        .items
        .iter()
        .find(|item| item.category == Category::Trash)
        .expect("trash item present");
    assert!(!trash_item.selected);
}

#[test]
fn execute_moves_selected_items_to_trash_and_reports() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);

    let cache = roots.caches.join("Homebrew");
    std::fs::create_dir_all(cache.join("api")).unwrap();
    std::fs::write(cache.join("api/x.json"), vec![0u8; 128]).unwrap();
    age_path(&cache, 5);

    let outcome = cleaner::scan(&roots, &InstalledIndex::default(), None, None).unwrap();
    let selected: Vec<_> = outcome
        .items
        .iter()
        .filter(|item| item.selected)
        .cloned()
        .collect();
    assert!(!selected.is_empty());

    std::fs::create_dir_all(&roots.trash).unwrap();
    let report = cleaner::execute(&selected, &roots).unwrap();
    assert!(report.moved >= 1, "report: {report:?}");
    assert!(report.bytes_reclaimed >= 128);
    assert!(!cache.exists(), "selected cache must be gone");
    assert!(
        roots.trash.join("Homebrew").exists(),
        "item must land in the Trash"
    );
}

#[test]
fn execute_empties_trash_special_item() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);
    std::fs::create_dir_all(roots.trash.join("old")).unwrap();
    std::fs::write(roots.trash.join("old/f"), b"data").unwrap();

    let outcome = cleaner::scan(&roots, &InstalledIndex::default(), None, None).unwrap();
    let trash_item = outcome
        .items
        .iter()
        .find(|item| item.category == Category::Trash)
        .unwrap()
        .clone();
    let report = cleaner::execute(&[trash_item], &roots).unwrap();
    assert_eq!(report.moved, 1);
    assert_eq!(report.bytes_reclaimed, 4);
    assert!(roots.trash.is_dir());
    assert!(std::fs::read_dir(&roots.trash).unwrap().next().is_none());
}

#[test]
fn scan_is_cancellable() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);
    let cancel = std::sync::Arc::new(Cancel::new());
    cancel.cancel();
    let err = cleaner::scan(&roots, &InstalledIndex::default(), Some(cancel), None).unwrap_err();
    assert!(matches!(err, MoxError::Cancelled));
}

#[test]
fn progress_is_shared() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);
    let brew = roots.caches.join("Homebrew");
    std::fs::create_dir_all(&brew).unwrap();
    std::fs::write(brew.join("f"), vec![0u8; 32]).unwrap();

    let progress = std::sync::Arc::new(Progress::default());
    cleaner::scan(
        &roots,
        &InstalledIndex::default(),
        None,
        Some(progress.clone()),
    )
    .unwrap();
    let (files, bytes) = progress.snapshot();
    assert!(files >= 1);
    assert!(bytes >= 32);
}

#[test]
fn duration_constants_match_spec() {
    assert_eq!(cleaner::LOG_MIN_AGE, Duration::from_secs(7 * 86_400));
    assert_eq!(cleaner::TEMP_MIN_AGE, Duration::from_secs(3 * 86_400));
}

#[test]
fn outcome_grouping_preserves_category_order() {
    let outcome = cleaner::ScanOutcome {
        items: vec![
            cleaner::CleanupItem {
                path: std::path::PathBuf::from("/t/trash"),
                category: Category::Trash,
                size: 1,
                note: String::new(),
                confidence: Confidence::High,
                selected: false,
            },
            cleaner::CleanupItem {
                path: std::path::PathBuf::from("/c/cache"),
                category: Category::AppCache,
                size: 2,
                note: String::new(),
                confidence: Confidence::High,
                selected: true,
            },
        ],
        trash_size: 1,
        errors: Vec::new(),
        duration_ms: 0,
    };
    let groups = outcome.grouped();
    assert_eq!(groups[0].0, Category::AppCache);
    assert_eq!(groups[1].0, Category::Trash);
    assert_eq!(outcome.total_reclaimable(), 2);
    assert_eq!(outcome.selected_reclaimable(), 2);
}
