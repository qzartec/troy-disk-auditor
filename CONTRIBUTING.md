# Contributing to Troy Disk Auditor

Thank you for your interest in contributing to **Troy Disk Auditor**!

## License & Attribution

By contributing to this repository, you agree that your contributions will be licensed under the **Apache License, Version 2.0** (see [LICENSE](LICENSE) and [NOTICE](NOTICE)).

## Development Setup

### Prerequisites
- **Rust** stable toolchain (`cargo`, `rustc`).
- **Windows:** Visual Studio Build Tools (MSVC x64).
- **Linux (Fedora / Debian / Ubuntu):** `gcc`, `g++`, `pkg-config`, `libxkbcommon-devel` (`libxkbcommon-dev`), `wayland-devel` (`libwayland-dev`), `libxcb-devel` (`libxcb1-dev`), `dbus-devel` (`libdbus-1-dev`).

### Building

```bash
cargo check --workspace --lib --bins --locked
cargo build --release -p troy-app --bin troy-disk-auditor --locked
```

## Guidelines

- Keep pull requests focused on a single issue or feature.
- Do not add dependencies with incompatible licenses (no required GPL/AGPL/LGPL/non-commercial crates).
- Verify that scanning and deletion paths handle symlinks, junctions, mount boundaries, and non-UTF-8/Unicode filenames safely.
- Keep all Rust source files strictly comment-free; maintain documentation outside source code.
- Never commit personal data, credentials, API keys, or local logs.
