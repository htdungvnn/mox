#!/usr/bin/env bash
# Builds the browser extension and the macOS app in one step.
#
# Usage: scripts/build-all.sh [debug|release] [output-dir]
#   debug   (default) builds target/debug/mox
#   release           builds target/release/mox
#
# Output:
#   extension/dist        load as an unpacked extension
#   <output-dir>/Mox.app  default target/macos/Mox.app
#
# Pass --install as an extra argument to copy the bundle to /Applications.
set -euo pipefail

cd "$(dirname "$0")/.."

PROFILE="debug"
OUT_DIR="target/macos"
INSTALL=0
for arg in "$@"; do
    case "$arg" in
        debug | release) PROFILE="$arg" ;;
        --install) INSTALL=1 ;;
        *) OUT_DIR="$arg" ;;
    esac
done

echo "==> building the extension (extension/dist)"
(
    cd extension
    if [ ! -d node_modules ]; then
        npm ci
    fi
    npm run build
)

echo "==> building Mox.app ($PROFILE)"
scripts/bundle-macos.sh "$PROFILE" "$OUT_DIR"

if [ "$INSTALL" = 1 ]; then
    echo "==> installing to /Applications/Mox.app"
    rm -rf /Applications/Mox.app
    cp -R "$OUT_DIR/Mox.app" /Applications/
fi

echo "==> done"
echo "    extension: $(pwd)/extension/dist"
echo "    app:       $(pwd)/$OUT_DIR/Mox.app"
