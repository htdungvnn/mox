//! Real network download tests against the catalog's actual sources.
//!
//! Ignored by default because they need internet access and transfer ~75 MB:
//!
//! ```sh
//! cargo test -p mox-models --test download_live -- --ignored --nocapture
//! ```

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use mox_models::{
    catalog,
    download::{self, CancelFlag, DownloadError, DownloadProgress, Integrity},
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mox-download-live-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
#[ignore = "requires network access and transfers the whisper tiny model (~75 MB)"]
fn downloads_verifies_and_reuses_the_whisper_tiny_model() {
    let entry = catalog::entry("ggml-tiny").expect("catalog entry");
    let dir = scratch("tiny");
    let cancel = CancelFlag::new();
    let mut last = None;
    let mut sink = |progress: DownloadProgress| last = Some(progress);

    let outcome = download::download(entry, &dir, &cancel, &mut sink).expect("download");
    assert_eq!(outcome.bytes, entry.size);
    assert_eq!(outcome.resumed_from, 0);
    assert_eq!(
        std::fs::metadata(&outcome.path).expect("file").len(),
        entry.size
    );
    let progress = last.expect("progress was reported");
    assert_eq!(progress.downloaded, entry.size);
    assert_eq!(progress.fraction(), Some(1.0));
    assert!(progress.bytes_per_second().is_some());
    assert_eq!(
        download::verify(&outcome.path, entry).expect("verify"),
        Integrity::Verified
    );

    // A second run reuses the verified file instead of downloading again.
    let again = download::download_silent(entry, &dir, &cancel).expect("reuse");
    assert_eq!(again.path, outcome.path);
    assert!(again.elapsed < outcome.elapsed);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
#[ignore = "requires network access and transfers part of the whisper tiny model"]
fn resumes_after_an_interrupted_download() {
    let entry = catalog::entry("ggml-tiny").expect("catalog entry");
    let dir = scratch("resume");
    let cancel = CancelFlag::new();
    let target = dir.join(format!("{}.bin", entry.id));
    let part = download::part_path(&target);

    // Cancel early: the partial file must be kept.
    let seen = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&seen);
    let mut sink =
        move |progress: DownloadProgress| counter.store(progress.downloaded, Ordering::Relaxed);
    let early = CancelFlag::new();
    {
        let flag = early.clone();
        std::thread::spawn(move || {
            while seen.load(Ordering::Relaxed) < 8 * 1024 * 1024 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            flag.cancel();
        });
    }
    let result = download::download(entry, &dir, &early, &mut sink);
    assert_eq!(result, Err(DownloadError::Cancelled));
    let partial = std::fs::metadata(&part).expect("partial kept").len();
    assert!(partial > 0 && partial < entry.size);

    // Resuming continues from the partial size and verifies the final file.
    let outcome = download::download_silent(entry, &dir, &cancel).expect("resume");
    assert_eq!(outcome.resumed_from, partial);
    assert_eq!(outcome.bytes, entry.size);
    assert_eq!(
        download::verify(&outcome.path, entry).expect("verify"),
        Integrity::Verified
    );
    assert!(!part.exists());

    std::fs::remove_dir_all(&dir).ok();
}
