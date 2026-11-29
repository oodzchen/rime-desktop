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

case "$ARCH" in
    x86_64|amd64)
        PKG_ARCH="x86_64"
        DEB_ARCH="amd64"
        RPM_ARCH="x86_64"
        ;;
    aarch64|arm64)
        PKG_ARCH="aarch64"
        DEB_ARCH="arm64"
        RPM_ARCH="aarch64"
        ;;
    *)
        echo "Unsupported arch: $ARCH" >&2
        exit 1
        ;;
esac

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

# 1. Portable tar.gz bundle
ICON_SRC_DIR="$REPO_ROOT/assets/icons/hicolor"
ICON_SIZES=(16 24 32 48 64 128 256 512)

TAR_NAME="rime-desktop-v${VERSION}-linux-${PKG_ARCH}"
TAR_ROOT="$WORK_DIR/tar/${TAR_NAME}"
mkdir -p "$TAR_ROOT"
install -m 0755 "$BINARY_PATH" "$TAR_ROOT/rime-desktop"
install -m 0644 "$REPO_ROOT/packaging/rime-desktop.desktop" "$TAR_ROOT/rime-desktop.desktop"
install -m 0755 "$REPO_ROOT/packaging/install.sh" "$TAR_ROOT/install.sh"
install -m 0644 "$REPO_ROOT/LICENSE" "$TAR_ROOT/LICENSE"
install -m 0644 "$REPO_ROOT/README.md" "$TAR_ROOT/README.md"
for sz in "${ICON_SIZES[@]}"; do
    install -Dm0644 "${ICON_SRC_DIR}/${sz}x${sz}/apps/rime-desktop.png" \
        "$TAR_ROOT/icons/hicolor/${sz}x${sz}/apps/rime-desktop.png"
done
tar -C "$WORK_DIR/tar" -czf "$OUT_DIR/${TAR_NAME}.tar.gz" "$TAR_NAME"

# 2. Debian .deb package
DEB_ROOT="$WORK_DIR/deb"
mkdir -p "$DEB_ROOT/DEBIAN" \
    "$DEB_ROOT/usr/bin" \
    "$DEB_ROOT/usr/share/applications" \
    "$DEB_ROOT/usr/share/doc/rime-desktop"

install -m 0755 "$BINARY_PATH" "$DEB_ROOT/usr/bin/rime-desktop"
install -m 0644 "$REPO_ROOT/packaging/rime-desktop.desktop" "$DEB_ROOT/usr/share/applications/rime-desktop.desktop"
install -m 0644 "$REPO_ROOT/LICENSE" "$DEB_ROOT/usr/share/doc/rime-desktop/copyright"
install -m 0644 "$REPO_ROOT/README.md" "$DEB_ROOT/usr/share/doc/rime-desktop/README.md"
for sz in "${ICON_SIZES[@]}"; do
    install -Dm0644 "${ICON_SRC_DIR}/${sz}x${sz}/apps/rime-desktop.png" \
        "$DEB_ROOT/usr/share/icons/hicolor/${sz}x${sz}/apps/rime-desktop.png"
done

cat > "$DEB_ROOT/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
EOF
chmod 0755 "$DEB_ROOT/DEBIAN/postinst"

INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: rime-desktop
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: libc6, libfontconfig1
Maintainer: Kholin <https://github.com/oodzchen/rime-desktop>
Homepage: https://github.com/oodzchen/rime-desktop
Description: Rime input method visual configuration manager (QiuZhong / Rime Desktop)
 Cross-platform visual configuration and schema package manager for Rime.
EOF
chmod 0755 "$DEB_ROOT/DEBIAN"
chmod 0644 "$DEB_ROOT/DEBIAN/control"

dpkg-deb --root-owner-group --build "$DEB_ROOT" "$OUT_DIR/rime-desktop_${VERSION}_${DEB_ARCH}.deb"

# 3. RPM .rpm package
RPM_TOP="$WORK_DIR/rpmbuild"
mkdir -p "$RPM_TOP/BUILD" "$RPM_TOP/RPMS" "$RPM_TOP/SOURCES" "$RPM_TOP/SPECS" "$RPM_TOP/SRPMS"

cat > "$RPM_TOP/SPECS/rime-desktop.spec" <<EOF
%define debug_package %{nil}
%define _build_id_links none

Name:           rime-desktop
Version:        ${VERSION}
Release:        1
Summary:        Rime input method visual configuration manager (QiuZhong)
License:        BSD-3-Clause
URL:            https://github.com/oodzchen/rime-desktop
AutoReqProv:    no
Requires:       fontconfig

%description
Cross-platform visual configuration and schema package manager for the Rime input method engine.

%install
rm -rf %{buildroot}
install -Dm0755 "${BINARY_PATH}" "%{buildroot}%{_bindir}/rime-desktop"
install -Dm0644 "${REPO_ROOT}/packaging/rime-desktop.desktop" "%{buildroot}%{_datadir}/applications/rime-desktop.desktop"
for sz in 16 24 32 48 64 128 256 512; do
    install -Dm0644 "${ICON_SRC_DIR}/\${sz}x\${sz}/apps/rime-desktop.png" "%{buildroot}%{_datadir}/icons/hicolor/\${sz}x\${sz}/apps/rime-desktop.png"
done
install -Dm0644 "${REPO_ROOT}/LICENSE" "%{buildroot}%{_datadir}/licenses/rime-desktop/LICENSE"
install -Dm0644 "${REPO_ROOT}/README.md" "%{buildroot}%{_datadir}/doc/rime-desktop/README.md"

%post
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t %{_datadir}/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database %{_datadir}/applications >/dev/null 2>&1 || true
fi

%files
%{_bindir}/rime-desktop
%{_datadir}/applications/rime-desktop.desktop
%{_datadir}/icons/hicolor/*/apps/rime-desktop.png
%{_datadir}/licenses/rime-desktop/LICENSE
%{_datadir}/doc/rime-desktop/README.md
EOF

rpmbuild -bb \
    --define "_topdir $RPM_TOP" \
    --target "$RPM_ARCH" \
    "$RPM_TOP/SPECS/rime-desktop.spec"

cp "$RPM_TOP/RPMS/${RPM_ARCH}/rime-desktop-${VERSION}-1.${RPM_ARCH}.rpm" "$OUT_DIR/"

ls -lh "$OUT_DIR"
