# Project: MOX — Offline Real-Time Video Subtitle Translator

> A lightweight, cross-platform **Rust local AI engine** with a minimal **GPUI Setup & Control** desktop window and a **WebExtension subtitle overlay**.
>
> Watch video in an existing browser tab. The native app listens to permitted system audio, transcribes with whisper.cpp, translates with llama.cpp/Qwen, and streams two Vietnamese caption stages to the extension:
>
> - **Instant Bottom:** Fast provisional translation.
> - **Final Right:** Natural, context-aware translation.

**Status:** Final product specification for implementation.

**MVP:** macOS-first development, Chrome and Edge extension targets. Windows/Linux and other compatible browsers are subsequent validation targets.

All performance numbers are engineering targets, not verified results.

---

# 1. Vision & Core Principles

## 1.1 Product Vision

Build a lightweight native desktop application that translates speech from online videos into natural Vietnamese subtitles in real time.

The application consists of:

1. Rust Local AI Engine.
2. GPUI Setup & Control Application.
3. Lightweight Browser Subtitle Extension.

Users should be able to:

1. Open the desktop application.
2. Select and configure AI models.
3. Select the audio source.
4. Start translation.
5. Minimize the desktop application.
6. Open a video in their preferred supported browser.
7. Watch the video with Vietnamese subtitles.
8. View provisional and finalized translations.
9. Stop translation or export transcript history.

The application must not require downloading the video.

## 1.2 Core Principles

### Native First

Use:

- Rust for backend logic.
- GPUI for native desktop UI.
- Native operating system APIs for audio capture.
- WebExtensions for browser subtitle presentation.

Avoid:

- Electron.
- Tauri.
- Qt.
- Embedded WebView.
- Native video player.
- Python runtime dependencies.

### Offline AI First

Speech recognition and translation must run locally by default.

Core functionality must work without internet access after models are installed.

Network access is permitted for:

- Explicit model downloads.
- Optional BYOK translation.
- Explicit update checks.

Online video playback remains the responsibility of the user's browser.

### Privacy First

- No mandatory accounts.
- No mandatory subscriptions.
- No hidden telemetry.
- No cloud synchronization.
- No unauthorized transcript uploads.
- No remote speech recognition by default.

### Lightweight First

Prioritize:

- Small application binary.
- Low idle CPU usage.
- Predictable memory consumption.
- Efficient GPU inference.
- Minimal background activity.
- Responsive desktop controls.

### Translation Fidelity

Preserve:

- Meaning.
- Context.
- Tone.
- Slang.
- Profanity.
- Technical terminology.
- Speaker intent.

Do not implement application-level censorship or intentional omission.

Model behavior cannot guarantee perfect translation fidelity or zero refusals.

---

# 2. Final Product Architecture

## 2.1 Architecture Overview

```text
Browser (Chrome / Edge / Compatible Browser)
                    |
                    | Video Audio Output
                    v
             Operating System
                    |
                    v
           Rust Native Backend
                    |
             Audio Capture
                    |
                    v
               Silero VAD
                    |
                    v
              Whisper STT
                    |
          +---------+---------+
          |                   |
          v                   v
     Partial STT          Final STT
          |                   |
          v                   v
  Instant Translation   Final Translation
          |                   |
          +---------+---------+
                    |
                    v
            Subtitle Event Bus
                    |
                    v
        Authenticated Local WebSocket
                    |
                    v
             Browser Extension
                    |
          +---------+---------+
          |                   |
          v                   v
    Instant Bottom        Final Right
```

The GPUI application communicates with the same Rust backend for configuration, model management, and session control.

## 2.2 Fixed Decisions

- One browser video tab.
- One GPUI Setup & Control window.
- One browser subtitle presentation surface.
- Two subtitle stages.
- Rust owns audio capture and AI inference.
- Extension owns subtitle presentation.
- No browser extension audio capture.
- No video downloading.
- No embedded video player.
- No second processing tab.
- No intentional video playback delay.

---

# 3. Technology Stack

| Layer              | Technology                           |
| ------------------ | ------------------------------------ |
| Backend            | Rust                                 |
| Desktop UI         | GPUI                                 |
| Browser UI         | WebExtensions                        |
| UI Design          | Google Stitch MCP                    |
| Audio Capture      | Native OS APIs                       |
| VAD                | Silero VAD                           |
| Speech Recognition | whisper.cpp                          |
| STT Rust Binding   | whisper-rs                           |
| Translation        | llama.cpp                            |
| Translation Model  | Qwen2.5 Instruct GGUF                |
| Async Runtime      | Tokio or verified compatible runtime |
| Communication      | Local WebSocket                      |
| Serialization      | serde / serde_json                   |
| HTTP               | reqwest                              |
| Logging            | tracing                              |
| Error Handling     | anyhow / thiserror                   |

Dependencies must be verified against the actual repository and supported platforms before integration.

---

# 4. Supported Platforms

## 4.1 Desktop Platforms

| Platform | Audio Capture                | GPU Acceleration           | UI   |
| -------- | ---------------------------- | -------------------------- | ---- |
| macOS    | ScreenCaptureKit / CoreAudio | Metal                      | GPUI |
| Windows  | WASAPI Loopback              | Verified supported backend | GPUI |
| Linux    | PipeWire / PulseAudio        | Verified supported backend | GPUI |

Development priority:

1. macOS.
2. Windows.
3. Linux.

Shared business logic must remain platform-independent.

## 4.2 Browser Support

### P0: Initial Targets

- Google Chrome.
- Microsoft Edge.

### P1: Compatibility Expansion

- Brave.
- Opera.
- Vivaldi.

### P2: Future Compatibility

- Firefox.

Safari is outside the initial MVP.

Use a shared WebExtensions codebase where supported.

Do not assume extension installation guarantees identical API behavior.

Verify each browser independently.

---

# 5. Workspace Architecture

## 5.1 Repository Structure

```text
.
├── Cargo.toml
├── Cargo.lock
│
├── crates/
│   ├── core/
│   │   └── src/
│   │
│   ├── platform-macos/
│   │   └── src/
│   │
│   ├── stt/
│   │   └── src/
│   │
│   ├── translator/
│   │   └── src/
│   │
│   ├── models/
│   │   └── src/
│   │
│   ├── local-bridge/
│   │   └── src/
│   │
│   ├── ui/
│   │   └── src/
│   │
│   └── app/
│       └── src/
│
├── extension/
│   ├── src/
│   ├── public/
│   └── manifest.json
│
├── docs/
│   └── SPEC.md
│
└── .cursor/
    ├── rules/
    ├── skills/
    └── commands/
```

Future platform crates:

```text
crates/
├── platform-windows/
└── platform-linux/
```

Introduce future platform crates only when implementing their corresponding native integrations.

## 5.2 Crate Responsibilities

### core

Owns:

- Domain models.
- Engine interfaces.
- Pipeline orchestration.
- Audio buffers.
- Subtitle events.
- Translation coordination.
- Session state.
- Transcript history.
- Configuration contracts.

Must not depend on GPUI or platform-specific APIs.

### platform-macos

Owns:

- ScreenCaptureKit integration.
- Native audio capture.
- Permission handling.
- Device management.
- Platform-specific lifecycle.

### stt

Owns:

- whisper.cpp integration.
- Silero VAD inference.
- STT model lifecycle.
- Language detection.
- Partial transcription.
- Final transcription.
- Timestamp extraction.

### translator

Owns:

- llama.cpp integration.
- GGUF model loading.
- Instant translation.
- Final translation.
- Translation context.
- Inference scheduling.
- Optional BYOK adapters.

### models

Owns:

- Model discovery.
- Model manifests.
- Downloads.
- Integrity verification.
- Model storage.
- Model lifecycle.

### local-bridge

Owns:

- Local WebSocket server.
- Client authentication.
- Session pairing.
- Subtitle event delivery.
- Connection lifecycle.
- Reconnection support.

### ui

Owns:

- GPUI Setup & Control.
- Model Manager modal.
- Settings modal.
- Session History modal.
- Presentation state.

### app

Owns:

- Application entrypoint.
- Runtime initialization.
- Dependency wiring.
- Background engine lifecycle.
- Application shutdown.

---

# 6. Native Audio Capture

## 6.1 Audio Sources

Supported:

1. System Audio.
2. Microphone.

Default:

System Audio.

The application captures audio through native operating system APIs.

The browser extension must not capture audio.

## 6.2 Platform Backends

### macOS

Use ScreenCaptureKit and CoreAudio where appropriate.

### Windows

Use WASAPI Loopback.

### Linux

Use PipeWire or PulseAudio monitor sources.

## 6.3 Requirements

Support:

- Audio source selection.
- Device selection.
- Permission handling.
- Audio activity monitoring.
- Start / Pause / Stop.
- Device interruption recovery.
- Sample format conversion.
- Resource cleanup.

## 6.4 Audio Format

Default STT input:

- 16 kHz.
- Mono.
- f32 PCM.

Implement:

- Channel conversion.
- Resampling.
- Timestamp preservation.
- Bounded buffering.
- Audio validation.

Never run inference inside audio callbacks.

## 6.5 Audio Source Limitations

System audio capture is not automatically browser-tab-specific.

If multiple applications produce audio simultaneously, captured audio may contain multiple sources.

The MVP must communicate this limitation clearly.

Per-application capture is a future capability where supported.

Protected audio may be unavailable to capture even when browser playback works.

Do not bypass DRM or operating system restrictions.

---

# 7. Speech Recognition

## 7.1 Primary Engine

Use whisper.cpp.

Preferred Rust integration:

whisper-rs.

## 7.2 Supported Languages

Initial recognition languages:

- English.
- Japanese.
- Chinese.

Support automatic language detection where available (the default: Auto
Detect). The hint is sent to the STT helper in the IPC handshake; Auto Detect
leaves it empty and enables whisper.cpp's own detection.

Translation output languages:

- Vietnamese (default).
- English.
- Japanese.
- Chinese.

## 7.3 Partial Transcription

Whisper is not a streaming-native model.

Evaluate incremental processing using overlapping audio windows.

Requirements:

- Stable partial detection.
- Transcript deduplication.
- Revision tracking.
- Minimal repeated inference.
- Timestamp preservation.

Do not translate every unstable token.

## 7.4 Final Transcription

Finalize speech segments using:

- Natural pauses.
- VAD silence detection.
- Maximum segment duration.

Initial completed segment duration:

Approximately 1.5–3 seconds.

This is a tuning candidate, not a fixed requirement.

## 7.5 Model Candidates

| Model                  | Role                      |
| ---------------------- | ------------------------- |
| Whisper Tiny           | Ultra-light               |
| Whisper Base           | Lightweight               |
| Whisper Small          | Initial default candidate |
| Whisper Medium         | Higher accuracy           |
| Whisper Large V3 Turbo | High accuracy option      |

Select defaults based on measured quality, latency, and memory usage.

Do not hardcode unverified model sizes or download URLs.

---

# 8. Translation Engine

## 8.1 Primary Engine

Use llama.cpp.

Initial model family:

Qwen2.5 Instruct.

Preferred initial model:

Qwen2.5-1.5B Instruct GGUF.

Higher accuracy option:

Qwen2.5-3B Instruct GGUF.

## 8.2 Translation Requirements

Produce natural Vietnamese.

Preserve:

- Meaning.
- Tone.
- Context.
- Slang.
- Profanity.
- Technical terminology.

Avoid:

- Unnecessary explanations.
- Invented information.
- Intentional censorship.
- Excessively literal translation.

## 8.3 Translation Prompt

The target language is a user setting (Output Language), defaulting to
Vietnamese; the prompt template substitutes it:

```text
Translate the supplied speech transcript into natural
conversational {language}.

Preserve meaning, tone, slang, profanity,
terminology, and relevant context.

Do not intentionally censor, omit, judge,
or invent information.

Return only the {language} subtitle text.
```

When the recognized input language equals the target ("same-language"),
the engine passes the transcript through unchanged instead of asking the
model to translate a language into itself.

## 8.4 Context Management

Default Final translation context:

- Current finalized segment.
- Previous two finalized segments.

Do not include the entire transcript in every request.

Keep context size configurable.

Treat `n_ctx = 512` as an initial benchmark candidate, not a universal requirement.

---

# 9. Dual-Layer Translation

## 9.1 Overview

The application uses two coordinated translation stages:

1. Instant.
2. Final.

Both stages should reuse the same loaded translation model by default.

## 9.2 Instant Translation

Purpose:

Provide fast provisional Vietnamese subtitles.

Input:

- Stable partial STT.
- Minimal recent context.

Output:

- Provisional Vietnamese text.

Requirements:

- Prioritize low perceived latency.
- Keep output concise.
- Avoid excessive revisions.
- Cancel obsolete provisional work.
- Prevent flickering.

Destination:

Browser Extension Instant Bottom.

## 9.3 Final Translation

Purpose:

Provide natural, context-aware Vietnamese subtitles.

Input:

- Finalized STT.
- Previous two finalized segments.

Output:

- Stable Vietnamese translation.

Requirements:

- Preserve meaning.
- Preserve tone.
- Maintain terminology consistency.
- Preserve chronological ordering.
- Avoid unnecessary explanations.

Destination:

Browser Extension Final Right.

## 9.4 Shared Model Strategy

Default:

One shared Qwen model.

Do not load separate Instant and Final LLM instances unless explicitly configured.

Use bounded inference scheduling.

Prevent Final tasks from being indefinitely delayed by Instant updates.

A separate fast model for Instant is an optional future optimization.

## 9.5 Finalization Rules

1. Instant may update before finalization.
2. Every segment has a stable segment ID.
3. Instant revisions must increase monotonically.
4. Final supersedes Instant for the same segment.
5. Reject stale revisions.
6. Preserve chronological ordering.
7. Never overwrite finalized content with provisional output.

---

# 10. Subtitle Event Contract

## 10.1 Event Schema

Example:

```json
{
  "type": "subtitle",
  "protocol_version": 1,
  "session_id": "session-uuid",
  "segment_id": 42,
  "stage": "instant",
  "revision": 2,
  "start_ms": 81240,
  "end_ms": 83400,
  "language": "ja",
  "original": "この設定を使えば...",
  "vietnamese": "Với thiết lập này thì...",
  "state": "provisional"
}
```

Final event:

```json
{
  "type": "subtitle",
  "protocol_version": 1,
  "session_id": "session-uuid",
  "segment_id": 42,
  "stage": "final",
  "revision": 3,
  "start_ms": 81240,
  "end_ms": 83400,
  "language": "ja",
  "original": "この設定を使えば、めちゃくちゃ速くなりますよ。",
  "vietnamese": "Dùng thiết lập này thì chạy nhanh cực kỳ luôn.",
  "state": "finalized"
}
```

## 10.2 Event Requirements

- Stable session IDs.
- Stable segment IDs.
- Monotonic revisions.
- Source-relative timestamps.
- Language metadata.
- Original transcript.
- Vietnamese translation.
- Processing state.

Reject:

- Stale revisions.
- Events from previous sessions.
- Invalid message schemas.
- Unauthorized client messages.

## 10.3 Timestamp Semantics

`start_ms` and `end_ms` represent session-relative audio capture time.

They do not automatically represent browser media `currentTime`.

The extension displays captions when received.

Do not claim precise browser video synchronization without a verified media-clock integration.

---

# 11. Local Communication Bridge

## 11.1 Technology

Use an authenticated local WebSocket connection.

The Rust backend owns the server.

The browser extension connects as a client.

## 11.2 Security Requirements

- Bind only to loopback interfaces.
- Never expose the service publicly.
- Require client authentication.
- Validate WebSocket Origin.
- Use session-bound credentials.
- Use explicit pairing.
- Limit message sizes.
- Validate message schemas.
- Never log authentication tokens.

Origin validation is additional protection, not a replacement for authentication.

## 11.3 Pairing

Required flow:

1. Rust starts the local service.
2. User initiates extension pairing.
3. Rust generates a short-lived pairing secret.
4. Extension authenticates.
5. Backend establishes an authorized session.
6. Extension receives subtitle events.

Never ship a hardcoded authentication token.

## 11.4 Connection Lifecycle

Support:

- Connected.
- Disconnected.
- Pairing.
- Reconnecting.
- Authentication failure.
- Session expired.

Implement:

- Heartbeat.
- Bounded reconnection backoff.
- Message validation.
- Connection cleanup.
- Session invalidation.

## 11.5 Active Browser Tab

MVP supports one active subtitle presentation tab.

Requirements:

- Explicit active-tab selection.
- No accidental delivery to other tabs.
- Session isolation.
- Cleanup after navigation.
- Cleanup after tab closure.
- Stale event rejection.

The Rust backend may continue inference when the extension disconnects.

GPUI must clearly display the disconnected state.

---

# 12. Browser Extension

## 12.1 Responsibilities

The browser extension is a lightweight subtitle presentation client.

It must:

1. Connect to the local Rust backend.
2. Authenticate.
3. Receive subtitle events.
4. Render Instant Bottom.
5. Render Final Right.
6. Apply subtitle revisions.
7. Handle visibility.
8. Handle presentation preferences.
9. Handle disconnection.

## 12.2 Explicit Non-Responsibilities

The extension must not perform:

- Audio capture.
- Speech recognition.
- Translation inference.
- Model management.
- Video downloading.
- Video playback control.
- Credential interception.

## 12.3 Implementation

Use WebExtensions APIs.

Prefer a shared Manifest V3 codebase where supported.

Use lightweight HTML, CSS, and JavaScript or TypeScript.

Avoid unnecessary frameworks.

Use isolated styles to minimize conflicts with host websites.

## 12.4 Instant Bottom

Position:

Bottom center of the video viewport.

Appearance:

- Compact translucent caption.
- Blue accent.
- White Vietnamese text.
- Maximum two visible lines.
- Adaptive width.
- Minimal visual obstruction.

Behavior:

- Display provisional translations.
- Apply valid revisions.
- Avoid flickering.
- Hide when inactive.
- Retire provisional content after finalization.

## 12.5 Final Right

Position:

Right side of the video viewport.

Appearance:

- Narrow translucent panel.
- Emerald accent.
- Timestamped entries.
- Recent translation history.

Behavior:

- Display 3–5 finalized entries.
- Preserve chronological order.
- Allow scrolling.
- Allow collapsing.
- Keep finalized text stable.

## 12.6 Presentation Controls

Support:

- Instant visibility.
- Final visibility.
- Font size.
- Background opacity.
- Final panel collapse.
- Overlay close/hide.

Non-interactive subtitle regions should not block normal video controls.

## 12.7 Browser Lifecycle

Handle:

- Page navigation.
- SPA route changes.
- Video element replacement.
- Window resizing.
- Fullscreen transitions.
- Tab closure.
- Extension disconnection.

Remove stale overlay nodes and event listeners.

## 12.8 Browser Compatibility

Verify independently:

- Installation.
- Permissions.
- Local WebSocket connectivity.
- Subtitle rendering.
- Fullscreen behavior.
- Navigation cleanup.
- Session switching.

Do not assume identical behavior across browsers.

---

# 13. GPUI Setup & Control

## 13.1 Purpose

Provide a minimal native desktop interface for configuring and controlling the local AI engine.

The desktop application has exactly one primary window.

Default design target:

720 × 520 logical pixels.

The window must be resizable.

## 13.2 Header

Include:

- Application title.
- Backend status.
- Extension connection status.
- Settings button.

Example states:

- Backend Ready.
- Extension Connected.
- Waiting for Extension.
- Translation Active.

## 13.3 Audio Configuration

Include:

- System Audio.
- Microphone.
- Input device selector.
- Audio permission status.
- Audio activity indicator.

Default:

System Audio.

## 13.4 Model Selection

Include:

### Speech Recognition

- Selected Whisper model.
- Installed status.
- Change model action.

### Translation

- Selected Qwen model.
- Offline status.
- Change model action.

Clicking a model row opens Model Manager.

## 13.5 Translation Configuration

Include, in this order:

- Audio Source.
- Input Language: Auto Detect / English / Japanese / Chinese.
- Output Language: Vietnamese (default) / English / Japanese / Chinese.
- Whisper Model.
- Qwen Model.
- Start / Pause / Stop.

Language selections persist across restarts. During an active session the
selectors are locked (the UI says so) because whisper is already loaded with
the handshake hint: restart to apply a change, never a silent mid-session
switch.

Instant enabled / Final enabled toggles and Offline/BYOK status remain in the
same card.

## 13.6 Primary Controls

Include:

- Start Translation.
- Pause / Resume.
- Stop Translation.

When Start succeeds:

- Start native capture.
- Initialize the inference pipeline.
- Enable subtitle event streaming.
- Allow minimizing the GPUI window.

Do not terminate inference when hiding the window.

## 13.7 Session Controls

Include compact access to:

- Session status.
- Connected browser client.
- Transcript history.
- Export SRT.
- Export TXT.

Do not create a large transcript dashboard.

## 13.8 Background Lifecycle

After Start:

- Keep Rust workers running.
- Allow hiding or minimizing the window.
- Provide tray/menu bar access where supported.
- Preserve a reliable Stop action.

Closing the window must follow an explicit hide-versus-exit policy.

Never leave orphaned workers.

---

# 14. Model Manager

Model Manager is a modal inside GPUI Setup & Control.

## 14.1 Speech Recognition Models

Initial candidates:

- Whisper Tiny.
- Whisper Base.
- Whisper Small.
- Whisper Medium.
- Whisper Large V3 Turbo.

## 14.2 Translation Models

Initial candidates:

- Qwen2.5-1.5B.
- Qwen2.5-3B.
- Compatible custom GGUF.
- Optional BYOK.

## 14.3 Model Actions

Each model entry should support:

- Model name.
- Installed status.
- Download action.
- Select action.
- Active indicator.
- Verification status.

## 14.4 Model Downloads

Support:

- Explicit downloads.
- Progress reporting.
- Resume where feasible.
- Integrity verification.
- Atomic finalization.
- Local model discovery.
- Safe removal.

Do not silently download large models.

## 14.5 Model Metadata

Each model manifest must include:

```text
model_id
display_name
model_role
source_url
file_format
quantization
expected_size
checksum
license
runtime_compatibility
```

Do not invent unverified metadata.

---

# 15. Settings

Settings is a modal or popover inside GPUI.

## 15.1 Audio

- Default audio source.
- Input device.
- Recognition language.
- VAD sensitivity.

## 15.2 Translation

- Instant enabled.
- Final enabled.
- Context size.
- Translation model.
- Optional BYOK.

## 15.3 Browser Connection

- Extension connection status.
- Pairing.
- Active browser client.
- Connection diagnostics.
- Disconnect action.

## 15.4 Subtitle Appearance

- Instant visibility.
- Final visibility.
- Font size.
- Background opacity.
- Final panel collapse.

## 15.5 Application

- Theme.
- Model storage location.
- Startup behavior.
- Background operation.
- Global hotkeys.

Settings must persist locally.

---

# 16. Stitch MCP Design Integration

## 16.1 Design Source

Google Stitch is the authoritative visual design source.

The user provides exactly two primary design references.

Cursor must retrieve designs through Stitch MCP.

Do not generate replacement designs without explicit authorization.

## 16.2 Design References

### Screen 1: GPUI Setup & Control

Stitch URL:

Get the 1 selected screen from my Stitch project using `npx @google/stitch`. See https://stitch.google.com/docs/cli/overview/ if you need to install or sign in.

Project:
Title: mox
ID: 14421115977445547303

Screens:

1. 1 · GPUI Setup & Control
   ID: node_18408925469043494640
   File: screens/main-control/MainControl.html

### Screen 2: Browser Dual-Layer Subtitle Overlay

Stitch URL:

Get the 1 selected screen from my Stitch project using `npx @google/stitch`. See https://stitch.google.com/docs/cli/overview/ if you need to install or sign in.

Project:
Title: mox
ID: 14421115977445547303

Screens:

1. 2 · Browser Subtitle Overlay
   ID: node_13060080141833048822
   File: screens/floating-overlay/FloatingOverlay.html

## 16.3 Cursor Agent Workflow

For UI implementation:

1. Read the corresponding Stitch URL.
2. Connect to Stitch MCP.
3. Discover available tools.
4. Retrieve the referenced design.
5. Inspect design assets and metadata.
6. Extract visual properties.
7. Inspect existing UI components.
8. Implement the appropriate interface.
9. Verify the result against Stitch.

## 16.4 Implementation Boundaries

Screen 1:

Implement using Rust + GPUI.

Screen 2:

Implement using WebExtension HTML/CSS/JS.

Do not implement browser subtitles using GPUI.

Do not embed Stitch-generated HTML into the GPUI application.

## 16.5 Missing Designs

If a Stitch URL is missing or inaccessible:

- Do not fabricate a design.
- Do not generate an unrelated replacement.
- Report the blocker.
- Continue independent backend work.

## 16.6 Visual Verification

Verify:

- Layout.
- Typography.
- Colors.
- Spacing.
- Alignment.
- Interaction states.
- Responsive behavior.
- Unicode rendering.
- Fullscreen behavior where supported.

Do not claim visual fidelity without actual inspection.

---

# 17. Transcript History & Export

## 17.1 History

Store finalized transcript segments locally.

Each record contains:

- Session ID.
- Segment ID.
- Language.
- Source-relative start time.
- Source-relative end time.
- Original transcript.
- Final Vietnamese translation.

## 17.2 Actions

Support:

- Copy.
- Copy All.
- Export TXT.
- Export SRT.

## 17.3 SRT Export

Use session-relative audio capture timestamps.

Do not use translation completion timestamps as subtitle start timestamps.

Handle:

- Chronological ordering.
- Overlapping segments.
- Empty translations.
- UTF-8 text.
- Valid SRT formatting.

Explain that exported timestamps are based on the capture session rather than the browser's media timeline.

---

# 18. Performance Targets

## 18.1 Application Size

Aspirational installer target:

15–30 MB without bundled models.

Actual size must be measured per platform.

## 18.2 Translation Latency

Aspirational completed short-segment latency:

1–2 seconds under suitable hardware.

Instant should appear earlier than Final when stable partial transcription is available.

Do not guarantee sub-second translation for all utterances.

## 18.3 Measurements

Measure:

- Audio capture delay.
- VAD segmentation.
- Partial STT.
- Final STT.
- Instant translation.
- Final translation.
- WebSocket delivery.
- Extension rendering.
- End-to-end latency.

Track:

- Latest latency.
- Average latency.
- p50.
- p95.
- Queue occupancy.
- Dropped segments.
- Subtitle revision frequency.

## 18.4 Resource Usage

Measure:

- Idle RAM.
- Active RAM.
- VRAM.
- CPU usage.
- GPU usage.
- Startup time.
- Model loading time.
- Battery impact where measurable.

## 18.5 Optimization Rules

- Never block audio callbacks.
- Never block the GPUI main thread.
- Use bounded channels.
- Avoid repeated model loading.
- Reuse audio buffers.
- Avoid unnecessary cloning.
- Cancel obsolete Instant work.
- Prevent Final starvation.
- Release native resources.

---

# 19. Security & Privacy

## 19.1 Audio Capture

Capture only after explicit user initiation.

Respect operating system permissions.

Display a visible active state.

Provide a reliable Stop action.

## 19.2 Local Communication

Requirements:

- Loopback-only binding.
- Client authentication.
- Origin validation.
- Message validation.
- Payload size limits.
- Bounded queues.
- Secure pairing.
- Session cleanup.

## 19.3 Credentials

Store BYOK credentials securely.

Use appropriate native credential storage.

Never log credentials.

Never store API keys in plaintext configuration files.

## 19.4 Browser Privacy

The extension must not:

- Intercept passwords.
- Read authentication tokens.
- Upload browser content.
- Capture audio.
- Download video.
- Bypass DRM.

Website login and DRM playback remain the responsibility of the browser.

## 19.5 Failure Handling

Handle:

- Missing audio permissions.
- Missing audio devices.
- Missing models.
- Invalid model files.
- GPU initialization errors.
- Out-of-memory conditions.
- WebSocket disconnections.
- Browser tab changes.
- Extension authentication failures.
- Unsupported protected media.

Recover gracefully where possible.

---

# 20. MVP Scope

## 20.1 Must-Have

### Rust Foundation

- Cargo workspace.
- Core interfaces.
- Session state.
- Background runtime.
- Subtitle event bus.

### Native Audio

- macOS system audio capture.
- Microphone input.
- PCM normalization.
- VAD.
- Audio activity monitoring.

### Speech Recognition

- Whisper integration.
- EN/JP/ZH recognition.
- Partial transcription.
- Final transcription.

### Translation

- llama.cpp integration.
- Qwen GGUF loading.
- Instant translation.
- Final translation.
- Shared model scheduling.

### Local Communication

- Authenticated WebSocket.
- Client pairing.
- Subtitle delivery.
- Reconnection.
- One active presentation tab.

### GPUI

- Setup & Control.
- Model Manager.
- Settings.
- Start/Pause/Stop.
- Session status.
- Export.

### Browser Extension

- Instant Bottom.
- Final Right.
- Subtitle revisions.
- Visibility controls.
- Responsive positioning.
- Connection states.

## 20.2 Subsequent Milestones

- Windows native audio capture.
- Linux native audio capture.
- Additional browser compatibility.
- Advanced model scheduling.
- Per-application audio capture where supported.
- More accurate media timeline synchronization.

---

# 21. Non-Goals

Out of scope for MVP:

- Native GPUI Floating Overlay.
- Extension-side audio capture.
- Extension-side AI inference.
- Embedded WebView.
- Native video player.
- Video downloading.
- Two-tab processing.
- Audio-ahead fetching.
- Browser playback delay.
- Browser pause/seek control.
- User accounts.
- Mandatory subscriptions.
- Cloud synchronization.
- Mobile applications.
- AI dubbing.
- Text-to-Speech.
- Guaranteed DRM audio capture.
- Guaranteed browser-media-clock synchronization.

---

# 22. Development Roadmap

## Phase 1: Foundation

Implement:

- Cargo workspace.
- Core domain types.
- Session state.
- Subtitle event contracts.
- Local bridge interfaces.
- Minimal GPUI shell.
- Extension scaffold.

Acceptance:

- Workspace compiles.
- GPUI launches on macOS.
- Core interfaces exist.
- Extension builds.
- No unnecessary dependencies.

Status: implemented and verified.

## Phase 2: Native Audio Capture

Implement:

- ScreenCaptureKit.
- Microphone capture.
- Permissions.
- PCM normalization.
- Resampling.
- VAD.
- Audio activity indicator.

Acceptance:

- Real audio capture works.
- Speech segments are produced.
- Timestamps are preserved.
- Capture stops cleanly.

Status: native ScreenCaptureKit system audio and CoreAudio microphone capture, permissions, PCM normalization, 16 kHz resampling, bounded channels, and the audio activity meter are implemented and verified against real hardware. VAD is the next step (Phase 3).

## Phase 3: Speech Recognition

Implement:

- whisper.cpp integration.
- Model loading.
- Language detection.
- Partial transcription.
- Final transcription.

Acceptance:

- Real speech is transcribed.
- EN/JP/ZH are supported.
- Timestamps are preserved.
- UI remains responsive.

Status: implemented. Silero VAD (`silero` ONNX Runtime binding), whisper.cpp (`whisper-rs`) with language detection and partial/final transcription, VAD-driven speech segmentation with bounded buffering, and a worker-thread pipeline feeding the local bridge are in place.

whisper.cpp runs in a separate **STT helper process** (`mox-stt-helper`, crate `crates/stt-helper`) so its bundled `ggml` never shares a binary with llama.cpp's copy (a verified `GGML_OP_FLASH_ATTN_EXT` enum mismatch caused a SIGABRT). The main process keeps capture, the bridge, the UI and Qwen translation, and talks to the helper over a private local socket (a Unix domain socket on macOS and Linux, an authenticated loopback TCP port on Windows) with a versioned binary protocol (crate `crates/stt-ipc`). Real-speech verification requires a ggml model and a speech WAV; see `crates/stt-helper/tests/stt_integration.rs` and `crates/stt-helper/tests/helper_process.rs` (`MOX_WHISPER_MODEL`, `MOX_SPEECH_WAV`).

## Phase 4: Translation

Implement:

- llama.cpp integration.
- GGUF loading.
- Instant translation.
- Final translation.
- Context management.
- Shared model scheduling.

Acceptance:

- Real transcripts are translated.
- Instant revisions work.
- Final results remain stable.
- Stale events are rejected.

Status: implemented. llama.cpp (`llama-cpp-2`, Metal-enabled on Apple) with Qwen GGUF loading/unloading, a language-aware EN/JA/ZH -> {VI, EN, JA, ZH} prompt driven by the selected Output Language, greedy deterministic decoding, cooperative cancellation, per-language output validation that never publishes the source or a wrong-language reply, explicit same-language pass-through, the single-model `SubtitleService` (bounded queue, Final priority, Instant deduplication, staleness rejection, two-segment Final context), and runtime wiring from Whisper through translation to the bridge are in place. Real-inference verification for each target language requires a Qwen GGUF; see `crates/translator/tests/qwen_inference.rs` (`MOX_QWEN_MODEL`).

## Phase 5: Local Bridge

Implement:

- WebSocket server.
- Secure pairing.
- Client authentication.
- Subtitle event delivery.
- Reconnection.
- Active-tab selection.

Acceptance:

- Extension authenticates.
- Events arrive correctly.
- Unauthorized clients are rejected.
- Disconnects are handled.

Status: implemented and verified (pairing codes, session tokens, origin and protocol-version checks, size limits, rate limiting, bounded queues, ping/pong, reconnection, and real-browser subtitle delivery).

## Phase 6: UI Implementation

Use Stitch MCP.

Implement:

- GPUI Setup & Control.
- Model Manager modal.
- Settings modal.
- Browser Instant Bottom.
- Browser Final Right.

Acceptance:

- Designs retrieved.
- Required interactions work.
- UI renders correctly.
- Visual comparison completed where possible.

## Phase 7: Product Completion

Implement:

- Model downloads.
- Settings persistence.
- Transcript history.
- SRT/TXT export.
- Background lifecycle.
- Hotkeys.
- Error recovery.
- Performance benchmarks.

Acceptance:

- End-to-end workflow works.
- Relevant tests pass.
- No known critical regressions.
- Performance measurements documented.

## Phase 8: Platform Expansion

Implement and verify:

- Windows native audio backend.
- Linux native audio backend.
- Additional browser compatibility.
- Platform-specific packaging.

Do not claim platform support without native verification.

---

# 23. Testing Strategy

## 23.1 Unit Tests

Test:

- Domain logic.
- Session state.
- VAD framing.
- Subtitle revisions.
- Final ordering.
- Stale event rejection.
- Translation scheduling.
- Cancellation.
- Export formatting.

## 23.2 Integration Tests

Test:

- Native audio capture.
- Whisper inference.
- llama.cpp inference.
- Model loading.
- WebSocket authentication.
- Browser extension connection.
- Subtitle delivery.
- Background runtime.

## 23.3 Browser Tests

Verify:

- Extension installation.
- Pairing.
- Instant Bottom.
- Final Right.
- Fullscreen behavior.
- Navigation cleanup.
- Tab switching.
- Disconnection recovery.

## 23.3.1 CI Runner Scheduling

GitHub-hosted runners are a shared pool. A job that shows
"Job is waiting for a hosted runner to come online" has not
started executing; it is waiting for GitHub to allocate a
machine, most often for `macos-latest`, which has a smaller
pool than Linux. This is infrastructure delay, not a
compilation or test failure: never conclude the application
is broken from a queued job.

Rules:

- Keep macOS, Linux, Windows, and Browser Extension jobs
  automatically triggered.
- Do not add `continue-on-error` to hide real failures.
- Distinguish runner acquisition from build failures when
  triaging.
- macOS verification remains required for changes that touch
  native audio, GPUI, FFI, the platform-macos crate, or
  macOS-specific dependencies.

## 23.4 Performance Tests

Test:

- Silence.
- Short speech.
- Continuous speech.
- Fast speech.
- Language switching.
- Music mixed with speech.
- Variable inference latency.
- Long-running sessions.

---

# 24. Verification Commands

Run applicable Rust checks:

```bash
cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets
cargo test --workspace
```

Run extension build, lint, unit tests, and browser integration tests using the actual package manager configured in the repository.

The extension end-to-end test loads the built MV3 extension in real Chromium, pairs it with a live bridge, and asserts that both subtitle regions render. It is ignored by default because it needs a browser binary and Playwright's Node packages:

```bash
MOX_CHROMIUM_PATH="<path to chrome>" MOX_PLAYWRIGHT_NODE_MODULES="<node_modules with playwright-core>" \
  cargo test -p mox-ui --test extension_e2e -- --ignored --nocapture
```

Do not invent verification results.

Report:

- Passed.
- Failed.
- Not Verified.

---

# 25. Definition of Done

A feature is complete only when:

1. Requirements are implemented.
2. Relevant code compiles.
3. Relevant tests pass.
4. Error paths are handled.
5. Resource cleanup is correct.
6. No unrelated regressions are introduced.
7. Privacy requirements are preserved.
8. Performance implications are understood.
9. UI changes are verified against Stitch where possible.
10. Remaining limitations are documented.

Never claim successful verification without executing the corresponding checks.

---

# 26. AI Coding Agent Instructions

Before implementation:

1. Read relevant sections of `docs/SPEC.md`.
2. Inspect the actual repository.
3. Identify existing implementations.
4. Read applicable `.cursor/rules/`.
5. Use relevant `.cursor/skills/`.
6. Follow the implementation workflow.
7. Add tests.
8. Run verification.
9. Fix introduced failures.
10. Report results.

For UI tasks:

- Retrieve the two user-provided Stitch designs.
- Implement Screen 1 using native GPUI.
- Implement Screen 2 using WebExtension technologies.
- Do not independently redesign screens.
- Do not introduce WebView or Electron.

For Rust tasks:

- Preserve cross-platform abstractions.
- Isolate native APIs.
- Use bounded channels.
- Avoid blocking operations.
- Handle cancellation and cleanup.

For subtitle tasks:

- Preserve segment IDs.
- Track revisions.
- Reject stale events.
- Preserve Final ordering.
- Avoid excessive Instant updates.
- Reuse model resources where practical.

For local communication:

- Authenticate clients.
- Bind to loopback only.
- Validate messages.
- Handle reconnects.
- Protect session credentials.

Do not invent APIs, dependencies, model metadata, or unsupported capabilities.

---

# 27. Final Product Acceptance Criteria

The initial macOS MVP is ready when:

- GPUI Setup & Control launches reliably.
- Native system audio capture works.
- Microphone capture works.
- Whisper transcription works offline.
- Qwen translation works offline.
- Instant and Final stages function.
- Local WebSocket authentication works.
- Browser Extension connects successfully.
- Instant Bottom displays provisional subtitles.
- Final Right displays finalized translations.
- Subtitle revisions are handled correctly.
- Model Manager works.
- Settings persist locally.
- Transcript export works.
- Background runtime remains stable.
- No mandatory account is required.
- No mandatory subscription is required.
- No hidden telemetry exists.
- Critical errors are handled.
- Relevant tests pass.

Windows, Linux, and additional browser readiness require separate verification.

---

# 28. Final Engineering Principle

Build a genuinely lightweight, privacy-first, offline AI subtitle translator.

Prioritize:

1. Correctness.
2. Translation quality.
3. Low perceived latency.
4. Subtitle stability.
5. Privacy.
6. Lightweight resource usage.
7. Maintainability.
8. Cross-platform compatibility.

Use:

- **Rust** for native audio capture and AI processing.
- **GPUI** for Setup & Control.
- **WebExtensions** for subtitle presentation.
- **Stitch MCP** for UI design integration.
- **Whisper** for local speech recognition.
- **llama.cpp/Qwen** for local Vietnamese translation.

Keep the browser extension presentation-only.

Keep the local backend independent of browser rendering.

Never sacrifice correctness, privacy, or maintainability for unverified performance claims.
