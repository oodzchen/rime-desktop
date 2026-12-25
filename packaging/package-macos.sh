#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 4 ]; then
    echo "Usage: $0 <binary_path> <version> <arch> <out_dir>" >&2
    exit 1
fi

BINARY_PATH="$1"
VERSION="${2#v}"
ARCH="$3"
OUT_DIR="$4"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

if [ ! -f "$BINARY_PATH" ]; then
    echo "Binary not found: $BINARY_PATH" >&2
    exit 1
fi
BINARY_PATH="$(cd "$(dirname "$BINARY_PATH")" && pwd)/$(basename "$BINARY_PATH")"

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

DMG_ROOT="$WORK_DIR/dmg"
APP_DIR="$DMG_ROOT/RimeDesktop.app"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

install -m 0755 "$BINARY_PATH" "$APP_DIR/Contents/MacOS/rime-desktop"
install -m 0644 "$REPO_ROOT/LICENSE" "$APP_DIR/Contents/Resources/LICENSE"
install -m 0644 "$REPO_ROOT/README.md" "$APP_DIR/Contents/Resources/README.md"

# Generate AppIcon.icns from master PNG on macOS
ICON_SRC="$REPO_ROOT/assets/icons/rime-desktop.png"
if [ -f "$ICON_SRC" ] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
    ICONSET_DIR="$WORK_DIR/AppIcon.iconset"
    mkdir -p "$ICONSET_DIR"
    sips -z 16 16     "$ICON_SRC" --out "$ICONSET_DIR/icon_16x16.png" >/dev/null
    sips -z 32 32     "$ICON_SRC" --out "$ICONSET_DIR/icon_16x16@2x.png" >/dev/null
    sips -z 32 32     "$ICON_SRC" --out "$ICONSET_DIR/icon_32x32.png" >/dev/null
    sips -z 64 64     "$ICON_SRC" --out "$ICONSET_DIR/icon_32x32@2x.png" >/dev/null
    sips -z 128 128   "$ICON_SRC" --out "$ICONSET_DIR/icon_128x128.png" >/dev/null
    sips -z 256 256   "$ICON_SRC" --out "$ICONSET_DIR/icon_128x128@2x.png" >/dev/null
    sips -z 256 256   "$ICON_SRC" --out "$ICONSET_DIR/icon_256x256.png" >/dev/null
    sips -z 512 512   "$ICON_SRC" --out "$ICONSET_DIR/icon_256x256@2x.png" >/dev/null
    cp "$ICON_SRC" "$ICONSET_DIR/icon_512x512.png"
    iconutil -c icns "$ICONSET_DIR" -o "$APP_DIR/Contents/Resources/AppIcon.icns"
fi

# Localized display names: English = Rime Desktop, Chinese = 裘钟
mkdir -p "$APP_DIR/Contents/Resources/en.lproj" \
    "$APP_DIR/Contents/Resources/zh-Hans.lproj" \
    "$APP_DIR/Contents/Resources/zh-Hant.lproj"
cat > "$APP_DIR/Contents/Resources/en.lproj/InfoPlist.strings" <<'EOF'
CFBundleDisplayName = "Rime Desktop";
CFBundleName = "Rime Desktop";
EOF
cat > "$APP_DIR/Contents/Resources/zh-Hans.lproj/InfoPlist.strings" <<'EOF'
CFBundleDisplayName = "裘钟";
CFBundleName = "裘钟";
EOF
cat > "$APP_DIR/Contents/Resources/zh-Hant.lproj/InfoPlist.strings" <<'EOF'
CFBundleDisplayName = "裘钟";
CFBundleName = "裘钟";
EOF

cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>Rime Desktop</string>
    <key>CFBundleExecutable</key>
    <string>rime-desktop</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.oodzchen.rime-desktop</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Rime Desktop</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSHasLocalizedDisplayName</key>
    <true/>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
EOF

if [ -n "${APPLE_SIGN_IDENTITY:-}" ]; then
    codesign --force --deep --options runtime --timestamp --sign "$APPLE_SIGN_IDENTITY" "$APP_DIR"
else
    codesign --force --deep --sign - "$APP_DIR"
fi

ZIP_PATH="$OUT_DIR/rime-desktop-v${VERSION}-macos-${ARCH}.zip"
rm -f "$ZIP_PATH"
ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$ZIP_PATH"

ln -s /Applications "$DMG_ROOT/Applications"

DMG_PATH="$OUT_DIR/rime-desktop-v${VERSION}-macos-${ARCH}.dmg"
hdiutil create \
    -volname "Rime Desktop v${VERSION}" \
    -srcfolder "$DMG_ROOT" \
    -ov \
    -format UDZO \
    "$DMG_PATH"

if [ -n "${APPLE_SIGN_IDENTITY:-}" ] && [ -n "${APPLE_NOTARY_PROFILE:-}" ]; then
    xcrun notarytool submit "$DMG_PATH" --keychain-profile "$APPLE_NOTARY_PROFILE" --wait
    xcrun stapler staple "$DMG_PATH"
    if xcrun stapler staple "$APP_DIR"; then
        rm -f "$ZIP_PATH"
        ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$ZIP_PATH"
    fi
fi

ls -lh "$ZIP_PATH" "$DMG_PATH"
