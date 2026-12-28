# Troy Disk Auditor — Release Notes

## 0.12.0-1.fc45

Interactive hierarchical Table View and Collector search & sorting release adding a switchable Diagram / Table exploration mode with persisted column widths, multi-selection, marquee drag selection, context menus, and live search and multi-column sorting in the Collector drawer.

### New Features
- **Interactive hierarchical Table View**: Switch seamlessly between the Sunburst Diagram and a full hierarchical Table View (`Name`, `Type`, `Size`, `Created`, `Modified`, `Owner`) with up to 5 expandable tree depth levels, live search filtering, ascending/descending column sorting, resizable columns saved automatically to `preferences.json`, and lazy on-demand timestamp caching.
- **Multi-selection, marquee drag & context menu in Table View**: Select multiple rows via click, `Ctrl+Click`, `Shift+Click`, or drag-box marquee selection, stage or unstage selections directly in the Collector, and access quick actions (Open, Quick Preview, Reveal in File Manager, Rescan Folder) from the right-click context menu while staying synchronized with category and owner filters.
- **Collector search & multi-column sorting**: Filter staged items live by path or name and sort the expanded Collector table by `Full Path`, `Created`, `Modified`, or `Size` in either direction.

- Synchronized with Windows `0.12.0.1` from the same source tree.

## 0.12.0.1

Interactive hierarchical Table View and Collector search & sorting release adding a switchable Diagram / Table exploration mode with persisted column widths, multi-selection, marquee drag selection, context menus, and live search and multi-column sorting in the Collector drawer.

### New Features
- **Interactive hierarchical Table View**: Switch seamlessly between the Sunburst Diagram and a full hierarchical Table View (`Name`, `Type`, `Size`, `Created`, `Modified`, `Owner`) with up to 5 expandable tree depth levels, live search filtering, ascending/descending column sorting, resizable columns saved automatically to `preferences.json`, and lazy on-demand timestamp caching.
- **Multi-selection, marquee drag & context menu in Table View**: Select multiple rows via click, `Ctrl+Click`, `Shift+Click`, or drag-box marquee selection, stage or unstage selections directly in the Collector, and access quick actions (Open, Quick Preview, Reveal in File Manager, Rescan Folder) from the right-click context menu while staying synchronized with category and owner filters.
- **Collector search & multi-column sorting**: Filter staged items live by path or name and sort the expanded Collector table by `Full Path`, `Created`, `Modified`, or `Size` in either direction.

- Synchronized with Fedora `0.12.0-1.fc45` from the same source tree.

## 0.11.0.1

Sunburst readability, callout, and scanner accuracy release introducing a high-contrast 8-category color palette, a redesigned interactive legend card with exact category totals and active framing, always-visible full callout bubbles with radial-edge avoidance and soft backdrop shading, Btrfs same-filesystem subvolume traversal awareness, and exact file-count aggregation for capped sunburst categories.

### Sunburst Visualization, Legend & Callouts
- **High-contrast file category palette**: Redesigned the 8 sunburst file-category colors across both Dark and Light themes for strong perceptual separation (vivid red for Video, bright gold for Archive, emerald green for Image, bright cyan for Code, deep royal blue for Document, electric violet for Audio, hot magenta for App/library, and warm bronze-brown for Other) so no two categories blend together on screen.
- **Interactive legend card & active framing**: Displays exact byte totals and a proportional share bar for all categories, dims both color dots and labels for absent categories, and highlights active or pinned rows with crisp colored frames.
- **Always-visible full callout bubbles**: Sector callouts now appear even when an inline sector label is present, always include the full name, category, size, and share, route leader lines strictly clear of radial sector edges, and fall back to an on-top overlay with soft multi-layer backdrop shading whenever no empty margin space is available.

### Scanner & Accuracy
- **Accurate aggregated-tail file counts in sunburst totals**: Category and filtered file-count readouts in the sunburst map now sum the underlying `file_count` of aggregated tail nodes instead of counting each aggregated group as a single file, keeping file totals exact on large directory trees capped by `soft_node_cap`.
- **Same-filesystem matcher architecture**: Added a pluggable `SameFsMatcher` interface in the scanner engine to support filesystem-specific subvolume boundary resolution during both full scans and in-place folder rescans while keeping one-filesystem containment strict.

- Synchronized with Fedora `0.11.0-1.fc45` from the same source tree.

## 0.11.0-1.fc45

Sunburst readability, callout, and Linux scanner accuracy release introducing a high-contrast 8-category color palette, a redesigned interactive legend card with exact category totals and active framing, always-visible full callout bubbles with radial-edge avoidance and soft backdrop shading, Btrfs same-filesystem subvolume traversal awareness, and exact file-count aggregation for capped sunburst categories.

### Sunburst Visualization, Legend & Callouts
- **High-contrast file category palette**: Redesigned the 8 sunburst file-category colors across both Dark and Light themes for strong perceptual separation (vivid red for Video, bright gold for Archive, emerald green for Image, bright cyan for Code, deep royal blue for Document, electric violet for Audio, hot magenta for App/library, and warm bronze-brown for Other) so no two categories blend together on screen.
- **Interactive legend card & active framing**: Displays exact byte totals and a proportional share bar for all categories, dims both color dots and labels for absent categories, and highlights active or pinned rows with crisp colored frames.
- **Always-visible full callout bubbles**: Sector callouts now appear even when an inline sector label is present, always include the full name, category, size, and share, route leader lines strictly clear of radial sector edges, and fall back to an on-top overlay with soft multi-layer backdrop shading whenever no empty margin space is available.

### Scanner & Linux Filesystem Support
- **Btrfs subvolume same-filesystem traversal**: Added `BtrfsSameFsPlan` and `SameFsMatcher` in the Unix scanner backend so scanning a Btrfs root volume (such as Fedora `/` with `/home` or `/var/log` mounted as separate Btrfs subvolumes on the same backing filesystem) traverses disjoint same-filesystem subvolumes automatically under `stay_on_one_fs` while blocking bind-mount loops, overlapping mounts, and foreign filesystems.
- **Dynamic Btrfs `f_fsid` subvolume detection**: Nested Btrfs subvolumes mounted or created without separate `/proc/self/mountinfo` entries are matched dynamically via `statfs` magic (`BTRFS_SUPER_MAGIC`) and `statvfs` filesystem ID parity.

### Visualization Accuracy
- **Accurate aggregated-tail file counts in sunburst totals**: Category and filtered file-count readouts in the sunburst map now sum the underlying `file_count` of aggregated tail nodes instead of counting each aggregated group as a single file, keeping file totals exact on large directory trees capped by `soft_node_cap`.

- Synchronized with Windows `0.11.0.1` from the same source tree.

## 0.9.0.1

Major reliability, data-integrity, and usability release introducing transactional atomic writes with CRC32/SHA-256 verification, a full two-step verified Restore engine, self-healing cooperative retries across local, SMB, and cloud storage, startup crash recovery with cooperative shutdown, rich JSONL diagnostics, OneDrive/Cloud Filter placeholder scanning, privileged helper IPC, in-place folder rescanning, improved Streamer Mode, and 6 built-in UI languages.

### New Features
- **Transactional atomic writes & checksum verification**: Backups, settings, and exported reports now use durable `sync_all` flushes with a three-phase atomic swap, CRC32 and SHA-256 integrity verification, read-back verification before source removal on Move operations, and optional multi-generation backup retention.
- **Strict All-or-Nothing Move barrier & native Recycle Bin**: Move workflows enforce an All-or-Nothing completion barrier before touching source files, and Trash deletions now invoke the native Windows `IFileOperation` Recycle Bin API so deleted items appear reliably in the system Recycle Bin.
- **Two-step verified Restore engine & wizard**: Added a dedicated Restore engine and two-step Restore wizard supporting both Copy and ZIP backups, with pre-flight validation against Zip Slip path traversal, archive bombs, symlinks, and free-space exhaustion before extracting a single byte.
- **Self-healing cooperative retry engine**: Transient I/O, lock, network, and cloud errors now recover automatically via cooperative retries (`0 ms` immediate retry escalating to exponential backoff with jitter), automatic SMB share reconnection, `Retry-After` throttling, and single-flight OAuth2 token refresh for cloud storage.
- **Startup crash recovery & cooperative shutdown**: A startup `CrashRecoveryJanitor` detects and cleans or surfaces leftover temporary staging artifacts from unexpected power loss or crashes, while window close (`CancelClose`) and `Ctrl+C` signals trigger cooperative shutdown confirmation when active backup or deletion tasks are in flight.
- **OneDrive/Cloud Filter scanning, in-place Rescan & helper IPC**: Added accurate detection of OneDrive and Cloud Filter placeholders with optional explicit hydration during backup, adaptive `soft_node_cap` sizing for large trees, in-place `Rescan Folder` updates without losing navigation state, and a real privileged `troy-disk-helper` IPC transport for elevated scans.

### Diagnostics & Stability
- **Rich diagnostics & Retry Failed Items**: Surfaced structured `RichError` failure summaries directly in the Task Queue and failure history alongside a rotating JSONL diagnostic log and one-click `Retry Failed Items` for partial transfer failures.

### Interface
- **6 built-in UI languages & improved Streamer Mode**: Added full UI localization across English, German, Spanish, French, Russian, and Simplified Chinese, enhanced Streamer Mode masking for sensitive paths and labels, and refreshed all product screenshots for `v0.9.0`.

- Synchronized with Fedora `0.9.0-1.fc45` from the same source tree.

## 0.9.0-1.fc45

Major reliability, data-integrity, and usability release introducing transactional atomic writes with CRC32/SHA-256 verification, a full two-step verified Restore engine, self-healing cooperative retries across local, SMB, and cloud storage, startup crash recovery with cooperative shutdown, rich JSONL diagnostics, FreeDesktop Trash 1.0 integration, privileged helper IPC, in-place folder rescanning, improved Streamer Mode, and 6 built-in UI languages.

### New Features
- **Transactional atomic writes & checksum verification**: Backups, settings, and exported reports now use durable `sync_all` flushes with a three-phase atomic swap, CRC32 and SHA-256 integrity verification, read-back verification before source removal on Move operations, and optional multi-generation backup retention.
- **Strict All-or-Nothing Move barrier & FreeDesktop Trash 1.0**: Move workflows enforce an All-or-Nothing completion barrier before touching source files, and Trash deletions now write compliant FreeDesktop Trash 1.0 entries (`files/` and `.trashinfo`) so deleted items integrate cleanly with Linux desktop environments.
- **Two-step verified Restore engine & wizard**: Added a dedicated Restore engine and two-step Restore wizard supporting both Copy and ZIP backups, with pre-flight validation against Zip Slip path traversal, archive bombs, symlinks, and free-space exhaustion before extracting a single byte.
- **Self-healing cooperative retry engine**: Transient I/O, lock, network, and cloud errors now recover automatically via cooperative retries (`0 ms` immediate retry escalating to exponential backoff with jitter), automatic SMB reconnection, `Retry-After` throttling, and single-flight OAuth2 token refresh for cloud storage.
- **Startup crash recovery & cooperative shutdown**: A startup `CrashRecoveryJanitor` detects and cleans or surfaces leftover temporary staging artifacts from unexpected power loss or crashes, while window close (`CancelClose`) and `Ctrl+C` signals trigger cooperative shutdown confirmation when active backup or deletion tasks are in flight.
- **Adaptive soft node cap, in-place Rescan & helper IPC**: Added adaptive `soft_node_cap` sizing for massive directory trees, in-place `Rescan Folder` updates without losing navigation state, and a real privileged `troy-disk-helper` IPC transport for elevated scans.

### Diagnostics & Stability
- **Rich diagnostics & Retry Failed Items**: Surfaced structured `RichError` failure summaries directly in the Task Queue and failure history alongside a rotating JSONL diagnostic log and one-click `Retry Failed Items` for partial transfer failures.

### Interface & Packaging
- **6 built-in UI languages, improved Streamer Mode & refreshed screenshots**: Added full UI localization across English, German, Spanish, French, Russian, and Simplified Chinese, enhanced Streamer Mode masking for sensitive paths and labels, and updated all repository and AppStream screenshots for `v0.9.0`.

- Synchronized with Windows `0.9.0.1` from the same source tree.

## 0.8.0.1

Maintenance and distribution release standardizing a clean, comment-free Rust source tree with automated repository hygiene checks and synchronized cross-platform packages.

### Maintenance & Packaging
- **Clean comment-free source tree**: Standardized all workspace Rust crates to a comment-free source layout backed by automated verification checks during builds and publishing.
- **Synchronized cross-platform packages**: Updated standalone Windows x64, Fedora RPM, Debian/Ubuntu .deb, universal Linux AppImage, COPR, Homebrew, Nix, and AUR release metadata for 0.8.0.

- Synchronized with Fedora `0.8.0-1.fc45` from the same source tree.

## 0.8.0-1.fc45

Maintenance and distribution release standardizing a clean, comment-free Rust source tree with automated repository hygiene checks and synchronized cross-platform packages.

### Maintenance & Packaging
- **Clean comment-free source tree**: Standardized all workspace Rust crates to a comment-free source layout backed by automated verification checks during builds and publishing.
- **Synchronized cross-platform packages**: Updated standalone Windows x64, Fedora RPM, Debian/Ubuntu .deb, universal Linux AppImage, COPR, Homebrew, Nix, and AUR release metadata for 0.8.0.

- Synchronized with Windows `0.8.0.1` from the same source tree.

## 0.7.0.1

Interface refinement displaying the application version directly in the program header and native window title bar, accompanied by refreshed screenshots and cross-platform distribution packages.

### Interface
- **Application version in header and window title**: Added a compact version pill (`v0.7.0`) alongside the brand title in the top Overview header with responsive toolbar layout sizing, and included the version in the native window title bar (`Troy Disk Auditor v0.7.0`) so it remains visible across all views.
- **Updated product screenshots**: Refreshed the Storage Overview screenshot to reflect the version badge in the application header.

- Synchronized with Fedora `0.7.0-1.fc45` from the same source tree.

## 0.7.0-1.fc45

Interface refinement displaying the application version directly in the program header and native window title bar, accompanied by refreshed screenshots and cross-platform distribution packages.

### Interface & Packaging
- **Application version in header and window title**: Added a compact version pill (`v0.7.0`) alongside the brand title in the top Overview header with responsive toolbar layout sizing, and included the version in the native window title bar (`Troy Disk Auditor v0.7.0`) so it remains visible across all views.
- **Updated product screenshots**: Refreshed the Storage Overview screenshot and AppStream metadata for `0.7.0`.

- Synchronized with Windows `0.7.0.1` from the same source tree.

## 0.6.0.1

Major sunburst visualization and interaction upgrade introducing proportional radial folder coloring, cascading descendant sector highlighting with stable magnified lens hit-testing, smooth 2× proportional map legend scaling, absent-category hiding, full category highlighting across folders and grouped slices, interactive zoom/pan/reset controls, a top-right volume capacity card, and a sunburst right-click context menu.

### Sunburst Visualization & Interaction
- **Proportional radial folder coloring**: Folder sectors now render inner-to-outer radial color bands in exact map legend order (`Video → Image → Audio → Archive → Document → Code → App → Other`) proportional to the actual byte share of each file type inside that folder, while retaining subtle 45° cross-hatching and Collector/in-flight/restricted state colors.
- **Cascading descendant highlight & locked magnification lens**: Highlighting or sweeping any folder sector now cascades across all descendant folders and files at every deeper ring; moving the cursor from a magnified sector onto its magnified subsectors tracks the lifted/magnified coordinates smoothly without jumping back to base ring positions.
- **Interactive sunburst zoom, pan & reset**: Zoom in and out with `Ctrl + +` / `Ctrl + -` or `Ctrl + Mouse Wheel`, reset with `Ctrl + 0`, drag the diagram to pan when zoomed (or with middle mouse button / empty canvas drag), double-click empty space to reset zoom, use `Reset Zoom` in the right-click context menu, or click the bottom-right zoom indicator pill.
- **Full category highlighting across folders & grouped slices**: Hovering or clicking any category in the map legend now highlights not only matching loose files, but every folder (at any depth) and `…smaller objects…` group containing files of that category, while updating the center hub and readout bar with exact totals.

### Interface
- **Dynamic map legend with smooth 2× proportional scaling & absent-category hiding**: File categories that have zero bytes in the current scope are automatically omitted from the legend; hovering a file smoothly enlarges `Files` and its category label up to 2×, while hovering a folder enlarges `Folders` up to 2× and scales every constituent file category proportionally to its share inside that folder.
- **Top-right volume capacity card above the sunburst**: Displays total volume capacity, remaining free space, and a color-coded utilization gauge directly above the right side of the sunburst diagram, updating live after Collector deletions.
- **Sunburst right-click context menu**: Right-clicking any folder or file sector opens quick actions (`+ Add to Collector` / `× Remove from Collector`, Open folder, Quick Preview, Reveal in File Manager, Rescan Folder, and `Reset Zoom`); right-clicking empty canvas or center hub also exposes `Reset Zoom`.

- Synchronized with Fedora `0.6.0-1.fc45` from the same source tree.

## 0.6.0-1.fc45

Major sunburst visualization and interaction upgrade introducing proportional radial folder coloring, cascading descendant sector highlighting with stable magnified lens hit-testing, smooth 2× proportional map legend scaling, absent-category hiding, full category highlighting across folders and grouped slices, interactive zoom/pan/reset controls, a top-right volume capacity card, and a sunburst right-click context menu.

### Sunburst Visualization & Interaction
- **Proportional radial folder coloring**: Folder sectors now render inner-to-outer radial color bands in exact map legend order (`Video → Image → Audio → Archive → Document → Code → App → Other`) proportional to the actual byte share of each file type inside that folder, while retaining subtle 45° cross-hatching and Collector/in-flight/restricted state colors.
- **Cascading descendant highlight & locked magnification lens**: Highlighting or sweeping any folder sector now cascades across all descendant folders and files at every deeper ring; moving the cursor from a magnified sector onto its magnified subsectors tracks the lifted/magnified coordinates smoothly without jumping back to base ring positions.
- **Interactive sunburst zoom, pan & reset**: Zoom in and out with `Ctrl + +` / `Ctrl + -` or `Ctrl + Mouse Wheel`, reset with `Ctrl + 0`, drag the diagram to pan when zoomed (or with middle mouse button / empty canvas drag), double-click empty space to reset zoom, use `Reset Zoom` in the right-click context menu, or click the bottom-right zoom indicator pill.
- **Full category highlighting across folders & grouped slices**: Hovering or clicking any category in the map legend now highlights not only matching loose files, but every folder (at any depth) and `…smaller objects…` group containing files of that category, while updating the center hub and readout bar with exact totals.

### Interface & Packaging
- **Dynamic map legend with smooth 2× proportional scaling & absent-category hiding**: File categories that have zero bytes in the current scope are automatically omitted from the legend; hovering a file smoothly enlarges `Files` and its category label up to 2×, while hovering a folder enlarges `Folders` up to 2× and scales every constituent file category proportionally to its share inside that folder.
- **Top-right volume capacity card & sunburst context menu**: Added the top-right volume capacity gauge card above the sunburst diagram and right-click context menus on both sectors and empty canvas.
- **Updated product screenshots**: Refreshed all five repository and AppStream screenshots to reflect the `0.6.0` sunburst visualization and interface.

- Synchronized with Windows `0.6.0.1` from the same source tree.

## 0.5.0.1

Major release introducing local and authenticated UNC/SMB network folder scanning and backup, a topology-aware RAM-buffered Copy and parallel SIMD ZIP engine with dual-layer read/write progress, smart per-physical-HDD parallel task queuing, complete trace-free cancel rollback, direct-select vertical Owner filtering, and explicit deletion confirmation with a 10-second pulsing Cancel countdown.

### New Features
- **Local and network folder scanning and backup with credentials**: Added direct local and UNC network share selection (`+ Scan Folder…` and `Network Path…`) on Storage overview as well as UNC network destinations in the Backup dialog (Copy & ZIP), with non-blocking SMB username/password authentication that prompts automatically when a remote share requires credentials and wipes credential buffers immediately after use.
- **Explicit deletion confirmation & 10-second pulsing Cancel countdown**: Clicking Delete or using delete shortcuts opens a confirmation modal listing the staged items and total size before starting a 10-second countdown with a smoothly pulsing `Cancel` button displaying the live remaining time.
- **Trace-free transactional rollback on cancel**: Cancelling an active Copy or ZIP backup thoroughly removes every trace in the destination (partial folders, read-only files, `.troy_part` staging archives, newly created subdirectories, and checkpoints) with transient-lock retries before marking the job cancelled, leaving source files untouched; cancelling an active deletion restores staged items back to their original paths and cleans temporary staging folders.
- **Optional delete originals after verified backup**: Added a `Delete original files after backup` option in the Backup dialog with a smoothly pulsing red warning; originals are deleted only after the full copy or archive completes with zero errors.
- **Direct-select vertical Owner filtering**: Moved file owner filtering into a compact vertical panel above the map legend; selecting one or more owners isolates their exact matching files and sizes across the sunburst, center hub, breadcrumbs, and sidebar without ever falling back to zero-byte views, and clicking `Show All` restores the full scan tree.

### Performance
- **Topology-aware RAM-buffered Copy & ZIP engine**: Automatically selects the optimal transfer architecture from live physical memory headroom and storage topology — strict alternating read-then-write RAM waves (and 8–16 MiB large-file blocks) ONLY when source and destination share the exact same physical HDD to prevent head thrashing, and an overlapped parallel producer-consumer RAM pipeline (with per-media reader/writer concurrency and a 2-thread recycled buffer ring for large files) across distinct drives, SSDs, or network shares, with automatic direct-streaming fallback when memory headroom is tight.
- **Dual-layer Read/Write progress & smart parallel task queue**: Visualizes RAM-buffered transfers with a wide translucent read-ahead bar and a vivid blue chasing write bar; runs queued backup tasks in parallel across SSDs, network shares, unknown media, and distinct HDDs while serializing only jobs sharing the exact same rotational HDD.
- **Parallel SIMD ZIP archiving with freeze-free progress**: Upgraded ZIP backups to a pure-Rust SIMD Deflate engine with multi-threaded chunk compression, automatic stored-block fast-skip for incompressible files, paced dirty-cache flushing, and direct UI repaint wakeups so multi-gigabyte archives stream smoothly without stalling.
- **High-throughput resilient network share scanning**: Tuned SMB/UNC folder scans with a bounded 6-worker network pool, per-share directory query class caching, skipped redundant remote metadata/owner round-trips, and automatic backoff retries on transient network errors.

### Interface
- **Refined Collector table, task queue, and subtle folder hatching**: Fixed column alignment in the expanded Collector drawer with vector arrows on Expand/Hide controls, expanded the Task Queue overlay to display 3 tasks before scrolling with a green `CANCELED` badge, softened folder cross-hatching to 2–3 shades darker than each sector's fill, switched timestamps to `DD.MM.YYYY HH:MM:SS`, added a close button to the Backup dialog, and formatted scanned file counts with thousands separators.

- Synchronized with Fedora `0.5.0-1.fc45` from the same source tree.

## 0.5.0-1.fc45

Major release introducing local and network folder scanning and backup, a topology-aware RAM-buffered Copy and parallel SIMD ZIP engine with dual-layer read/write progress, smart per-physical-HDD parallel task queuing, complete trace-free cancel rollback, direct-select vertical Owner filtering, and explicit deletion confirmation with a 10-second pulsing Cancel countdown.

### New Features
- **Local and network folder scanning and backup**: Added direct folder and network path selection (`+ Scan Folder…` and `Network Path…`) on Storage overview as well as network mount destinations in the Backup dialog (Copy & ZIP).
- **Explicit deletion confirmation & 10-second pulsing Cancel countdown**: Clicking Delete or using delete shortcuts opens a confirmation modal listing the staged items and total size before starting a 10-second countdown with a smoothly pulsing `Cancel` button displaying the live remaining time.
- **Trace-free transactional rollback on cancel**: Cancelling an active Copy or ZIP backup thoroughly removes every trace in the destination (partial folders, read-only files, `.troy_part` staging archives, newly created subdirectories, and checkpoints) before marking the job cancelled, leaving source files untouched; cancelling an active deletion restores staged items back to their original paths cleanly.
- **Optional delete originals after verified backup**: Added a `Delete original files after backup` option in the Backup dialog with a smoothly pulsing red warning; originals are deleted only after the full copy or archive completes with zero errors.
- **Direct-select vertical Owner filtering**: Moved file owner filtering into a compact vertical panel above the map legend; selecting one or more owners isolates their exact matching files and sizes across the sunburst, center hub, breadcrumbs, and sidebar without ever falling back to zero-byte views, and clicking `Show All` restores the full scan tree.

### Performance
- **Topology-aware RAM-buffered Copy & ZIP engine**: Reads `/proc/meminfo` headroom and physical block-device topology automatically — using strict alternating read-then-write RAM waves ONLY when source and destination share the exact same rotational HDD to prevent head thrashing, and an overlapped parallel producer-consumer RAM pipeline across distinct drives, SSDs, or network mounts, with graceful direct-streaming fallback when memory headroom is tight.
- **Dual-layer Read/Write progress & smart parallel task queue**: Visualizes RAM-buffered transfers with a wide translucent read-ahead bar and a vivid blue chasing write bar; executes queued tasks in parallel across SSDs, network mounts, and distinct HDDs while serializing only jobs sharing the exact same rotational HDD.
- **Parallel SIMD ZIP archiving with freeze-free progress**: Upgraded ZIP backups to a pure-Rust SIMD Deflate engine with multi-threaded chunk compression, automatic stored-block fast-skip for incompressible files, paced dirty-cache flushing, and direct UI repaint wakeups so multi-gigabyte archives stream smoothly without stalling.

### Interface & Packaging
- **Refined Collector table, task queue, screenshots, and AppStream metadata**: Fixed column alignment in the expanded Collector drawer with vector arrows on Expand/Hide controls, expanded the Task Queue overlay to display 3 tasks before scrolling with a green `CANCELED` badge, softened folder cross-hatching, switched timestamps to `DD.MM.YYYY HH:MM:SS`, added product screenshots to AppStream metadata, and formatted scanned file counts with thousands separators.

- Synchronized with Windows `0.5.0.1` from the same source tree.

## 0.4.0.1

Expanded Linux distribution packaging with universal AppImage, Debian/Ubuntu `.deb`, Fedora COPR, Homebrew Tap, Nix flake, and Arch AUR manifests synchronized from the same source tree.

### Updates & Platform
- **Multi-distribution Linux packaging**: Added automated GitHub Actions builds for universal Linux `AppImage` (`x86_64`) and Debian/Ubuntu `.deb` (`amd64`) packages alongside the native Fedora RPM.
- **Linux package repository manifests**: Added Fedora COPR SCM spec, Homebrew Tap formula, Arch Linux AUR `PKGBUILD`/`.SRCINFO`, Flathub manifest, and updated Nix flake metadata for `0.4.0`.

- Synchronized with Fedora `0.4.0-1.fc45` from the same source tree.

## 0.4.0-1.fc45

Expanded Linux distribution packaging with universal AppImage, Debian/Ubuntu `.deb`, Fedora COPR, Homebrew Tap, Nix flake, and Arch AUR manifests synchronized from the same source tree.

### Updates & Platform
- **Universal AppImage and Debian/Ubuntu `.deb` builds**: Added GitHub Actions workflows that build and attach `Troy-Disk-Auditor-0.4.0-x86_64.AppImage` and `troy-disk-auditor_0.4.0_amd64.deb` with SHA-256 checksums to each Linux GitHub Release.
- **Fedora COPR, Homebrew Tap, Nix, and AUR support**: Added Fedora COPR SCM packaging (`qzartec/troy-disk-auditor`), Linux Homebrew Tap formula (`qzartec/tap`), Nix `flake.nix` (`0.4.0`), and Arch AUR manifests (`troy-disk-auditor-bin`).

- Synchronized with Windows `0.4.0.1` from the same source tree.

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
