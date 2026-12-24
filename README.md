# Troy Disk Auditor

**Fast, open-source native Rust disk space analyzer with an interactive sunburst map, network folder scanning, RAM-accelerated Copy & ZIP backup, and safe transactional deletion for Windows and Linux.**

Built for speed, safety, and clarity — single standalone native executable, high-throughput parallel directory scanning, hard-link deduplication, and zero telemetry.

[![License](https://img.shields.io/badge/License-Apache--2.0-2ea043?style=flat-square)](LICENSE)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20x64%20%7C%20Linux%20x86__64-1f6feb?style=flat-square)](https://github.com/qzartec/troy-disk-auditor/releases)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-dea584?style=flat-square)](Cargo.toml)

---

## Screenshots

### Interactive Sunburst Map & Owner Filtering (Dark Theme)
![Interactive Sunburst Map with vertical Owners filter and full-path readout](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/sunburst-owners-dark.png)

### Storage Overview (Local Drives, Folders & SMB/UNC Network Shares)
![Storage Overview with local drives, folder picker, and network path button](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/overview-dark.png)

### Daylight Light Theme & Expanded Collector Drawer
![Light Theme Sunburst Map and expanded Collector staging drawer with XLSX export](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/sunburst-light.png)

### Local & Network Backup Modal (Copy & Parallel SIMD ZIP with Credentials)
![Backup dialog supporting Copy and ZIP archiving to local drives or authenticated UNC network shares](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/backup-network-dark.png)

### Smart Parallel Task Queue & Dual-Layer RAM Read/Write Progress
![Task Queue overlay showing parallel Copy and ZIP tasks with dual-layer RAM Read and chasing Written progress bars](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/task-queue-dark.png)

---

## Key Features

**Troy Disk Auditor** is a lightweight native Rust (`egui`) disk space analyzer for **Windows** and **Linux** (Wayland and X11).

- **High-speed local and network scanning:**
  - **Parallel scanning on SSD and NVMe:** Windows reads directory metadata in batches with `NtQueryDirectoryFile`; Linux uses `getdents64` and `statat`. The sunburst map updates live while large folders are still being scanned.
  - **Spindle-friendly sequential scans on HDD:** Requests for the same physical rotational drive run in order, grouping up to 2,048 pending directories by [NTFS record number](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/d4bc551b-7aaf-4b4f-ba0e-3a75e7c528f0) or [ext2/3/4 inode number](https://kernel.org/doc/html/latest/filesystems/ext4/inodes.html) to minimize head seeking.
  - **Local & SMB/UNC network folders with credentials:** Pick any local folder or connect directly to network shares (`\\server\share`) from Storage overview using non-blocking SMB username/password authentication, tuned with a bounded 6-worker network pool, query-class caching, and automatic transient-error retries.
- **Accurate disk accounting:** Measures real on-disk allocated footprint, deduplicates hard links accurately, safely skips symlinks/reparse points and external mount boundaries, and reports hidden volume space.
- **Interactive sunburst map & direct Owner filtering:**
  - **Proportional radial folder coloring:** Folder wedges display inner-to-outer radial color bands in legend order matching the exact byte composition of files inside each folder, overlaid with subtle 45° cross-hatching, while files render as crisp flat fills across 8 semantic categories (Video, Image, Audio, Archive/ISO, Document, Code/config, App/library, Other).
  - **Cascading descendant highlight & stable lens magnification:** Highlighting a folder lifts and highlights all descendant folders and files across every deeper ring; moving into magnified subsectors tracks lifted coordinates smoothly without jumping.
  - **Interactive zoom, pan & context menu:** Zoom with `Ctrl + Mouse Wheel` or `Ctrl + +`/`-` (`Ctrl + 0`, double-click empty space, or right-click `Reset Zoom` to reset), pan by dragging, and right-click any sector for instant Collector staging, Quick Preview, Reveal, or Rescan actions.
  - **Smart dynamic legend, volume capacity card & Owner filtering:** Automatically hides file categories not present in the current scope, smoothly scales legend labels up to 2× in proportion to the hovered file or folder's contents, highlights every folder and grouped slice containing a selected category, displays a live volume capacity gauge above the sunburst, and offers a compact vertical **Owners** filter right above the legend.
- **Topology-aware RAM-buffered Backup (Copy & Parallel SIMD ZIP):**
  - Back up staged Collector files and folders as a direct copy or a multi-threaded SIMD Deflate `.zip` archive (with automatic stored-block fast-skip for already-compressed media/archives) to local drives or authenticated UNC network shares.
  - **Smart transfer engine:** Automatically chooses strict alternating read-then-write RAM waves ONLY when source and destination share the exact same physical rotational HDD (preventing head thrashing), and switches to an overlapped parallel producer-consumer RAM pipeline with per-media workers and recycled large-file buffers across distinct drives, SSDs, or network shares — with safe automatic fallback to direct streaming under low-memory conditions.
  - **Dual-layer progress & smart parallel queue:** A wide translucent bar shows `RAM Read` ahead while a vivid blue bar chases behind showing `Written`. Tasks run in parallel across SSDs, network shares, and distinct HDDs, serializing only jobs that contend for the exact same physical HDD.
  - **Optional delete originals after verified backup:** Optionally remove source files only after the entire Copy or ZIP task completes with zero errors.
  - **Trace-free cancel rollback:** Cancelling an active backup cleans up every partial file, read-only item, `.troy_part` staging archive, newly created subdirectory, and checkpoint with transient-lock retries before marking the task `CANCELED`.
- **Safe Collector staging, XLSX export & transactional deletion:**
  - Stage items with ancestor deduplication, protected system-path guards, search & column sorting, and one-click `.xlsx` spreadsheet export.
  - Explicit Delete confirmation modal followed by a 10-second smoothly pulsing **Cancel** countdown; cancelling an in-progress deletion restores staged items back to their original paths cleanly.
- **Single standalone binary, zero telemetry:** Application version displayed clearly in both the Overview header badge and the native window title bar, Dark/Light/System themes persisted per user, no background helper service, no VC++ Redistributable requirement on Windows (statically linked CRT), no account, and zero network tracking.

## Installation

### Pre-built Releases

Download the latest release from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases):

- **Windows x64:**
  - Single-file executable: download `troy-disk-auditor.exe` and run directly (zero external DLLs required).
  - Full portable archive: download `TroyDiskAuditor-0.7.0.1-win64.zip` (includes `troy-disk-auditor.exe`, SHA-256 `manifest.json`, CycloneDX SBOM, and licenses).
  - **Scoop:**
    ```powershell
    scoop bucket add qzartec https://github.com/qzartec/scoop-bucket
    scoop install troy-disk-auditor
    ```
  - **Chocolatey:**
    ```powershell
    choco install troy-disk-auditor
    ```
  - **WinGet:**
    ```powershell
    winget install Qzartec.TroyDiskAuditor
    ```
- **Fedora Linux (COPR — automatic updates):**
  ```bash
  sudo dnf copr enable qzartec/troy-disk-auditor
  sudo dnf install troy-disk-auditor
  ```
- **Fedora Linux x86_64 (direct RPM):**
  Download `troy-disk-auditor-0.7.0-1.fc45.x86_64.rpm` from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases) and install:
  ```bash
  sudo dnf install ./troy-disk-auditor-0.7.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu (amd64 `.deb`):**
  Download `troy-disk-auditor_0.7.0_amd64.deb` from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases) and install:
  ```bash
  sudo apt install ./troy-disk-auditor_0.7.0_amd64.deb
  ```
- **Universal Linux (`AppImage` x86_64):**
  Download `Troy-Disk-Auditor-0.7.0-x86_64.AppImage` from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases):
  ```bash
  chmod +x Troy-Disk-Auditor-0.7.0-x86_64.AppImage
  ./Troy-Disk-Auditor-0.7.0-x86_64.AppImage
  ```
- **Linux Homebrew Tap:**
  ```bash
  brew tap qzartec/tap
  brew install troy-disk-auditor
  ```
- **Nix / NixOS:**
  ```bash
  nix run github:qzartec/troy-disk-auditor
  ```

### Build from Source

Prerequisites: stable Rust toolchain (on Linux, also `gcc`, `pkg-config`, `libxkbcommon-devel`, `wayland-devel`, `libxcb-devel`, `dbus-devel`).

```bash
git clone https://github.com/qzartec/troy-disk-auditor.git
cd troy-disk-auditor
cargo build --release -p troy-app --bin troy-disk-auditor --locked
```

### Command-Line Interface

```bash
troy-disk-auditor --version
troy-disk-auditor --diagnostics --json
troy-disk-auditor --scan /path/to/folder --json
troy-disk-auditor --scan /path/to/folder --theme dark --units iec
```

## Documentation & Policies

- [Release Notes](packaging/RELEASE-NOTES.md)
- [Security Policy](SECURITY.md)
- [Contributing Guidelines](CONTRIBUTING.md)
- [Code of Conduct](CODE_OF_CONDUCT.md)

## License, Third-Party Notices & Disclaimer of Liability

Troy Disk Auditor is licensed under the **Apache License, Version 2.0** — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

All third-party Rust crates and embedded fonts (`Hack-Regular`, `NotoEmoji-Regular`, `Ubuntu-Light`, `emoji-icon-font`) included in binary distributions are provided under permissive open-source and open font licenses (`Apache-2.0`, `MIT`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `BSL-1.0`, `Unicode-3.0`, `0BSD`, `Unlicense`, `OFL-1.1`, `Ubuntu-font-1.0`). Complete component attributions, license elections, and verbatim upstream license texts are bundled in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

**NO WARRANTY & NO LIABILITY:** This software is provided on an **"AS IS" and "AS AVAILABLE" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND**, either express or implied, including without limitation any warranties of title, non-infringement, merchantability, fitness for a particular purpose, or accuracy. You assume full responsibility and sole risk for all filesystem operations performed with this software (including scanning, copying, archiving, network transfers, and permanent or Trash/Recycle Bin deletion). Always verify staged targets and maintain independent backups before modifying or deleting data. In no event and under no legal theory shall the authors, copyright holders, or contributors be liable for any direct, indirect, incidental, special, exemplary, punitive, or consequential damages — including data loss, file corruption, unintended deletion, downtime, or lost profits — arising out of the use of or inability to use this software (see Sections 7 and 8 of the Apache License, Version 2.0).

Copyright © 2026 Andrey Filatov, Egor Filatov.
