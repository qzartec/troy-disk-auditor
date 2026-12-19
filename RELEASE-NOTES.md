# Troy Disk Auditor — Release Notes

## 0.1.0-1.fc45

Initial Fedora Linux x86_64 release of Troy Disk Auditor with high-speed parallel scanning, interactive sunburst navigation, and safe deletion staging.

### New Features
- **Interactive sunburst disk map**: Explore volumes and folders with smooth radial gradient folder rings, flat category-colored file wedges, synchronized sidebar, quick preview, and breadcrumb navigation.
- **Dock-style narrow sector magnification**: Hovering or selecting thin wedges smoothly magnifies them ~2x with a gentle neighbor wave so tiny files and folders remain easy to inspect and click.
- **Safe Collector staging & deletion**: Stage items for removal with protected system-path guards, ancestor deduplication, and a cancellable 5-second countdown before permanent or trash deletion.

### Performance
- **Work-stealing parallel scan engine**: Overlaps multi-threaded directory enumeration with streaming arena tree construction on SSD/NVMe drives while keeping rotational HDDs strictly FIFO per physical spindle.
- **Zero-allocation directory buffers**: Reuses per-thread buffers for `getdents64` on Linux with lazy hard-link deduplication.

### Stability
- **Safe symlink and mount-boundary handling**: Prevents traversal loops across symlinks, virtual filesystems, and external mount points, and safely handles Unicode paths and multi-byte UTF-8 text previews.

- Synchronized with Windows `0.1.0.1` from the same source tree.
## 0.1.0.1

Initial Windows x64 release of Troy Disk Auditor as a single standalone native Rust executable with high-speed `NtQueryDirectoryFile` scanning, interactive sunburst navigation, and safe deletion staging.

### New Features
- **Interactive sunburst disk map**: Explore volumes and folders with smooth radial gradient folder rings, flat category-colored file wedges, synchronized sidebar, quick preview, and breadcrumb navigation.
- **Dock-style narrow sector magnification**: Hovering or selecting thin wedges smoothly magnifies them ~2x with a gentle neighbor wave so tiny files and folders remain easy to inspect and click.
- **Safe Collector staging & deletion**: Stage items for removal with protected system-path guards, ancestor deduplication, and a cancellable 5-second countdown before permanent or Recycle Bin deletion.

### Performance
- **Native Windows `NtQueryDirectoryFile` backend**: Reads directory entries, cluster-allocated sizes, reparse tags, and 128-bit file IDs in 64 KiB batches without per-file `CreateFileW` overhead.
- **Work-stealing parallel scan engine**: Overlaps multi-threaded directory enumeration with streaming arena tree construction on SSD/NVMe drives while keeping rotational HDDs strictly FIFO per physical spindle.

### Stability & Packaging
- **Zero external DLL dependencies**: Built with a statically linked Windows CRT as a single GUI executable (`troy-disk-auditor.exe`), shipping alongside SHA-256 `manifest.json`, CycloneDX SBOM, and full third-party notices.
- **Safe junction and symlink handling**: Unlinks directory symlinks and NTFS junctions without traversing into targets and normalizes Windows device and trailing-dot path aliases against protected system paths.

- Synchronized with Fedora `0.1.0-1.fc45` from the same source tree.

