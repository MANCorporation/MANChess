#!/bin/bash
# Builds a self-contained Chess.app (GTK, libadwaita and their data bundled)
# into dist/. Needs Homebrew's gtk4, libadwaita, librsvg and adwaita-icon-theme.
set -eo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BREW="$(brew --prefix)"
APP="$ROOT/dist/Chess.app"
CONTENTS="$APP/Contents"
FW="$CONTENTS/Frameworks"
RES="$CONTENTS/Resources"
APP_ID="com.mancorporation.Chess"
VERSION="$(sed -n 's/^version = "\([0-9]*\).*/\1/p' "$ROOT/Cargo.toml" | head -1)"

echo "==> Building release binary"
cargo build --release --manifest-path "$ROOT/Cargo.toml"

echo "==> Creating bundle skeleton"
rm -rf "$APP"
mkdir -p "$CONTENTS/MacOS" "$FW" "$RES"
cp "$ROOT/target/release/chess" "$CONTENTS/MacOS/chess-bin"

echo "==> Making Chess.icns"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
ICONSET="$WORK/Chess.iconset"
mkdir -p "$ICONSET"
SVG="$ROOT/data/icons/hicolor/scalable/apps/$APP_ID.svg"
for s in 16 32 128 256 512; do
    rsvg-convert -w "$s" -h "$s" "$SVG" -o "$ICONSET/icon_${s}x${s}.png"
    rsvg-convert -w $((s * 2)) -h $((s * 2)) "$SVG" -o "$ICONSET/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$ICONSET" -o "$RES/Chess.icns"

echo "==> Writing Info.plist"
cat > "$CONTENTS/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Chess</string>
    <key>CFBundleDisplayName</key><string>Chess</string>
    <key>CFBundleIdentifier</key><string>$APP_ID</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleExecutable</key><string>Chess</string>
    <key>CFBundleIconFile</key><string>Chess</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.board-games</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSHumanReadableCopyright</key><string>© 2026 MAN Corporation</string>
</dict>
</plist>
EOF

echo "==> Copying GTK runtime data"
mkdir -p "$RES/share/icons" "$RES/share/glib-2.0/schemas"
cp -RL "$BREW/share/icons/Adwaita" "$RES/share/icons/"
cp -RL "$BREW/share/icons/hicolor" "$RES/share/icons/"
mkdir -p "$RES/share/icons/hicolor/scalable/apps"
cp "$SVG" "$RES/share/icons/hicolor/scalable/apps/"
cp "$BREW/share/glib-2.0/schemas/gschemas.compiled" "$RES/share/glib-2.0/schemas/"

LOADERS_REL="lib/gdk-pixbuf-2.0/2.10.0/loaders"
mkdir -p "$RES/$LOADERS_REL"
cp "$BREW/$LOADERS_REL"/*.so "$RES/$LOADERS_REL/" 2>/dev/null || true
# librsvg ships its pixbuf loader separately
for so in "$BREW"/opt/librsvg/lib/gdk-pixbuf-2.0/2.10.0/loaders/*.so; do
    if [ -e "$so" ] && [ ! -e "$RES/$LOADERS_REL/$(basename "$so")" ]; then
        cp "$so" "$RES/$LOADERS_REL/"
    fi
done
chmod u+w "$RES/$LOADERS_REL"/*.so

echo "==> Bundling shared libraries"
declare -a QUEUE=("$CONTENTS/MacOS/chess-bin")
for so in "$RES/$LOADERS_REL"/*.so; do
    if [ -e "$so" ]; then QUEUE+=("$so"); fi
done
SEEN=" "

# Resolve a dependency path as written in `file` (originally located at `orig_dir`).
resolve_dep() {
    local dep="$1" orig_dir="$2"
    case "$dep" in
        @loader_path/*) echo "$orig_dir/${dep#@loader_path/}" ;;
        @rpath/*) for d in "$orig_dir" "$BREW/lib"; do
                      [ -e "$d/${dep#@rpath/}" ] && { echo "$d/${dep#@rpath/}"; return; }
                  done ;;
        *) echo "$dep" ;;
    esac
}

ORIGIN_FILE="$WORK/origins"
: > "$ORIGIN_FILE"
origin_of() { grep -F "$1|" "$ORIGIN_FILE" | head -1 | cut -d'|' -f2 || true; }

while [ ${#QUEUE[@]} -gt 0 ]; do
    file="${QUEUE[0]}"
    QUEUE=("${QUEUE[@]:1}")
    orig="$(origin_of "$file")"
    orig_dir="$(dirname "${orig:-$file}")"
    chmod u+w "$file"
    self_id="$(otool -D "$file" | tail -n +2 | head -1)"
    case "$file" in
        *.so) install_name_tool -id "@loader_path/$(basename "$file")" "$file" 2>/dev/null || true ;;
    esac
    while read -r dep; do
        if [ -n "$self_id" ] && [ "$dep" = "$self_id" ]; then continue; fi
        case "$dep" in
            /usr/lib/*|/System/*|"") continue ;;
        esac
        real="$(resolve_dep "$dep" "$orig_dir" || true)"
        [ -z "$real" ] && continue
        case "$real" in
            "$BREW"/*|/usr/local/*) ;;
            *) continue ;;
        esac
        name="$(basename "$dep")"
        install_name_tool -change "$dep" "@executable_path/../Frameworks/$name" "$file" 2>/dev/null || true
        if [[ "$SEEN" != *" $name "* ]]; then
            SEEN="$SEEN$name "
            cp -L "$real" "$FW/$name"
            chmod u+w "$FW/$name"
            install_name_tool -id "@executable_path/../Frameworks/$name" "$FW/$name" 2>/dev/null || true
            echo "$FW/$name|$(cd "$(dirname "$real")" && pwd -P)/$(basename "$real")" >> "$ORIGIN_FILE"
            QUEUE+=("$FW/$name")
        fi
    done < <(otool -L "$file" | tail -n +2 | awk '{print $1}')
done
echo "    $(ls "$FW" | wc -l | tr -d ' ') libraries bundled"

echo "==> Generating pixbuf loader cache"
# Query the original Homebrew loaders, then point the paths into the bundle.
ORIG_LOADERS=()
for so in "$RES/$LOADERS_REL"/*.so; do
    n="$(basename "$so")"
    for d in "$BREW/$LOADERS_REL" "$BREW/opt/librsvg/lib/gdk-pixbuf-2.0/2.10.0/loaders"; do
        if [ -e "$d/$n" ]; then ORIG_LOADERS+=("$d/$n"); break; fi
    done
done
"$BREW/bin/gdk-pixbuf-query-loaders" "${ORIG_LOADERS[@]}" \
    | sed -E "s|\"[^\"]*/(libpixbufloader[^\"]*\\.so)\"|\"@RESOURCES@/$LOADERS_REL/\\1\"|" \
    > "$RES/lib/gdk-pixbuf-2.0/2.10.0/loaders.cache.in"

echo "==> Writing launcher"
cat > "$CONTENTS/MacOS/Chess" <<'EOF'
#!/bin/bash
CONTENTS="$(cd "$(dirname "$0")/.." && pwd)"
RES="$CONTENTS/Resources"
CACHE="${TMPDIR:-/tmp}/com.mancorporation.Chess-loaders.cache"
sed "s|@RESOURCES@|$RES|g" "$RES/lib/gdk-pixbuf-2.0/2.10.0/loaders.cache.in" > "$CACHE"
export GDK_PIXBUF_MODULE_FILE="$CACHE"
export XDG_DATA_DIRS="$RES/share"
export GSETTINGS_SCHEMA_DIR="$RES/share/glib-2.0/schemas"
export GTK_DATA_PREFIX="$RES"
exec "$CONTENTS/MacOS/chess-bin" "$@"
EOF
chmod +x "$CONTENTS/MacOS/Chess"

echo "==> Checking for leftover Homebrew references"
if otool -L "$CONTENTS/MacOS/chess-bin" "$FW"/* "$RES/$LOADERS_REL"/*.so | grep -q "$BREW"; then
    otool -L "$CONTENTS/MacOS/chess-bin" "$FW"/* "$RES/$LOADERS_REL"/*.so | grep "$BREW" | sort -u
    echo "warning: some libraries still point into $BREW" >&2
fi

echo "==> Signing (ad-hoc)"
find "$FW" "$RES/$LOADERS_REL" -type f \( -name '*.dylib' -o -name '*.so' \) -exec codesign --force -s - {} \; 2>/dev/null
codesign --force -s - "$CONTENTS/MacOS/chess-bin"
codesign --force -s - "$APP"

echo "==> Done: $APP ($(du -sh "$APP" | cut -f1))"
