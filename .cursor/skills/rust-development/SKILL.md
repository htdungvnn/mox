---
name: rust-development
description: implement, refactor, debug, and optimize cross-platform rust desktop application code, including cargo workspaces, traits, ownership, concurrency, ffi, native audio integrations, background runtimes, and local communication services.
---

# Rust Development

## Objective

Implement reliable, efficient, maintainable, cross-platform Rust code.

Preserve the existing workspace architecture.

## 1. Inspect

Before implementation:

1. Read relevant sections of `docs/SPEC.md`.
2. Inspect affected crates.
3. Inspect existing public interfaces.
4. Check dependency versions and feature flags.
5. Identify reusable implementations.
6. Identify platform-specific requirements.

Never invent APIs or dependencies.

## 2. Design

Determine:

- Affected crates.
- Required interfaces.
- Ownership model.
- Threading requirements.
- Platform-specific behavior.
- Error handling.
- Cancellation.
- Test strategy.

Prefer the smallest complete design.

Avoid premature abstractions.

## 3. Cross-Platform Engineering

Keep shared logic platform-independent.

Use traits for native capabilities.

Avoid:

- Platform-specific imports in core.
- Hardcoded operating system paths.
- Platform-specific assumptions.
- Unconditional native dependencies.

Use conditional compilation where appropriate.

Verify target-specific dependencies.

## 4. Implementation

Follow:

- Small cohesive modules.
- Explicit ownership.
- Minimal public APIs.
- Strongly typed domain models.
- Structured error handling.
- Reusable abstractions.

Prefer borrowing over unnecessary cloning.

Avoid global mutable state.

Avoid unnecessary heap allocations in hot paths.

## 5. Concurrency

For concurrent code:

1. Define resource ownership.
2. Define worker lifecycle.
3. Use bounded channels.
4. Support cancellation.
5. Prevent deadlocks.
6. Ensure clean shutdown.

Never block the GPUI main thread.

Never perform inference inside audio callbacks.

Avoid holding locks across blocking operations.

## 6. Native FFI

For native integrations:

- Verify ABI compatibility.
- Validate pointer lifetimes.
- Document unsafe invariants.
- Release native resources.
- Handle initialization failures.
- Handle null pointers.
- Verify callback lifetimes.

Do not guess native function signatures.

## 7. Background Runtime

The translation engine must remain active when the GPUI window is hidden.

Support explicit lifecycle states:

- Starting.
- Running.
- Paused.
- Stopping.
- Stopped.
- Failed.

Closing the GPUI window must follow an explicit policy:

- Hide to tray/menu bar.
- Or stop the engine and exit.

Never leave orphaned workers.

## 8. Local Services

For local communication:

- Bind to loopback only.
- Authenticate clients.
- Validate messages.
- Limit payload sizes.
- Handle disconnects.
- Support cancellation.
- Avoid exposing sensitive data.

Never hardcode pairing credentials.

## 9. Performance

Measure:

- CPU usage.
- Memory allocation.
- Thread contention.
- Inference latency.
- Startup time.
- Resource cleanup.

Useful tools:

- Criterion.
- tracing.
- Instruments on macOS.
- Platform-specific profilers.

Do not claim improvements without measurements.

## 10. Testing

Add tests for:

- Normal behavior.
- Edge cases.
- State transitions.
- Error paths.
- Cancellation.
- Resource cleanup.
- Concurrent operations.

Keep core tests independent of physical audio devices where possible.

## 11. Verification

Run applicable:

cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets
cargo test --workspace

Report unsupported platform checks.

## Completion Criteria

- Requirements implemented.
- Architecture preserved.
- Platform boundaries respected.
- Resource ownership correct.
- Relevant tests pass.
- Verification results documented.
