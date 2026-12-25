#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-0.1.2-alpha}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

mkdir -p dist
cargo build --release --bins

# 1. Build .deb package
DEB_DIR="dist/retrono_${VERSION}_amd64"
rm -rf "$DEB_DIR"
mkdir -p "$DEB_DIR/DEBIAN" \
  "$DEB_DIR/usr/bin" \
  "$DEB_DIR/usr/share/applications" \
  "$DEB_DIR/usr/share/icons/hicolor/512x512/apps" \
  "$DEB_DIR/usr/share/metainfo" \
  "$DEB_DIR/usr/share/doc/retrono"

cat > "$DEB_DIR/DEBIAN/control" <<EOF
Package: retrono
Version: ${VERSION}
Section: sound
Priority: optional
Architecture: amd64
Depends: libc6, libasound2 | libasound2t64, libxkbcommon0, libfontconfig1, libvulkan1
Maintainer: Retrono Open-Source Project <https://github.com/chiay/retrono>
Description: Open-source audiophile music player and entity-graph media library
EOF

install -m755 target/release/retrono "$DEB_DIR/usr/bin/retrono"
install -m755 target/release/retrono-server "$DEB_DIR/usr/bin/retrono-server"
install -m755 target/release/retrono-bridge "$DEB_DIR/usr/bin/retrono-bridge"
install -m644 packaging/linux/retrono.desktop "$DEB_DIR/usr/share/applications/retrono.desktop"
install -m644 packaging/assets/retrono.png "$DEB_DIR/usr/share/icons/hicolor/512x512/apps/retrono.png"
install -m644 packaging/linux/org.retrono.Retrono.metainfo.xml "$DEB_DIR/usr/share/metainfo/org.retrono.Retrono.metainfo.xml"
install -m644 LICENSE NOTICE THIRD_PARTY_LICENSES.md "$DEB_DIR/usr/share/doc/retrono/"

dpkg-deb --build "$DEB_DIR" "dist/retrono_${VERSION}_amd64.deb"
rm -rf "$DEB_DIR"
echo "Created DEB: dist/retrono_${VERSION}_amd64.deb"

# 2. Build .AppImage
APPDIR="dist/Retrono.AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/512x512/apps" "$APPDIR/usr/share/doc/retrono"
install -m755 target/release/retrono "$APPDIR/usr/bin/retrono"
install -m755 target/release/retrono-server "$APPDIR/usr/bin/retrono-server"
install -m755 target/release/retrono-bridge "$APPDIR/usr/bin/retrono-bridge"
install -m644 LICENSE NOTICE THIRD_PARTY_LICENSES.md "$APPDIR/usr/share/doc/retrono/"
install -m644 packaging/linux/retrono.desktop "$APPDIR/retrono.desktop"
install -m644 packaging/assets/retrono.png "$APPDIR/retrono.png"
ln -sf retrono.png "$APPDIR/.DirIcon"

cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/retrono" "$@"
EOF
chmod +x "$APPDIR/AppRun"

if command -v appimagetool >/dev/null 2>&1; then
  ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 appimagetool "$APPDIR" "dist/Retrono-${VERSION}-x86_64.AppImage"
  echo "Created AppImage: dist/Retrono-${VERSION}-x86_64.AppImage"
else
  tar -czf "dist/Retrono-${VERSION}-x86_64-AppDir.tar.gz" -C dist Retrono.AppDir
  echo "appimagetool not found; created AppDir tarball"
fi
rm -rf "$APPDIR"
