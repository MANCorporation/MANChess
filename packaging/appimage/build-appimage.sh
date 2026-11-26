#!/bin/bash
# Builds Chess-<version>-<arch>.AppImage into dist/. Run on Linux with
# GTK >= 4.12, libadwaita >= 1.6 (dev packages), Rust and librsvg (rsvg-convert).
# Uses linuxdeploy + linuxdeploy-plugin-gtk (downloaded into packaging/appimage/tools).
set -eo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
ARCH="${ARCH:-$(uname -m)}"
APP_ID="com.mancorporation.Chess"
VERSION="$(sed -n 's/^version = "\([0-9]*\).*/\1/p' "$ROOT/Cargo.toml" | head -1)"
TOOLS="$ROOT/packaging/appimage/tools"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
APPDIR="$TARGET/AppDir"

mkdir -p "$TOOLS" "$ROOT/dist"
if [ ! -x "$TOOLS/linuxdeploy-$ARCH.AppImage" ]; then
    curl -fsSL -o "$TOOLS/linuxdeploy-$ARCH.AppImage" \
        "https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-$ARCH.AppImage"
    chmod +x "$TOOLS/linuxdeploy-$ARCH.AppImage"
fi
if [ ! -x "$TOOLS/linuxdeploy-plugin-gtk.sh" ]; then
    curl -fsSL -o "$TOOLS/linuxdeploy-plugin-gtk.sh" \
        "https://raw.githubusercontent.com/linuxdeploy/linuxdeploy-plugin-gtk/master/linuxdeploy-plugin-gtk.sh"
    chmod +x "$TOOLS/linuxdeploy-plugin-gtk.sh"
fi

echo "==> Building release binary"
cargo build --release --locked --manifest-path "$ROOT/Cargo.toml"

echo "==> Preparing AppDir"
rm -rf "$APPDIR"
install -Dm755 "$TARGET/release/chess" "$APPDIR/usr/bin/chess"
install -Dm644 "$ROOT/data/$APP_ID.desktop" "$APPDIR/usr/share/applications/$APP_ID.desktop"
install -Dm644 "$ROOT/data/$APP_ID.metainfo.xml" "$APPDIR/usr/share/metainfo/$APP_ID.appdata.xml"
install -Dm644 "$ROOT/data/icons/hicolor/scalable/apps/$APP_ID.svg" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg"
mkdir -p "$APPDIR/usr/share/icons/hicolor/256x256/apps"
rsvg-convert -w 256 -h 256 "$ROOT/data/icons/hicolor/scalable/apps/$APP_ID.svg" \
    -o "$APPDIR/usr/share/icons/hicolor/256x256/apps/$APP_ID.png"

echo "==> Running linuxdeploy"
cd "$ROOT/dist"
export PATH="$TOOLS:$PATH"
export DEPLOY_GTK_VERSION=4
export APPIMAGE_EXTRACT_AND_RUN=1   # works in containers without FUSE
export LDAI_OUTPUT="Chess-$VERSION-$ARCH.AppImage"
export OUTPUT="$LDAI_OUTPUT"
"$TOOLS/linuxdeploy-$ARCH.AppImage" \
    --appdir "$APPDIR" \
    --plugin gtk \
    --desktop-file "$APPDIR/usr/share/applications/$APP_ID.desktop" \
    --icon-file "$APPDIR/usr/share/icons/hicolor/256x256/apps/$APP_ID.png" \
    --output appimage

echo "==> Done: dist/$OUTPUT"
