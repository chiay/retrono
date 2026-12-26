#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-0.1.3-alpha}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

mkdir -p dist
cargo build --release -p retrono-bridge -p retrono-server-app

# Verify ELF architecture and native ARM64 CLI execution.
file target/release/retrono-bridge target/release/retrono-server
./target/release/retrono-bridge --help
./target/release/retrono-bridge --list-devices

# 1. retrono-bridge tarball
BRIDGE_DIR="dist/retrono-bridge-${VERSION}-linux-arm64"
rm -rf "$BRIDGE_DIR"
mkdir -p "$BRIDGE_DIR"
install -m755 target/release/retrono-bridge "$BRIDGE_DIR/retrono-bridge"
install -m644 packaging/linux/retrono-bridge.service "$BRIDGE_DIR/retrono-bridge.service"
install -m644 README.md "$BRIDGE_DIR/README.md"
install -m644 LICENSE NOTICE THIRD_PARTY_LICENSES.md "$BRIDGE_DIR/"
tar -C dist -czf "dist/retrono-bridge-${VERSION}-linux-arm64.tar.gz" "retrono-bridge-${VERSION}-linux-arm64"
rm -rf "$BRIDGE_DIR"
echo "Created tarball: dist/retrono-bridge-${VERSION}-linux-arm64.tar.gz"

# 2. retrono-server tarball
SERVER_DIR="dist/retrono-server-${VERSION}-linux-arm64"
rm -rf "$SERVER_DIR"
mkdir -p "$SERVER_DIR"
install -m755 target/release/retrono-server "$SERVER_DIR/retrono-server"
install -m644 packaging/linux/retrono-server.service "$SERVER_DIR/retrono-server.service"
install -m644 README.md "$SERVER_DIR/README.md"
install -m644 LICENSE NOTICE THIRD_PARTY_LICENSES.md "$SERVER_DIR/"
tar -C dist -czf "dist/retrono-server-${VERSION}-linux-arm64.tar.gz" "retrono-server-${VERSION}-linux-arm64"
rm -rf "$SERVER_DIR"
echo "Created tarball: dist/retrono-server-${VERSION}-linux-arm64.tar.gz"

# 3. retrono-headless .deb (both binaries + systemd units)
DEB_DIR="dist/retrono-headless_${VERSION}_arm64"
rm -rf "$DEB_DIR"
mkdir -p "$DEB_DIR/DEBIAN" \
  "$DEB_DIR/usr/bin" \
  "$DEB_DIR/lib/systemd/system" \
  "$DEB_DIR/usr/share/doc/retrono-headless"

cat > "$DEB_DIR/DEBIAN/control" <<EOF
Package: retrono-headless
Version: ${VERSION}
Section: sound
Priority: optional
Architecture: arm64
Depends: libc6, libasound2 | libasound2t64
Maintainer: Retrono Open-Source Project <https://github.com/chiay/retrono>
Description: Headless Retrono Core server and ORAT audio bridge for Linux ARM64
EOF

install -m755 target/release/retrono-bridge "$DEB_DIR/usr/bin/retrono-bridge"
install -m755 target/release/retrono-server "$DEB_DIR/usr/bin/retrono-server"
install -m644 packaging/linux/retrono-bridge.service "$DEB_DIR/lib/systemd/system/retrono-bridge.service"
install -m644 packaging/linux/retrono-server.service "$DEB_DIR/lib/systemd/system/retrono-server.service"
install -m644 LICENSE NOTICE THIRD_PARTY_LICENSES.md "$DEB_DIR/usr/share/doc/retrono-headless/"

dpkg-deb --build "$DEB_DIR" "dist/retrono-headless_${VERSION}_arm64.deb"
rm -rf "$DEB_DIR"
echo "Created DEB: dist/retrono-headless_${VERSION}_arm64.deb"
