<p align="center">
  <img src="images/mox_logo.jpg" alt="Mox Logo" width="160" />
</p>

<h1 align="center">Mox</h1>

<p align="center">
  <strong>Understand every video, in your language.</strong>
</p>

<p align="center">
  Offline-first, real-time AI captions and translation
  powered by local speech recognition and language models.
</p>

<p align="center">
  <a href="https://htdungvnn.github.io/mox/">Website</a> ·
  <a href="https://github.com/htdungvnn/mox/wiki">Wiki</a> ·
  <a href="docs/SPEC.md">Documentation</a> ·
  <a href="https://github.com/htdungvnn/mox/issues">Issues</a> ·
  <a href="https://github.com/htdungvnn/mox/discussions">Discussions</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-Native-orange?logo=rust" alt="Rust" />
  <img src="https://img.shields.io/badge/GPUI-Desktop-blue" alt="GPUI" />
  <img src="https://img.shields.io/badge/AI-Offline--First-16a34a" alt="Offline First" />
  <img src="https://img.shields.io/badge/Status-Active%20Development-yellow" alt="Development Status" />
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-green" alt="MIT License" />
  </a>
</p>

---

## ✨ What is Mox?

**Mox** is an open-source desktop application that generates
real-time captions and AI-powered translations for online videos.

Unlike cloud-dependent translation services, Mox is designed
to perform speech recognition and translation locally on
your computer.

It combines a native Rust application with a lightweight
browser extension to display subtitles directly over videos.

### Why Mox?

- **Privacy-first:** Audio and AI inference stay local by default.
- **Offline-first:** Run transcription and translation without mandatory cloud services.
- **Real-time captions:** Follow spoken content as the video plays.
- **Dual-layer subtitles:** Fast provisional and refined translations.
- **Native performance:** Built with Rust and GPUI.
- **Open source:** Transparent architecture and community-driven development.

---

## 🎬 Features

### 🎙️ Local Speech Recognition

Mox uses Whisper and Silero VAD to detect speech and
generate transcripts from system audio.

- Native macOS system audio capture
- Microphone input
- Voice activity detection
- Partial and final transcription
- Local Whisper model management

### 🌍 AI Translation

Mox uses local language models through llama.cpp.

- Qwen GGUF model support
- Context-aware translation
- English, Japanese, and Chinese recognition targets
- Vietnamese translation
- Configurable AI models
- Multilingual translation support under development

Translation quality depends on the selected model,
language pair, and available hardware.

### ⚡ Dual-Layer Subtitles

Mox provides two subtitle stages:

**Instant Bottom**

Fast provisional subtitles displayed near the
bottom of the video.

**Final Right**

Refined, context-aware translations displayed
in a separate subtitle history panel.

### 🖥️ Native Desktop Control

The GPUI application provides:

- Audio source selection
- AI model management
- Language configuration
- Translation controls
- Browser extension pairing
- Session status
- Transcript history
- SRT/TXT export

### 🌐 Browser Extension

The browser extension:

- Connects to the local Rust backend
- Displays subtitles over supported videos
- Supports subtitle customization
- Uses authenticated localhost WebSocket communication

The extension does not perform AI inference
or capture audio.

---

## 🏗️ Architecture

Mox consists of three components:

| Component           | Technology                | Responsibility                               |
| ------------------- | ------------------------- | -------------------------------------------- |
| Local AI Engine     | Rust, Whisper, llama.cpp  | Audio processing, transcription, translation |
| Desktop Application | Rust + GPUI               | Model management, settings, session control  |
| Browser Extension   | TypeScript, WebExtensions | Subtitle rendering and interaction           |

### Processing Pipeline

```text
Video / System Audio
        |
        v
Native Audio Capture
        |
        v
Silero VAD
        |
        v
Whisper Speech Recognition
        |
        v
Local LLM Translation
        |
        v
Authenticated WebSocket
        |
        v
Browser Extension
        |
        +-- Instant Bottom
        |
        +-- Final Right
```

All AI inference runs locally by default.

---

## 💻 Platform Support

### Desktop

| Platform | Status                       |
| -------- | ---------------------------- |
| macOS    | Primary development platform |
| Windows  | Planned native support       |
| Linux    | Planned native support       |

### Browsers

| Browser        | Status               |
| -------------- | -------------------- |
| Google Chrome  | Primary target       |
| Microsoft Edge | Compatibility target |
| Brave          | Planned              |
| Opera          | Planned              |
| Vivaldi        | Planned              |
| Firefox        | Under consideration  |

Build compatibility does not necessarily mean
full runtime compatibility.

---

## 🚀 Getting Started

Mox is currently under active development.

A stable public release is not yet available.

### Requirements

For local development:

- macOS
- Rust toolchain
- CMake
- Node.js
- npm
- Chrome or a compatible Chromium browser
- Local Whisper model
- Local Qwen GGUF model

### 1. Clone the Repository

```bash
git clone https://github.com/htdungvnn/mox.git
cd mox
```

### 2. Build the Desktop Application

```bash
cargo build --workspace
```

Run the application using the package name
defined in `crates/app/Cargo.toml`.

### 3. Build the Browser Extension

```bash
cd extension

npm ci
npm run build
```

### 4. Install the Extension Locally

1. Open `chrome://extensions`.
2. Enable Developer mode.
3. Select **Load unpacked**.
4. Select `extension/dist`.

### 5. Connect to Mox

1. Launch Mox Desktop.
2. Start a translation session.
3. Open the browser extension popup.
4. Copy the WebSocket address and pairing code
   from Mox Desktop.
5. Connect the extension.

Default local bridge address:

```text
ws://127.0.0.1:9420
```

### 6. Start Translating

1. Open a supported video.
2. Select the audio source.
3. Select Whisper and Qwen models.
4. Configure input/output languages.
5. Start translation.
6. View subtitles in the browser.

---

## 🗺️ Development Roadmap

| Phase | Description                 | Status         |
| ----- | --------------------------- | -------------- |
| 1     | Foundation                  | ✅ Completed   |
| 2     | Native Audio & Local Bridge | ✅ Completed   |
| 3     | Speech Recognition          | ✅ Completed   |
| 4     | Local AI Translation        | ✅ Completed   |
| 5     | Product Integration         | ✅ Implemented |
| 6     | Testing & Release Readiness | ✅ Implemented |

### Current Focus

- Manual desktop and browser QA
- Multilingual translation improvements
- Performance optimization
- macOS signing and notarization
- First public beta preparation

Completed phases represent implementation milestones,
not a guarantee of production readiness.

---

## 🔐 Privacy & Security

Mox is designed around local processing.

- Audio processing runs locally.
- AI models run on the user's device.
- Browser communication uses an authenticated localhost connection.
- No mandatory user account.
- No mandatory cloud inference.

Network access may be required to download AI models.

See [Privacy Policy](PRIVACY.md) and
[Security Policy](SECURITY.md).

---

## 🤝 Contributing

Contributions are welcome!

You can help with:

- Rust development
- GPUI interfaces
- AI inference optimization
- Browser extension development
- Translation quality
- Documentation
- Testing

Read [Contributing Guidelines](CONTRIBUTING.md)
before submitting a Pull Request.

For questions and ideas, visit
[GitHub Discussions](https://github.com/htdungvnn/mox/discussions).

---

## 📚 Documentation

- [Project Specification](docs/SPEC.md)
- [Privacy Policy](PRIVACY.md)
- [Security Policy](SECURITY.md)
- [Contributing Guidelines](CONTRIBUTING.md)

---

## 📄 License

Mox source code is licensed under the
[MIT License](LICENSE).

Third-party dependencies and AI models retain
their respective licenses.

Users and distributors are responsible for complying
with applicable model licenses.

---

<p align="center">
  <strong>Built with Rust. Powered by local AI.</strong>
</p>
