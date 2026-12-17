#!/usr/bin/env bash
# Regenerates every mox icon/logo derivative from the Stitch master logo.
#
# Source: images/mox_logo.jpg (1024x1024)
# Requires: macOS `sips`, `iconutil`, and python3 with Pillow.
set -euo pipefail

cd "$(dirname "$0")/.."

SRC="images/mox_logo.jpg"
MACOS_DIR="assets/icons/macos"
WIN_DIR="assets/icons/windows"
EXT_DIR="extension/public/icons"
SITE_DIR="site/assets"

[ -f "$SRC" ] || { echo "missing $SRC" >&2; exit 1; }
mkdir -p "$MACOS_DIR/AppIcon.iconset" "$WIN_DIR" "$EXT_DIR" "$SITE_DIR"

# Raster derivatives + Windows ICO assembly.
python3 - "$SRC" "$MACOS_DIR" "$EXT_DIR" "$WIN_DIR" "$SITE_DIR" <<'PY'
import struct, sys
from PIL import Image

src_path, macos_dir, ext_dir, win_dir, site_dir = sys.argv[1:]
src = Image.open(src_path).convert("RGBA")

iconset = [
    (16, "icon_16x16"), (32, "icon_16x16@2x"),
    (32, "icon_32x32"), (64, "icon_32x32@2x"),
    (128, "icon_128x128"), (256, "icon_128x128@2x"),
    (256, "icon_256x256"), (512, "icon_256x256@2x"),
    (512, "icon_512x512"), (1024, "icon_512x512@2x"),
]
for size, name in iconset:
    src.resize((size, size), Image.LANCZOS).save(f"{macos_dir}/AppIcon.iconset/{name}.png")

for size in (16, 32, 48, 128):
    src.resize((size, size), Image.LANCZOS).save(f"{ext_dir}/icon{size}.png")

sizes = [16, 24, 32, 48, 64, 128, 256]
blobs = []
for size in sizes:
    out = f"/tmp/mox_ico_{size}.png"
    src.resize((size, size), Image.LANCZOS).save(out)
    blobs.append(open(out, "rb").read())

header = struct.pack("<HHH", 0, 1, len(blobs))
offset = 6 + 16 * len(blobs)
entries, data = b"", b""
for size, blob in zip(sizes, blobs):
    dim = 0 if size == 256 else size
    entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(blob), offset)
    offset += len(blob)
    data += blob
open(f"{win_dir}/AppIcon.ico", "wb").write(header + entries + data)

src.resize((512, 512), Image.LANCZOS).convert("RGB").save(f"{site_dir}/mox-mark.png", optimize=True)
PY

# macOS .icns (iconutil requires a non-sandboxed environment on some machines).
iconutil -c icns "$MACOS_DIR/AppIcon.iconset" -o "$MACOS_DIR/AppIcon.icns"

rm -f /tmp/mox_ico_*.png
echo "icons regenerated:"
find "$MACOS_DIR" "$WIN_DIR" "$EXT_DIR" -type f | sort
