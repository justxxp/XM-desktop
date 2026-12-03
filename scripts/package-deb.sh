#!/usr/bin/env bash
# Packages target/release/lx-music-am as a .deb with dpkg-deb, without the Tauri CLI
# (handy when `tauri build` cannot start its file watcher: "Too many open files").
# Build first:  npm run build && cargo build --release -p lx-music-am --features tauri/custom-protocol
set -euo pipefail
cd "$(dirname "$0")/.."
VER=$(node -p "require('./package.json').version")
OUT=target/release/bundle/deb
PKG="$OUT/lx-music-am_${VER}_amd64"
rm -rf "$PKG"
mkdir -p "$PKG/DEBIAN" "$PKG/usr/bin" "$PKG/usr/share/applications"
install -m755 target/release/lx-music-am "$PKG/usr/bin/lx-music-am"
for pair in "32x32:32x32.png" "128x128:128x128.png" "256x256:128x128@2x.png"; do
  size=${pair%%:*}; file=${pair#*:}
  install -Dm644 "src-tauri/icons/$file" "$PKG/usr/share/icons/hicolor/$size/apps/lx-music-am.png"
done
cat > "$PKG/usr/share/applications/lx-music-am.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=LX Music AM
Name[zh_CN]=洛雪音乐 AM
Comment=Apple Music 风格的洛雪音乐客户端
Exec=lx-music-am
Icon=lx-music-am
Categories=AudioVideo;Audio;Player;
Terminal=false
StartupWMClass=lx-music-am
DESK
SIZE=$(du -sk "$PKG/usr" | cut -f1)
cat > "$PKG/DEBIAN/control" <<CTRL
Package: lx-music-am
Version: $VER
Architecture: amd64
Maintainer: LX Music AM contributors
Installed-Size: $SIZE
Depends: libwebkit2gtk-4.1-0, libgtk-3-0t64 | libgtk-3-0
Recommends: gstreamer1.0-plugins-good, gstreamer1.0-libav
Section: sound
Priority: optional
Description: Apple Music style client for LX Music custom sources
 Rust + Tauri rewrite of the LX Music desktop client. Search, charts,
 playlists and lyrics for kw/kg/tx/wy/mg; playback through user-imported
 LX Music custom source scripts run in a QuickJS sandbox.
CTRL
dpkg-deb --root-owner-group --build "$PKG" >/dev/null
echo "$PKG.deb"
