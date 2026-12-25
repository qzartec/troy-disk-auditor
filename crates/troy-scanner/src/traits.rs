use std::path::{Path, PathBuf};

use thiserror::Error;
use troy_model::DriveMediaType;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileIdentity {
    pub dev: u64,
    pub ino: u128,
}

impl FileIdentity {
    #[must_use]
    pub const fn new(dev: u64, ino: u128) -> Self {
        Self { dev, ino }
    }

    #[must_use]
    pub const fn is_valid_for_hardlink_dedup(self) -> bool {
        self.ino != 0
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VolumeStats {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    pub purgeable_bytes: u64,
    pub other_volumes_bytes: u64,
}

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
    pub nlink: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirListingBatch {
    pub names: String,
    pub entries: Vec<CompactDirEntry>,
}

impl DirListingBatch {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_capacity(entry_cap: usize, name_bytes_cap: usize) -> Self {
        Self {
            names: String::with_capacity(name_bytes_cap),
            entries: Vec::with_capacity(entry_cap),
        }
    }

    pub fn push_name(&mut self, name: &str) -> (u32, u16) {
        let mut end = name.len().min(u16::MAX as usize);
        while end > 0 && !name.is_char_boundary(end) {
            end -= 1;
        }
        let offset = u32::try_from(self.names.len()).expect("DirListingBatch names exceeded u32");
        self.names.push_str(&name[..end]);
        (offset, end as u16)
    }

    #[must_use]
    pub fn name(&self, entry: &CompactDirEntry) -> &str {
        let start = entry.name_offset as usize;
        let end = start + entry.name_len as usize;
        self.names.get(start..end).unwrap_or("")
    }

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirReadOptions {
    pub volume_hint: Option<u64>,
    pub order: MetadataOrder,
    pub parallel_stat: bool,
    pub is_network: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MetadataOrder {
    #[default]
    Native,
    NtfsMft,
    Inode,
}

pub trait FsBackend: Send + Sync {
    fn read_dir(&self, path: &Path) -> Result<Vec<DirEntryMeta>, ScanError>;

    fn read_dir_batch(&self, path: &Path) -> Result<DirListingBatch, ScanError> {
        let entries = self.read_dir(path)?;
        Ok(DirListingBatch::from_entries(&entries))
    }

    fn read_options(&self, _root: &DirEntryMeta, _media: DriveMediaType) -> DirReadOptions {
        DirReadOptions::default()
    }

    fn read_dir_chunked(
        &self,
        path: &Path,
        _options: DirReadOptions,
        _on_chunk: &mut dyn FnMut(DirListingBatch) -> Result<(), ScanError>,
    ) -> Result<DirListingBatch, ScanError> {
        self.read_dir_batch(path)
    }

    fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError>;

    fn volume_stats(&self, path: &Path) -> Result<VolumeStats, ScanError>;

    fn is_virtual_fs_path(&self, path: &Path) -> bool;

    fn has_virtual_fs_paths(&self) -> bool {
        true
    }

    fn may_have_virtual_children(&self, _dir: &Path) -> bool {
        self.has_virtual_fs_paths()
    }
}

pub trait DeviceProbe: Send + Sync {
    fn probe_media_type(&self, path: &Path) -> DriveMediaType;

    fn physical_disk_id(&self, path: &Path) -> String;
}


