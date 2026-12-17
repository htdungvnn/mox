# Verify Implementation

Review the current implementation for correctness, architecture, performance, privacy, communication security, and UI fidelity.

## Step 1: Inspect

Review:

- Git diff.
- Modified files.
- Affected crates.
- Extension changes.
- Related interfaces.
- Relevant tests.

Understand intended behavior.

## Step 2: Requirements

Compare implementation against:

- Explicit user requirements.
- `docs/SPEC.md`.
- Existing application behavior.

Identify missing or incorrect functionality.

## Step 3: Architecture

Verify:

- Correct crate responsibilities.
- Dependency direction.
- No circular dependencies.
- No duplicated business logic.
- No platform-specific leakage into core.
- No inference logic inside UI components.

## Step 4: Dual-Layer Translation

Verify:

- Stable segment IDs.
- Instant revisions.
- Final ordering.
- Stale event rejection.
- No provisional overwrite after finalization.
- Shared model lifecycle.
- Bounded scheduling.
- No Final starvation.

## Step 5: Audio Pipeline

Verify:

- Native capture.
- PCM normalization.
- VAD segmentation.
- Timestamp preservation.
- Buffer bounds.
- Cancellation.
- Resource cleanup.

## Step 6: Local Communication

Verify:

- Loopback-only binding.
- Client authentication.
- Origin validation.
- Protocol version validation.
- Message validation.
- Bounded queues.
- Reconnection.
- Session cleanup.
- No token leakage.

## Step 7: GPUI

Verify:

- Setup Window.
- Model Manager.
- Settings.
- Start/Pause/Stop.
- Background runtime.
- Session status.
- Export.

Compare against Stitch when available.

## Step 8: Browser Extension

Verify:

- Installation.
- Backend connection.
- Authentication.
- Instant Bottom.
- Final Right.
- Subtitle revisions.
- Visibility controls.
- Fullscreen behavior.
- Navigation cleanup.
- Active-tab selection.
- Connection recovery.

Compare against Stitch when available.

## Step 9: Rust Safety

Check:

- Ownership.
- Lifetimes.
- Lock usage.
- Channel behavior.
- Cancellation.
- Resource cleanup.
- Unsafe FFI.
- Error handling.

## Step 10: Performance

Check:

- Blocking UI operations.
- Blocking audio callbacks.
- Unbounded queues.
- Repeated model loading.
- Excessive allocations.
- Busy polling.
- Inference latency.
- Event delivery latency.
- Extension rendering overhead.

## Step 11: Privacy

Verify:

- Offline inference by default.
- No unexpected network requests.
- No credential logging.
- No plaintext API keys.
- No unauthorized transcript uploads.
- No extension-side audio capture.

## Step 12: Tests

Run applicable Rust checks:

cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets
cargo test --workspace

Run relevant extension tests.

Do not invent commands before inspecting the extension project configuration.

## Step 13: Fix

For confirmed defects:

1. Identify the root cause.
2. Apply the smallest correct fix.
3. Add regression tests where appropriate.
4. Repeat verification.

Avoid unrelated refactoring.

## Step 14: Report

### Passed

List successful checks.

### Issues Fixed

List resolved defects.

### Remaining Issues

List unresolved findings.

Classify severity:

- Critical.
- High.
- Medium.
- Low.

### Platform Status

List verified and unverified platforms.

### Browser Compatibility

List tested browsers and results.

### UI Fidelity

Report Stitch comparison results.

### Performance

Report measured latency and resource usage.

### Not Verified

List checks that could not be executed.

### Final Status

Choose:

- PASS.
- PASS WITH LIMITATIONS.
- FAIL.

Never report PASS when required checks fail.
