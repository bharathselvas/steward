Name:           steward
Version:        %{?version}%{!?version:1.0.0}
Release:        %{?release}%{!?release:1}
Summary:        Fedora desktop application manager
License:        GPL-3.0-or-later
BuildArch:      x86_64
%global debug_package %{nil}

Requires:       gtk3
Recommends:     PackageKit
Recommends:     flatpak
Recommends:     snapd

Source0:        steward-%{version}-linux-x64.tar.gz
Source1:        LICENSE

%description
Steward is a local desktop application manager for RPM/DNF5, Flatpak,
Snap, and registered AppImage installations.

%prep
%setup -q -n steward-%{version}
cp %{SOURCE1} LICENSE

%build

%install
install -d %{buildroot}%{_libexecdir}/steward
cp -a bundle/. %{buildroot}%{_libexecdir}/steward/
install -d %{buildroot}%{_bindir}
ln -s ../libexec/steward/steward %{buildroot}%{_bindir}/steward
install -Dpm 0644 %{_sourcedir}/dev.steward.desktop \
  %{buildroot}%{_datadir}/applications/dev.steward.desktop
install -Dpm 0644 %{_sourcedir}/dev.steward.desktop.svg \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/dev.steward.desktop.svg
install -Dpm 0644 %{_sourcedir}/dev.steward.desktop.metainfo.xml \
  %{buildroot}%{_datadir}/metainfo/dev.steward.desktop.metainfo.xml
install -Dpm 0644 %{_sourcedir}/%{version}.md \
  %{buildroot}%{_datadir}/doc/steward/RELEASE_NOTES.md

%files
%license LICENSE
%{_bindir}/steward
%{_libexecdir}/steward/
%{_datadir}/applications/dev.steward.desktop
%{_datadir}/icons/hicolor/scalable/apps/dev.steward.desktop.svg
%{_datadir}/metainfo/dev.steward.desktop.metainfo.xml
%{_datadir}/doc/steward/RELEASE_NOTES.md

