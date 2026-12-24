%global debug_package %{nil}

Name:           rustyrar
Version:        %{pkg_version}
Release:        %{pkg_release}%{?dist}
Summary:        Fast, memory-safe, multi-threaded archive manager
License:        MIT AND LicenseRef-UnRAR
URL:            https://github.com/RigenEdnu/Rustyrar

ExclusiveArch:  x86_64

Requires:       libEGL.so.1()(64bit)
Requires:       libGL.so.1()(64bit)
Requires:       libwayland-client.so.0()(64bit)
Requires:       libwayland-egl.so.1()(64bit)
Requires:       libxkbcommon.so.0()(64bit)
Requires:       libxkbcommon-x11.so.0()(64bit)
Requires:       libX11.so.6()(64bit)
Requires:       libX11-xcb.so.1()(64bit)
Requires:       libXcursor.so.1()(64bit)
Requires:       libXi.so.6()(64bit)
Recommends:     xdg-desktop-portal

%description
RustyRAR is a fast, memory-safe, multi-threaded archive utility for ZIP, 7z,
RAR, TAR, TAR.GZ, TAR.ZST, TAR.XZ, TAR.BZ2, GZ, and ZST archives.

%prep

%build

%install
install -Dm755 "%{repo_root}/crates/rustyrar-native/target/release/rustyrar-desktop" \
    "%{buildroot}%{_bindir}/rustyrar-desktop"
install -Dm755 "%{repo_root}/target/release/rustyrar" \
    "%{buildroot}%{_bindir}/rustyrar"
install -Dm644 "%{repo_root}/scripts/dev.rustyrar.app.desktop" \
    "%{buildroot}%{_datadir}/applications/dev.rustyrar.app.desktop"
install -Dm644 "%{repo_root}/desktop/src-tauri/icons/128x128.png" \
    "%{buildroot}%{_datadir}/icons/hicolor/128x128/apps/dev.rustyrar.app.png"
install -Dm644 "%{repo_root}/.github/assets/logo.png" \
    "%{buildroot}%{_datadir}/icons/hicolor/256x256/apps/dev.rustyrar.app.png"
install -Dm644 "%{repo_root}/LICENSE" \
    "%{buildroot}%{_licensedir}/%{name}/LICENSE"
install -Dm644 "%{repo_root}/packaging/linux/UnRAR-license.txt" \
    "%{buildroot}%{_licensedir}/%{name}/UnRAR-license.txt"

%files
%license LICENSE UnRAR-license.txt
%{_bindir}/rustyrar-desktop
%{_bindir}/rustyrar
%{_datadir}/applications/dev.rustyrar.app.desktop
%{_datadir}/icons/hicolor/128x128/apps/dev.rustyrar.app.png
%{_datadir}/icons/hicolor/256x256/apps/dev.rustyrar.app.png
