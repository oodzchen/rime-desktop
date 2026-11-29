#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
APP_DIR="${DATA_DIR}/applications"
ICON_BASE="${DATA_DIR}/icons/hicolor"

mkdir -p "$BIN_DIR" "$APP_DIR"
install -m 0755 "$SCRIPT_DIR/rime-desktop" "$BIN_DIR/rime-desktop"
sed "s|^Exec=.*|Exec=$BIN_DIR/rime-desktop|" "$SCRIPT_DIR/rime-desktop.desktop" > "$APP_DIR/rime-desktop.desktop"
chmod 0644 "$APP_DIR/rime-desktop.desktop"

ICON_SRC=""
if [ -d "$SCRIPT_DIR/icons/hicolor" ]; then
    ICON_SRC="$SCRIPT_DIR/icons/hicolor"
elif [ -d "$SCRIPT_DIR/../assets/icons/hicolor" ]; then
    ICON_SRC="$SCRIPT_DIR/../assets/icons/hicolor"
fi

if [ -n "$ICON_SRC" ]; then
    for sz in 16 24 32 48 64 128 256 512; do
        src_png="${ICON_SRC}/${sz}x${sz}/apps/rime-desktop.png"
        if [ -f "$src_png" ]; then
            install -Dm0644 "$src_png" "${ICON_BASE}/${sz}x${sz}/apps/rime-desktop.png"
        fi
    done
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
    fi
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v kbuildsycoca6 >/dev/null 2>&1; then
    kbuildsycoca6 >/dev/null 2>&1 || true
fi

echo "Installed binary to: $BIN_DIR/rime-desktop"
echo "Installed desktop entry to: $APP_DIR/rime-desktop.desktop"
echo "Installed icons to: $ICON_BASE/*/apps/rime-desktop.png"
