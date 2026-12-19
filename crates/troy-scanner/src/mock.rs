//! Deterministic thread-safe mocks for [`FsBackend`] and [`DeviceProbe`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use troy_model::DriveMediaType;

use crate::traits::{DeviceProbe, DirEntryMeta, FileIdentity, FsBackend, ScanError, VolumeStats};

#[derive(Debug, Default)]
struct MockFsState {
    dirs: HashMap<PathBuf, Vec<DirEntryMeta>>,
    roots: HashMap<PathBuf, DirEntryMeta>,
    volume_stats: HashMap<PathBuf, VolumeStats>,
    default_volume_stats: VolumeStats,
    virtual_paths: HashSet<PathBuf>,
    errors: HashMap<PathBuf, ScanError>,
    default_dev_id: Option<u64>,
    read_dir_calls: HashMap<PathBuf, usize>,
}

/// Thread-safe in-memory mock implementing [`FsBackend`] for deterministic tests.
#[derive(Debug, Clone, Default)]
pub struct MockFs {
    state: Arc<RwLock<MockFsState>>,
}

impl MockFs {
    /// Creates an empty mock filesystem.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the default `dev_id` assigned to newly inserted entries.
    pub fn set_default_dev_id(&self, dev_id: u64) {
        self.state.write().expect("lock poisoned").default_dev_id = Some(dev_id);
    }

    /// Registers an explicit root metadata entry.
    pub fn set_root(&self, meta: DirEntryMeta) {
        let mut st = self.state.write().expect("lock poisoned");
        let path = meta.path.clone();
        st.dirs.entry(path.clone()).or_default();
        st.roots.insert(path, meta);
    }

    /// Ensures a directory exists as a child of `parent` and initializes its listing.
    pub fn add_dir(&self, parent: impl AsRef<Path>, name: impl Into<String>) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut st = self.state.write().expect("lock poisoned");
        let dev_id = st.default_dev_id;
        let mut meta = DirEntryMeta::dir(name, path.clone());
        meta.dev_id = dev_id;
        st.dirs.entry(path.clone()).or_default();
        st.dirs
            .entry(parent.as_ref().to_path_buf())
            .or_default()
            .push(meta);
        path
    }

    /// Inserts an arbitrary [`DirEntryMeta`] under `parent`.
    pub fn add_entry(&self, parent: impl AsRef<Path>, entry: DirEntryMeta) {
        let mut st = self.state.write().expect("lock poisoned");
        if entry.is_dir && !entry.is_symlink && !entry.is_reparse_point {
            st.dirs.entry(entry.path.clone()).or_default();
        }
        st.dirs
            .entry(parent.as_ref().to_path_buf())
            .or_default()
            .push(entry);
    }

    /// Adds a regular file under `parent`.
    pub fn add_file(
        &self,
        parent: impl AsRef<Path>,
        name: impl Into<String>,
        allocated_bytes: u64,
        logical_bytes: u64,
    ) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let dev_id = self.state.read().expect("lock poisoned").default_dev_id;
        let mut entry = DirEntryMeta::file(name, path.clone(), allocated_bytes, logical_bytes);
        entry.dev_id = dev_id;
        self.add_entry(parent, entry);
        path
    }

    /// Adds a file with explicit hard-link metadata (`file_id` and `nlink`).
    pub fn add_hardlink(
        &self,
        parent: impl AsRef<Path>,
        name: impl Into<String>,
        allocated_bytes: u64,
        logical_bytes: u64,
        file_id: FileIdentity,
        nlink: u32,
    ) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::file(name, path.clone(), allocated_bytes, logical_bytes);
        entry.file_id = Some(file_id);
        entry.dev_id = Some(file_id.dev);
        entry.nlink = nlink;
        self.add_entry(parent, entry);
        path
    }

    /// Adds a symbolic link entry under `parent`.
    pub fn add_symlink(&self, parent: impl AsRef<Path>, name: impl Into<String>) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let entry = DirEntryMeta::symlink(name, path.clone());
        self.add_entry(parent, entry);
        path
    }

    /// Adds a reparse point / junction directory entry under `parent`.
    pub fn add_reparse_dir(&self, parent: impl AsRef<Path>, name: impl Into<String>) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::dir(name, path.clone());
        entry.is_reparse_point = true;
        self.add_entry(parent, entry);
        path
    }

    /// Adds a cloud-only placeholder file (0 local allocated bytes).
    pub fn add_cloud_only_file(
        &self,
        parent: impl AsRef<Path>,
        name: impl Into<String>,
        logical_bytes: u64,
    ) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::file(name, path.clone(), 0, logical_bytes);
        entry.is_cloud_only = true;
        self.add_entry(parent, entry);
        path
    }

    /// Adds a directory marked as access-denied whose `read_dir` returns [`ScanError::AccessDenied`].
    pub fn add_access_denied_dir(&self, parent: impl AsRef<Path>, name: impl Into<String>) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::dir(name, path.clone());
        entry.access_denied = true;
        self.add_entry(parent, entry);
        self.inject_error(path.clone(), ScanError::AccessDenied { path: path.clone() });
        path
    }

    /// Adds a directory located on a different filesystem (`dev_id`).
    pub fn add_mount_point(
        &self,
        parent: impl AsRef<Path>,
        name: impl Into<String>,
        other_dev_id: u64,
    ) -> PathBuf {
        let name = name.into();
        let path = parent.as_ref().join(&name);
        let mut entry = DirEntryMeta::dir(name, path.clone());
        entry.dev_id = Some(other_dev_id);
        self.add_entry(parent, entry);
        path
    }

    /// Marks `path` (and its descendants via prefix matching) as a virtual filesystem path.
    pub fn mark_virtual_fs(&self, path: impl Into<PathBuf>) {
        self.state
            .write()
            .expect("lock poisoned")
            .virtual_paths
            .insert(path.into());
    }

    /// Injects an error to be returned when `read_dir(path)` is called.
    pub fn inject_error(&self, path: impl Into<PathBuf>, error: ScanError) {
        self.state
            .write()
            .expect("lock poisoned")
            .errors
            .insert(path.into(), error);
    }

    /// Replaces the direct entries of `dir` (useful for testing `rescan_node`).
    pub fn replace_dir_entries(&self, dir: impl Into<PathBuf>, entries: Vec<DirEntryMeta>) {
        self.state
            .write()
            .expect("lock poisoned")
            .dirs
            .insert(dir.into(), entries);
    }

    /// Sets volume stats returned for a specific `path`.
    pub fn set_volume_stats(&self, path: impl Into<PathBuf>, stats: VolumeStats) {
        self.state
            .write()
            .expect("lock poisoned")
            .volume_stats
            .insert(path.into(), stats);
    }

    /// Sets fallback volume stats returned when no path-specific override exists.
    pub fn set_default_volume_stats(&self, stats: VolumeStats) {
        self.state
            .write()
            .expect("lock poisoned")
            .default_volume_stats = stats;
    }

    /// Returns how many times `read_dir` was invoked for `path`.
    #[must_use]
    pub fn read_dir_call_count(&self, path: impl AsRef<Path>) -> usize {
        self.state
            .read()
            .expect("lock poisoned")
            .read_dir_calls
            .get(path.as_ref())
            .copied()
            .unwrap_or(0)
    }
}

impl FsBackend for MockFs {
    fn read_dir(&self, path: &Path) -> Result<Vec<DirEntryMeta>, ScanError> {
        let mut st = self.state.write().expect("lock poisoned");
        *st.read_dir_calls.entry(path.to_path_buf()).or_insert(0) += 1;
        if let Some(err) = st.errors.get(path) {
            return Err(err.clone());
        }
        st.dirs
            .get(path)
            .cloned()
            .ok_or_else(|| ScanError::NotFound {
                path: path.to_path_buf(),
            })
    }

    fn stat_root(&self, path: &Path) -> Result<DirEntryMeta, ScanError> {
        let st = self.state.read().expect("lock poisoned");
        if let Some(root) = st.roots.get(path) {
            return Ok(root.clone());
        }
        if st.dirs.contains_key(path) {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.to_str().unwrap_or("/"));
            let mut meta = DirEntryMeta::dir(name, path.to_path_buf());
            meta.dev_id = st.default_dev_id;
            return Ok(meta);
        }
        Err(ScanError::NotFound {
            path: path.to_path_buf(),
        })
    }

    fn volume_stats(&self, path: &Path) -> Result<VolumeStats, ScanError> {
        let st = self.state.read().expect("lock poisoned");
        Ok(st
            .volume_stats
            .get(path)
            .copied()
            .unwrap_or(st.default_volume_stats))
    }

    fn is_virtual_fs_path(&self, path: &Path) -> bool {
        let st = self.state.read().expect("lock poisoned");
        st.virtual_paths.iter().any(|vp| path.starts_with(vp))
    }
}

/// Thread-safe mock implementing [`DeviceProbe`] for deterministic scheduler tests.
#[derive(Debug, Clone, Default)]
pub struct MockDeviceProbe {
    mappings: Arc<RwLock<HashMap<PathBuf, (DriveMediaType, String)>>>,
}

impl MockDeviceProbe {
    /// Creates an empty device probe mapping.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Maps `path` (and descendants matching prefix) to `(media_type, physical_disk_id)`.
    pub fn insert(
        &self,
        path: impl Into<PathBuf>,
        media_type: DriveMediaType,
        physical_disk_id: impl Into<String>,
    ) {
        self.mappings
            .write()
            .expect("lock poisoned")
            .insert(path.into(), (media_type, physical_disk_id.into()));
    }

    fn resolve(&self, path: &Path) -> Option<(DriveMediaType, String)> {
        let map = self.mappings.read().expect("lock poisoned");
        map.iter()
            .filter(|(prefix, _)| path.starts_with(prefix.as_path()))
            .max_by_key(|(prefix, _)| prefix.as_os_str().len())
            .map(|(_, val)| val.clone())
    }
}

impl DeviceProbe for MockDeviceProbe {
    fn probe_media_type(&self, path: &Path) -> DriveMediaType {
        self.resolve(path)
            .map_or(DriveMediaType::Unknown, |(kind, _)| kind)
    }

    fn physical_disk_id(&self, path: &Path) -> String {
        self.resolve(path)
            .map_or_else(|| "unknown".to_string(), |(_, id)| id)
    }
}


