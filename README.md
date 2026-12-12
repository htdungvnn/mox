# Mox

**Keep your Mac clean, cool, and fast.**

A fast, lightweight, open-source macOS maintenance toolkit built entirely with Rust.

Mox combines system cleaning, application uninstallation, disk analysis, fan control, and real-time system monitoring into one beautiful terminal application.

Inspired by [Mole](https://github.com/tw93/Mole), Mox focuses on simplicity, performance, safety, and a polished terminal experience.

> **Project Status:** Under development.
>
> **Primary Goal:** Build a complete, production-ready macOS CLI/TUI application with five integrated maintenance tools.
>
> **Implementation status (v0.1.0):** All five modules are implemented behind
> the CLI and TUI described below, with the safety workflows of this
> specification (dry-run default, Trash-only removal, re-validation before
> every destructive step, hardware-gated fan control). See
> [§20 Installation](#20-installation) for building from source and
> [§20.1 Known limitations](#201-known-limitations) for platform notes.

---

## 1. Product Vision

Mox should feel like a premium native macOS utility running directly inside the terminal.

### Core Principles

1. **Minimal** — Only essential system maintenance features.
2. **Fast** — Responsive startup, navigation, and filesystem operations.
3. **Lightweight** — Minimal RAM, CPU, and dependency overhead.
4. **Beautiful** — Polished terminal UI inspired by Mole.
5. **Safe** — No destructive operation without validation and confirmation.
6. **Native** — Built entirely in Rust for macOS.
7. **Private** — Fully local, no telemetry or cloud services.
8. **Reliable** — Predictable behavior and graceful error handling.
9. **Accessible** — Keyboard-first, readable, and intuitive.
10. **Open Source** — Free to use, inspect, and contribute to.

### Supported Platforms

| Platform | Architecture | Priority |
|----------|--------------|----------|
| macOS | Apple Silicon (ARM64) | P0 |
| macOS | Intel (x86_64) | P0 |
| Windows | Not supported | — |
| Linux | Not supported | — |

Support the current macOS release and the two preceding major releases where practical.

Validate compatibility through CI and real-device testing.

---

## 2. Core Features

Mox contains exactly five primary features.

| # | Feature | Command | Description |
|---|---------|---------|-------------|
| 1 | Smart Cleaner | `mox clean` | Remove unnecessary system and application files |
| 2 | App Uninstaller | `mox uninstall` | Uninstall applications and associated leftovers |
| 3 | Disk Analyzer | `mox analyze` | Explore disk usage and discover large files |
| 4 | Fan Control | `mox fan` | Monitor fans and safely control supported hardware |
| 5 | System Monitor | `mox status` | Monitor CPU, RAM, disk, network, and processes |

All features must be accessible through both CLI commands and the interactive TUI.

CLI and TUI must share the same core implementation.

---

## 3. Smart Cleaner

**Command:** `mox clean`

### Features

- Scan application caches.
- Scan user logs.
- Detect temporary files.
- Detect safe-to-remove application leftovers.
- Calculate reclaimable storage.
- Group results by category.
- Display individual file and directory sizes.
- Select cleanup categories or individual items.
- Preview cleanup operations.
- Execute confirmed cleanup.
- Display reclaimed storage and operation results.

### Cleanup Categories

| Category | Description |
|----------|-------------|
| Application Cache | Recognized disposable application caches |
| User Logs | Eligible old user-level log files |
| Temporary Files | Verified temporary data |
| App Leftovers | High-confidence files belonging to removed applications |
| Trash | Display Trash usage and offer explicit emptying |

### Safety Rules

- Dry-run by default.
- Never automatically delete unknown files.
- Never remove personal documents.
- Never delete protected system files.
- Never delete active application data.
- Never follow unsafe symbolic links.
- Never blindly delete entire cache directories.
- Use reviewed, category-specific cleanup rules.
- Require confirmation before destructive operations.
- Prefer macOS Trash when supported.
- Revalidate targets immediately before deletion.
- Report partial failures accurately.

### Cleanup Workflow

```text
Scan
  ↓
Classify
  ↓
Calculate Sizes
  ↓
Select Items
  ↓
Preview
  ↓
Validate
  ↓
Confirm
  ↓
Execute
  ↓
Verify Results
```

The cleanup engine must never assume a file is safe to delete solely because it is located inside a cache directory.

---

## 4. App Uninstaller

**Command:** `mox uninstall`

### Features

- Discover installed macOS applications.
- Display application names and locations.
- Search applications by name.
- Display application bundle sizes.
- Detect related application files.
- Preview removal targets.
- Select applications for removal.
- Uninstall selected applications.
- Display reclaimed storage.
- Report files that could not be removed.

### Application Discovery

Support common application locations:

- `/Applications`
- `~/Applications`
- Other user-selected application directories

Detect applications installed through:

- Direct `.app` installation
- Homebrew Cask
- Mac App Store, where supported

### Related Files

Identify associated files using verified application identifiers and ownership evidence.

Potential locations include:

- `~/Library/Application Support`
- `~/Library/Caches`
- `~/Library/Preferences`
- `~/Library/Containers`
- `~/Library/Group Containers`
- `~/Library/Logs`
- `~/Library/Saved Application State`

### Safety Rules

- Never uninstall protected macOS applications.
- Never remove applications currently running.
- Never delete shared application data automatically.
- Never rely only on filename similarity.
- Never remove unknown files.
- Never bypass macOS permissions.
- Clearly distinguish verified and uncertain leftovers.
- Require explicit confirmation.
- Prefer Trash for supported removal operations.
- Respect package-manager ownership.
- Do not silently invoke package-manager uninstall scripts.
- Do not promise complete removal when permissions prevent it.

Application-related files must be classified by confidence.

Uncertain files must remain unselected by default.

---

## 5. Disk Analyzer

**Command:** `mox analyze`

### Features

- Analyze selected directories.
- Calculate directory sizes.
- Display largest files.
- Display largest directories.
- Navigate directory hierarchies.
- Sort results by size or name.
- Show scan progress.
- Support cancellation.
- Handle inaccessible directories.
- Display available disk capacity.
- Refresh analysis on demand.

### CLI Examples

```bash
mox analyze
mox analyze ~/Downloads
mox analyze --top 20
mox analyze --path ~/Documents
```

### TUI Requirements

- Interactive directory navigation.
- Sortable file and folder lists.
- Human-readable sizes.
- Clear scan progress.
- Breadcrumb navigation.
- Keyboard shortcuts.
- Visible permission errors.
- Responsive navigation during background scanning.

### Performance Requirements

- Stream filesystem entries.
- Use bounded parallel scanning.
- Avoid loading unnecessary file contents.
- Avoid unbounded memory growth.
- Avoid following symbolic links by default.
- Handle hard links without misleading double-counting.
- Handle filesystem changes during scanning.
- Support cancellation without leaving background workers running.

Disk Analyzer must remain strictly read-only.

---

## 6. Fan Control

**Command:** `mox fan`

### Features

- Detect available fans.
- Display current fan RPM.
- Display supported RPM limits when available.
- Display available temperature sensors.
- Show current fan-control mode.
- Restore automatic fan control.
- Support manual fan control only on verified hardware.

### CLI Examples

```bash
mox fan
mox fan status
mox fan auto
```

Manual control commands may be introduced only after hardware compatibility and safety requirements are verified.

### Fan Modes

| Mode | Description |
|------|-------------|
| Auto | macOS manages fan speed |
| Monitor | Read-only fan and temperature monitoring |
| Manual | User-defined fan speed on verified hardware |

### Safety Requirements

- Auto mode must be the default.
- Never assume all Macs expose identical SMC interfaces.
- Detect Apple Silicon and Intel hardware separately.
- Reject unsupported fan-control operations.
- Validate RPM against verified hardware limits.
- Never bypass firmware thermal protections.
- Never force unsupported SMC writes.
- Require explicit confirmation before manual control.
- Detect conflicting fan-control software where possible.
- Restore automatic mode after controlled sessions.
- Provide an independent failsafe for crashes or abnormal termination.
- Use a privileged helper only when technically required and security-reviewed.
- Never request elevated privileges for read-only monitoring.

### Critical Implementation Rule

Do not enable manual fan control until it has been tested on the specific supported hardware family.

A process-exit handler alone is not a sufficient safety mechanism.

If reliable control and recovery cannot be guaranteed, provide read-only fan monitoring and automatic-mode reporting instead.

**Fan Control is considered complete for the initial MVP when safe monitoring works. Manual RPM control is a hardware-gated enhancement.**

---

## 7. System Monitor

**Command:** `mox status`

### Features

- CPU utilization.
- Memory usage.
- Disk usage.
- Network upload/download speed.
- Top processes by CPU usage.
- Top processes by memory usage.
- System uptime.
- Periodic refresh.

### Refresh Behavior

- Default refresh interval: 2 seconds.
- Refresh only while monitoring is active.
- Stop monitoring immediately when leaving the screen.
- Avoid unnecessary background polling.
- Handle unavailable metrics gracefully.

### Process Information

Display:

- Process name.
- PID.
- CPU usage.
- Memory usage.

Allow sorting by CPU or memory consumption.

System Monitor must remain read-only in the MVP.

No process termination or automatic optimization features.

---

## 8. Terminal UI / UX

### Design Reference

**Primary inspiration:** [Mole](https://github.com/tw93/Mole)

Study Mole's terminal interface carefully before implementing Mox.

Use Mole as a reference for:

- Visual hierarchy.
- Typography.
- Spacing.
- Color consistency.
- Terminal navigation.
- Progress indicators.
- Selection states.
- Status messages.
- Confirmation workflows.
- Overall simplicity.

### Design Direction

Mox should feel:

- Minimal.
- Modern.
- Clean.
- Professional.
- Responsive.
- Native to the terminal.
- Visually consistent across all features.

### Important

Do not blindly reproduce Mole's source code, artwork, or protected assets.

Create an original Mox visual identity while adopting effective terminal UX patterns.

Any reused code must comply with its original license.

### Main Menu

```text
  MOX
  Keep your Mac clean, cool, and fast.

  ─────────────────────────────────────

  >  Smart Cleaner
     App Uninstaller
     Disk Analyzer
     Fan Control
     System Monitor

  ─────────────────────────────────────

  ↑↓ Navigate   Enter Select   Q Quit
```

### Layout Guidelines

- Compact, centered content where appropriate.
- Consistent screen margins.
- Clear section headers.
- Minimal decorative elements.
- Consistent alignment.
- Subtle colors.
- No unnecessary animations.
- Avoid excessive borders.
- Use terminal-native visual components.
- Preserve readability on smaller terminals.

### Color System

Use a restrained, terminal-friendly palette.

| Purpose | Color |
|---------|-------|
| Primary | Cyan |
| Success | Green |
| Warning | Yellow |
| Error | Red |
| Secondary Text | Gray |
| Background | Terminal default |
| Selection | Theme-aware highlight |

Support terminals with limited color capabilities.

Do not depend on a specific terminal theme.

### Keyboard Navigation

| Key | Action |
|-----|--------|
| `↑` / `↓` | Navigate |
| `Enter` | Select |
| `Space` | Toggle selection |
| `Esc` | Back |
| `/` | Search |
| `r` | Refresh |
| `q` | Quit or return to parent screen |
| `?` | Show shortcuts |

Use consistent keyboard behavior across all modules.

### UI States

Every screen must support:

1. Initial state.
2. Loading state.
3. Progress state.
4. Empty state.
5. Success state.
6. Error state.
7. Cancellation state.
8. Confirmation state.

Never leave the interface frozen during long-running operations.

### Responsive Terminal Behavior

- Adapt to terminal resizing.
- Support reasonable minimum terminal dimensions.
- Truncate long paths safely.
- Avoid broken borders.
- Avoid overlapping content.
- Restore terminal state after errors and normal exit.
- Support graceful cancellation.

---

## 9. CLI Design

### Commands

```bash
mox                    # Launch interactive TUI

mox clean              # Smart Cleaner
mox uninstall          # App Uninstaller
mox analyze            # Disk Analyzer
mox fan                # Fan Control
mox status             # System Monitor

mox --help
mox --version
```

### Behavior

- Running `mox` opens the main TUI.
- Running a feature command opens that feature's interactive TUI when attached to a terminal.
- Explicit flags may enable non-interactive operations.
- Read-only commands must support text output where practical.
- Destructive commands must never proceed without explicit authorization.
- Non-interactive destructive operations require explicit target selection and an intentional confirmation mechanism.
- Commands must return meaningful exit codes.
- Errors must be actionable and human-readable.

### CLI Principles

- Predictable commands.
- Consistent naming.
- Minimal flags.
- Useful help messages.
- No unnecessary output.
- No hidden side effects.

---

## 10. Technology Stack

| Component | Technology |
|-----------|------------|
| Language | Rust stable |
| CLI | clap |
| TUI | ratatui |
| Terminal Backend | crossterm |
| Filesystem Traversal | jwalk / walkdir |
| Parallel Processing | rayon |
| System Information | sysinfo |
| Error Handling | thiserror |
| Serialization | serde |
| macOS Integration | Rust bindings / FFI |
| Fan Monitoring | Verified macOS SMC interfaces |
| Testing | cargo test |
| Benchmarking | criterion |

### Dependency Policy

- Prefer mature, maintained Rust crates.
- Avoid unnecessary dependencies.
- Avoid duplicate functionality.
- Review security-sensitive dependencies.
- Avoid shell commands when a reliable native implementation exists.
- Use platform APIs when required.
- Keep dependency versions controlled.

### Prohibited Frameworks

Do not use:

- SwiftUI.
- AppKit for application UI.
- Electron.
- Tauri.
- WebView.
- React.
- Node.js runtime.
- Python runtime.

Rust FFI to native macOS system libraries is permitted when required.

---

## 11. Architecture

Use a modular architecture without unnecessary workspace complexity.

```text
mox/
├── Cargo.toml
├── Cargo.lock
├── README.md
├── LICENSE
│
├── src/
│   ├── main.rs
│   ├── cli.rs
│   ├── app.rs
│   │
│   ├── tui/
│   │   ├── mod.rs
│   │   ├── theme.rs
│   │   ├── navigation.rs
│   │   ├── components.rs
│   │   ├── menu.rs
│   │   ├── cleaner.rs
│   │   ├── uninstaller.rs
│   │   ├── analyzer.rs
│   │   ├── fan.rs
│   │   └── monitor.rs
│   │
│   ├── core/
│   │   ├── mod.rs
│   │   ├── cleaner.rs
│   │   ├── uninstaller.rs
│   │   ├── analyzer.rs
│   │   ├── fan.rs
│   │   ├── monitor.rs
│   │   └── safety.rs
│   │
│   └── macos/
│       ├── mod.rs
│       ├── filesystem.rs
│       ├── applications.rs
│       ├── hardware.rs
│       └── smc.rs
│
├── tests/
│
└── .github/
    └── workflows/
        ├── ci.yml
        └── release.yml
```

### Architecture Rules

1. Keep UI separate from business logic.
2. Keep macOS-specific integrations isolated.
3. Reuse shared filesystem utilities.
4. Centralize destructive operation safety.
5. Use structured errors.
6. Keep modules independently testable.
7. Avoid unnecessary abstractions.
8. Prefer composition over complex inheritance-like patterns.
9. Do not create separate crates without a demonstrated need.
10. Keep the codebase easy to understand.

### Concurrency

- Run long operations outside the TUI rendering loop.
- Use bounded worker pools.
- Support progress reporting.
- Support cancellation.
- Avoid shared mutable state where possible.
- Prevent concurrent destructive operations against the same targets.

---

## 12. Performance Requirements

Mox must be optimized for low resource usage.

### Performance Goals

| Metric | Target |
|--------|--------|
| CLI startup | < 100 ms |
| TUI responsiveness | No perceptible input lag |
| Idle CPU | Near zero |
| Idle RAM | < 20 MB target |
| Background services | None by default |
| Filesystem scanning | Streaming and bounded |
| Binary size | Minimize without sacrificing reliability |

These are engineering targets, not guaranteed results.

### Optimization Rules

- Avoid unnecessary allocations.
- Avoid excessive cloning.
- Avoid redundant filesystem scans.
- Avoid loading entire directory trees into memory.
- Limit parallel workers.
- Reuse buffers where appropriate.
- Avoid unnecessary refreshes.
- Do not poll hardware when monitoring is inactive.
- Profile before optimizing.

### Benchmarking

Measure:

- Startup time.
- Idle RAM.
- Peak RAM.
- CPU usage.
- Filesystem scan throughput.
- Disk Analyzer performance.
- Cleanup discovery time.
- TUI responsiveness.

Compare Mox with Mole using equivalent workloads and environments.

Never claim Mox is faster or lighter without reproducible benchmarks.

---

## 13. Security and Safety

### General Rules

- Never silently delete user data.
- Never bypass macOS security protections.
- Never automatically elevate privileges.
- Never execute untrusted shell commands.
- Never store sensitive credentials.
- Never introduce telemetry.
- Never modify unrelated system settings.
- Never disable macOS security features.

### Filesystem Safety

- Validate all target paths.
- Protect system directories.
- Handle symbolic links safely.
- Prevent path traversal.
- Guard against filesystem race conditions.
- Handle permission errors.
- Validate deletion plans immediately before execution.
- Preserve user data when ownership is uncertain.
- Prefer reversible operations where practical.

### Privileged Operations

If an operation requires elevated privileges:

1. Explain why.
2. Request explicit authorization.
3. Restrict privileges to the minimum necessary.
4. Never run the entire TUI as root by default.
5. Reject operations that cannot be implemented safely.

---

## 14. Testing Strategy

### Unit Tests

Test:

- Cleanup classification.
- File size calculations.
- Path validation.
- Application discovery.
- Related-file ownership matching.
- Disk analysis.
- Fan-control validation.
- Monitoring calculations.
- Error handling.

### Integration Tests

Test:

- Realistic temporary directory trees.
- Large directories.
- Empty directories.
- Symbolic links.
- Hard links.
- Permission errors.
- Interrupted scans.
- Cancelled operations.
- Partially completed cleanup.
- Application removal planning.
- Terminal resizing.
- Terminal state restoration.

### Hardware Tests

Test on:

- Apple Silicon Macs.
- Intel Macs.
- Macs with multiple fans.
- Macs without accessible fan-control interfaces.
- Unsupported SMC configurations.

Manual fan control must never be tested through unverified RPM writes.

### Test Safety

- Use isolated fixtures.
- Never delete real user files during automated tests.
- Mock destructive operations.
- Mock fan-control writes.
- Keep hardware-dependent tests separate from CI.

---

## 15. Development Roadmap

### Phase 1 — Foundation

- [ ] Initialize Rust project.
- [ ] Configure dependencies.
- [ ] Implement CLI routing.
- [ ] Implement Ratatui application shell.
- [ ] Create main menu.
- [ ] Implement navigation.
- [ ] Implement shared theme.
- [ ] Implement error handling.
- [ ] Implement terminal cleanup on exit.

### Phase 2 — Disk Analyzer

- [ ] Filesystem traversal.
- [ ] Directory size calculation.
- [ ] Largest file discovery.
- [ ] Progress reporting.
- [ ] Cancellation.
- [ ] Interactive navigation.
- [ ] Unit and integration tests.

### Phase 3 — Smart Cleaner

- [ ] Cleanup rule definitions.
- [ ] Cache discovery.
- [ ] Log discovery.
- [ ] Temporary file discovery.
- [ ] Cleanup classification.
- [ ] Reclaimable space calculation.
- [ ] Selection UI.
- [ ] Dry-run preview.
- [ ] Safe cleanup execution.
- [ ] Result reporting.
- [ ] Safety tests.

### Phase 4 — App Uninstaller

- [ ] Application discovery.
- [ ] Application search.
- [ ] Bundle size calculation.
- [ ] Related-file detection.
- [ ] Ownership validation.
- [ ] Removal preview.
- [ ] Safe uninstallation.
- [ ] Homebrew-aware behavior.
- [ ] Result reporting.
- [ ] Safety tests.

### Phase 5 — System Monitor

- [ ] CPU monitoring.
- [ ] RAM monitoring.
- [ ] Disk monitoring.
- [ ] Network monitoring.
- [ ] Process monitoring.
- [ ] Periodic refresh.
- [ ] Interactive TUI.
- [ ] Resource cleanup on exit.

### Phase 6 — Fan Control

- [ ] Fan detection.
- [ ] RPM monitoring.
- [ ] Temperature monitoring.
- [ ] Auto mode reporting.
- [ ] Hardware compatibility checks.
- [ ] Read-only fan TUI.
- [ ] Safe automatic-mode restoration where supported.
- [ ] Manual control feasibility assessment.
- [ ] Manual control only after verified hardware testing.
- [ ] Failsafe validation.

### Phase 7 — UI Polish

- [ ] Review Mole's terminal UX.
- [ ] Refine spacing and alignment.
- [ ] Improve typography.
- [ ] Improve color consistency.
- [ ] Refine loading indicators.
- [ ] Refine confirmation dialogs.
- [ ] Improve empty and error states.
- [ ] Test terminal resizing.
- [ ] Verify keyboard consistency.

### Phase 8 — Production Readiness

- [ ] Complete automated tests.
- [ ] Run Clippy.
- [ ] Run rustfmt.
- [ ] Run performance benchmarks.
- [ ] Review dependencies.
- [ ] Validate macOS compatibility.
- [ ] Build release binaries.
- [ ] Configure GitHub Actions.
- [ ] Document installation.
- [ ] Document known limitations.
- [ ] Prepare v1.0.0 release.

---

## 16. AI Coding Agent Instructions

This README is the primary product and implementation specification.

AI coding agents must follow it throughout development.

### Core Rules

1. Build the complete Mox application described here.
2. Use Rust for all application code.
3. Support macOS only.
4. Use CLI and Ratatui TUI only.
5. Implement exactly five primary features.
6. Use Mole as the main UI/UX reference.
7. Create original implementation code.
8. Prioritize correctness and safety.
9. Keep the architecture simple.
10. Avoid unnecessary dependencies.
11. Avoid unrelated features.
12. Do not introduce cloud services.
13. Do not introduce background daemons unless essential for a verified safety requirement.
14. Do not add placeholder functionality disguised as complete features.
15. Do not claim unsupported hardware features work.

### Implementation Strategy

- Inspect the existing repository before changing code.
- Reuse existing components.
- Implement the smallest correct solution.
- Keep changes focused.
- Write production-quality Rust.
- Handle errors explicitly.
- Add meaningful tests.
- Validate behavior before moving forward.
- Avoid unnecessary refactoring.
- Preserve working functionality.
- Update documentation when behavior changes.

### UI Implementation Strategy

Before implementing the TUI:

1. Study Mole's terminal UI patterns.
2. Identify reusable interaction principles.
3. Define Mox's own visual system.
4. Build reusable Ratatui components.
5. Establish consistent keyboard navigation.
6. Implement all five screens using shared components.
7. Refine spacing, alignment, colors, and states.
8. Test responsiveness across terminal sizes.

Do not build five unrelated terminal interfaces.

All screens must feel like one cohesive application.

### Development Efficiency

- Reuse the current terminal session where practical.
- Avoid unnecessary terminal launches.
- Avoid redundant checks.
- Run targeted tests during implementation.
- Run full validation at milestone boundaries.
- Avoid long waits without a clear reason.
- Do not repeatedly inspect unchanged files.
- Do not install dependencies without justification.

### Feature Completion

A feature is complete only when:

- Its core functionality works.
- CLI integration works.
- TUI integration works.
- Errors are handled.
- Safety requirements are satisfied.
- Relevant tests pass.
- Performance is acceptable.
- No placeholder behavior remains.
- Known limitations are documented.

### Handling Blockers

If an operation cannot be implemented safely:

1. Do not invent unsupported behavior.
2. Do not bypass system protections.
3. Implement the safe supported subset.
4. Clearly document the limitation.
5. Continue with independent features.

This rule is especially important for Fan Control.

---

## 17. Definition of Done

Mox v1.0.0 is complete when:

### Functionality

- [ ] All five modules are accessible.
- [ ] CLI commands work.
- [ ] Interactive TUI works.
- [ ] Cleaner safely removes selected eligible files.
- [ ] Uninstaller safely removes supported applications.
- [ ] Analyzer accurately reports disk usage.
- [ ] Fan monitoring works on verified supported hardware.
- [ ] System Monitor displays supported live metrics.

### UI / UX

- [ ] Consistent visual design.
- [ ] Consistent keyboard navigation.
- [ ] Responsive terminal layout.
- [ ] Clear progress reporting.
- [ ] Clear confirmation dialogs.
- [ ] Graceful empty and error states.
- [ ] Terminal state restored on exit.

### Quality

- [ ] Tests pass.
- [ ] No known critical bugs.
- [ ] No unsafe deletion behavior.
- [ ] No unsupported fan-control writes.
- [ ] No unnecessary background processes.
- [ ] No unnecessary dependencies.
- [ ] Performance benchmarks documented.
- [ ] Intel and Apple Silicon limitations documented.

### Release

- [ ] Release binaries available.
- [ ] Installation instructions complete.
- [ ] GitHub Actions configured.
- [ ] License finalized.
- [ ] Known limitations documented.
- [ ] README updated to reflect implemented functionality.

---

## 18. Non-Goals

Do not implement:

- Antivirus.
- AI assistant.
- Cloud synchronization.
- Windows support.
- Linux support.
- Desktop GUI.
- Browser interface.
- Automatic background cleaning.
- Registry optimization.
- Battery optimization.
- Network optimization.
- Startup manager.
- Package manager.
- Backup system.
- Unrelated developer tools.

Keep Mox focused on its five core features.

---

## 19. Release Strategy

### v0.1.0 — Functional Foundation

- CLI/TUI foundation.
- Disk Analyzer.
- Smart Cleaner.

### v0.2.0 — Maintenance Tools

- App Uninstaller.
- System Monitor.

### v0.3.0 — Hardware Monitoring

- Fan monitoring.
- Temperature monitoring.
- Verified hardware compatibility.

### v1.0.0 — Stable Release

- Five integrated modules.
- Polished terminal UI.
- Complete safety workflows.
- Tested macOS compatibility.
- Performance benchmarks.
- Automated releases.

Manual fan control is optional for v1.0.0 unless safe, hardware-specific support has been verified.

---

## 20. Installation

Installation commands will be documented after the first verified release.

The intended distribution methods are:

- GitHub Releases.
- Homebrew formula, when available.
- Build from source using Cargo.

Do not publish installation commands that have not been tested.

### Build from source

Requires Rust stable and macOS for full functionality:

```bash
cargo build --release
# Binary: target/release/mox
```

Run the checks locally before contributing:

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo bench            # filesystem-scan benchmark
```

### 20.1 Known limitations

- **macOS only.** The portable core compiles and tests on other platforms,
  but every macOS integration (SMC fan monitoring, application discovery,
  Library cleanup roots) reports `UnsupportedPlatform` elsewhere and the TUI
  is only meaningful on a Mac.
- **Fan control is read-only by design.** Manual RPM control is a
  hardware-gated enhancement (§6): Mox never writes to the SMC. `mox fan`
  reports fan speeds, limits, temperatures and the control mode; `mox fan
  auto` only documents that macOS manages fan speed.
- **Homebrew casks are not auto-removed.** Cask-managed applications are
  detected and reported with `brew uninstall --cask <name>` guidance instead
  of being deleted, per the package-manager ownership rules (§4).
- **Cleanup and uninstall targets go to the Trash.** Nothing is deleted
  permanently except an explicit "Empty Trash" confirmation.

---

## 21. License

Mox is intended to be free and open-source.

Preferred license: MIT or Apache-2.0 for independently written code.

Final licensing must be verified against all included dependencies and reused third-party code.

Mole is a design and functional reference, not a source-code template.

---

## 22. Final Product Requirements

Mox must deliver:

**One binary. Five tools. One beautiful terminal experience.**

```text
MOX
├── Cleaner
├── Uninstaller
├── Disk Analyzer
├── Fan Control
└── System Monitor
```

### Final Priorities

1. Safety
2. Correctness
3. Beautiful TUI
4. Performance
5. Low resource usage
6. Simplicity
7. Maintainability

### Product Philosophy

Mox should not become a large system optimization suite.

It should remain a small, reliable, beautifully designed macOS maintenance toolkit.

**Build less. Build better. Keep it fast.**