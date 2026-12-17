#!/usr/bin/env bash
# Builds Mox.app and a distributable Mox-<version>.dmg.
#
# Usage: scripts/package-macos.sh [output-dir]   (default target/macos)
#
# Signing is optional and driven by the environment (never hardcoded):
#   MOX_CODESIGN_IDENTITY  Developer ID Application certificate name.
#                          Without it the app is ad-hoc signed.
#
# Notarization is NOT performed here. After `xcrun notarytool submit`
# succeeds (see docs/PACKAGING.md), staple with:
#   xcrun stapler staple Mox-<version>.dmg
set -euo pipefail

cd "$(dirname "$0")/.."

OUT_DIR="${1:-target/macos}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
APP="$OUT_DIR/Mox.app"
DMG="$OUT_DIR/Mox-$VERSION.dmg"
STAGE="$OUT_DIR/dmg-stage"

scripts/bundle-macos.sh release "$OUT_DIR"

rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
# Install layout: the app plus a symlink to /Applications so the user can
# drag it across in the Finder window.
cp -R "$APP" "$STAGE/Mox.app"
ln -s /Applications "$STAGE/Applications"

hdiutil create \
    -volname "Mox $VERSION" \
    -srcfolder "$STAGE" \
    -ov -format UDZO \
    "$DMG"

# Sign the disk image itself when a Developer ID is configured, so the
# notarized artifact carries a verifiable signature too.
if [ -n "${MOX_CODESIGN_IDENTITY:-}" ]; then
    codesign --force --timestamp --sign "$MOX_CODESIGN_IDENTITY" "$DMG"
    codesign --verify --verbose=2 "$DMG"
fi

rm -rf "$STAGE"
echo "created $DMG"
echo "sha256: $(shasum -a 256 "$DMG" | awk '{print $1}')"
