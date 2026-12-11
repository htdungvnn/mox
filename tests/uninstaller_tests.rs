//! App Uninstaller tests: discovery via fake .app bundles, related-file
//! matching by evidence, and safe removal planning/execution.

use std::path::{Path, PathBuf};

use filetime::{set_file_mtime, FileTime};
use tempfile::TempDir;

use mox::core::cleaner::{CleanupRoots, Confidence};
use mox::core::safety;
use mox::core::uninstaller::{self, AppInfo, AppSource, InstalledIndex, RunningApps};
use mox::core::MoxError;

const INFO_PLIST_TEMPLATE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>{ID}</string>
    <key>CFBundleName</key>
    <string>{NAME}</string>
    <key>CFBundleShortVersionString</key>
    <string>1.2.3</string>
</dict>
</plist>
"#;

fn make_app(apps_dir: &Path, name: &str, bundle_id: &str) -> PathBuf {
    let bundle = apps_dir.join(format!("{name}.app"));
    std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
    std::fs::write(bundle.join("Contents/MacOS").join(name), vec![0u8; 2048]).unwrap();
    let plist = INFO_PLIST_TEMPLATE
        .replace("{ID}", bundle_id)
        .replace("{NAME}", name);
    std::fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
    bundle
}

fn fixture_roots(home: &Path) -> CleanupRoots {
    let mut roots = CleanupRoots::for_home(home);
    roots.temp = home.join("fixture-tmp");
    for dir in [
        roots.app_support.clone(),
        roots.preferences.clone(),
        roots.containers.clone(),
        roots.group_containers.clone(),
        roots.saved_state.clone(),
        roots.logs.clone(),
        roots.trash.clone(),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
    }
    roots
}

fn age_path(path: &Path, days: u64) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mtime = FileTime::from_unix_time(now - (days * 86_400) as i64, 0);
    set_file_mtime(path, mtime).unwrap();
}

fn app_at(path: PathBuf, name: &str, id: &str, source: AppSource) -> AppInfo {
    AppInfo {
        name: name.into(),
        bundle_id: Some(id.into()),
        version: Some("1.2.3".into()),
        size: safety::dir_size(&path),
        path,
        source,
        protected: id.starts_with("com.apple.") || source == AppSource::System,
        is_running: false,
    }
}

#[test]
fn discovery_reads_info_plists_and_sizes() {
    let tmp = TempDir::new().unwrap();
    let apps_dir = tmp.path().join("Applications");
    let bundle = make_app(&apps_dir, "Zed", "dev.zed.Zed");

    let apps = uninstaller::discover_apps(std::slice::from_ref(&apps_dir), &RunningApps::none());
    assert_eq!(apps.len(), 1);
    let found = &apps[0];
    assert_eq!(found.name, "Zed");
    assert_eq!(found.bundle_id.as_deref(), Some("dev.zed.Zed"));
    assert_eq!(found.version.as_deref(), Some("1.2.3"));
    assert_eq!(
        found.size,
        2048 + bundle.join("Contents/Info.plist").metadata().unwrap().len()
    );
    assert!(matches!(found.source, AppSource::User));
    assert!(!found.protected);
}

#[test]
fn discovery_marks_mas_and_homebrew_apps() {
    let tmp = TempDir::new().unwrap();
    let apps_dir = tmp.path().join("Applications");
    let mas = make_app(&apps_dir, "Store App", "com.vendor.StoreApp");
    std::fs::create_dir_all(mas.join("Contents/_MASReceipt")).unwrap();
    std::fs::write(mas.join("Contents/_MASReceipt/receipt"), b"r").unwrap();

    // A cask-managed bundle lives inside a Caskroom path.
    let caskroom = tmp.path().join("Caskroom/Wget/1.0");
    make_app(&caskroom, "Wget", "org.wget.Wget");

    let apps = uninstaller::discover_apps(&[apps_dir, caskroom], &RunningApps::none());
    let mas_app = apps.iter().find(|a| a.name == "Store App").unwrap();
    assert!(matches!(mas_app.source, AppSource::MacAppStore));
    assert!(!mas_app.protected);
    let brew_app = apps.iter().find(|a| a.name == "Wget").unwrap();
    assert!(matches!(brew_app.source, AppSource::Homebrew));
    assert!(!brew_app.protected);
}

#[test]
fn apple_bundles_are_protected_even_outside_system() {
    let tmp = TempDir::new().unwrap();
    let apps_dir = tmp.path().join("Applications");
    make_app(&apps_dir, "Safari", "com.apple.Safari");
    let apps = uninstaller::discover_apps(&[apps_dir], &RunningApps::none());
    assert!(apps[0].protected);
}

#[test]
fn running_apps_detected_by_executable_path() {
    let bundle = PathBuf::from("/Applications/Foo.app");
    let running = RunningApps::from_paths(vec![bundle.join("Contents/MacOS/Foo")]);
    let app = AppInfo {
        name: "Foo".into(),
        bundle_id: None,
        version: None,
        path: bundle.clone(),
        size: 0,
        source: AppSource::User,
        protected: false,
        is_running: false,
    };
    assert!(running.is_running(&app));

    let other = RunningApps::from_paths(vec![PathBuf::from("/usr/bin/ls")]);
    assert!(!other.is_running(&app));
}

#[test]
fn related_files_matched_by_identifier_with_confidence() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);
    let apps_dir = tmp.path().join("Applications");
    let bundle = make_app(&apps_dir, "Orbit", "com.orbit.App");
    let app = app_at(bundle, "Orbit", "com.orbit.App", AppSource::User);

    // High confidence: exact identifier matches.
    std::fs::create_dir_all(roots.app_support.join("com.orbit.App")).unwrap();
    std::fs::write(roots.app_support.join("com.orbit.App/data"), b"12345").unwrap();
    std::fs::write(roots.preferences.join("com.orbit.App.plist"), b"plist-data").unwrap();
    std::fs::create_dir_all(roots.containers.join("com.orbit.App")).unwrap();
    std::fs::create_dir_all(roots.group_containers.join("group.com.orbit.App")).unwrap();
    std::fs::create_dir_all(roots.saved_state.join("com.orbit.App.savedState")).unwrap();

    // Uncertain: fuzzy name match.
    let name_dir = roots.logs.join("Orbit");
    std::fs::create_dir_all(&name_dir).unwrap();
    std::fs::write(name_dir.join("session.log"), b"log").unwrap();
    age_path(&name_dir, 5);

    // Installed app that must NOT match.
    std::fs::create_dir_all(roots.app_support.join("com.other.App")).unwrap();

    let related = uninstaller::related_files(&app, &roots);
    let high: Vec<_> = related
        .iter()
        .filter(|r| r.confidence == Confidence::High)
        .collect();
    let low: Vec<_> = related
        .iter()
        .filter(|r| r.confidence == Confidence::Low)
        .collect();

    assert_eq!(
        high.len(),
        5,
        "id-based matches: app support, prefs, containers, group, saved state"
    );
    assert!(
        high.iter().all(|r| r.selected),
        "high-confidence items are selected by default"
    );
    assert_eq!(low.len(), 1, "only the name-matched log dir is uncertain");
    assert!(
        !low[0].selected,
        "uncertain items are never selected by default"
    );
    let other_dir = roots.app_support.join("com.other.App");
    assert!(related.iter().all(|r| !r.path.starts_with(&other_dir)));
}

#[test]
fn installed_index_keeps_prefix_data() {
    let index = InstalledIndex::from_apps(&[app_at(
        PathBuf::from("/Applications/Bar.app"),
        "Bar",
        "com.foo.Bar",
        AppSource::User,
    )]);
    assert!(index.matches_id("com.foo.Bar"));
    assert!(
        index.matches_id("com.foo"),
        "parent prefixes stay with the installed app"
    );
    assert!(index.matches_id("group.com.foo.Bar"));
    assert!(!index.matches_id("com.other"));
    assert!(index.matches_name("Bar"));
    assert!(index.matches_name("  bar!! "));
}

#[test]
fn build_plan_refuses_protected_homebrew_and_running() {
    let tmp = TempDir::new().unwrap();
    let roots = fixture_roots(&tmp.path().join("home"));

    let protected = app_at(
        PathBuf::from("/System/Applications/S.app"),
        "S",
        "com.apple.S",
        AppSource::System,
    );
    let err = uninstaller::build_plan(&protected, &roots, &RunningApps::none()).unwrap_err();
    assert!(matches!(err, MoxError::UnsafeOperation(_)));

    let brew = app_at(
        PathBuf::from("/Applications/H.app"),
        "H",
        "com.h.H",
        AppSource::Homebrew,
    );
    let err = uninstaller::build_plan(&brew, &roots, &RunningApps::none()).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("brew uninstall"),
        "Homebrew apps get explicit guidance: {msg}"
    );

    let normal = app_at(
        PathBuf::from("/Applications/N.app"),
        "N",
        "com.n.N",
        AppSource::User,
    );
    let running = RunningApps::from_paths(vec![normal.path.join("Contents/MacOS/N")]);
    let err = uninstaller::build_plan(&normal, &roots, &running).unwrap_err();
    assert!(matches!(err, MoxError::UnsafeOperation(_)));

    let plan = uninstaller::build_plan(&normal, &roots, &RunningApps::none()).unwrap();
    assert_eq!(plan.app.name, "N");
}

#[test]
fn execute_plan_moves_app_and_selected_related_files() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);
    let apps_dir = tmp.path().join("Applications");
    let bundle = make_app(&apps_dir, "Gone", "com.gone.App");
    let app = app_at(bundle.clone(), "Gone", "com.gone.App", AppSource::User);

    let support = roots.app_support.join("com.gone.App");
    std::fs::create_dir_all(&support).unwrap();
    std::fs::write(support.join("data"), vec![0u8; 4096]).unwrap();
    age_path(&support, 30);
    std::fs::create_dir_all(&roots.trash).unwrap();

    let plan = uninstaller::build_plan(&app, &roots, &RunningApps::none()).unwrap();
    let report = uninstaller::execute_plan(&plan, &roots, &RunningApps::none()).unwrap();

    assert_eq!(report.removed, 2, "bundle + high-confidence related dir");
    assert_eq!(report.failed, 0);
    assert!(!bundle.exists());
    assert!(!support.exists());
    assert!(roots.trash.join("Gone.app").exists());
    assert!(roots.trash.join("com.gone.App").exists());
}

#[test]
fn execute_plan_rechecks_running_state() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let roots = fixture_roots(&home);
    let bundle = make_app(&tmp.path().join("Applications"), "Racer", "com.racer.App");
    let app = app_at(bundle, "Racer", "com.racer.App", AppSource::User);
    let plan = uninstaller::build_plan(&app, &roots, &RunningApps::none()).unwrap();

    // App started running between planning and execution.
    let running = RunningApps::from_paths(vec![app.path.join("Contents/MacOS/Racer")]);
    let err = uninstaller::execute_plan(&plan, &roots, &running).unwrap_err();
    assert!(matches!(err, MoxError::UnsafeOperation(_)));
}

#[test]
fn find_app_matches_name_and_identifier() {
    let apps = vec![
        app_at(
            PathBuf::from("/Applications/A.app"),
            "Alpha",
            "com.a.Alpha",
            AppSource::User,
        ),
        app_at(
            PathBuf::from("/Applications/B.app"),
            "Beta",
            "com.b.Beta",
            AppSource::User,
        ),
    ];
    assert!(uninstaller::find_app(&apps, "beta").is_some());
    assert!(uninstaller::find_app(&apps, "com.b.Beta").is_some());
    assert!(uninstaller::find_app(&apps, "alphabet-soup").is_none());
}

#[test]
fn identity_index_built_from_discovery() {
    let tmp = TempDir::new().unwrap();
    let apps_dir = tmp.path().join("Applications");
    make_app(&apps_dir, "Installed", "com.ok.Installed");
    let apps = uninstaller::discover_apps(&[apps_dir], &RunningApps::none());
    let index = InstalledIndex::from_apps(&apps);
    assert!(index.matches_id("com.ok.Installed"));
}
