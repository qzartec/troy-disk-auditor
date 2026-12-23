//! Pluggable [`StorageOpsBackend`] contract for cross-protocol Backup, Streaming ZIP64,
//! Move, Delete, 16 KiB Quick Preview, and host Reveal operations.
//!
//! Standalone `troy-app` uses [`LocalStorageOpsBackend`] (Local + SMB/UNC with zero extra
//! dependencies), while external host applications can inject protocol backends
//! for `SSH`, `SFTP`, `FTP/FTPS`, `S3`, and `SMB`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::backup::{query_available_space, BackupSourceItem};
use crate::deletion::{DeleteBatchReport, DeleteMode, DeletionService, OsTrashProvider};
use crate::integration::{FileManagerBridge, OsFileManagerBridge};
use crate::safety::{OsSystemPathsPolicy, SystemPathsPolicy};

/// Maximum byte prefix read by [`StorageOpsBackend::preview_head_16k`].
pub const PREVIEW_HEAD_BYTES: usize = 16 * 1024;

/// Verification metadata returned by [`StorageOpsBackend::verify_target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetVerification {
    pub exists: bool,
    pub size_bytes: u64,
    pub checksum_or_etag: Option<String>,
}

/// Outcome of attempting an endpoint-native copy or move without relaying bytes through the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerSideTransferOutcome {
    /// Transfer completed natively on the endpoint (e.g. S3 `CopyObject`, SSH `cp`/`mv`, SMB copychunk).
    Completed,
    /// Fast path unavailable or endpoints differ; caller falls back to streaming transfer.
    Unsupported,
}

/// Single file entry expanded from a [`BackupSourceItem`] by [`StorageOpsBackend::walk_source`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageWalkEntry {
    pub source_path: PathBuf,
    pub relative_path: PathBuf,
    pub size_bytes: u64,
    pub is_dir: bool,
}

/// Non-seeking write stream returned by [`StorageOpsBackend::create_write_stream`].
///
/// Supports explicit [`Self::commit`] (e.g. S3 `CompleteMultipartUpload` / atomic rename)
/// and [`Self::abort`] (e.g. S3 `AbortMultipartUpload` / delete partial target on error or cancel).
pub trait StorageWriteStream: Write + Send {
    /// Finalizes and commits the written object/file cleanly.
    fn commit(self: Box<Self>) -> io::Result<()>;

    /// Aborts and cleans up any partial upload/file on error or cancellation.
    fn abort(self: Box<Self>) -> io::Result<()>;
}

/// Local/UNC atomic-commit [`StorageWriteStream`] writing to a temporary `.part` sibling
/// and renaming into place on [`Self::commit`] (or deleting on [`Self::abort`]).
pub struct FileWriteStream {
    file: Option<File>,
    temp_path: PathBuf,
    final_path: PathBuf,
}

impl FileWriteStream {
    /// Creates a new local write stream targeting `final_path` via a sibling `.part` file.
    pub fn create(final_path: PathBuf) -> io::Result<Self> {
        if let Some(parent) = final_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let temp_path = {
            let mut os = final_path.as_os_str().to_os_string();
            os.push(".troy.part");
            PathBuf::from(os)
        };
        let file = File::create(&temp_path)?;
        Ok(Self {
            file: Some(file),
            temp_path,
            final_path,
        })
    }
}

impl Write for FileWriteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let f = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("write stream already finalized"))?;
        f.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(f) = self.file.as_mut() {
            f.flush()?;
        }
        Ok(())
    }
}

impl StorageWriteStream for FileWriteStream {
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        if let Some(mut f) = self.file.take() {
            f.flush()?;
        }
        if self.final_path.exists() {
            let _ = fs::remove_file(&self.final_path);
        }
        fs::rename(&self.temp_path, &self.final_path)
    }

    fn abort(mut self: Box<Self>) -> io::Result<()> {
        drop(self.file.take());
        let _ = fs::remove_file(&self.temp_path);
        Ok(())
    }
}

impl Drop for FileWriteStream {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.temp_path);
        }
    }
}

/// Pluggable storage operations backend executed by [`crate::TaskQueueManager`] and host UI.
pub trait StorageOpsBackend: Send + Sync {
    /// Human-readable short identifier for this backend (e.g. `"Local"`, `"SSH prod"`, `"S3 backups"`).
    fn backend_label(&self) -> &str;

    /// Queries available free space in bytes at `path`, returning `Ok(None)` when unknown/unlimited.
    fn probe_free_space(&self, path: &Path) -> io::Result<Option<u64>>;

    /// Opens a streaming reader for `path` (no `Seek` required).
    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>>;

    /// Opens a non-seeking write stream for `path` (supports direct streaming copy & ZIP64).
    fn create_write_stream(
        &self,
        path: &Path,
        expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>>;

    /// Recursively ensures directory/prefix `path` exists.
    fn mkdir_all(&self, path: &Path) -> io::Result<()>;

    /// Verifies that `path` exists after transfer and reports its final byte size (and optional ETag).
    fn verify_target(&self, path: &Path, expected_size: Option<u64>) -> io::Result<TargetVerification>;

    /// Attempts a native server-side copy or move without transferring bytes through the client.
    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome>;

    /// Deletes a batch of files/directories on this backend.
    fn delete_batch(&self, paths: &[(PathBuf, u64)], mode: DeleteMode) -> DeleteBatchReport;

    /// Reads at most the first 16 KiB of `path` for Quick Preview without downloading full remote files.
    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut reader = self.open_read(path)?;
        let mut buf = Vec::new();
        reader.by_ref().take(PREVIEW_HEAD_BYTES as u64).read_to_end(&mut buf)?;
        Ok(buf)
    }

    /// Reveals `path` inside the host UI (OS File Manager, SSH Explorer, File Manager, or S3 Browser).
    fn reveal_in_host(&self, path: &Path) -> Result<(), String>;

    /// Returns `Err(reason)` when `path` is a protected system/volume/share/bucket root.
    fn is_protected_path(&self, path: &Path) -> Result<(), String>;

    /// Expands a top-level [`BackupSourceItem`] into individual files to copy or archive.
    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        Ok(vec![StorageWalkEntry {
            source_path: source.path.clone(),
            relative_path: PathBuf::from(&source.name),
            size_bytes: source.allocated_bytes,
            is_dir: source.is_dir,
        }])
    }

    /// Best-effort cleanup of an incomplete target directory/file after cancellation.
    fn remove_target_cleanup(&self, path: &Path) -> io::Result<()> {
        let _ = self.delete_batch(&[(path.to_path_buf(), 0)], DeleteMode::Permanent);
        Ok(())
    }
}

/// Default local & SMB/UNC [`StorageOpsBackend`] backed by standard OS filesystem APIs.
pub struct LocalStorageOpsBackend {
    label: String,
    policy: OsSystemPathsPolicy,
}

impl Default for LocalStorageOpsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalStorageOpsBackend {
    /// Creates a new OS-backed local/UNC storage backend.
    #[must_use]
    pub fn new() -> Self {
        Self {
            label: "Local".to_string(),
            policy: OsSystemPathsPolicy::current(),
        }
    }
}

impl StorageOpsBackend for LocalStorageOpsBackend {
    fn backend_label(&self) -> &str {
        &self.label
    }

    fn probe_free_space(&self, path: &Path) -> io::Result<Option<u64>> {
        match query_available_space(path) {
            Ok(avail) => Ok(Some(avail)),
            Err(msg) => Err(io::Error::other(msg)),
        }
    }

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(File::open(path)?))
    }

    fn create_write_stream(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>> {
        Ok(Box::new(FileWriteStream::create(path.to_path_buf())?))
    }

    fn mkdir_all(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn verify_target(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<TargetVerification> {
        match fs::metadata(path) {
            Ok(meta) => Ok(TargetVerification {
                exists: true,
                size_bytes: meta.len(),
                checksum_or_etag: None,
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(TargetVerification {
                exists: false,
                size_bytes: 0,
                checksum_or_etag: None,
            }),
            Err(e) => Err(e),
        }
    }

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome> {
        if is_move {
            if let Some(parent) = dst.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            if fs::rename(src, dst).is_ok() {
                return Ok(ServerSideTransferOutcome::Completed);
            }
        }
        Ok(ServerSideTransferOutcome::Unsupported)
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], mode: DeleteMode) -> DeleteBatchReport {
        let svc = DeletionService::new();
        let trash = OsTrashProvider;
        svc.delete_paths(paths, mode, &self.policy, &trash)
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String> {
        OsFileManagerBridge.reveal_in_file_manager(path)
    }

    fn is_protected_path(&self, path: &Path) -> Result<(), String> {
        self.policy
            .check(path)
            .map_err(|r| r.description().to_string())
    }

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        if !source.is_dir {
            let size = fs::metadata(&source.path).map_or(source.allocated_bytes, |m| m.len());
            return Ok(vec![StorageWalkEntry {
                source_path: source.path.clone(),
                relative_path: PathBuf::from(&source.name),
                size_bytes: size,
                is_dir: false,
            }]);
        }
        let mut out = Vec::new();
        let mut stack = vec![(source.path.clone(), PathBuf::from(&source.name))];
        while let Some((cur_src, cur_rel)) = stack.pop() {
            for entry_res in fs::read_dir(&cur_src)? {
                let entry = entry_res?;
                let ft = entry.file_type()?;
                if ft.is_symlink() {
                    continue;
                }
                let child_src = entry.path();
                let child_rel = cur_rel.join(entry.file_name());
                if ft.is_dir() {
                    stack.push((child_src, child_rel));
                } else {
                    let size = entry.metadata().map_or(0, |m| m.len());
                    out.push(StorageWalkEntry {
                        source_path: child_src,
                        relative_path: child_rel,
                        size_bytes: size,
                        is_dir: false,
                    });
                }
            }
        }
        Ok(out)
    }
}

/// Thread-safe in-memory non-seeking [`StorageOpsBackend`] for fast, 20-thread-safe unit
/// and integration testing of cross-protocol backups, streaming ZIP64, server-side copy/move,
/// protected paths, and cancellation/error rollback.
#[derive(Debug, Default)]
struct MemoryStorageState {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    protected: BTreeSet<String>,
    free_space: Option<u64>,
    enable_server_side: bool,
    server_side_ops: usize,
    aborted_streams: usize,
    revealed_paths: Vec<PathBuf>,
    fail_read_paths: BTreeSet<String>,
}

fn normalize_mem_key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    s.trim_end_matches('/').to_string()
}

/// In-memory mock implementation of [`StorageOpsBackend`].
#[derive(Debug, Clone)]
pub struct MemoryStorageOpsBackend {
    label: String,
    state: Arc<Mutex<MemoryStorageState>>,
}

impl MemoryStorageOpsBackend {
    /// Creates a fresh empty in-memory storage backend with the given display `label`.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            state: Arc::new(Mutex::new(MemoryStorageState::default())),
        }
    }

    pub fn insert_file(&self, path: impl AsRef<Path>, data: impl Into<Vec<u8>>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.files.insert(normalize_mem_key(path.as_ref()), data.into());
    }

    #[must_use]
    pub fn read_file(&self, path: impl AsRef<Path>) -> Option<Vec<u8>> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .files
            .get(&normalize_mem_key(path.as_ref()))
            .cloned()
    }

    pub fn set_free_space(&self, bytes: Option<u64>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .free_space = bytes;
    }

    pub fn set_server_side_enabled(&self, enabled: bool) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .enable_server_side = enabled;
    }

    pub fn add_protected_path(&self, path: impl AsRef<Path>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .protected
            .insert(normalize_mem_key(path.as_ref()));
    }

    pub fn set_fail_read(&self, path: impl AsRef<Path>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fail_read_paths
            .insert(normalize_mem_key(path.as_ref()));
    }

    #[must_use]
    pub fn server_side_ops_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .server_side_ops
    }

    #[must_use]
    pub fn aborted_streams_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .aborted_streams
    }

    #[must_use]
    pub fn revealed_paths(&self) -> Vec<PathBuf> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revealed_paths
            .clone()
    }
}

struct MemoryWriteStream {
    key: String,
    buf: Vec<u8>,
    state: Arc<Mutex<MemoryStorageState>>,
    finalized: bool,
}

impl Write for MemoryWriteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl StorageWriteStream for MemoryWriteStream {
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        self.finalized = true;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.files.insert(self.key.clone(), std::mem::take(&mut self.buf));
        Ok(())
    }

    fn abort(mut self: Box<Self>) -> io::Result<()> {
        self.finalized = true;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.aborted_streams += 1;
        Ok(())
    }
}

impl Drop for MemoryWriteStream {
    fn drop(&mut self) {
        if !self.finalized {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.aborted_streams += 1;
        }
    }
}

impl StorageOpsBackend for MemoryStorageOpsBackend {
    fn backend_label(&self) -> &str {
        &self.label
    }

    fn probe_free_space(&self, _path: &Path) -> io::Result<Option<u64>> {
        Ok(self.state.lock().unwrap_or_else(|e| e.into_inner()).free_space)
    }

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        let key = normalize_mem_key(path);
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.fail_read_paths.contains(&key) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("injected read error for {key}"),
            ));
        }
        let data = st
            .files
            .get(&key)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("not found: {key}")))?;
        Ok(Box::new(io::Cursor::new(data)))
    }

    fn create_write_stream(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>> {
        Ok(Box::new(MemoryWriteStream {
            key: normalize_mem_key(path),
            buf: Vec::new(),
            state: Arc::clone(&self.state),
            finalized: false,
        }))
    }

    fn mkdir_all(&self, path: &Path) -> io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dirs.insert(normalize_mem_key(path));
        Ok(())
    }

    fn verify_target(
        &self,
        path: &Path,
        _expected_size: Option<u64>,
    ) -> io::Result<TargetVerification> {
        let key = normalize_mem_key(path);
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(data) = st.files.get(&key) {
            Ok(TargetVerification {
                exists: true,
                size_bytes: data.len() as u64,
                checksum_or_etag: Some(format!("{:08x}", crc32fast::hash(data))),
            })
        } else {
            Ok(TargetVerification {
                exists: false,
                size_bytes: 0,
                checksum_or_etag: None,
            })
        }
    }

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.enable_server_side {
            return Ok(ServerSideTransferOutcome::Unsupported);
        }
        let src_key = normalize_mem_key(src);
        let dst_key = normalize_mem_key(dst);
        let Some(data) = st.files.get(&src_key).cloned() else {
            return Ok(ServerSideTransferOutcome::Unsupported);
        };
        st.files.insert(dst_key, data);
        if is_move {
            st.files.remove(&src_key);
        }
        st.server_side_ops += 1;
        Ok(ServerSideTransferOutcome::Completed)
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], _mode: DeleteMode) -> DeleteBatchReport {
        let mut report = DeleteBatchReport::default();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for (path, bytes) in paths {
            let key = normalize_mem_key(path);
            if st.protected.contains(&key) {
                report.failed.push((path.clone(), "protected path".to_string()));
                continue;
            }
            let prefix = format!("{key}/");
            let removed_exact = st.files.remove(&key).is_some();
            let nested: Vec<String> = st
                .files
                .keys()
                .filter(|k| k.starts_with(&prefix))
                .cloned()
                .collect();
            for nk in &nested {
                st.files.remove(nk);
            }
            st.dirs.remove(&key);
            if removed_exact || !nested.is_empty() {
                report.succeeded.push(path.clone());
                report.total_freed_bytes = report.total_freed_bytes.saturating_add(*bytes);
            } else {
                report
                    .failed
                    .push((path.clone(), "path not found".to_string()));
            }
        }
        report
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revealed_paths
            .push(path.to_path_buf());
        Ok(())
    }

    fn is_protected_path(&self, path: &Path) -> Result<(), String> {
        let key = normalize_mem_key(path);
        if self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .protected
            .contains(&key)
        {
            Err(format!("Protected path: {key}"))
        } else {
            Ok(())
        }
    }

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        let root_key = normalize_mem_key(&source.path);
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !source.is_dir {
            let size = st
                .files
                .get(&root_key)
                .map_or(source.allocated_bytes, |v| v.len() as u64);
            return Ok(vec![StorageWalkEntry {
                source_path: source.path.clone(),
                relative_path: PathBuf::from(&source.name),
                size_bytes: size,
                is_dir: false,
            }]);
        }
        let prefix = format!("{root_key}/");
        let mut out = Vec::new();
        for (k, v) in &st.files {
            if let Some(tail) = k.strip_prefix(&prefix) {
                out.push(StorageWalkEntry {
                    source_path: PathBuf::from(k),
                    relative_path: PathBuf::from(&source.name).join(tail),
                    size_bytes: v.len() as u64,
                    is_dir: false,
                });
            }
        }
        Ok(out)
    }
}


