#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-0.1.3-alpha}"
UNIVERSAL="${2:-0}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

mkdir -p dist
APP="dist/Retrono.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

if [ "$UNIVERSAL" = "universal" ]; then
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  cargo build --release --target aarch64-apple-darwin --bins
  cargo build --release --target x86_64-apple-darwin --bins
  for bin in retrono retrono-server retrono-bridge; do
    lipo -create \
      "target/aarch64-apple-darwin/release/$bin" \
      "target/x86_64-apple-darwin/release/$bin" \
      -output "$APP/Contents/MacOS/$bin"
    chmod +x "$APP/Contents/MacOS/$bin"
  done
  ARCH="universal"
else
  cargo build --release --bins
  for bin in retrono retrono-server retrono-bridge; do
    cp "target/release/$bin" "$APP/Contents/MacOS/$bin"
    chmod +x "$APP/Contents/MacOS/$bin"
  done
  ARCH="$(uname -m)"
fi

cp packaging/macos/Info.plist "$APP/Contents/Info.plist"
cp LICENSE NOTICE THIRD_PARTY_LICENSES.md "$APP/Contents/Resources/"

ICONSET="dist/retrono.iconset"
rm -rf "$ICONSET"
mkdir -p "$ICONSET"
for sz in 16 32 128 256 512; do
  sips -z "$sz" "$sz" packaging/assets/retrono.png --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
done
cp "$ICONSET/icon_32x32.png" "$ICONSET/icon_16x16@2x.png"
cp "$ICONSET/icon_256x256.png" "$ICONSET/icon_128x128@2x.png"
cp "$ICONSET/icon_512x512.png" "$ICONSET/icon_256x256@2x.png"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/retrono.icns"
rm -rf "$ICONSET"

if [ "$UNIVERSAL" = "universal" ]; then
  lipo -info "$APP/Contents/MacOS/retrono"
fi

# Sign app bundle (ad-hoc by default so Apple Silicon arm64 Mach-O binaries launch cleanly).
SIGN_IDENTITY="${MACOS_SIGN_IDENTITY:--}"
if [ "$SIGN_IDENTITY" = "-" ]; then
  echo "Ad-hoc signing $APP for Apple Silicon / macOS launch compatibility..."
  codesign --force --deep --sign - "$APP"
else
  echo "Signing $APP with identity: $SIGN_IDENTITY"
  codesign --force --deep --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP"
fi
codesign --verify --deep --strict --verbose=2 "$APP"

DMG="dist/Retrono-${VERSION}-macos-${ARCH}.dmg"
rm -f "$DMG"
hdiutil create -volname "Retrono ${VERSION}" -srcfolder "$APP" -ov -format UDZO "$DMG"
echo "Created macOS DMG: $DMG"
