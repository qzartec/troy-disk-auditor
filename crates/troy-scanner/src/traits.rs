//! Core traits and value types abstracting filesystem traversal and drive probing.

use std::path::{Path, PathBuf};

use thiserror::Error;
use troy_model::DriveMediaType;

/// Cross-platform unique file identifier used to deduplicate hard links.
///
/// On Windows this maps to `(VolumeSerialNumber, FileId)` from `FILE_ID_INFO`
/// or `BY_HANDLE_FILE_INFORMATION`. On Unix it maps to `(st_dev, st_ino)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileIdentity {
    pub dev: u64,
    pub ino: u128,
}

impl FileIdentity {
    /// Creates a new file identity from a device/volume ID and inode/file index.
    #[must_use]
    pub const fn new(dev: u64, ino: u128) -> Self {
        Self { dev, ino }
    }

    /// Returns `true` when this identity is valid for hard-link deduplication.
    ///
    /// Many Samba / NAS SMB implementations and virtual filesystems report
    /// `FileId == 0` (or `st_ino == 0`) for every entry; deduplicating on `0`
    /// would falsely zero out every file on the share after the first one.
    #[must_use]
    pub const fn is_valid_for_hardlink_dedup(self) -> bool {
        self.ino != 0
    }
}

/// Errors produced by [`FsBackend`] implementations and the scan engine.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ScanError {
    #[error("access denied: {path}")]
    AccessDenied { path: PathBuf },
    #[error("path not found: {path}")]
    NotFound { path: PathBuf },
    #[error("I/O error at {path}: {message}")]
    Io { path: PathBuf, message: String },
    #[error("scan cancelled")]
    Cancelled,
    #[error("invalid node ID: {0}")]
    InvalidNode(u32),
    #[error("invalid path: {path}")]
    InvalidPath { path: PathBuf },
}

/// Platform-agnostic metadata describing a single directory entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntryMeta {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_reparse_point: bool,
    pub is_cloud_only: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub file_id: Option<FileIdentity>,
    pub dev_id: Option<u64>,
    pub nlink: u32,
    pub access_denied: bool,
}

impl DirEntryMeta {
    /// Constructs metadata for a regular file.
    #[must_use]
    pub fn file(
        name: impl Into<String>,
        path: impl Into<PathBuf>,
        allocated_bytes: u64,
        logical_bytes: u64,
    ) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            is_dir: false,
            is_symlink: false,
            is_reparse_point: false,
            is_cloud_only: false,
            allocated_bytes,
            logical_bytes,
            file_id: None,
            dev_id: None,
            nlink: 1,
            access_denied: false,
        }
    }

    /// Constructs metadata for a directory.
    #[must_use]
    pub fn dir(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            is_dir: true,
            is_symlink: false,
            is_reparse_point: false,
            is_cloud_only: false,
            allocated_bytes: 0,
            logical_bytes: 0,
            file_id: None,
            dev_id: None,
            nlink: 1,
            access_denied: false,
        }
    }

    /// Constructs metadata for a symbolic link (not traversed recursively).
    #[must_use]
    pub fn symlink(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            is_dir: false,
            is_symlink: true,
            is_reparse_point: false,
            is_cloud_only: false,
            allocated_bytes: 0,
            logical_bytes: 0,
            file_id: None,
            dev_id: None,
            nlink: 1,
            access_denied: false,
        }
    }
}

/// Volume capacity and hidden-space accounting figures returned by the OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VolumeStats {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    pub purgeable_bytes: u64,
    pub other_volumes_bytes: u64,
}

/// Compact directory entry stored inside a [`DirListingBatch`].
///
/// Avoids per-entry heap allocations for `name` (`String`) and `path` (`PathBuf`):
/// names are stored contiguously in [`DirListingBatch::names`], and full child
/// paths are materialized lazily only when descending into subdirectories or
/// reporting per-entry access errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactDirEntry {
    pub name_offset: u32,
    pub name_len: u16,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_reparse_point: bool,
    pub is_cloud_only: bool,
    pub access_denied: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub file_id: Option<FileIdentity>,
    pub dev_id: Option<u64>,
    /// Link count when cheaply known (`>= 1`), or `0` when unknown and the
    /// scan engine should deduplicate hard links lazily via `file_id`.
    pub nlink: u32,
}

/// Contiguous directory listing minimizing per-entry heap allocations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirListingBatch {
    pub names: String,
    pub entries: Vec<CompactDirEntry>,
}

impl DirListingBatch {
    /// Creates an empty batch.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a batch with pre-allocated entry and name capacities.
    #[must_use]
    pub fn with_capacity(entry_cap: usize, name_bytes_cap: usize) -> Self {
        Self {
            names: String::with_capacity(name_bytes_cap),
            entries: Vec::with_capacity(entry_cap),
        }
    }

    /// Appends a UTF-8 entry name into the packed buffer and returns `(offset, len)`.
    pub fn push_name(&mut self, name: &str) -> (u32, u16) {
        let mut end = name.len().min(u16::MAX as usize);
        while end > 0 && !name.is_char_boundary(end) {
            end -= 1;
        }
        let offset = u32::try_from(self.names.len()).expect("DirListingBatch names exceeded u32");
        self.names.push_str(&name[..end]);
        (offset, end as u16)
    }

    /// Returns the packed UTF-8 name slice for `entry`.
    #[must_use]
    pub fn name(&self, entry: &CompactDirEntry) -> &str {
        let start = entry.name_offset as usize;
        let end = start + entry.name_len as usize;
        self.names.get(start..end).unwrap_or("")
    }

    /// Packs a slice of [`DirEntryMeta`] into a [`DirListingBatch`].
    #[must_use]
    pub fn from_entries(entries: &[DirEntryMeta]) -> Self {
        let name_bytes: usize = entries.iter().map(|e| e.name.len()).sum();
        let mut batch = Self::with_capacity(entries.len(), name_bytes);
        for entry in entries {
            let (name_offset, name_len) = batch.push_name(&entry.name);
            batch.entries.push(CompactDirEntry {
                name_offset,
                name_len,
                is_dir: entry.is_dir,
                is_symlink: entry.is_symlink,
                is_reparse_point: entry.is_reparse_point,
                is_cloud_only: entry.is_cloud_only,
                access_denied: entry.access_denied,
                allocated_bytes: entry.allocated_bytes,
                logical_bytes: entry.logical_bytes,
                file_id: entry.file_id,
                dev_id: entry.dev_id,
                nlink: entry.nlink,
            });
        }
        batch
    }

    /// Expands this compact batch back into owned [`DirEntryMeta`] records under `parent_path`.
    #[must_use]
    pub fn into_dir_entries(self, parent_path: &Path) -> Vec<DirEntryMeta> {
        let mut out = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            let name = self.name(entry).to_owned();
            let path = parent_path.join(&name);
            out.push(DirEntryMeta {
                name,
                path,
                is_dir: entry.is_dir,
                is_symlink: entry.is_symlink,
                is_reparse_point: entry.is_reparse_point,
                is_cloud_only: entry.is_cloud_only,
                allocated_bytes: entry.allocated_bytes,
                logical_bytes: entry.logical_bytes,
                file_id: entry.file_id,
                dev_id: entry.dev_id,
                nlink: entry.nlink,
                access_denied: entry.access_denied,
            });
        }
        out
    }
}

/// Locality hints for a scan confined to one filesystem.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirReadOptions {
    pub volume_hint: Option<u64>,
    pub order: MetadataOrder,
    pub parallel_stat: bool,
    pub is_network: bool,
}

/// Only use file identifiers for scheduling where the filesystem layout is known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MetadataOrder {
    #[default]
    Native,
    NtfsMft,
    Inode,
}

/// Thread-safe filesystem backend used by the scan engine.
pub trait FsBackend: Send + Sync {
    /// Lists direct children of directory `path`.
    fn read_dir(&self, path: &Path) -> Result<Vec<DirEntryMeta>, ScanError>;

    /// Fast-path directory listing returning packed names and compact entries.
    ///
    /// Backends that do not override this method delegate to [`Self::read_dir`].
    fn read_dir_batch(&self, path: &Path) -> Result<DirListingBatch, ScanError> {
        let entries = self.read_dir(path)?;
        Ok(DirListingBatch::from_entries(&entries))
    }

    /// Called once before a single-filesystem traversal.
    fn read_options(&self, _root: &DirEntryMeta, _media: DriveMediaType) -> DirReadOptions {
        DirReadOptions::default()
    }

    /// Sends complete chunks of a large directory as they become available and
    /// returns the last batch. Small directories only need the return value.
    /// A backend may reuse the root device ID when it knows descent cannot
    /// cross volumes. Stop enumeration on a callback error.
    fn read_dir_chunked(
        &self,
        path: &Path,
        _options: DirReadOptions,
        _on_chunk: &mut dyn FnMut(DirListingBatch) -> Result<(), ScanError>,
    ) -> Result<DirListingBatch, ScanError> {
        self.read_dir_batch(path)
    }

    /// Returns metadata for the scan root `path`.
    fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError>;

    /// Queries OS volume capacity and usage statistics for the volume holding `path`.
    fn volume_stats(&self, path: &Path) -> Result<VolumeStats, ScanError>;

    /// Returns `true` if `path` resides on a virtual or special filesystem that
    /// should be skipped by default (e.g. `/proc`, `/sys`, `/dev`, `tmpfs`).
    fn is_virtual_fs_path(&self, path: &Path) -> bool;

    /// Returns `true` if [`Self::is_virtual_fs_path`] can ever return `true`.
    ///
    /// Backends without virtual filesystem paths (e.g. Windows) return `false` so
    /// the scan engine avoids constructing full child paths for regular files.
    fn has_virtual_fs_paths(&self) -> bool {
        true
    }

    /// Whether a child of this particular directory needs a virtual-path check.
    fn may_have_virtual_children(&self, _dir: &Path) -> bool {
        self.has_virtual_fs_paths()
    }
}

/// Thread-safe hardware probe classifying media type and physical disk identity.
pub trait DeviceProbe: Send + Sync {
    /// Returns the media type (SSD/NVMe, HDD, Network, Cloud, Unknown) for `path`.
    fn probe_media_type(&self, path: &Path) -> DriveMediaType;

    /// Returns a stable identifier for the underlying physical disk holding `path`.
    ///
    /// Multiple partitions/volumes sharing the same physical HDD must return the
    /// same identifier so [`crate::ScanScheduler`] serializes them in a single FIFO queue.
    fn physical_disk_id(&self, path: &Path) -> String;
}


