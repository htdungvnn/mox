# Implement Feature

You are the principal engineer responsible for implementing the requested feature.

## Objective

Deliver a complete, verified implementation while preserving the existing Rust + GPUI + WebExtension architecture.

## Step 1: Inspect

Read:

- Relevant sections of `docs/SPEC.md`.
- Applicable project rules.
- Existing repository implementation.

Identify:

- Required behavior.
- Affected components.
- Existing implementations.
- Dependencies.
- Acceptance criteria.

Never assume the repository matches an earlier implementation plan.

## Step 2: Classify Task

Determine whether the task involves:

- Rust core.
- Native audio capture.
- Speech recognition.
- Translation.
- Dual-layer subtitles.
- Local WebSocket bridge.
- GPUI Setup UI.
- Browser Extension UI.
- Model management.

Use relevant project skills.

## Step 3: UI Design

For UI implementation:

1. Read Stitch URLs from `docs/SPEC.md`.
2. Connect to Stitch MCP.
3. Retrieve the referenced designs.
4. Inspect design information.
5. Implement the appropriate UI.
6. Verify against Stitch.

Do not generate or redesign Stitch screens without explicit instructions.

If design references are missing, continue independent non-UI work.

## Step 4: Architecture

Identify:

- Files to modify.
- Interfaces to extend.
- Data flow.
- Concurrency requirements.
- Security requirements.
- Error handling.
- Tests.

Keep shared Rust logic platform-independent.

## Step 5: Implement

Implement in dependency order:

1. Domain models.
2. Core interfaces.
3. Concrete implementations.
4. Local communication.
5. Application integration.
6. UI integration.
7. Tests.

Preserve existing functionality.

Avoid unrelated refactoring.

## Step 6: Dual-Layer Requirements

For translation changes:

- Preserve segment IDs.
- Support Instant revisions.
- Support Final events.
- Reject stale results.
- Preserve chronological ordering.
- Avoid unnecessary model duplication.
- Use bounded inference scheduling.

## Step 7: Local Bridge

For communication changes:

- Authenticate clients.
- Bind to loopback.
- Validate Origin.
- Validate messages.
- Limit payload sizes.
- Handle disconnects.
- Prevent unauthorized access.

## Step 8: Verify

Run applicable Rust checks:

cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets
cargo test --workspace

Run extension build and tests using the actual repository package manager.

For UI changes:

- Launch the relevant UI.
- Inspect rendering.
- Compare against Stitch.

## Step 9: Review

Check:

- Requirements satisfied.
- Architecture preserved.
- Cross-platform boundaries respected.
- No duplicate implementations.
- No blocking UI operations.
- No unbounded queues.
- No unexpected network activity.
- Appropriate error handling.

## Step 10: Report

### Implemented

List completed functionality.

### Files Changed

List modified files and responsibilities.

### Verification

List executed checks and observed results.

### Platform Status

List verified and unverified platforms.

### Limitations

List remaining issues.

### Next Step

Recommend one logical next implementation task.

## Execution Policy

Proceed autonomously when requirements are clear.

Do not stop after planning.

Do not substitute permanent mocks for real functionality.

Do not claim completion without verification.

If blocked, report the specific blocker and completed partial work.
