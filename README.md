# Troy Disk Auditor

**Fast, open-source native Rust disk space analyzer with an interactive sunburst map, transactional RAM-buffered Copy & ZIP backup, verified two-step Restore, self-healing network/cloud resilience, and safe transactional deletion for Windows and Linux.**

Built for speed, data integrity, and clarity — single standalone native executable, high-throughput parallel directory scanning, hard-link deduplication, 6 built-in UI languages, and zero telemetry.

[![License](https://img.shields.io/badge/License-Apache--2.0-2ea043?style=flat-square)](LICENSE)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20x64%20%7C%20Linux%20x86__64-1f6feb?style=flat-square)](https://github.com/qzartec/troy-disk-auditor/releases)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-dea584?style=flat-square)](Cargo.toml)

---

## Screenshots

### Interactive Sunburst Map & Owner Filtering (Dark Theme)
![Interactive Sunburst Map with vertical Owners filter and full-path readout](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/sunburst-owners-dark.png)

### Storage Overview (Local Drives, Folders, Network Shares & Restore)
![Storage Overview with local drives, folder picker, network path button, and Restore entry](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/overview-dark.png)

### Daylight Light Theme & Expanded Collector Drawer
![Light Theme Sunburst Map and expanded Collector staging drawer with XLSX export](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/sunburst-light.png)

### Local & Network Backup Modal (Verified Copy & Parallel SIMD ZIP)
![Backup dialog supporting verified Copy and ZIP archiving with generations and cloud placeholder controls](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/backup-network-dark.png)

### Smart Parallel Task Queue, Dual-Layer Progress & Diagnostics
![Task Queue overlay showing parallel Copy and ZIP tasks with dual-layer RAM Read and chasing Written progress bars, integrity badges, and Restore actions](https://raw.githubusercontent.com/qzartec/troy-disk-auditor/main/docs/screenshots/task-queue-dark.png)

---

## Key Features

**Troy Disk Auditor** is a lightweight native Rust (`egui`) disk space analyzer for **Windows** and **Linux** (Wayland and X11).

- **High-speed local, network & cloud-aware scanning:**
  - **Parallel scanning on SSD and NVMe:** Windows reads directory metadata in batches with `NtQueryDirectoryFile`; Linux uses `getdents64` and `statat`. The sunburst map updates live while large folders are still being scanned, backed by an adaptive `soft_node_cap` for massive directory trees.
  - **Spindle-friendly sequential scans on HDD:** Requests for the same physical rotational drive run in order, grouping up to 2,048 pending directories by [NTFS record number](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/d4bc551b-7aaf-4b4f-ba0e-3a75e7c528f0) or [ext2/3/4 inode number](https://kernel.org/doc/html/latest/filesystems/ext4/inodes.html) to minimize head seeking.
  - **OneDrive / Cloud Filter & SMB/UNC network folders:** Detects cloud-only placeholder files without triggering unwanted downloads, supports direct local folders and authenticated UNC/SMB shares (`\\server\share`) with a bounded 6-worker network pool, and offers in-place `Rescan Folder` updates plus privileged `troy-disk-helper` IPC for restricted directories.
- **Accurate disk accounting:** Measures real on-disk allocated footprint, deduplicates hard links accurately, safely skips symlinks/reparse points and external mount boundaries, and reports hidden volume space.
- **Interactive sunburst map & direct Owner filtering:**
  - **Proportional radial folder coloring:** Folder wedges display inner-to-outer radial color bands in legend order matching the exact byte composition of files inside each folder, overlaid with subtle 45° cross-hatching, while files render as crisp flat fills across 8 semantic categories (Video, Image, Audio, Archive/ISO, Document, Code/config, App/library, Other).
  - **Cascading descendant highlight & stable lens magnification:** Highlighting a folder lifts and highlights all descendant folders and files across every deeper ring; moving into magnified subsectors tracks lifted coordinates smoothly without jumping.
  - **Interactive zoom, pan & context menu:** Zoom with `Ctrl + Mouse Wheel` or `Ctrl + +`/`-` (`Ctrl + 0`, double-click empty space, or right-click `Reset Zoom` to reset), pan by dragging, and right-click any sector for instant Collector staging, Quick Preview, Reveal, or in-place Rescan actions.
  - **Smart dynamic legend, volume capacity card & Owner filtering:** Automatically hides absent categories, smoothly scales legend labels up to 2× in proportion to the hovered item, displays a live volume capacity gauge above the sunburst, and provides a compact vertical **Owners** filter right above the legend.
- **Transactional RAM-buffered Backup & Verified Two-Step Restore:**
  - **Atomic writes, checksums & generations:** Backups, preferences, and reports use durable `sync_all` flushes and three-phase atomic swaps with CRC32/SHA-256 verification, read-back verification before source removal on Move operations, and optional multi-generation backup retention.
  - **Topology-aware Copy & Parallel SIMD ZIP:** Uses strict alternating read-then-write RAM waves ONLY when source and destination share the exact same physical rotational HDD, and switches to an overlapped parallel producer-consumer RAM pipeline across distinct drives, SSDs, or network shares — with dual-layer `RAM Read` / `Written` progress bars and automatic direct-streaming fallback when memory headroom is tight.
  - **Strict All-or-Nothing Move barrier & optional cloud hydration:** Originals are removed only after the full backup completes and verifies with zero errors; cloud-only placeholders remain untouched unless explicit hydration is opted in.
  - **Two-step verified Restore wizard:** Restore Copy or ZIP backups cleanly to their original or custom locations with pre-flight protection against Zip Slip path traversal, archive bombs, unsafe symlinks, and insufficient destination space.
  - **Trace-free cancel rollback:** Cancelling an active backup removes every partial file, read-only item, `.troy_part` staging archive, newly created subdirectory, and checkpoint with transient-lock retries before marking the task `CANCELED`.
- **Self-healing retries, crash recovery & cloud storage resilience:**
  - **Cooperative retry engine:** Automatically recovers from transient I/O, lock, SMB drop, and cloud throttling errors using `0 ms` immediate retries escalating to exponential backoff with jitter, automatic SMB reconnection, `Retry-After` handling, and single-flight OAuth2 token refresh for cloud providers.
  - **Startup `CrashRecoveryJanitor` & safe shutdown:** Automatically detects and cleans or reports leftover staging artifacts after an unexpected crash or power loss, and intercepts window close (`CancelClose`) and `Ctrl+C` when active transfers or deletions are running so in-flight work is never silently truncated.
- **Rich diagnostics & failure recovery:**
  - Structured `RichError` diagnostics in the Task Queue and failure history, a rotating JSONL diagnostic log for troubleshooting, and one-click `Retry Failed Items` to re-run only failed items from a partially completed job.
- **Safe Collector staging, XLSX export & native system Trash:**
  - Stage items with ancestor deduplication, protected system-path guards, search & column sorting, and one-click `.xlsx` spreadsheet export.
  - Explicit Delete confirmation modal followed by a 10-second smoothly pulsing **Cancel** countdown; Trash deletions use native Windows `IFileOperation` Recycle Bin and Linux FreeDesktop Trash 1.0 (`files/` + `.trashinfo`), and cancelling an active deletion restores staged items cleanly.
- **6 UI languages, Streamer Mode & zero telemetry:**
  - Built-in localization for English, German, Spanish, French, Russian, and Simplified Chinese; enhanced **Streamer Mode** for masking sensitive paths and labels during screen sharing; Dark/Light/System themes persisted per user; single standalone binary with zero telemetry.

## Installation

### Pre-built Releases

Download the latest release from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases):

- **Windows x64:**
  - Single-file executable: download `troy-disk-auditor.exe` and run directly (zero external DLLs required).
  - Full portable archive: download `TroyDiskAuditor-0.12.0.1-win64.zip` (includes `troy-disk-auditor.exe`, SHA-256 `manifest.json`, CycloneDX SBOM, and licenses).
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
  Download `troy-disk-auditor-0.12.0-1.fc45.x86_64.rpm` from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases) and install:
  ```bash
  sudo dnf install ./troy-disk-auditor-0.12.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu (amd64 `.deb`):**
  Download `troy-disk-auditor_0.12.0_amd64.deb` from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases) and install:
  ```bash
  sudo apt install ./troy-disk-auditor_0.12.0_amd64.deb
  ```
- **Universal Linux (`AppImage` x86_64):**
  Download `Troy-Disk-Auditor-0.12.0-x86_64.AppImage` from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases):
  ```bash
  chmod +x Troy-Disk-Auditor-0.12.0-x86_64.AppImage
  ./Troy-Disk-Auditor-0.12.0-x86_64.AppImage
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

**NO WARRANTY & NO LIABILITY:** This software is provided on an **"AS IS" and "AS AVAILABLE" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND**, either express or implied, including without limitation any warranties of title, non-infringement, merchantability, fitness for a particular purpose, or accuracy. You assume full responsibility and sole risk for all filesystem operations performed with this software (including scanning, copying, archiving, restoring, network transfers, and permanent or Trash/Recycle Bin deletion). Always verify staged targets and maintain independent backups before modifying or deleting data. In no event and under no legal theory shall the authors, copyright holders, or contributors be liable for any direct, indirect, incidental, special, exemplary, punitive, or consequential damages — including data loss, file corruption, unintended deletion, downtime, or lost profits — arising out of the use of or inability to use this software (see Sections 7 and 8 of the Apache License, Version 2.0).

Copyright © 2026 Andrey Filatov, Egor Filatov.
