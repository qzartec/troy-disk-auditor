use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::atomic_tx::{AtomicCommitOptions, AtomicFileTransaction};
use crate::backup::{query_available_space, BackupSourceItem};
use crate::deletion::{
    is_reparse_or_symlink, DeleteBatchReport, DeleteMode, DeletionService, OsTrashProvider,
};
use crate::integration::{FileManagerBridge, OsFileManagerBridge};
use crate::safety::{OsSystemPathsPolicy, SystemPathsPolicy};

pub const PREVIEW_HEAD_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetVerification {
    pub exists: bool,
    pub size_bytes: u64,
    pub checksum_or_etag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerSideTransferOutcome {
    Completed,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageWalkEntry {
    pub source_path: PathBuf,
    pub relative_path: PathBuf,
    pub size_bytes: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetailedWalkReport {
    pub entries: Vec<StorageWalkEntry>,
    pub skipped_symlinks: Vec<PathBuf>,
}

pub trait StorageWriteStream: Write + Send {
    fn commit(self: Box<Self>) -> io::Result<()>;

    fn abort(self: Box<Self>) -> io::Result<()>;
}

pub struct FileWriteStream {
    tx: Option<AtomicFileTransaction>,
    read_back_verify: bool,
}

impl FileWriteStream {
    pub fn create(final_path: PathBuf) -> io::Result<Self> {
        let tx = AtomicFileTransaction::create(&final_path)?;
        Ok(Self {
            tx: Some(tx),
            read_back_verify: false,
        })
    }

    pub fn create_verified(final_path: PathBuf) -> io::Result<Self> {
        let tx = AtomicFileTransaction::create(&final_path)?;
        Ok(Self {
            tx: Some(tx),
            read_back_verify: true,
        })
    }
}

impl Write for FileWriteStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let tx = self
            .tx
            .as_mut()
            .ok_or_else(|| io::Error::other("write stream already finalized"))?;
        tx.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(tx) = self.tx.as_mut() {
            tx.flush()?;
        }
        Ok(())
    }
}

impl StorageWriteStream for FileWriteStream {
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        let tx = self
            .tx
            .take()
            .ok_or_else(|| io::Error::other("write stream already finalized"))?;
        let _receipt = tx.commit(AtomicCommitOptions {
            read_back_verify: self.read_back_verify,
            ..AtomicCommitOptions::default()
        })?;
        Ok(())
    }

    fn abort(mut self: Box<Self>) -> io::Result<()> {
        if let Some(tx) = self.tx.take() {
            tx.abort()?;
        }
        Ok(())
    }
}

#[must_use]
pub fn is_cloud_placeholder_metadata(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        let attrs = meta.file_attributes();
        (attrs
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
            != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

fn is_cross_device_error(err: &io::Error) -> bool {
    match err.raw_os_error() {
        #[cfg(windows)]
        Some(17) => true,
        #[cfg(unix)]
        Some(18) => true,
        _ => false,
    }
}

fn rename_no_replace(src: &Path, dst: &Path) -> io::Result<()> {
    if fs::symlink_metadata(dst).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("destination already exists: {}", dst.display()),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

        let src_w: Vec<u16> = src
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_w: Vec<u16> = dst
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), 0) };
        if ok != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(windows))]
    {
        fs::rename(src, dst)
    }
}

pub trait StorageOpsBackend: Send + Sync {
    fn backend_label(&self) -> &str;

    fn probe_free_space(&self, path: &Path) -> io::Result<Option<u64>>;

    fn open_read(&self, path: &Path) -> io::Result<Box<dyn Read + Send>>;

    fn create_write_stream(
        &self,
        path: &Path,
        expected_size: Option<u64>,
    ) -> io::Result<Box<dyn StorageWriteStream>>;

    fn mkdir_all(&self, path: &Path) -> io::Result<()>;

    fn verify_target(&self, path: &Path, expected_size: Option<u64>) -> io::Result<TargetVerification>;

    fn try_server_side_copy_or_move(
        &self,
        src: &Path,
        dst: &Path,
        is_move: bool,
    ) -> io::Result<ServerSideTransferOutcome>;

    fn delete_batch(&self, paths: &[(PathBuf, u64)], mode: DeleteMode) -> DeleteBatchReport;

    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut reader = self.open_read(path)?;
        let mut buf = Vec::new();
        reader.by_ref().take(PREVIEW_HEAD_BYTES as u64).read_to_end(&mut buf)?;
        Ok(buf)
    }

    fn reveal_in_host(&self, path: &Path) -> Result<(), String>;

    fn is_protected_path(&self, path: &Path) -> Result<(), String>;

    fn walk_source(&self, source: &BackupSourceItem) -> io::Result<Vec<StorageWalkEntry>> {
        Ok(vec![StorageWalkEntry {
            source_path: source.path.clone(),
            relative_path: PathBuf::from(&source.name),
            size_bytes: source.allocated_bytes,
            is_dir: source.is_dir,
        }])
    }

    fn remove_target_cleanup(&self, path: &Path) -> io::Result<()> {
        let report = self.delete_batch(&[(path.to_path_buf(), 0)], DeleteMode::Permanent);
        if let Some((_, msg)) = report.failed.into_iter().next() {
            Err(io::Error::other(msg))
        } else {
            Ok(())
        }
    }
}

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
    #[must_use]
    pub fn new() -> Self {
        Self {
            label: "Local".to_string(),
            policy: OsSystemPathsPolicy::current(),
        }
    }

    pub fn walk_source_detailed(&self, source: &BackupSourceItem) -> io::Result<DetailedWalkReport> {
        let mut report = DetailedWalkReport::default();
        let root_meta = fs::symlink_metadata(&source.path)?;
        if is_reparse_or_symlink(&root_meta) {
            report.skipped_symlinks.push(source.path.clone());
            return Ok(report);
        }
        if !source.is_dir || !root_meta.file_type().is_dir() {
            report.entries.push(StorageWalkEntry {
                source_path: source.path.clone(),
                relative_path: PathBuf::from(&source.name),
                size_bytes: root_meta.len(),
                is_dir: false,
            });
            return Ok(report);
        }

        let mut stack = vec![(source.path.clone(), PathBuf::from(&source.name))];
        while let Some((cur_src, cur_rel)) = stack.pop() {
            let mut has_children = false;
            for entry_res in fs::read_dir(&cur_src)? {
                let entry = entry_res?;
                let child_src = entry.path();
                let child_meta = fs::symlink_metadata(&child_src)?;
                if is_reparse_or_symlink(&child_meta) {
                    report.skipped_symlinks.push(child_src);
                    continue;
                }
                has_children = true;
                let child_rel = cur_rel.join(entry.file_name());
                if child_meta.file_type().is_dir() {
                    stack.push((child_src, child_rel));
                } else {
                    report.entries.push(StorageWalkEntry {
                        source_path: child_src,
                        relative_path: child_rel,
                        size_bytes: child_meta.len(),
                        is_dir: false,
                    });
                }
            }
            if !has_children {
                report.entries.push(StorageWalkEntry {
                    source_path: cur_src,
                    relative_path: cur_rel,
                    size_bytes: 0,
                    is_dir: true,
                });
            }
        }
        Ok(report)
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
        if !is_move {
            return Ok(ServerSideTransferOutcome::Unsupported);
        }
        if let Err(reason) = self.policy.check(src) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                reason.to_string(),
            ));
        }
        if let Err(reason) = self.policy.check(dst) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                reason.to_string(),
            ));
        }
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        match rename_no_replace(src, dst) {
            Ok(()) => Ok(ServerSideTransferOutcome::Completed),
            Err(e) if is_cross_device_error(&e) => Ok(ServerSideTransferOutcome::Unsupported),
            Err(e) => Err(e),
        }
    }

    fn delete_batch(&self, paths: &[(PathBuf, u64)], mode: DeleteMode) -> DeleteBatchReport {
        let svc = DeletionService::new();
        let trash = OsTrashProvider;
        svc.delete_paths(paths, mode, &self.policy, &trash)
    }

    fn preview_head_16k(&self, path: &Path) -> io::Result<Vec<u8>> {
        let sym_meta = fs::symlink_metadata(path)?;
        if is_cloud_placeholder_metadata(&sym_meta) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "cloud placeholder file not hydrated",
            ));
        }
        let target_meta = if sym_meta.file_type().is_symlink() {
            fs::metadata(path)?
        } else {
            sym_meta
        };
        if !target_meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "preview only supports regular files",
            ));
        }
        if is_cloud_placeholder_metadata(&target_meta) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "cloud placeholder file not hydrated",
            ));
        }
        let mut file = File::open(path)?;
        let mut buf = Vec::new();
        io::Read::by_ref(&mut file)
            .take(PREVIEW_HEAD_BYTES as u64)
            .read_to_end(&mut buf)?;
        Ok(buf)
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
        Ok(self.walk_source_detailed(source)?.entries)
    }
}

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

#[derive(Debug, Clone)]
pub struct MemoryStorageOpsBackend {
    label: String,
    state: Arc<Mutex<MemoryStorageState>>,
}

impl MemoryStorageOpsBackend {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, MemoryStorageState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            state: Arc::new(Mutex::new(MemoryStorageState::default())),
        }
    }

    pub fn insert_file(&self, path: impl AsRef<Path>, data: impl Into<Vec<u8>>) {
        let mut st = self.lock_state();
        st.files.insert(normalize_mem_key(path.as_ref()), data.into());
    }

    #[must_use]
    pub fn read_file(&self, path: impl AsRef<Path>) -> Option<Vec<u8>> {
        self.lock_state()
            .files
            .get(&normalize_mem_key(path.as_ref()))
            .cloned()
    }

    pub fn set_free_space(&self, bytes: Option<u64>) {
        self.lock_state().free_space = bytes;
    }

    pub fn set_server_side_enabled(&self, enabled: bool) {
        self.lock_state().enable_server_side = enabled;
    }

    pub fn add_protected_path(&self, path: impl AsRef<Path>) {
        self.lock_state()
            .protected
            .insert(normalize_mem_key(path.as_ref()));
    }

    pub fn set_fail_read(&self, path: impl AsRef<Path>) {
        self.lock_state()
            .fail_read_paths
            .insert(normalize_mem_key(path.as_ref()));
    }

    #[must_use]
    pub fn server_side_ops_count(&self) -> usize {
        self.lock_state().server_side_ops
    }

    #[must_use]
    pub fn aborted_streams_count(&self) -> usize {
        self.lock_state().aborted_streams
    }

    #[must_use]
    pub fn revealed_paths(&self) -> Vec<PathBuf> {
        self.lock_state().revealed_paths.clone()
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


