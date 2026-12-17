---
name: ai-pipeline
description: implement native audio capture, silero vad, whisper transcription, instant and final llama translation, subtitle event streaming, model management, latency measurement, and offline inference.
---

# Dual-Layer AI Pipeline

## Objective

Convert captured speech into natural Vietnamese subtitles using two coordinated stages:

1. Instant.
2. Final.

Prioritize low perceived latency without sacrificing translation stability.

## 1. Audio Sources

Supported:

- System Audio.
- Microphone.

The Rust backend owns audio capture.

The browser extension must not capture audio.

## 2. Native Capture

Platform candidates:

### macOS

- ScreenCaptureKit.
- CoreAudio where appropriate.

### Windows

- WASAPI Loopback.

### Linux

- PipeWire.
- PulseAudio fallback.

Handle:

- Permissions.
- Device availability.
- Capture interruptions.
- Sample format changes.
- Start / Pause / Stop.
- Resource cleanup.

## 3. Audio Processing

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

Avoid unnecessary audio copies.

Never block audio callbacks.

## 4. Voice Activity Detection

Use Silero VAD or a verified compatible backend.

Support:

- Speech onset.
- Speech end.
- Minimum segment duration.
- Maximum segment duration.
- Silence threshold.
- Optional overlap.

Avoid arbitrary speech cuts.

Do not assume VAD can perfectly distinguish speech from music.

## 5. Speech Recognition

Primary engine:

whisper.cpp.

Preferred Rust binding:

whisper-rs.

Support:

- English.
- Japanese.
- Chinese.
- Automatic language detection.
- Partial transcription.
- Final transcription.
- Timestamp extraction.
- Model switching.

Whisper is not streaming-native.

Evaluate incremental or overlapping-window processing for provisional results.

Avoid excessive repeated inference.

## 6. Instant Translation

Purpose:

Provide fast provisional Vietnamese subtitles.

Input:

- Stable partial transcript.
- Minimal recent context.

Output:

- Provisional Vietnamese translation.

Requirements:

- Prioritize latency.
- Keep output concise.
- Avoid excessive revisions.
- Cancel obsolete provisional work.
- Preserve segment identity.

Do not translate every unstable token.

## 7. Final Translation

Purpose:

Provide natural, context-aware Vietnamese subtitles.

Input:

- Finalized transcript.
- Previous two finalized segments.

Output:

- Stable Vietnamese translation.

Requirements:

- Preserve meaning.
- Preserve tone.
- Maintain terminology.
- Preserve context.
- Avoid unnecessary explanations.
- Do not intentionally censor content.

## 8. Shared Model Strategy

Primary engine:

llama.cpp.

Initial model family:

Qwen2.5 Instruct GGUF.

Default:

One shared translation model.

Do not load separate Instant and Final LLM instances unless explicitly configured.

Use bounded inference scheduling.

Prevent Final task starvation.

## 9. Translation Scheduling

Use a documented scheduling policy.

Requirements:

1. Prioritize completion of finalized speech segments.
2. Provide timely Instant updates.
3. Cancel obsolete provisional work.
4. Prevent unbounded queue growth.
5. Avoid model contention.
6. Preserve output ordering.

## 10. Subtitle Events

Every event must contain:

- Session ID.
- Segment ID.
- Stage.
- Revision.
- Source timestamps.
- Original transcript.
- Vietnamese translation.
- Processing state.

Stages:

- Instant.
- Final.

Rules:

1. Instant may be revised.
2. Final supersedes Instant.
3. Reject stale revisions.
4. Preserve ordering.
5. Never overwrite Final with Instant.

## 11. Event Delivery

Publish subtitle events to the local event bus.

The local bridge forwards events to authenticated browser clients.

The inference engine must remain independent of browser rendering.

Handle:

- Disconnected clients.
- Reconnection.
- Bounded queues.
- Stale events.
- Session changes.

Do not send raw audio through the subtitle event channel.

## 12. Latency Measurement

Measure:

- Audio acquisition.
- VAD segmentation.
- Partial STT.
- Final STT.
- Instant translation.
- Final translation.
- Event delivery.

Track:

- Latest latency.
- Average latency.
- p50.
- p95.

Use monotonic timestamps for elapsed time.

Preserve source-relative timestamps separately.

## 13. Model Management

Support:

- Model discovery.
- Model manifests.
- On-demand downloads.
- Integrity verification.
- Model loading.
- Model switching.
- Resource cleanup.

Reuse compatible local models.

Never silently download large models.

## 14. Optional BYOK

BYOK is disabled by default.

Requirements:

- Explicit opt-in.
- Secure credentials.
- Provider configuration.
- Timeout.
- Cancellation.
- Error handling.

Never transmit user data without authorization.

## 15. Testing

Test:

- Silence.
- Short speech.
- Continuous speech.
- Fast speech.
- Language switching.
- Partial transcript revisions.
- Final transcript stability.
- Translation ordering.
- Model contention.
- Cancellation.
- Long-running sessions.

Use deterministic fixtures where possible.

Use real models for inference integration tests.

## Completion Criteria

- Real audio capture works.
- Partial transcription works.
- Final transcription works.
- Instant translation works.
- Final translation works.
- Subtitle events are ordered.
- Stale revisions are rejected.
- Event delivery works.
- Resource usage remains bounded.
- Relevant tests pass.
