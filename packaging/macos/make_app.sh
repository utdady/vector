#!/usr/bin/env bash
# Builds a universal, ad-hoc signed Vector.app from the two release binaries. Run on macOS from
# the repository root:  make_app.sh <arm64 binary> <x86_64 binary> <output dir> <version>
set -euo pipefail

ARM="$1"; X86="$2"; OUT="$3"; VERSION="$4"
APP="$OUT/Vector.app"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/vector" "$ARM" "$X86"
sed "s/__VERSION__/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"

# App icon: icon_256.png scaled into the sizes iconutil expects.
ICONSET="$(mktemp -d)/icon.iconset"
mkdir -p "$ICONSET"
while read -r name px; do
  sips -z "$px" "$px" assets/icon_256.png --out "$ICONSET/$name.png" > /dev/null
done <<'SIZES'
icon_16x16 16
icon_16x16@2x 32
icon_32x32 32
icon_32x32@2x 64
icon_128x128 128
icon_128x128@2x 256
icon_256x256 256
SIZES
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/icon.icns"

# Apple Silicon refuses unsigned code; an ad-hoc signature is enough to run it locally.
codesign --force --deep --sign - "$APP"
echo "Built $APP"
