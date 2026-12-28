Name:           troy-disk-auditor
Version:        0.12.0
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
Troy Disk Auditor is a fast, open-source native Rust disk space analyzer
featuring parallel SSD/NVMe scanning, spindle-friendly HDD ordering,
local and network folder scanning, OneDrive/Cloud Filter placeholder
inspection, hard-link deduplication, an interactive sunburst map with
vertical owner filtering, transactional RAM-buffered Copy and parallel
SIMD ZIP backup with checksum verification and two-step verified Restore,
self-healing cooperative retries, crash recovery, and a safe staging
Collector with XLSX export and transactional deletion.
Provided AS IS under the Apache License 2.0 without warranty or liability
of any kind; see LICENSE, NOTICE, and THIRD-PARTY-NOTICES.txt.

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
install -Dm0644 THIRD-PARTY-NOTICES.txt %{buildroot}%{_licensedir}/%{name}/THIRD-PARTY-NOTICES.txt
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
* Mon Dec 28 2026 Andrey Filatov <druid123@users.noreply.github.com> - 0.12.0-1
- Release Troy Disk Auditor 0.12.0 for Fedora COPR with interactive hierarchical Table View, persisted resizable columns, marquee multi-selection, and Collector search and sorting (Apache-2.0).

* Sun Dec 27 2026 Andrey Filatov <druid123@users.noreply.github.com> - 0.11.0-1
- Release Troy Disk Auditor 0.11.0 for Fedora COPR with high-contrast sunburst category colors, redesigned interactive legend card, always-visible callout bubbles with backdrop shading, Btrfs same-filesystem subvolume traversal, and accurate aggregated-tail file counts (Apache-2.0).

* Sat Dec 26 2026 Andrey Filatov <druid123@users.noreply.github.com> - 0.9.0-1
- Release Troy Disk Auditor 0.9.0 for Fedora COPR with transactional atomic backup writes and checksum verification, two-step verified Restore, self-healing cooperative retries, CrashRecoveryJanitor, FreeDesktop Trash 1.0 integration, rich JSONL diagnostics, 6 UI languages, and refreshed screenshots (Apache-2.0).

* Fri Dec 25 2026 Andrey Filatov <druid123@users.noreply.github.com> - 0.8.0-1
- Release Troy Disk Auditor 0.8.0 for Fedora COPR with a clean comment-free source tree and synchronized cross-platform packaging (Apache-2.0).

* Thu Dec 24 2026 Andrey Filatov <druid123@users.noreply.github.com> - 0.7.0-1
- Release Troy Disk Auditor 0.7.0 for Fedora COPR with application version badge in the header and window title bar and refreshed screenshots (Apache-2.0).

* Wed Dec 23 2026 Andrey Filatov <druid123@users.noreply.github.com> - 0.6.0-1
- Release Troy Disk Auditor 0.6.0 for Fedora COPR with proportional radial folder coloring, cascading descendant highlight, interactive sunburst zoom/pan, dynamic 2x legend, and updated screenshots (Apache-2.0).

* Wed Dec 23 2026 Andrey Filatov <druid123@users.noreply.github.com> - 0.5.0-1
- Release Troy Disk Auditor 0.5.0 for Fedora COPR with full THIRD-PARTY-NOTICES.txt compliance (Apache-2.0).

* Sun Dec 20 2026 Andrey Filatov <druid123@users.noreply.github.com> - 0.4.0-1
- Release Troy Disk Auditor 0.4.0 for Fedora COPR (Apache-2.0).
