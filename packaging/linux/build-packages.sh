#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 2 ]; then
    echo "Usage: $0 <version> <release>" >&2
    exit 1
fi

VERSION="$1"
RELEASE="$2"
REPO_ROOT="$(pwd)"
GUI_BIN="$REPO_ROOT/crates/rustyrar-native/target/release/rustyrar-desktop"
CLI_BIN="$REPO_ROOT/target/release/rustyrar"

for bin in "$GUI_BIN" "$CLI_BIN"; do
    if [ ! -x "$bin" ]; then
        echo "Missing binary: $bin" >&2
        exit 1
    fi
    if objdump -p "$bin" | grep -E 'NEEDED' | grep -q 'libbz2'; then
        echo "Error: $bin dynamically links against libbz2" >&2
        exit 1
    fi
done

while IFS= read -r req; do
    soname="${req%%()*}"
    if ! grep -aqF "$soname" "$GUI_BIN"; then
        echo "Error: $soname listed in rustyrar.spec Requires not found in $GUI_BIN" >&2
        exit 1
    fi
done < <(awk '/^Requires:/ { print $2 }' "$REPO_ROOT/packaging/linux/rustyrar.spec")

desktop-file-validate "$REPO_ROOT/scripts/dev.rustyrar.app.desktop"

mkdir -p "$REPO_ROOT/dist"

RPM_TOPDIR="$(mktemp -d)"
trap 'rm -rf "$RPM_TOPDIR" "${APPDIR:-}" "${TOOLS_DIR:-}"' EXIT

rpmbuild -bb \
    --define "_topdir $RPM_TOPDIR" \
    --define "pkg_version $VERSION" \
    --define "pkg_release $RELEASE" \
    --define "repo_root $REPO_ROOT" \
    "$REPO_ROOT/packaging/linux/rustyrar.spec"

RPM_OUT="$(find "$RPM_TOPDIR/RPMS" -name '*.rpm' -type f | head -n 1)"
if [ -z "$RPM_OUT" ]; then
    echo "No RPM produced" >&2
    exit 1
fi
cp "$RPM_OUT" "$REPO_ROOT/dist/rustyrar-${VERSION}-${RELEASE}.x86_64.rpm"

APPDIR="$(mktemp -d)/RustyRAR.AppDir"
mkdir -p \
    "$APPDIR/usr/bin" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
    "$APPDIR/usr/share/licenses/rustyrar"

install -Dm755 "$GUI_BIN" "$APPDIR/usr/bin/rustyrar-desktop"
ln -s usr/bin/rustyrar-desktop "$APPDIR/AppRun"

install -Dm644 "$REPO_ROOT/scripts/dev.rustyrar.app.desktop" \
    "$APPDIR/dev.rustyrar.app.desktop"
install -Dm644 "$REPO_ROOT/scripts/dev.rustyrar.app.desktop" \
    "$APPDIR/usr/share/applications/dev.rustyrar.app.desktop"

install -Dm644 "$REPO_ROOT/.github/assets/logo.png" \
    "$APPDIR/dev.rustyrar.app.png"
install -Dm644 "$REPO_ROOT/.github/assets/logo.png" \
    "$APPDIR/usr/share/icons/hicolor/256x256/apps/dev.rustyrar.app.png"

install -Dm644 "$REPO_ROOT/LICENSE" \
    "$APPDIR/usr/share/licenses/rustyrar/LICENSE"
install -Dm644 "$REPO_ROOT/packaging/linux/UnRAR-license.txt" \
    "$APPDIR/usr/share/licenses/rustyrar/UnRAR-license.txt"

TOOLS_DIR="$(mktemp -d)"
curl -fsSL -o "$TOOLS_DIR/appimagetool.AppImage" \
    "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage"
curl -fsSL -o "$TOOLS_DIR/runtime-x86_64" \
    "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64"

sha256sum -c - <<EOF
ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0  $TOOLS_DIR/appimagetool.AppImage
2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  $TOOLS_DIR/runtime-x86_64
EOF

chmod +x "$TOOLS_DIR/appimagetool.AppImage"

APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$TOOLS_DIR/appimagetool.AppImage" \
    --no-appstream \
    --runtime-file "$TOOLS_DIR/runtime-x86_64" \
    "$APPDIR" \
    "$REPO_ROOT/dist/RustyRAR-${VERSION}-${RELEASE}-x86_64.AppImage"
