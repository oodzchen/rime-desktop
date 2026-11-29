#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"

mkdir -p "$BIN_DIR" "$APP_DIR"
install -m 0755 "$SCRIPT_DIR/rime-desktop" "$BIN_DIR/rime-desktop"
sed "s|^Exec=.*|Exec=$BIN_DIR/rime-desktop|" "$SCRIPT_DIR/rime-desktop.desktop" > "$APP_DIR/rime-desktop.desktop"
chmod 0644 "$APP_DIR/rime-desktop.desktop"

echo "Installed binary to: $BIN_DIR/rime-desktop"
echo "Installed desktop entry to: $APP_DIR/rime-desktop.desktop"
