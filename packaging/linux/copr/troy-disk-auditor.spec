Name:           troy-disk-auditor
Version:        0.4.0
Release:        1%{?dist}
Summary:        Troy Disk Auditor - fast native Rust disk space analyzer

License:        Apache-2.0
URL:            https://github.com/qzartec/troy-disk-auditor
Source0:        https://github.com/qzartec/troy-disk-auditor/archive/refs/heads/main.tar.gz#/%{name}-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  gcc-c++
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib
BuildRequires:  pkgconf-pkg-config
BuildRequires:  gtk3-devel
BuildRequires:  libxcb-devel
BuildRequires:  wayland-devel
BuildRequires:  libxkbcommon-devel
BuildRequires:  pkgconfig(dbus-1)

Requires:       libwayland-client
Requires:       libxkbcommon
Recommends:     libglvnd-egl
Recommends:     libglvnd-glx
Recommends:     xdg-desktop-portal

%description
Troy Disk Auditor is a fast native Rust disk space analyzer featuring
work-stealing parallel directory scanning, hard-link deduplication,
an interactive sunburst map with narrow-sector magnification, and a safe
staging Collector for reclaiming disk space.

%prep
%autosetup -n troy-disk-auditor-main

%build
export TROY_RPM_RELEASE="%{release}"
cargo build --release -p troy-app --bin troy-disk-auditor --locked

%install
install -Dm0755 target/release/troy-disk-auditor %{buildroot}%{_bindir}/troy-disk-auditor
install -Dm0644 packaging/linux/troy-disk-auditor.desktop %{buildroot}%{_datadir}/applications/troy-disk-auditor.desktop
install -Dm0644 packaging/linux/io.github.qzartec.TroyDiskAuditor.metainfo.xml %{buildroot}%{_metainfodir}/io.github.qzartec.TroyDiskAuditor.metainfo.xml
install -Dm0644 packaging/linux/troy-disk-auditor-256.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/troy-disk-auditor.png
install -Dm0644 README.md %{buildroot}%{_docdir}/%{name}/README.md
install -Dm0644 packaging/RELEASE-NOTES.md %{buildroot}%{_docdir}/%{name}/RELEASE-NOTES.md
install -Dm0644 LICENSE %{buildroot}%{_licensedir}/%{name}/LICENSE
install -Dm0644 LICENSE.txt %{buildroot}%{_licensedir}/%{name}/LICENSE.txt
install -Dm0644 NOTICE %{buildroot}%{_licensedir}/%{name}/NOTICE
desktop-file-validate %{buildroot}%{_datadir}/applications/troy-disk-auditor.desktop
appstream-util validate-relax --nonet %{buildroot}%{_metainfodir}/io.github.qzartec.TroyDiskAuditor.metainfo.xml

%post
update-desktop-database &>/dev/null || :
gtk-update-icon-cache -q %{_datadir}/icons/hicolor &>/dev/null || :

%postun
update-desktop-database &>/dev/null || :
gtk-update-icon-cache -q %{_datadir}/icons/hicolor &>/dev/null || :

%files
%{_bindir}/troy-disk-auditor
%{_datadir}/applications/troy-disk-auditor.desktop
%{_metainfodir}/io.github.qzartec.TroyDiskAuditor.metainfo.xml
%{_datadir}/icons/hicolor/256x256/apps/troy-disk-auditor.png
%doc %{_docdir}/%{name}/
%license %{_licensedir}/%{name}/

%changelog
* Sun Dec 20 2026 Andrey Filatov <druid123@users.noreply.github.com> - 0.4.0-1
- Release Troy Disk Auditor 0.4.0 for Fedora COPR (Apache-2.0).
