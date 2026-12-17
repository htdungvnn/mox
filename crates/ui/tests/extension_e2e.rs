//! Real-browser end-to-end check: the built Chrome extension connects to the
//! Rust loopback bridge and renders Instant + Final subtitles.
//!
//! Ignored by default because it needs Node, the `playwright-core` package, and
//! a cached Chromium build. Run explicitly:
//!
//! ```sh
//! (cd extension && npm run build)
//! cargo test -p mox-ui --test extension_e2e -- --ignored --nocapture
//! ```
//!
//! The test fails (does not skip silently) when the prerequisites are missing,
//! so a green run always means the extension really rendered the subtitles.

use std::{
    path::PathBuf,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use mox_ui::Runtime;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/ui is two levels below the workspace root")
        .to_path_buf()
}

fn playwright_node_modules() -> Option<PathBuf> {
    std::env::var_os("MOX_PLAYWRIGHT_NODE_MODULES").map(PathBuf::from)
}

#[test]
#[ignore = "requires node, playwright-core, and a cached Chromium"]
// The node child is reaped by `try_wait` inside the polling loop (or killed
// and waited on the timeout path), which the lint does not model.
#[allow(clippy::zombie_processes)]
fn extension_renders_instant_and_final_from_the_bridge() {
    let root = workspace_root();
    let extension_dist = root.join("extension/dist");
    assert!(
        extension_dist.join("manifest.json").exists(),
        "build the extension first: (cd extension && npm run build)"
    );
    let node_modules = playwright_node_modules().expect(
        "set MOX_PLAYWRIGHT_NODE_MODULES to a directory containing playwright-core \
         (e.g. /tmp/mox_e2e/node_modules)",
    );
    assert!(
        node_modules.join("playwright-core").exists(),
        "playwright-core is not installed in {}",
        node_modules.display()
    );

    // Start the real runtime on an ephemeral port.
    let mut runtime = Runtime::new().with_bridge_port(0);
    runtime.start().expect("bridge starts");
    let code = runtime.pairing_code().expect("pairing code");
    let address = runtime.bridge_address().to_owned();

    let script = root.join("extension/e2e/e2e.mjs");
    let mut child = Command::new("node")
        .arg(&script)
        .arg(&address)
        .arg(&code)
        .arg(&extension_dist)
        .arg(&node_modules)
        .spawn()
        .expect("spawn node");
    // The child is reaped by the polling loop below (try_wait) or killed on
    // timeout; nothing leaves it to the OS.

    // Publish a synthetic pair periodically after startup: the extension may
    // still be pairing when the first events are queued, and the bridge only
    // delivers to authenticated clients. The extension rejects repeats of the
    // same segment/revision as stale, so duplicates are harmless.
    let script_started = Instant::now();
    let mut last_publish = None;
    let mut exit = None;
    while script_started.elapsed() < Duration::from_secs(60) {
        if let Some(status) = child.try_wait().expect("wait node") {
            exit = Some(status);
            break;
        }
        let elapsed = script_started.elapsed();
        if elapsed > Duration::from_secs(3)
            && last_publish.is_none_or(|last: Instant| last.elapsed() > Duration::from_secs(2))
        {
            let published = runtime
                .publish_synthetic("hello from rust")
                .expect("publish");
            assert_eq!(published, 2);
            last_publish = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(100));
    }
    let status = match exit {
        Some(status) => status,
        None => {
            let _ = child.kill();
            panic!("e2e script did not finish within 60s");
        }
    };
    runtime.stop();
    assert!(status.success(), "e2e script failed: {status}");
}
