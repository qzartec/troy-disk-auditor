# Troy Disk Auditor

**Fast, open-source native Rust disk space analyzer with an interactive sunburst map for Windows and Linux.**

Built for speed and clarity — single standalone native executable, high-throughput parallel directory scanning, hard-link deduplication, and zero telemetry.

[![License](https://img.shields.io/badge/License-Apache--2.0-2ea043?style=flat-square)](LICENSE)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20x64%20%7C%20Fedora%20Linux%20x86__64-1f6feb?style=flat-square)](https://github.com/qzartec/troy-disk-auditor/releases)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-dea584?style=flat-square)](Cargo.toml)

---

## Overview

**Troy Disk Auditor** is a lightweight native Rust (`egui`) disk space analyzer for **Windows** and **Linux** (Wayland and X11).

- **High-speed parallel scanning:** uses native `NtQueryDirectoryFile` batches on Windows and `rustix` (`getdents64`) on Linux with a work-stealing I/O pool for SSD/NVMe drives and strict FIFO serialization per physical HDD spindle.
- **Accurate disk accounting:** measures real on-disk allocated footprint, deduplicates hard links accurately, safely skips symlinks/reparse points and external mount boundaries, and reports hidden volume space.
- **Interactive sunburst map:** smooth radial gradient folder rings, flat category-colored file wedges, lens-style ~2× narrow-sector magnification on hover/selection, synchronized sidebar, quick preview, and breadcrumb navigation.
- **Safe deletion Collector:** stage files and folders for cleanup with ancestor deduplication, protected system path guards, and a cancellable 5-second countdown before moving to Trash/Recycle Bin or deleting permanently.
- **Single standalone binary, zero telemetry:** no background helper service, no VC++ Redistributable requirement on Windows (statically linked CRT), no account, and no network tracking.

## Installation

### Pre-built Releases

Download the latest release from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases):

- **Windows x64:**
  - Single-file executable: download `troy-disk-auditor.exe` and run directly (zero external DLLs required).
  - Full portable archive: download `TroyDiskAuditor-<version>-win64.zip` (includes `troy-disk-auditor.exe`, SHA-256 `manifest.json`, CycloneDX SBOM, and licenses).
- **Fedora Linux (COPR — automatic updates):**
  ```bash
  sudo dnf copr enable qzartec/troy-disk-auditor
  sudo dnf install troy-disk-auditor
  ```
- **Fedora Linux x86_64 (direct RPM):**
  Download `troy-disk-auditor-0.4.0-1.fc45.x86_64.rpm` from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases) and install:
  ```bash
  sudo dnf install ./troy-disk-auditor-0.4.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu (amd64 `.deb`):**
  Download `troy-disk-auditor_0.4.0_amd64.deb` from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases) and install:
  ```bash
  sudo apt install ./troy-disk-auditor_0.4.0_amd64.deb
  ```
- **Universal Linux (`AppImage` x86_64):**
  Download `Troy-Disk-Auditor-0.4.0-x86_64.AppImage` from [GitHub Releases](https://github.com/qzartec/troy-disk-auditor/releases):
  ```bash
  chmod +x Troy-Disk-Auditor-0.4.0-x86_64.AppImage
  ./Troy-Disk-Auditor-0.4.0-x86_64.AppImage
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

## License & Attribution

Troy Disk Auditor is licensed under the **Apache License, Version 2.0** — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

This software is provided on an **"AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND**, either express or implied. In no event shall the authors or contributors be liable for any damages arising from the use of or inability to use this software (see Sections 7 and 8 of the Apache License 2.0).

Copyright © 2026 Andrey Filatov, Egor Filatov.
