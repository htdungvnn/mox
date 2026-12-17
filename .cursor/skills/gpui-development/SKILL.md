---
name: gpui-development
description: implement the native gpui setup and control window and lightweight browser subtitle overlay from user-provided google stitch designs. use for setup controls, model management, settings, instant bottom captions, final right captions, and visual verification.
---

# UI Development with Stitch MCP

## Objective

Implement two presentation surfaces:

1. Native GPUI Setup & Control.
2. Browser Extension Dual-Layer Overlay.

Google Stitch is the authoritative visual design source.

The user provides Stitch URLs in `docs/SPEC.md`.

Retrieve and implement the designs.

Do not independently generate or redesign screens.

## 1. Technology Boundaries

### GPUI

Use Rust + GPUI for:

- Setup.
- Model selection.
- Settings.
- Start / Pause / Stop.
- Session status.
- Transcript history.
- Export.

### Browser Extension

Use lightweight WebExtension technologies for:

- Instant Bottom.
- Final Right.
- Subtitle visibility.
- Presentation preferences.
- Connection status.

Do not implement AI inference in the extension.

## 2. Stitch References

Read design URLs from `docs/SPEC.md`.

Required references:

- GPUI Setup & Control.
- Browser Dual-Layer Overlay.

Do not hardcode Stitch URLs inside this skill.

## 3. Mandatory Stitch Workflow

For UI implementation:

1. Read the relevant Stitch URL.
2. Connect to Stitch MCP.
3. Discover available MCP tools.
4. Retrieve the referenced design.
5. Inspect assets and metadata.
6. Extract visual properties.
7. Inspect existing UI components.
8. Implement the appropriate interface.
9. Verify against Stitch.

Use actual MCP tool schemas.

Do not invent MCP tool names.

Do not substitute unrelated designs.

## 4. Missing Designs

If a Stitch URL is missing:

- Do not fabricate a design.
- Do not generate a replacement screen.
- Continue independent backend work.
- Report UI implementation as blocked.

If Stitch MCP cannot retrieve the design:

- Identify the access problem.
- Report the blocker.
- Do not claim successful retrieval.

## 5. GPUI Setup & Control

The desktop application has one primary window.

Default design target:

720 x 520 logical pixels.

Required sections:

### Header

- Application name.
- Backend status.
- Extension connection status.
- Settings access.

### Audio

- System Audio.
- Microphone.
- Input device.
- Audio permission status.
- Audio activity indicator.

### Models

- Active Whisper model.
- Active translation model.
- Installed model status.
- Model Manager access.

### Translation

- Source language.
- Instant enabled.
- Final enabled.
- Offline/BYOK status.

### Controls

- Start Translation.
- Pause / Resume.
- Stop Translation.

### Session

- Active session status.
- Connected browser client.
- Transcript history access.
- Export SRT/TXT.

## 6. GPUI Window Lifecycle

After Start:

- Keep the Rust engine running.
- Allow minimizing or hiding the window.
- Preserve access through tray/menu bar where supported.
- Provide a reliable Stop action.

Do not terminate inference when hiding the window.

## 7. Model Manager

Use a modal or popover.

Support:

- STT model selection.
- Translation model selection.
- Download progress.
- Installed models.
- Model switching.
- Shared model status.
- Optional advanced configuration.

Do not create a separate primary screen.

## 8. Settings

Use a modal or popover.

Support:

- Audio configuration.
- Recognition language.
- Translation configuration.
- Instant/Final settings.
- Browser connection status.
- Optional BYOK.
- Hotkeys.
- Startup behavior.

## 9. Browser Overlay

The extension receives subtitle events from Rust.

It must not perform:

- Audio capture.
- Speech recognition.
- Translation inference.
- Model management.
- Video downloading.
- Playback control.

### Instant Bottom

- Bottom center of video.
- Compact translucent caption.
- Blue accent.
- Maximum two lines.
- Provisional updates.
- Minimal flickering.

### Final Right

- Right side of video.
- Narrow translucent panel.
- Emerald accent.
- Recent finalized translations.
- Timestamps.
- Scrollable.
- Collapsible.

## 10. Browser Presentation

Support:

- Video-relative positioning.
- Responsive sizing.
- Fullscreen where supported.
- Visibility toggles.
- Font size.
- Opacity.
- Non-interactive click-through regions.

Use isolated styles to minimize conflicts with host website CSS.

Do not intercept video controls unnecessarily.

## 11. Application State

UI must consume real backend state.

Support:

- Idle.
- Starting.
- Listening.
- Translating.
- Paused.
- Error.
- Disconnected.

Do not display fabricated inference results.

Do not display fake model download progress.

## 12. Responsiveness

Never block the GPUI main thread.

Use event-driven updates.

Avoid:

- Blocking I/O.
- Excessive state updates.
- Busy polling.
- Unnecessary layout recalculation.

## 13. Cross-Platform

Verify GPUI independently on:

- macOS.
- Windows.
- Linux.

Verify browser overlay independently on supported browsers.

Do not assume identical platform behavior.

## 14. Visual Verification

For GPUI:

1. Compile.
2. Launch.
3. Test interactions.
4. Compare against Stitch.

For Extension:

1. Build.
2. Load in a supported browser.
3. Test subtitle rendering.
4. Test fullscreen.
5. Test connection lifecycle.
6. Compare against Stitch.

Do not claim visual verification without inspection.

## Completion Criteria

- Required Stitch designs retrieved.
- GPUI Setup Window implemented.
- Browser Overlay implemented.
- Required interactions functional.
- Local connection works.
- Relevant tests pass.
- Visual verification completed where possible.
- Limitations documented.
