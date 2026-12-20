# Troy Disk Auditor — Release Notes

## 0.4.0-1.fc45

Expanded Linux distribution packaging with universal AppImage, Debian/Ubuntu `.deb`, Fedora COPR, Homebrew Tap, Nix flake, and Arch AUR manifests synchronized from the same source tree.

### Updates & Platform
- **Universal AppImage and Debian/Ubuntu `.deb` builds**: Added GitHub Actions workflows that build and attach `Troy-Disk-Auditor-0.4.0-x86_64.AppImage` and `troy-disk-auditor_0.4.0_amd64.deb` with SHA-256 checksums to each Linux GitHub Release.
- **Fedora COPR, Homebrew Tap, Nix, and AUR support**: Added Fedora COPR SCM packaging (`qzartec/troy-disk-auditor`), Linux Homebrew Tap formula (`qzartec/tap`), Nix `flake.nix` (`0.4.0`), and Arch AUR manifests (`troy-disk-auditor-bin`).

- Synchronized with Windows `0.4.0.1` from the same source tree.

## 0.4.0.1

Expanded Linux distribution packaging with universal AppImage, Debian/Ubuntu `.deb`, Fedora COPR, Homebrew Tap, Nix flake, and Arch AUR manifests synchronized from the same source tree.

### Updates & Platform
- **Multi-distribution Linux packaging**: Added automated GitHub Actions builds for universal Linux `AppImage` (`x86_64`) and Debian/Ubuntu `.deb` (`amd64`) packages alongside the native Fedora RPM.
- **Linux package repository manifests**: Added Fedora COPR SCM spec, Homebrew Tap formula, Arch Linux AUR `PKGBUILD`/`.SRCINFO`, Flathub manifest, and updated Nix flake metadata for `0.4.0`.

- Synchronized with Fedora `0.4.0-1.fc45` from the same source tree.

## 0.3.0.1

Expanded license and disclaimer notices across releases and unified all interface terminology under clean, neutral naming.

### Interface & Design
- **Unified Quick Preview naming**: Renamed the inline file preview button and modal header to `Quick Preview` for consistent, platform-neutral terminology across Windows and Linux.
- **Refined narrow-sector lens magnification**: Updated documentation and internal descriptions to reflect the radial-lens narrow-sector magnification behavior consistently.

### Updates & Platform
- **Explicit Apache 2.0 license and warranty disclaimer**: Included the full Apache License 2.0 (`LICENSE.txt`), attribution `NOTICE`, and explicit AS-IS warranty and liability disclaimer across repository documentation, portable archives, and release publications.

- Synchronized with Fedora `0.3.0-1.fc45` from the same source tree.

## 0.3.0-1.fc45

Expanded license and disclaimer notices across releases and unified all interface terminology under clean, neutral naming.

### Interface & Design
- **Unified Quick Preview naming**: Renamed the inline file preview button and modal header to `Quick Preview` for consistent, platform-neutral terminology across Linux and Windows.
- **Refined narrow-sector lens magnification**: Updated documentation and internal descriptions to reflect the radial-lens narrow-sector magnification behavior consistently.

### Updates & Platform
- **Explicit Apache 2.0 license and warranty disclaimer**: Included the full Apache License 2.0 (`LICENSE`, `LICENSE.txt`), attribution `NOTICE`, and explicit AS-IS warranty and liability disclaimer across the RPM package, repository documentation, and release publications.

- Synchronized with Windows `0.3.0.1` from the same source tree.

## 0.2.0.1

Refined Windows x64 visual design and usability with 45-degree cross-hatched folders, standard semantic file-type colors, a complete interactive legend, a single full-path readout bar beneath the sunburst, and persistent per-user theme preferences.

### New Features
- **Persistent theme preference**: Selecting Dark, Light, or System in the toolbar now saves your choice outside the application folder (`%APPDATA%\Qzartec\TroyDiskAuditor\preferences.json`) and restores it automatically on next launch unless overridden with `--theme`.
- **Live full-path readout bar below the sunburst**: A single clean bar directly underneath the disk map displays an explicit `FOLDER` / `FILE` / `GROUP` / `HIDDEN SPACE` badge, the complete path with item name (using smart middle-ellipsis for long paths), size, and percentage share without duplicating details in a second card.

### Interface & Design
- **Fine 45° cross-hatched folders**: Folder wedges now use crisp, anti-aliased ±45° diagonal cross-hatching over flat branch colors while files remain pure flat fills, making folders immediately distinguishable at a glance.
- **Standard semantic file-category colors**: Video in crimson red, Images in emerald green, Audio in violet, Archives in amber-gold, Documents in classic blue, Code in cyan, Apps/libraries in muted cool slate, and Other files in calm neutral gray.
- **Complete legend with synchronized hover scaling**: All eight file categories are always visible in the map legend; hovering a folder sector smoothly enlarges the `Folders` label, and hovering a file sector enlarges its matching file category.
- **Larger sunburst canvas**: Removing the redundant lower details card gives the sunburst diagram more vertical breathing room.

- Synchronized with Fedora `0.2.0-1.fc45` from the same source tree.

## 0.2.0-1.fc45

Refined Fedora Linux x86_64 visual design and usability with 45-degree cross-hatched folders, standard semantic file-type colors, a complete interactive legend, a single full-path readout bar beneath the sunburst, and persistent per-user theme preferences.

### New Features
- **Persistent theme preference**: Selecting Dark, Light, or System in the toolbar now saves your choice outside the application directory (`$XDG_CONFIG_HOME/troy-disk-auditor/preferences.json` or `~/.config/troy-disk-auditor/preferences.json`) and restores it automatically on next launch unless overridden with `--theme`.
- **Live full-path readout bar below the sunburst**: A single clean bar directly underneath the disk map displays an explicit `FOLDER` / `FILE` / `GROUP` / `HIDDEN SPACE` badge, the complete path with item name (using smart middle-ellipsis for long paths), size, and percentage share without duplicating details in a second card.

### Interface & Design
- **Fine 45° cross-hatched folders**: Folder wedges now use crisp, anti-aliased ±45° diagonal cross-hatching over flat branch colors while files remain pure flat fills, making folders immediately distinguishable at a glance.
- **Standard semantic file-category colors**: Video in crimson red, Images in emerald green, Audio in violet, Archives in amber-gold, Documents in classic blue, Code in cyan, Apps/libraries in muted cool slate, and Other files in calm neutral gray.
- **Complete legend with synchronized hover scaling**: All eight file categories are always visible in the map legend; hovering a folder sector smoothly enlarges the `Folders` label, and hovering a file sector enlarges its matching file category.
- **Larger sunburst canvas**: Removing the redundant lower details card gives the sunburst diagram more vertical breathing room.

- Synchronized with Windows `0.2.0.1` from the same source tree.

## 0.1.0.1

Initial Windows x64 release of Troy Disk Auditor as a single standalone native Rust executable with high-speed `NtQueryDirectoryFile` scanning, interactive sunburst navigation, and safe deletion staging.

### New Features
- **Interactive sunburst disk map**: Explore volumes and folders with concentric folder rings, flat category-colored file wedges, synchronized sidebar, quick preview, and breadcrumb navigation.
- **Lens-style narrow sector magnification**: Hovering or selecting thin wedges smoothly magnifies them ~2x with a gentle neighbor wave so tiny files and folders remain easy to inspect and click.
- **Safe Collector staging & deletion**: Stage items for removal with protected system-path guards, ancestor deduplication, and a cancellable 5-second countdown before permanent or Recycle Bin deletion.

### Performance
- **Native Windows `NtQueryDirectoryFile` backend**: Reads directory entries, cluster-allocated sizes, reparse tags, and 128-bit file IDs in 64 KiB batches without per-file `CreateFileW` overhead.
- **Work-stealing parallel scan engine**: Overlaps multi-threaded directory enumeration with streaming arena tree construction on SSD/NVMe drives while keeping rotational HDDs strictly FIFO per physical spindle.

### Stability & Packaging
- **Zero external DLL dependencies**: Built with a statically linked Windows CRT as a single GUI executable (`troy-disk-auditor.exe`), shipping alongside SHA-256 `manifest.json`, CycloneDX SBOM, and full third-party notices.
- **Safe junction and symlink handling**: Unlinks directory symlinks and NTFS junctions without traversing into targets and normalizes Windows device and trailing-dot path aliases against protected system paths.

- Synchronized with Fedora `0.1.0-1.fc45` from the same source tree.

## 0.1.0-1.fc45

Initial Fedora Linux x86_64 release of Troy Disk Auditor with high-speed parallel scanning, interactive sunburst navigation, and safe deletion staging.

### New Features
- **Interactive sunburst disk map**: Explore volumes and folders with concentric folder rings, flat category-colored file wedges, synchronized sidebar, quick preview, and breadcrumb navigation.
- **Lens-style narrow sector magnification**: Hovering or selecting thin wedges smoothly magnifies them ~2x with a gentle neighbor wave so tiny files and folders remain easy to inspect and click.
- **Safe Collector staging & deletion**: Stage items for removal with protected system-path guards, ancestor deduplication, and a cancellable 5-second countdown before permanent or trash deletion.

### Performance
- **Work-stealing parallel scan engine**: Overlaps multi-threaded directory enumeration with streaming arena tree construction on SSD/NVMe drives while keeping rotational HDDs strictly FIFO per physical spindle.
- **Zero-allocation directory buffers**: Reuses per-thread buffers for `getdents64` on Linux with lazy hard-link deduplication.

### Stability
- **Safe symlink and mount-boundary handling**: Prevents traversal loops across symlinks, virtual filesystems, and external mount points, and safely handles Unicode paths and multi-byte UTF-8 text previews.

- Synchronized with Windows `0.1.0.1` from the same source tree.
