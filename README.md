<p align="center">
  <img src="images/mox_logo.jpg" alt="MOX logo" width="160" />
</p>

# MOX

Offline, real-time AI subtitle translation for online videos.

Built with Rust, GPUI, Whisper, and llama.cpp.

## Features

- Offline speech recognition
- Natural Vietnamese translation
- Instant provisional subtitles
- Final context-aware subtitles
- Browser extension overlay
- Native desktop control application
- Local AI model management
- Optional BYOK
- SRT export

## Architecture

The application consists of:

1. Rust Local AI Engine
2. GPUI Setup & Control
3. Browser Subtitle Extension

All AI inference runs locally by default.

## Supported Platforms

Desktop targets:

- macOS
- Windows
- Linux

Browser targets:

- Chrome
- Microsoft Edge
- Brave
- Opera
- Vivaldi

Platform and browser support are subject to verification.

## Technology

- Rust
- GPUI
- whisper.cpp
- llama.cpp
- Silero VAD
- WebExtensions
- TypeScript

## Development Status

Under active development.

Features and platform compatibility are not guaranteed
until independently tested.

## Documentation

See [Project Specification](docs/SPEC.md).

## Privacy

Audio processing and translation run locally by default.

See [Privacy Policy](PRIVACY.md).

## Contributing

Contributions are welcome.

See [Contributing Guidelines](CONTRIBUTING.md).

## Security

Report vulnerabilities according to [Security Policy](SECURITY.md).

## License

MIT License.

See [LICENSE](LICENSE).

Third-party libraries and AI models retain their
respective licenses.

# mox
