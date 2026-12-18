#!/usr/bin/env bash
# Packages the mox binary into a macOS .app bundle.
#
# Usage: scripts/bundle-macos.sh [debug|release] [output-dir]
#   debug   (default) builds target/debug/mox
#   release           builds target/release/mox
#
# Output: <output-dir>/Mox.app (default target/macos/Mox.app)
set -euo pipefail

cd "$(dirname "$0")/.."

PROFILE="${1:-debug}"
OUT_DIR="${2:-target/macos}"

case "$PROFILE" in
    debug)   CARGO_ARGS=() ;;
    release) CARGO_ARGS=(--release) ;;
    *) echo "unknown profile: $PROFILE (expected debug or release)" >&2; exit 1 ;;
esac

# Respect CARGO_TARGET_DIR / .cargo config instead of assuming ./target.
TARGET_DIR="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')"
BIN_DIR="$TARGET_DIR/$PROFILE"

APP="$OUT_DIR/Mox.app"
ICNS="assets/icons/macos/AppIcon.icns"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
EXECUTABLE="mox"

[ -f "$ICNS" ] || { echo "missing $ICNS; run scripts/generate-icons.sh" >&2; exit 1; }

echo "building mox and the STT helper ($PROFILE)..."
cargo build -p mox-app -p mox-stt-helper ${CARGO_ARGS[@]+"${CARGO_ARGS[@]}"}

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BIN_DIR/$EXECUTABLE" "$APP/Contents/MacOS/$EXECUTABLE"
# The STT helper is a separate process so whisper.cpp's ggml never shares a
# binary with llama.cpp's ggml (see docs/SPEC.md). It must ship next to the
# main executable: the supervisor resolves it from `current_exe`.
cp "$BIN_DIR/mox-stt-helper" "$APP/Contents/MacOS/mox-stt-helper"
chmod 755 "$APP/Contents/MacOS/$EXECUTABLE" "$APP/Contents/MacOS/mox-stt-helper"
cp "$ICNS" "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Mox</string>
    <key>CFBundleDisplayName</key>
    <string>Mox</string>
    <key>CFBundleIdentifier</key>
    <string>dev.mox.app</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>$EXECUTABLE</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSMicrophoneUsageDescription</key>
    <string>Mox uses the microphone to transcribe and translate speech when you choose microphone audio.</string>
    <key>NSScreenCaptureUsageDescription</key>
    <string>Mox captures system audio from the video you are watching to generate subtitles.</string>
</dict>
</plist>
PLIST

# Signing:
# - MOX_CODESIGN_IDENTITY set: sign with that Developer ID certificate
#   (hardened runtime) so the bundle can be notarized. Requires the
#   certificate to be installed in the login keychain.
# - otherwise: ad-hoc signature so macOS treats the bundle as a single
#   identity for microphone/screen-recording permission prompts.
#
# The nested helper executable is signed FIRST, then the bundle: codesign
# seals a bundle over its contents, so signing the outer bundle before the
# helper would invalidate the signature.
if [ -n "${MOX_CODESIGN_IDENTITY:-}" ]; then
    echo "signing with $MOX_CODESIGN_IDENTITY..."
    codesign --force --options runtime --timestamp \
        --sign "$MOX_CODESIGN_IDENTITY" "$APP/Contents/MacOS/mox-stt-helper"
    codesign --force --options runtime --timestamp \
        --sign "$MOX_CODESIGN_IDENTITY" "$APP"
    codesign --verify --strict --verbose=2 "$APP"
else
    codesign --force --sign - "$APP/Contents/MacOS/mox-stt-helper" 2>/dev/null || echo "warning: ad-hoc codesign of the helper failed"
    codesign --force --sign - "$APP" 2>/dev/null || echo "warning: ad-hoc codesign failed; bundle is unsigned"
fi

echo "created $APP"
