%global debug_package %{nil}

Name:           rustyrar
Version:        %{version}
Release:        %{release}
Summary:        Archive manager with desktop and CLI tools
License:        MIT
URL:            https://github.com/Sujalx77/Rustyrar
BuildArch:      x86_64

Requires:       libwayland-client
Requires:       libX11
Requires:       mesa-libEGL
Requires:       mesa-libGL
Requires:       libxkbcommon
Recommends:     xdg-desktop-portal

%description
RustyRAR archive manager for Linux, including native desktop and command-line
applications backed by a shared archive engine.

%install
rm -rf %{buildroot}
mkdir -p %{buildroot}
cp -a %{stage_dir}/. %{buildroot}/

%files
%attr(0755,root,root) /usr/bin/rustyrar-desktop
%attr(0755,root,root) /usr/bin/rustyrar
%attr(0644,root,root) /usr/share/applications/dev.rustyrar.app.desktop
%attr(0644,root,root) /usr/share/icons/hicolor/128x128/apps/dev.rustyrar.app.png
%attr(0644,root,root) /usr/share/icons/hicolor/32x32/apps/dev.rustyrar.app.png
%attr(0644,root,root) /usr/share/licenses/rustyrar/LICENSE

%changelog
* Wed Dec 30 2026 RustyRAR contributors - %{version}-%{release}
- Initial Linux RPM package
