//! Locating and sandboxing child executables (used by the STT helper
//! supervisor).
//!
//! The helper binary ships next to the main executable: in a macOS bundle both
//! live in `Mox.app/Contents/MacOS/`, and in a `cargo` build both live in
//! `target/<profile>/`. Resolution therefore never depends on the source
//! repository, only on the running executable's own directory.

use std::path::{Path, PathBuf};

/// File name of the STT helper executable (no extension on Unix).
pub const STT_HELPER_NAME: &str = "mox-stt-helper";

/// Platform executable file name for `base` (`base.exe` on Windows).
pub fn executable_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_owned()
    }
}

/// Candidate locations for a sibling executable named `name`, in priority
/// order, resolved from `current_exe`.
///
/// `Mox.app` keeps both binaries in `Contents/MacOS`; the `Contents/Helpers`
/// location is also accepted so packaging can move the helper later without
/// changing the supervisor. Cargo puts test executables in nested
/// `target/<profile>/build/<crate>/<hash>/out` directories, so ancestor
/// directories of the running executable are searched as well.
pub fn sibling_executable_candidates(current_exe: &Path, name: &str) -> Vec<PathBuf> {
    let Some(dir) = current_exe.parent() else {
        return Vec::new();
    };
    let mut candidates = vec![dir.join(name), dir.join("Helpers").join(name)];
    for ancestor in dir.ancestors().skip(1).take(MAX_ANCESTOR_DEPTH) {
        candidates.push(ancestor.join(name));
        candidates.push(ancestor.join("Helpers").join(name));
    }
    candidates
}

/// How far up from the executable's directory to look (covers the nested
/// cargo test layout without walking to the filesystem root).
const MAX_ANCESTOR_DEPTH: usize = 6;

/// First existing candidate for the helper next to `current_exe`.
///
/// Returns the path even when nothing exists (the preferred location), so the
/// caller can report an actionable "missing helper" error with a real path.
pub fn resolve_sibling_executable(current_exe: &Path, name: &str) -> PathBuf {
    let candidates = sibling_executable_candidates(current_exe, name);
    candidates
        .iter()
        .find(|path| path.is_file())
        .cloned()
        .unwrap_or_else(|| {
            candidates
                .into_iter()
                .next()
                .unwrap_or_else(|| PathBuf::from(name))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_name_matches_platform() {
        let name = executable_name("mox-stt-helper");
        if cfg!(windows) {
            assert_eq!(name, "mox-stt-helper.exe");
        } else {
            assert_eq!(name, "mox-stt-helper");
        }
    }

    #[test]
    fn candidates_are_next_to_the_main_executable() {
        let exe = Path::new("/Applications/Mox.app/Contents/MacOS/mox");
        let candidates = sibling_executable_candidates(exe, "mox-stt-helper");
        assert_eq!(
            candidates[0],
            PathBuf::from("/Applications/Mox.app/Contents/MacOS/mox-stt-helper")
        );
        assert_eq!(
            candidates[1],
            PathBuf::from("/Applications/Mox.app/Contents/MacOS/Helpers/mox-stt-helper")
        );
    }

    #[test]
    fn missing_helper_still_reports_a_concrete_path() {
        let exe = Path::new("/nonexistent/dir/mox");
        let path = resolve_sibling_executable(exe, "mox-stt-helper");
        assert_eq!(path, PathBuf::from("/nonexistent/dir/mox-stt-helper"));
    }

    #[test]
    fn existing_candidate_wins() {
        let dir = std::env::temp_dir().join(format!(
            "mox-subprocess-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(dir.join("Helpers")).expect("temp dir");
        let helper = dir.join("Helpers").join("mox-stt-helper");
        std::fs::write(&helper, b"").expect("write");
        let resolved = resolve_sibling_executable(&dir.join("mox"), "mox-stt-helper");
        assert_eq!(resolved, helper);
        std::fs::remove_dir_all(&dir).ok();
    }
}
