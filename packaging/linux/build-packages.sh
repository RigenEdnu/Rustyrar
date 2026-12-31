#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
DESKTOP_BIN=${DESKTOP_BIN:-$ROOT_DIR/crates/rustyrar-native/target/release/rustyrar-desktop}
CLI_BIN=${CLI_BIN:-$ROOT_DIR/target/release/rustyrar}
OUT_DIR=${OUT_DIR:-$ROOT_DIR/dist/linux}
RPM_RELEASE=${RPM_RELEASE:-1}
APPIMAGETOOL_BIN=${APPIMAGETOOL_BIN:-}
APPIMAGE_RUNTIME_BIN=${APPIMAGE_RUNTIME_BIN:-}
DESKTOP_FILE=$ROOT_DIR/scripts/dev.rustyrar.app.desktop
ICON_DIR=$ROOT_DIR/desktop/src-tauri/icons

fail() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

[[ $RPM_RELEASE =~ ^[1-9][0-9]*$ ]] || fail "RPM_RELEASE must be a positive integer"
for path in "$DESKTOP_BIN" "$CLI_BIN" "$DESKTOP_FILE" "$ICON_DIR/32x32.png" "$ICON_DIR/128x128.png" "$ROOT_DIR/LICENSE"; do
    [[ -f $path ]] || fail "required file not found: $path"
done
command -v desktop-file-validate >/dev/null || fail "desktop-file-validate is required"
command -v rpmbuild >/dev/null || fail "rpmbuild is required"
command -v sha256sum >/dev/null || fail "sha256sum is required"

desktop-file-validate "$DESKTOP_FILE"
version=$(sed -n '/^\[package\]/,/^\[/ s/^version = "\([^"]*\)"$/\1/p' "$ROOT_DIR/crates/rustyrar-native/Cargo.toml" | head -n 1)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "could not resolve Linux package version"
mkdir -p "$OUT_DIR"
OUT_DIR=$(cd "$OUT_DIR" && pwd)
work_dir=$(mktemp -d)
trap 'rm -rf "$work_dir"' EXIT

rpm_root=$work_dir/rpmbuild
mkdir -p "$rpm_root/BUILD" "$rpm_root/BUILDROOT" "$rpm_root/RPMS" "$rpm_root/SOURCES" "$rpm_root/SPECS" "$rpm_root/SRPMS"
stage=$work_dir/stage
install -D -m 0755 "$DESKTOP_BIN" "$stage/usr/bin/rustyrar-desktop"
install -D -m 0755 "$CLI_BIN" "$stage/usr/bin/rustyrar"
install -D -m 0644 "$DESKTOP_FILE" "$stage/usr/share/applications/dev.rustyrar.app.desktop"
install -D -m 0644 "$ICON_DIR/128x128.png" "$stage/usr/share/icons/hicolor/128x128/apps/dev.rustyrar.app.png"
install -D -m 0644 "$ICON_DIR/32x32.png" "$stage/usr/share/icons/hicolor/32x32/apps/dev.rustyrar.app.png"
install -D -m 0644 "$ROOT_DIR/LICENSE" "$stage/usr/share/licenses/rustyrar/LICENSE"
if find "$stage" -type f | grep -Eiq '(\.exe$|\.ico$|\.ps1$|\.nsi$|(^|/)\.env|(^|/)(credentials|secrets)(/|$))'; then
    fail "unexpected platform-specific or sensitive file in RPM staging"
fi
cp "$ROOT_DIR/packaging/linux/rustyrar.spec" "$rpm_root/SPECS/rustyrar.spec"
rpmbuild --define "_topdir $rpm_root" --define "version $version" --define "release $RPM_RELEASE" --define "stage_dir $stage" -bb "$rpm_root/SPECS/rustyrar.spec"
rpm_file=$rpm_root/RPMS/x86_64/rustyrar-${version}-${RPM_RELEASE}.x86_64.rpm
[[ -f $rpm_file ]] || fail "rpmbuild did not produce expected RPM"
rpm_out=$OUT_DIR/$(basename "$rpm_file")
install -m 0644 "$rpm_file" "$rpm_out"

[[ -n $APPIMAGETOOL_BIN && -n $APPIMAGE_RUNTIME_BIN ]] || fail "APPIMAGETOOL_BIN and APPIMAGE_RUNTIME_BIN are required"
[[ -x $APPIMAGETOOL_BIN && -f $APPIMAGE_RUNTIME_BIN ]] || fail "AppImage tools are missing or not executable"
appdir=$work_dir/RustyRAR.AppDir
install -D -m 0755 "$ROOT_DIR/packaging/linux/AppRun" "$appdir/AppRun"
install -D -m 0644 "$DESKTOP_FILE" "$appdir/dev.rustyrar.app.desktop"
install -D -m 0644 "$ICON_DIR/128x128.png" "$appdir/dev.rustyrar.app.png"
ln -s dev.rustyrar.app.png "$appdir/.DirIcon"
install -D -m 0755 "$DESKTOP_BIN" "$appdir/usr/bin/rustyrar-desktop"
install -D -m 0755 "$CLI_BIN" "$appdir/usr/bin/rustyrar"
install -D -m 0644 "$DESKTOP_FILE" "$appdir/usr/share/applications/dev.rustyrar.app.desktop"
install -D -m 0644 "$ICON_DIR/128x128.png" "$appdir/usr/share/icons/hicolor/128x128/apps/dev.rustyrar.app.png"
install -D -m 0644 "$ICON_DIR/32x32.png" "$appdir/usr/share/icons/hicolor/32x32/apps/dev.rustyrar.app.png"
install -D -m 0644 "$ROOT_DIR/LICENSE" "$appdir/usr/share/licenses/rustyrar/LICENSE"
if find "$appdir" -type f | grep -Eiq '(\.exe$|\.ico$|\.ps1$|\.nsi$|(^|/)\.env|(^|/)(credentials|secrets)(/|$))'; then
    fail "unexpected platform-specific or sensitive file in AppDir"
fi
appimage_out=$OUT_DIR/RustyRAR-${version}-x86_64.AppImage
ARCH=x86_64 "$APPIMAGETOOL_BIN" --runtime-file "$APPIMAGE_RUNTIME_BIN" "$appdir" "$appimage_out"
chmod 0755 "$appimage_out"

(
    cd "$OUT_DIR"
    : > SHA256SUMS.txt
    sha256sum "$(basename "$rpm_out")" >> SHA256SUMS.txt
    sha256sum "$(basename "$appimage_out")" >> SHA256SUMS.txt
    sha256sum --check SHA256SUMS.txt
)
printf 'Wrote Linux packages and checksums to %s\n' "$OUT_DIR"
