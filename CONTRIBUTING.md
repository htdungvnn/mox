# Contributing

Thank you for contributing to this project.

## Development Principles

- Native-first
- Offline-first
- Privacy-first
- Performance-first
- Cross-platform architecture
- Maintainable code
- Verified functionality

## Before Contributing

1. Read `docs/SPEC.md`.
2. Review existing issues.
3. Inspect relevant implementation.
4. Avoid duplicate functionality.
5. Keep changes focused.

## Technology

Backend:

- Rust

Desktop UI:

- GPUI

Browser Extension:

- TypeScript
- WebExtensions

AI:

- whisper.cpp
- llama.cpp

## Coding Standards

- Follow existing architecture.
- Preserve crate boundaries.
- Avoid unnecessary dependencies.
- Handle errors explicitly.
- Avoid blocking UI operations.
- Use bounded channels.
- Add tests for new functionality.

## Rust Verification

Run:

cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets
cargo test --workspace

## Browser Extension

- Use TypeScript strict mode.
- Keep permissions minimal.
- Do not introduce remote executable scripts.
- Avoid unnecessary dependencies.
- Test supported browsers.

## Pull Requests

Each pull request should include:

- Description
- Motivation
- Implementation summary
- Testing results
- Related issues
- Screenshots for UI changes

## Architecture Changes

Discuss significant architecture changes before implementation.

Do not introduce:

- Electron
- Embedded WebView
- Browser-side AI inference
- Mandatory cloud services

without an approved project decision.

## AI-Assisted Contributions

AI-generated code is welcome.

Contributors remain responsible for:

- Correctness
- Security
- Licensing
- Testing
- Code quality

Do not submit unverified AI-generated changes.
