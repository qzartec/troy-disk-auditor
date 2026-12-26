use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crc32fast::Hasher as Crc32Hasher;
use serde::{Deserialize, Serialize};
use troy_model::diagnostics::{
    CleanupStatus, DataIntegrityGuarantee, ErrorSubsystem, FailureSide, OperationStage, RichError,
    RichErrorCode,
};
use troy_model::{CollectorEntry, DriveMediaType};
use troy_scanner::{DeviceProbe, OsDeviceProbe, ScanScheduler};

use crate::atomic_tx::{
    build_staging_filename, sync_parent_dir, to_extended_windows_path, AtomicCommitOptions,
    AtomicFileTransaction, TempFileCommitGuard,
};
use crate::deletion::{is_reparse_or_symlink, DeleteBatchReport, DeleteMode, TrashProvider};
use crate::janitor::{
    ActiveTransactionRecord, CrashRecoveryJanitor, StageManifest, StageManifestEntry,
    TransactionKind, STAGE_MANIFEST_FILENAME,
};
use crate::retry_engine::{
    classify_os_io_error, execute_with_retry, interruptible_wait, RetryProfile,
};
use crate::safety::SystemPathsPolicy;
use crate::storage_ops::{
    is_cloud_placeholder_metadata, ServerSideTransferOutcome, StorageOpsBackend,
};
use crate::zip_writer::{
    verify_zip_archive_structure, Sha256Hasher, StreamingZipWriter, ZipCompressionLevel,
    ZipEntryMetadata, ZipStreamWriter,
};

pub const MAX_NAMED_BACKUP_LEN_CHARS: usize = 100;
pub const MAX_CONCURRENT_ACTIVE_JOBS: usize = 4;
pub const MAX_CONCURRENT_PER_NETWORK_HOST: usize = 2;
pub const LARGE_FILE_RESUME_THRESHOLD: u64 = 16 * 1024 * 1024;
pub const BACKUP_MANIFEST_FILENAME: &str = "troy_backup_manifest.json";

const WAL_MAGIC: u32 = 0x5452_574C;
const WAL_RECORD_BYTES: usize = 32;
const MAX_TORN_READ_RETRIES: u8 = 2;
const ZIP_OVERHEAD_PER_FILE_BYTES: u64 = 256;
const ZIP_EOCD_OVERHEAD_BYTES: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BackupMode {
    #[default]
    Copy,
    Zip(ZipCompressionLevel),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRequest {
    pub destination_dir: PathBuf,
    pub target_name: String,
    pub mode: BackupMode,
    pub sources: Vec<BackupSourceItem>,
    #[serde(default)]
    pub delete_originals_after: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupOptions {
    #[serde(default)]
    pub hydrate_cloud_placeholders: bool,
    #[serde(default)]
    pub keep_generations: Option<u16>,
    #[serde(default)]
    pub read_back_verify: bool,
    #[serde(default = "default_true")]
    pub write_manifest: bool,
}

const fn default_true() -> bool {
    true
}

impl Default for BackupOptions {
    fn default() -> Self {
        Self {
            hydrate_cloud_placeholders: false,
            keep_generations: None,
            read_back_verify: false,
            write_manifest: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupSourceItem {
    pub path: PathBuf,
    pub name: String,
    pub allocated_bytes: u64,
    pub is_dir: bool,
}

impl From<&CollectorEntry> for BackupSourceItem {
    fn from(entry: &CollectorEntry) -> Self {
        Self {
            path: entry.path.clone(),
            name: entry.name.clone(),
            allocated_bytes: entry.allocated_bytes,
            is_dir: entry.is_dir,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BackupValidation {
    pub resolved_target_path: PathBuf,
    pub required_bytes: u64,
    pub available_bytes: Option<u64>,
    pub has_enough_space: bool,
    pub deficit_bytes: u64,
    pub error: Option<String>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupErrorDetail {
    pub path: PathBuf,
    pub os_code: Option<i32>,
    pub summary: String,
    pub remediation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedItemRecord {
    pub path: PathBuf,
    pub reason: String,
    pub stage: OperationStage,
    pub rich_error: Option<RichError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskStatus {
    Queued,
    Preparing,
    Running,
    Reconnecting {
        attempt: u8,
        max_attempts: u8,
        reason: String,
    },
    Paused,
    PausedWithError(BackupErrorDetail),
    Completed,
    CompletedWithSkipped {
        skipped: usize,
    },
    Failed(Box<RichError>),
    Cancelled,
}

impl TaskStatus {
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::CompletedWithSkipped { .. }
                | Self::Failed(_)
                | Self::Cancelled
        )
    }

    #[must_use]
    pub fn is_active_or_queued(&self) -> bool {
        !self.is_terminal()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskKindSummary {
    BackupCopy {
        target_path: PathBuf,
    },
    BackupZip {
        target_path: PathBuf,
        compression: ZipCompressionLevel,
    },
    Delete {
        item_count: usize,
    },
}

#[derive(Debug, Clone)]
pub struct TaskProgressSnapshot {
    pub id: u64,
    pub title: String,
    pub source_scope: Option<String>,
    pub kind: TaskKindSummary,
    pub status: TaskStatus,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub buffered_bytes: u64,
    pub ram_batch_active: bool,
    pub total_files: usize,
    pub completed_files: usize,
    pub skipped_files: usize,
    pub current_file_name: String,
    pub current_file_bytes: u64,
    pub current_file_total: u64,
    pub speed_bytes_per_sec: f64,
    pub eta_secs: Option<f64>,
}

impl TaskProgressSnapshot {
    #[must_use]
    pub fn overall_fraction(&self) -> f32 {
        if self.status == TaskStatus::Completed
            || matches!(self.status, TaskStatus::CompletedWithSkipped { .. })
        {
            return 1.0;
        }
        if self.total_bytes > 0 {
            (self.completed_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        } else if self.total_files > 0 {
            (self.completed_files as f64 / self.total_files as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    #[must_use]
    pub fn buffered_fraction(&self) -> f32 {
        if self.status == TaskStatus::Completed
            || matches!(self.status, TaskStatus::CompletedWithSkipped { .. })
        {
            return 1.0;
        }
        if self.total_bytes > 0 {
            let eff = self.buffered_bytes.max(self.completed_bytes);
            (eff as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        } else {
            self.overall_fraction()
        }
    }

    #[must_use]
    pub fn current_file_fraction(&self) -> f32 {
        if self.current_file_total > 0 {
            (self.current_file_bytes as f64 / self.current_file_total as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AggregateTaskProgress {
    pub active_count: usize,
    pub queued_count: usize,
    pub errored_count: usize,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub remaining_bytes: u64,
    pub speed_bytes_per_sec: f64,
    pub eta_secs: Option<f64>,
}

impl AggregateTaskProgress {
    #[must_use]
    pub fn overall_fraction(&self) -> f32 {
        if self.total_bytes > 0 {
            (self.completed_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TaskQueueSnapshot {
    pub tasks: Vec<TaskProgressSnapshot>,
    pub aggregate: AggregateTaskProgress,
}

impl TaskQueueSnapshot {
    #[must_use]
    pub fn has_any(&self) -> bool {
        !self.tasks.is_empty()
    }

    #[must_use]
    pub fn has_running(&self) -> bool {
        self.tasks.iter().any(|t| {
            matches!(
                t.status,
                TaskStatus::Queued
                    | TaskStatus::Preparing
                    | TaskStatus::Running
                    | TaskStatus::Reconnecting { .. }
            )
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileCheckpointState {
    Pending,
    Completed,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifestFile {
    pub source_path: PathBuf,
    pub relative_path: PathBuf,
    pub expected_bytes: u64,
    pub state: FileCheckpointState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupCheckpoint {
    pub job_id: u64,
    pub mode: BackupMode,
    pub destination_path: PathBuf,
    pub total_bytes: u64,
    pub files: Vec<BackupManifestFile>,
}

impl BackupCheckpoint {
    pub fn save_atomic(&self, path: &Path) -> io::Result<()> {
        let data = serde_json::to_vec(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut tx = AtomicFileTransaction::create(path)?;
        tx.write_all(&data)?;
        tx.commit(AtomicCommitOptions::default())?;
        Ok(())
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let data = fs::read(path)?;
        serde_json::from_slice(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifestEntry {
    pub relative_path: String,
    pub size_bytes: u64,
    pub modified_unix_secs: Option<i64>,
    pub crc32: u32,
    pub sha256_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSymlinkEntry {
    pub relative_path: String,
    pub link_target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifestDocument {
    pub version: u32,
    pub created_unix_ms: u64,
    pub mode: BackupMode,
    pub read_back_verified: bool,
    pub files: Vec<BackupManifestEntry>,
    pub empty_dirs: Vec<String>,
    pub symlinks: Vec<BackupSymlinkEntry>,
    pub skipped_items: Vec<SkippedItemRecord>,
    pub cloud_placeholders_skipped: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalRecord {
    pub file_idx: u32,
    pub state: u8,
    pub synced_offset: u64,
    pub crc32: u32,
    pub flags: u32,
}

impl WalRecord {
    pub const STATE_PENDING: u8 = 0;
    pub const STATE_IN_PROGRESS: u8 = 1;
    pub const STATE_COMPLETED: u8 = 2;
    pub const STATE_SKIPPED: u8 = 3;

    #[must_use]
    pub fn to_bytes(&self) -> [u8; WAL_RECORD_BYTES] {
        let mut buf = [0u8; WAL_RECORD_BYTES];
        buf[0..4].copy_from_slice(&WAL_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&self.file_idx.to_le_bytes());
        buf[8] = self.state;
        buf[12..20].copy_from_slice(&self.synced_offset.to_le_bytes());
        buf[20..24].copy_from_slice(&self.crc32.to_le_bytes());
        buf[24..28].copy_from_slice(&self.flags.to_le_bytes());
        let mut h = Crc32Hasher::new();
        h.update(&buf[0..28]);
        buf[28..32].copy_from_slice(&h.finalize().to_le_bytes());
        buf
    }

    #[must_use]
    pub fn from_bytes(buf: &[u8; WAL_RECORD_BYTES]) -> Option<Self> {
        let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if magic != WAL_MAGIC {
            return None;
        }
        let mut h = Crc32Hasher::new();
        h.update(&buf[0..28]);
        let stored_crc = u32::from_le_bytes([buf[28], buf[29], buf[30], buf[31]]);
        if h.finalize() != stored_crc {
            return None;
        }
        Some(Self {
            file_idx: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
            state: buf[8],
            synced_offset: u64::from_le_bytes([
                buf[12], buf[13], buf[14], buf[15], buf[16], buf[17], buf[18], buf[19],
            ]),
            crc32: u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]),
            flags: u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WalManifestLine {
    file_idx: u32,
    source_path: PathBuf,
    relative_path: PathBuf,
    expected_bytes: u64,
    modified_unix_secs: Option<i64>,
}

pub struct WalJournal {
    manifest_path: PathBuf,
    wal_path: PathBuf,
    wal_file: Option<File>,
    last_sync: Instant,
    dirty_since_sync: bool,
    keep_on_drop: bool,
}

impl WalJournal {
    pub fn create(
        checkpoint_dir: &Path,
        job_id: u64,
        files: &[DiscoveredFile],
    ) -> io::Result<Self> {
        fs::create_dir_all(checkpoint_dir)?;
        let manifest_path = checkpoint_dir.join(format!("backup-job-{job_id}.manifest.jsonl"));
        let wal_path = checkpoint_dir.join(format!("backup-job-{job_id}.wal.bin"));

        let mut tx = AtomicFileTransaction::create(&manifest_path)?;
        for (idx, f) in files.iter().enumerate() {
            let line = WalManifestLine {
                file_idx: idx as u32,
                source_path: f.source_path.clone(),
                relative_path: f.relative_path.clone(),
                expected_bytes: f.expected_bytes,
                modified_unix_secs: f.identity.modified_unix_secs,
            };
            let json = serde_json::to_string(&line)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            tx.write_all(json.as_bytes())?;
            tx.write_all(b"\n")?;
        }
        tx.commit(AtomicCommitOptions::default())?;

        let wal_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&wal_path)?;
        Ok(Self {
            manifest_path,
            wal_path,
            wal_file: Some(wal_file),
            last_sync: Instant::now(),
            dirty_since_sync: false,
            keep_on_drop: false,
        })
    }

    pub fn append(&mut self, record: WalRecord) -> io::Result<()> {
        if let Some(ref mut f) = self.wal_file {
            f.write_all(&record.to_bytes())?;
            self.dirty_since_sync = true;
            if self.last_sync.elapsed() >= Duration::from_secs(1) {
                f.sync_data()?;
                self.last_sync = Instant::now();
                self.dirty_since_sync = false;
            }
        }
        Ok(())
    }

    pub fn flush_sync(&mut self) -> io::Result<()> {
        if let Some(ref mut f) = self.wal_file {
            f.flush()?;
            if self.dirty_since_sync {
                f.sync_data()?;
                self.last_sync = Instant::now();
                self.dirty_since_sync = false;
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn load_wal_records(wal_path: &Path) -> HashMap<u32, WalRecord> {
        let mut map = HashMap::new();
        let Ok(bytes) = fs::read(wal_path) else {
            return map;
        };
        for chunk in bytes.as_chunks::<WAL_RECORD_BYTES>().0 {
            if let Some(rec) = WalRecord::from_bytes(chunk) {
                map.insert(rec.file_idx, rec);
            }
        }
        map
    }

    #[must_use]
    pub fn manifest_path(&self) -> &Path {
        &self.manifest_path
    }

    #[must_use]
    pub fn wal_path(&self) -> &Path {
        &self.wal_path
    }

    pub fn persist_for_resume(&mut self) {
        self.keep_on_drop = true;
    }

    pub fn cleanup(mut self) {
        self.keep_on_drop = false;
        drop(self.wal_file.take());
    }
}

impl Drop for WalJournal {
    fn drop(&mut self) {
        drop(self.wal_file.take());
        if !self.keep_on_drop {
            let _ = force_remove_file_with_retry(&self.manifest_path);
            let _ = force_remove_file_with_retry(&self.wal_path);
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn prepare_os_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        to_extended_windows_path(path)
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

pub fn query_available_space(path: &Path) -> Result<u64, String> {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    if !probe.exists() {
        return Err(format!(
            "Destination path does not exist: {}",
            path.display()
        ));
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

        let wide: Vec<u16> = probe
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free_avail = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_avail,
                &mut total,
                &mut total_free,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            return Err(format!(
                "Unable to check free space on {}: {err}",
                probe.display()
            ));
        }
        Ok(free_avail)
    }

    #[cfg(unix)]
    {
        let stat = rustix::fs::statvfs(&probe)
            .map_err(|e| format!("Unable to check free space on {}: {e}", probe.display()))?;
        Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
    }

    #[cfg(not(any(windows, unix)))]
    {
        Err("Free space check is not supported on this platform".to_string())
    }
}

#[must_use]
pub fn resolve_backup_target_path(req: &BackupRequest) -> PathBuf {
    resolve_backup_target_path_for_kind(req, troy_model::SourceKind::Folder)
}

#[must_use]
pub fn resolve_backup_target_path_for_kind(
    req: &BackupRequest,
    source_kind: troy_model::SourceKind,
) -> PathBuf {
    let clean_name = req.target_name.trim();
    let final_name = match req.mode {
        BackupMode::Copy => clean_name.to_string(),
        BackupMode::Zip(_) => {
            if clean_name.to_ascii_lowercase().ends_with(".zip") {
                clean_name.to_string()
            } else if clean_name.is_empty() {
                String::new()
            } else {
                format!("{clean_name}.zip")
            }
        }
    };
    troy_model::join_path_preserving_style(&req.destination_dir, &final_name, source_kind)
}

#[must_use]
pub fn compute_required_bytes_for_request(
    req: &BackupRequest,
    options: &BackupOptions,
    existing_target_bytes: u64,
) -> u64 {
    let mut base = 0u64;
    for src in &req.sources {
        let logical = if !src.is_dir {
            fs::symlink_metadata(&src.path).map_or(0, |m| m.len())
        } else {
            0
        };
        let eff = logical.max(src.allocated_bytes);
        base = base.saturating_add(eff);
    }
    let zip_overhead = match req.mode {
        BackupMode::Copy => 0,
        BackupMode::Zip(_) => {
            let count = (req.sources.len() as u64).max(1);
            count
                .saturating_mul(ZIP_OVERHEAD_PER_FILE_BYTES)
                .saturating_add(ZIP_EOCD_OVERHEAD_BYTES)
        }
    };
    let generation_extra = if options.keep_generations.is_some() {
        existing_target_bytes
    } else {
        0
    };
    base.saturating_add(zip_overhead)
        .saturating_add(generation_extra)
}

#[must_use]
pub fn validate_backup_request_with_disk_info(
    req: &BackupRequest,
    dest_is_dir: Option<bool>,
    available_bytes: Option<u64>,
    target_exists: bool,
) -> BackupValidation {
    validate_backup_request_with_endpoint_info(
        req,
        dest_is_dir,
        available_bytes,
        target_exists,
        true,
    )
}

#[must_use]
pub fn validate_backup_request_with_endpoint_info(
    req: &BackupRequest,
    dest_is_dir: Option<bool>,
    available_bytes: Option<u64>,
    target_exists: bool,
    same_endpoint: bool,
) -> BackupValidation {
    validate_backup_request_with_options(
        req,
        &BackupOptions::default(),
        dest_is_dir,
        available_bytes,
        target_exists,
        same_endpoint,
    )
}

#[must_use]
pub fn validate_backup_request_with_options(
    req: &BackupRequest,
    options: &BackupOptions,
    dest_is_dir: Option<bool>,
    available_bytes: Option<u64>,
    target_exists: bool,
    same_endpoint: bool,
) -> BackupValidation {
    let resolved_target_path = resolve_backup_target_path(req);
    let existing_target_bytes = if target_exists {
        fs::symlink_metadata(&resolved_target_path).map_or(0, |m| m.len())
    } else {
        0
    };
    let required_bytes = compute_required_bytes_for_request(req, options, existing_target_bytes);

    let clean_name = req.target_name.trim();
    let final_name = match req.mode {
        BackupMode::Copy => clean_name.to_string(),
        BackupMode::Zip(_) => {
            if clean_name.to_ascii_lowercase().ends_with(".zip") {
                clean_name.to_string()
            } else if clean_name.is_empty() {
                String::new()
            } else {
                format!("{clean_name}.zip")
            }
        }
    };

    let mut error = None;
    let mut warning = None;

    if req.sources.is_empty() {
        error = Some("No items staged for backup.".to_string());
    } else if req.destination_dir.as_os_str().is_empty() {
        error = Some("Please select a destination directory.".to_string());
    } else if dest_is_dir == Some(false) {
        error = Some(format!(
            "Destination directory does not exist: {}",
            req.destination_dir.display()
        ));
    } else if final_name.is_empty() {
        error = Some(match req.mode {
            BackupMode::Copy => "Please enter a destination folder name.".to_string(),
            BackupMode::Zip(_) => "Please enter an archive filename.".to_string(),
        });
    } else if has_invalid_filename_chars(&final_name) {
        error = Some(
            "Target name contains invalid characters or reserved OS device name.".to_string(),
        );
    } else if same_endpoint && is_target_inside_any_source(&resolved_target_path, &req.sources) {
        error = Some(
            "Destination cannot be inside one of the folders being backed up (would cause infinite recursion)."
                .to_string(),
        );
    }

    let (has_enough_space, deficit_bytes) = match available_bytes {
        Some(avail) => {
            if avail >= required_bytes {
                (true, 0)
            } else {
                (false, required_bytes.saturating_sub(avail))
            }
        }
        None => (false, 0),
    };

    if error.is_none() && dest_is_dir == Some(true) {
        match available_bytes {
            None if crate::network::extract_unc_share_root(&req.destination_dir).is_some() => {
                warning = Some(
                    "Free space could not be queried from this network share — backup will pause safely if disk space runs out."
                        .to_string(),
                );
            }
            None => {
                error = Some("Could not determine free space on the destination drive.".to_string());
            }
            Some(_) if !has_enough_space => match req.mode {
                BackupMode::Copy => {
                    error = Some(format!(
                        "Not enough free space on destination drive (short by {}). Free up space or choose another drive.",
                        troy_model::format_size(deficit_bytes, troy_model::SizeUnit::Si)
                    ));
                }
                BackupMode::Zip(ZipCompressionLevel::None) => {
                    error = Some(format!(
                        "Not enough free space for uncompressed ZIP (short by {}).",
                        troy_model::format_size(deficit_bytes, troy_model::SizeUnit::Si)
                    ));
                }
                BackupMode::Zip(_) => {
                    warning = Some(format!(
                        "Destination has less free space than the uncompressed source size (short by {}). Compressed ZIP may fit, or may pause if disk fills up.",
                        troy_model::format_size(deficit_bytes, troy_model::SizeUnit::Si)
                    ));
                }
            },
            _ => {}
        }
    }

    if error.is_none() && dest_is_dir == Some(true) && target_exists {
        let note = match req.mode {
            BackupMode::Copy => {
                "Target folder already exists — existing matching files will be verified/resumed, others copied."
            }
            BackupMode::Zip(_) => {
                "Target archive already exists — it will be replaced only after the new archive finishes safely."
            }
        };
        if warning.is_none() {
            warning = Some(note.to_string());
        }
    }

    BackupValidation {
        resolved_target_path,
        required_bytes,
        available_bytes,
        has_enough_space,
        deficit_bytes,
        error,
        warning,
    }
}

#[must_use]
pub fn validate_backup_request(req: &BackupRequest) -> BackupValidation {
    let resolved = resolve_backup_target_path(req);
    let dest_is_dir = if req.destination_dir.as_os_str().is_empty() {
        false
    } else {
        req.destination_dir.exists() && req.destination_dir.is_dir()
    };
    let available_bytes = if dest_is_dir {
        query_available_space(&req.destination_dir).ok()
    } else {
        None
    };
    let target_exists = dest_is_dir && resolved.exists();
    validate_backup_request_with_disk_info(req, Some(dest_is_dir), available_bytes, target_exists)
}

#[must_use]
pub fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn has_invalid_filename_chars(name: &str) -> bool {
    name == "."
        || name == ".."
        || name.ends_with('.')
        || name.ends_with(' ')
        || is_windows_reserved_device_name(name)
        || name
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control())
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(c) = fs::canonicalize(path) {
        return c;
    }
    let mut existing = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        if let Some(name) = existing.file_name() {
            tail.push(name.to_os_string());
        }
        if !existing.pop() {
            return path.to_path_buf();
        }
    }
    let mut base = fs::canonicalize(&existing).unwrap_or(existing);
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    base
}

fn is_target_inside_any_source(target: &Path, sources: &[BackupSourceItem]) -> bool {
    let canon_target = canonicalize_best_effort(target);
    for src in sources {
        if src.is_dir {
            if is_same_or_descendant(target, &src.path) {
                return true;
            }
            let canon_src = canonicalize_best_effort(&src.path);
            if is_same_or_descendant(&canon_target, &canon_src) {
                return true;
            }
        }
    }
    false
}

fn is_same_or_descendant(candidate: &Path, ancestor: &Path) -> bool {
    let mut anc = ancestor.components();
    let mut cand = candidate.components();
    loop {
        match (anc.next(), cand.next()) {
            (None, _) => return true,
            (Some(a), Some(c)) if components_eq(a, c) => continue,
            _ => return false,
        }
    }
}

fn components_eq(a: Component<'_>, b: Component<'_>) -> bool {
    #[cfg(windows)]
    {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn deduplicate_root_name(
    raw_name: &str,
    is_dir: bool,
    used_roots_lower: &mut HashMap<String, usize>,
) -> String {
    let mut clean = sanitize_backup_item_name(raw_name);
    if clean.is_empty() || is_windows_reserved_device_name(&clean) {
        clean = format!("_{clean}");
        if clean == "_" {
            clean = "item".to_string();
        }
    }
    let key = clean.to_lowercase();
    let count = used_roots_lower.entry(key).or_insert(0);
    *count += 1;
    if *count == 1 {
        return clean;
    }
    let n = *count;
    if !is_dir {
        if let Some(dot) = clean.rfind('.') {
            if dot > 0 && dot + 1 < clean.len() {
                let stem = &clean[..dot];
                let ext = &clean[dot + 1..];
                return format!("{stem}_{n}.{ext}");
            }
        }
    }
    format!("{clean}_{n}")
}

fn validate_relative_segments(rel: &Path) -> Result<Vec<String>, io::Error> {
    let raw = rel.to_string_lossy();
    let mut segments = Vec::new();
    for seg in raw.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Unsafe relative path segment rejected: {raw}"),
            ));
        }
        let b = seg.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Drive prefix rejected in relative path: {raw}"),
            ));
        }
        segments.push(seg.to_string());
    }
    if segments.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Relative path cannot be empty",
        ));
    }
    Ok(segments)
}

#[must_use]
pub fn is_transient_network_io_error(err: &io::Error) -> bool {
    let classified = classify_os_io_error(err, OperationStage::ReadSourceStream);
    classified.is_transient
}

#[must_use]
pub fn classify_io_error_rich(
    path: &Path,
    err: &io::Error,
    subsystem: ErrorSubsystem,
    stage: OperationStage,
    side: FailureSide,
) -> RichError {
    let classified = classify_os_io_error(err, stage);
    let effective_side = if classified.is_disk_full {
        FailureSide::Destination
    } else {
        side
    };
    let (summary_key, remediation_key) = match classified.code {
        RichErrorCode::SharingOrLockViolation => (
            "err.io.locked_or_sharing",
            "remediation.io.close_locking_app_and_retry",
        ),
        RichErrorCode::AccessDenied => (
            "err.io.access_denied",
            "remediation.io.check_permissions_or_elevate",
        ),
        RichErrorCode::DiskFullEnospc => (
            "err.io.disk_full",
            "remediation.io.free_destination_space_and_retry",
        ),
        RichErrorCode::TransientNetworkFailure | RichErrorCode::HostUnreachableTimeout => (
            "err.io.network_transient",
            "remediation.io.check_network_and_retry",
        ),
        RichErrorCode::DevicePhysicallyDisconnected => (
            "err.io.device_disconnected",
            "remediation.io.reconnect_drive_and_retry",
        ),
        RichErrorCode::ResourceNotFound => (
            "err.io.not_found",
            "remediation.io.verify_path_exists",
        ),
        _ => ("err.io.unclassified", "remediation.io.inspect_and_retry"),
    };

    let mut rich = RichError::new(
        classified.code,
        subsystem,
        stage,
        effective_side,
        summary_key,
        remediation_key,
    )
    .with_path(path)
    .with_technical_detail(err.to_string())
    .with_integrity(DataIntegrityGuarantee::all_intact())
    .with_cleanup(CleanupStatus::Clean)
    .with_timestamp_unix_ms(now_unix_ms());

    if let Some(pcode) = classified.platform_code {
        rich = rich.with_platform_code(pcode);
    }
    rich
}

#[must_use]
pub fn classify_io_error(path: &Path, err: &io::Error) -> BackupErrorDetail {
    let os_code = err.raw_os_error();
    let classified = classify_os_io_error(err, OperationStage::WriteStagingStream);
    let code_label = classified
        .platform_code
        .as_ref()
        .map_or_else(String::new, |p| format!(" ({p})"));

    let (summary, remediation) = match classified.code {
        RichErrorCode::SharingOrLockViolation => (
            format!("File is locked by another process{code_label}: {err}"),
            "Close the application that currently has this file open, then click Retry — or click Skip to continue with the remaining files.".to_string(),
        ),
        RichErrorCode::AccessDenied => (
            format!("Access denied{code_label}: {err}"),
            "Check file/folder permissions or run Troy Disk Auditor as Administrator, then click Retry — or click Skip to bypass this file.".to_string(),
        ),
        RichErrorCode::TransientNetworkFailure | RichErrorCode::HostUnreachableTimeout => (
            format!("Network share error{code_label}: {err}"),
            "Check your network/VPN connection and confirm the remote share is reachable, then click Retry to resume safely — or click Skip.".to_string(),
        ),
        RichErrorCode::DiskFullEnospc => (
            format!("Destination drive is full{code_label}: {err}"),
            "Free up space on the destination drive (already completed files are preserved), then click Retry to continue from where it stopped.".to_string(),
        ),
        RichErrorCode::ResourceNotFound => (
            format!("File or folder not found{code_label}: {err}"),
            "Make sure the file was not moved or the drive was not disconnected, then click Retry — or click Skip to continue.".to_string(),
        ),
        RichErrorCode::DevicePhysicallyDisconnected => (
            format!("Storage device disconnected{code_label}: {err}"),
            "Reconnect the drive and verify it is mounted, then click Retry — or click Cancel.".to_string(),
        ),
        _ => (
            format!("I/O error{code_label}: {err}"),
            "Check disk health, connection, and available space, then click Retry — or click Skip to bypass this file.".to_string(),
        ),
    };

    BackupErrorDetail {
        path: path.to_path_buf(),
        os_code,
        summary,
        remediation,
    }
}

fn sanitize_backup_item_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_sep = false;
    for ch in raw.trim().chars() {
        let invalid = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || ch.is_control();
        if invalid {
            if !out.is_empty() {
                pending_sep = true;
            }
        } else {
            if pending_sep {
                if !out.ends_with('_') && ch != '_' {
                    out.push('_');
                }
                pending_sep = false;
            }
            out.push(ch);
        }
    }
    let trimmed = out.trim_matches(|c: char| c.is_whitespace() || c == '.');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        String::new()
    } else {
        trimmed.to_string()
    }
}

fn source_base_name_for_backup(item: &BackupSourceItem) -> String {
    let primary = sanitize_backup_item_name(&item.name);
    if !primary.is_empty() {
        return primary;
    }
    let raw_path = item.path.to_string_lossy();
    let trimmed = raw_path.trim_end_matches(['/', '\\']);
    let leaf = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
    sanitize_backup_item_name(leaf)
}

fn format_backup_name_for_sources(
    mode: BackupMode,
    sources: &[BackupSourceItem],
    unix_secs: i64,
) -> String {
    let ts = troy_model::format_unix_timestamp(Some(unix_secs))
        .replace(' ', "_")
        .replace(':', "-");
    let suffix = match mode {
        BackupMode::Copy => "",
        BackupMode::Zip(_) => ".zip",
    };
    let fallback = format!("TroyBackup_{ts}{suffix}");
    if sources.is_empty() {
        return fallback;
    }
    let mut parts = Vec::with_capacity(sources.len());
    for src in sources {
        let clean = source_base_name_for_backup(src);
        if clean.is_empty() {
            return fallback;
        }
        parts.push(clean);
    }
    let prefix = parts.join(", ");
    let candidate = format!("{prefix}_TroyBackup_{ts}{suffix}");
    if candidate.chars().count() < MAX_NAMED_BACKUP_LEN_CHARS
        && !has_invalid_filename_chars(&candidate)
    {
        candidate
    } else {
        fallback
    }
}

#[must_use]
pub fn default_backup_name(mode: BackupMode) -> String {
    default_backup_name_for_sources(mode, &[])
}

#[must_use]
pub fn default_backup_name_for_sources(
    mode: BackupMode,
    sources: &[BackupSourceItem],
) -> String {
    let secs = now_unix_secs() as i64;
    format_backup_name_for_sources(mode, sources, secs)
}

#[must_use]
pub fn default_checkpoint_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local)
                .join("TroyDiskAuditor")
                .join("backup-jobs");
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("troy-disk-auditor")
                .join("backup-jobs");
        }
    }
    std::env::temp_dir()
        .join("TroyDiskAuditor")
        .join("backup-jobs")
}

const CTRL_RUN: u8 = 0;
const CTRL_PAUSE: u8 = 1;
const CTRL_RETRY: u8 = 2;
const CTRL_SKIP: u8 = 3;
const CTRL_CANCEL: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskControl {
    Run,
    Pause,
    Retry,
    Skip,
    Cancel,
}

impl TaskControl {
    const fn to_u8(self) -> u8 {
        match self {
            Self::Run => CTRL_RUN,
            Self::Pause => CTRL_PAUSE,
            Self::Retry => CTRL_RETRY,
            Self::Skip => CTRL_SKIP,
            Self::Cancel => CTRL_CANCEL,
        }
    }
}

enum QueuedJobPayload {
    Backup {
        req: BackupRequest,
        options: BackupOptions,
    },
    BackendBackup {
        req: BackupRequest,
        options: BackupOptions,
        source_backend: Arc<dyn StorageOpsBackend>,
        dest_backend: Arc<dyn StorageOpsBackend>,
    },
    Delete {
        items: Vec<(PathBuf, u64)>,
        mode: DeleteMode,
        policy: Arc<dyn SystemPathsPolicy>,
        trash: Arc<dyn TrashProvider>,
    },
    BackendDelete {
        items: Vec<(PathBuf, u64)>,
        mode: DeleteMode,
        backend: Arc<dyn StorageOpsBackend>,
    },
}

struct TaskRecord {
    snapshot: TaskProgressSnapshot,
    control: TaskControl,
    control_flag: Arc<AtomicU8>,
    payload: Option<QueuedJobPayload>,
    checkpoint_path: Option<PathBuf>,
    hdd_disks: Option<Vec<String>>,
    target_lock_key: Option<PathBuf>,
    network_host: Option<String>,
    skipped_items: Vec<SkippedItemRecord>,
    rich_error: Option<RichError>,
}

struct QueueInner {
    next_id: u64,
    tasks: Vec<TaskRecord>,
    pending_order: VecDeque<u64>,
    completed_deletes: Vec<DeleteBatchReport>,
    busy_hdd_disks: HashSet<String>,
    busy_targets: HashSet<PathBuf>,
    active_network_hosts: HashMap<String, usize>,
    active_job_count: usize,
    repaint_cb: Option<Arc<dyn Fn() + Send + Sync>>,
    janitor: Option<CrashRecoveryJanitor>,
    shutdown: bool,
}

fn fire_repaint(cb: Option<Arc<dyn Fn() + Send + Sync>>) {
    if let Some(f) = cb {
        f();
    }
}

pub struct TaskQueueManager {
    shared: Arc<(Mutex<QueueInner>, Condvar)>,
    shutdown_flag: Arc<AtomicBool>,
    has_completed_deletes: Arc<AtomicBool>,
    active_jobs: Arc<(Mutex<usize>, Condvar)>,
    job_handles: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
    checkpoint_dir: PathBuf,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl Default for TaskQueueManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskQueueManager {
    #[must_use]
    pub fn new() -> Self {
        Self::with_checkpoint_dir(default_checkpoint_dir())
    }

    #[must_use]
    pub fn with_checkpoint_dir(checkpoint_dir: PathBuf) -> Self {
        let shared = Arc::new((
            Mutex::new(QueueInner {
                next_id: 1,
                tasks: Vec::new(),
                pending_order: VecDeque::new(),
                completed_deletes: Vec::new(),
                busy_hdd_disks: HashSet::new(),
                busy_targets: HashSet::new(),
                active_network_hosts: HashMap::new(),
                active_job_count: 0,
                repaint_cb: None,
                janitor: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let has_completed_deletes = Arc::new(AtomicBool::new(false));
        let active_jobs = Arc::new((Mutex::new(0usize), Condvar::new()));
        let job_handles = Arc::new(Mutex::new(Vec::new()));

        let worker_shared = Arc::clone(&shared);
        let worker_shutdown = Arc::clone(&shutdown_flag);
        let worker_has_deletes = Arc::clone(&has_completed_deletes);
        let worker_active_jobs = Arc::clone(&active_jobs);
        let worker_job_handles = Arc::clone(&job_handles);
        let worker_cp_dir = checkpoint_dir.clone();
        let handle = thread::Builder::new()
            .name("troy-task-worker".to_string())
            .spawn(move || {
                worker_loop(
                    worker_shared,
                    worker_shutdown,
                    worker_has_deletes,
                    worker_active_jobs,
                    worker_job_handles,
                    worker_cp_dir,
                )
            })
            .ok();

        Self {
            shared,
            shutdown_flag,
            has_completed_deletes,
            active_jobs,
            job_handles,
            checkpoint_dir,
            worker: Mutex::new(handle),
        }
    }

    #[must_use]
    pub fn checkpoint_dir(&self) -> &Path {
        &self.checkpoint_dir
    }

    pub fn set_repaint_callback(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.repaint_cb = Some(cb);
    }

    pub fn set_janitor(&self, janitor: CrashRecoveryJanitor) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.janitor = Some(janitor);
    }

    pub fn enqueue_backup(&self, req: BackupRequest) -> u64 {
        self.enqueue_backup_with_options(req, BackupOptions::default())
    }

    pub fn enqueue_backup_with_options(&self, req: BackupRequest, options: BackupOptions) -> u64 {
        let target_path = resolve_backup_target_path(&req);
        let total_bytes: u64 = req
            .sources
            .iter()
            .map(|s| s.allocated_bytes)
            .fold(0u64, u64::saturating_add);
        let (title, kind) = match req.mode {
            BackupMode::Copy => (
                format!("Copy -> {}", target_path.display()),
                TaskKindSummary::BackupCopy {
                    target_path: target_path.clone(),
                },
            ),
            BackupMode::Zip(level) => (
                format!("ZIP ({}) -> {}", level.label(), target_path.display()),
                TaskKindSummary::BackupZip {
                    target_path: target_path.clone(),
                    compression: level,
                },
            ),
        };
        let target_lock_key = Some(normalize_target_lock_key(&target_path));
        let net_host = crate::network::extract_unc_share_root(&req.destination_dir)
            .and_then(|root| crate::network::extract_unc_host(&root));

        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id += 1;
        let cp_path = self.checkpoint_dir.join(format!("backup-job-{id}.json"));

        inner.tasks.push(TaskRecord {
            snapshot: TaskProgressSnapshot {
                id,
                title,
                source_scope: None,
                kind,
                status: TaskStatus::Queued,
                total_bytes,
                completed_bytes: 0,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: req.sources.len(),
                completed_files: 0,
                skipped_files: 0,
                current_file_name: "Preparing…".to_string(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            },
            control: TaskControl::Run,
            control_flag: Arc::new(AtomicU8::new(CTRL_RUN)),
            payload: Some(QueuedJobPayload::Backup { req, options }),
            checkpoint_path: Some(cp_path),
            hdd_disks: None,
            target_lock_key,
            network_host: net_host,
            skipped_items: Vec::new(),
            rich_error: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    pub fn enqueue_delete(
        &self,
        items: Vec<(PathBuf, u64)>,
        mode: DeleteMode,
        policy: Arc<dyn SystemPathsPolicy>,
        trash: Arc<dyn TrashProvider>,
    ) -> u64 {
        let total_bytes: u64 = items.iter().map(|(_, s)| *s).fold(0u64, u64::saturating_add);
        let item_count = items.len();
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id += 1;

        inner.tasks.push(TaskRecord {
            snapshot: TaskProgressSnapshot {
                id,
                title: format!("Delete ({item_count} item(s))"),
                source_scope: None,
                kind: TaskKindSummary::Delete { item_count },
                status: TaskStatus::Queued,
                total_bytes,
                completed_bytes: 0,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: item_count,
                completed_files: 0,
                skipped_files: 0,
                current_file_name: "Preparing…".to_string(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            },
            control: TaskControl::Run,
            control_flag: Arc::new(AtomicU8::new(CTRL_RUN)),
            payload: Some(QueuedJobPayload::Delete {
                items,
                mode,
                policy,
                trash,
            }),
            checkpoint_path: None,
            hdd_disks: None,
            target_lock_key: None,
            network_host: None,
            skipped_items: Vec::new(),
            rich_error: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    pub fn enqueue_backup_with_backend(
        &self,
        req: BackupRequest,
        source_scope: Option<String>,
        backend: Arc<dyn StorageOpsBackend>,
    ) -> u64 {
        self.enqueue_backup_with_backends(req, source_scope, Arc::clone(&backend), backend)
    }

    pub fn enqueue_backup_with_backends(
        &self,
        req: BackupRequest,
        source_scope: Option<String>,
        source_backend: Arc<dyn StorageOpsBackend>,
        dest_backend: Arc<dyn StorageOpsBackend>,
    ) -> u64 {
        self.enqueue_backup_with_backends_and_options(
            req,
            BackupOptions::default(),
            source_scope,
            source_backend,
            dest_backend,
        )
    }

    pub fn enqueue_backup_with_backends_and_options(
        &self,
        req: BackupRequest,
        options: BackupOptions,
        source_scope: Option<String>,
        source_backend: Arc<dyn StorageOpsBackend>,
        dest_backend: Arc<dyn StorageOpsBackend>,
    ) -> u64 {
        let target_path = resolve_backup_target_path(&req);
        let total_bytes: u64 = req
            .sources
            .iter()
            .map(|s| s.allocated_bytes)
            .fold(0u64, u64::saturating_add);
        let scope = source_scope
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let lbl = source_backend.backend_label().trim();
                (!lbl.is_empty()).then(|| lbl.to_string())
            });
        let (base_title, kind) = match req.mode {
            BackupMode::Copy => (
                format!("Copy -> {}", target_path.display()),
                TaskKindSummary::BackupCopy {
                    target_path: target_path.clone(),
                },
            ),
            BackupMode::Zip(level) => (
                format!("ZIP ({}) -> {}", level.label(), target_path.display()),
                TaskKindSummary::BackupZip {
                    target_path: target_path.clone(),
                    compression: level,
                },
            ),
        };
        let title = match &scope {
            Some(sc) => format!("[{sc}] {base_title}"),
            None => base_title,
        };
        let target_lock_key = Some(normalize_target_lock_key(&target_path));

        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id += 1;

        inner.tasks.push(TaskRecord {
            snapshot: TaskProgressSnapshot {
                id,
                title,
                source_scope: scope,
                kind,
                status: TaskStatus::Queued,
                total_bytes,
                completed_bytes: 0,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: req.sources.len(),
                completed_files: 0,
                skipped_files: 0,
                current_file_name: "Preparing…".to_string(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            },
            control: TaskControl::Run,
            control_flag: Arc::new(AtomicU8::new(CTRL_RUN)),
            payload: Some(QueuedJobPayload::BackendBackup {
                req,
                options,
                source_backend,
                dest_backend,
            }),
            checkpoint_path: None,
            hdd_disks: Some(Vec::new()),
            target_lock_key,
            network_host: None,
            skipped_items: Vec::new(),
            rich_error: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    pub fn enqueue_delete_with_backend(
        &self,
        items: Vec<(PathBuf, u64)>,
        mode: DeleteMode,
        source_scope: Option<String>,
        backend: Arc<dyn StorageOpsBackend>,
    ) -> u64 {
        let total_bytes: u64 = items.iter().map(|(_, s)| *s).fold(0u64, u64::saturating_add);
        let item_count = items.len();
        let scope = source_scope
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let lbl = backend.backend_label().trim();
                (!lbl.is_empty()).then(|| lbl.to_string())
            });
        let base_title = format!("Delete ({item_count} item(s))");
        let title = match &scope {
            Some(sc) => format!("[{sc}] {base_title}"),
            None => base_title,
        };

        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id += 1;

        inner.tasks.push(TaskRecord {
            snapshot: TaskProgressSnapshot {
                id,
                title,
                source_scope: scope,
                kind: TaskKindSummary::Delete { item_count },
                status: TaskStatus::Queued,
                total_bytes,
                completed_bytes: 0,
                buffered_bytes: 0,
                ram_batch_active: false,
                total_files: item_count,
                completed_files: 0,
                skipped_files: 0,
                current_file_name: "Preparing…".to_string(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_secs: None,
            },
            control: TaskControl::Run,
            control_flag: Arc::new(AtomicU8::new(CTRL_RUN)),
            payload: Some(QueuedJobPayload::BackendDelete {
                items,
                mode,
                backend,
            }),
            checkpoint_path: None,
            hdd_disks: Some(Vec::new()),
            target_lock_key: None,
            network_host: None,
            skipped_items: Vec::new(),
            rich_error: None,
        });
        inner.pending_order.push_back(id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        id
    }

    pub fn pause_task(&self, id: u64) {
        self.set_control(id, TaskControl::Pause);
    }

    pub fn resume_task(&self, id: u64) {
        self.set_control(id, TaskControl::Run);
    }

    pub fn retry_task(&self, id: u64) {
        self.set_control(id, TaskControl::Retry);
    }

    pub fn skip_failed_file(&self, id: u64) {
        self.set_control(id, TaskControl::Skip);
    }

    pub fn cancel_task(&self, id: u64) {
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut cp_to_clean = None;
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == id) {
            rec.control = TaskControl::Cancel;
            rec.control_flag.store(CTRL_CANCEL, Ordering::Release);
            if rec.snapshot.status == TaskStatus::Queued {
                rec.snapshot.status = TaskStatus::Cancelled;
                rec.snapshot.current_file_name = "Removed from queue".to_string();
                rec.payload = None;
                cp_to_clean = rec.checkpoint_path.clone();
            } else if !rec.snapshot.status.is_terminal() {
                rec.snapshot.current_file_name =
                    "Cancelling & cleaning up destination…".to_string();
                rec.snapshot.speed_bytes_per_sec = 0.0;
                rec.snapshot.eta_secs = None;
            }
        }
        inner.pending_order.retain(|&pid| pid != id);
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        cleanup_checkpoint_files(cp_to_clean.as_deref());
        fire_repaint(repaint);
    }

    #[must_use]
    pub fn pause_all_active(&self) -> Vec<u64> {
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut paused_ids = Vec::new();
        for rec in &mut inner.tasks {
            if rec.snapshot.status.is_active_or_queued()
                && rec.control != TaskControl::Pause
                && rec.control != TaskControl::Cancel
                && !matches!(rec.snapshot.status, TaskStatus::PausedWithError(_))
            {
                rec.control = TaskControl::Pause;
                rec.control_flag.store(CTRL_PAUSE, Ordering::Release);
                paused_ids.push(rec.snapshot.id);
            }
        }
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
        paused_ids
    }

    pub fn resume_tasks(&self, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        for rec in &mut inner.tasks {
            if ids.contains(&rec.snapshot.id)
                && rec.control == TaskControl::Pause
                && !matches!(rec.snapshot.status, TaskStatus::PausedWithError(_))
            {
                rec.control = TaskControl::Run;
                rec.control_flag.store(CTRL_RUN, Ordering::Release);
            }
        }
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
    }

    pub fn cancel_all_active(&self) {
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut cps_to_clean = Vec::new();
        for rec in &mut inner.tasks {
            if rec.snapshot.status.is_active_or_queued() {
                rec.control = TaskControl::Cancel;
                rec.control_flag.store(CTRL_CANCEL, Ordering::Release);
                if rec.snapshot.status == TaskStatus::Queued {
                    rec.snapshot.status = TaskStatus::Cancelled;
                    rec.snapshot.current_file_name = "Removed from queue".to_string();
                    rec.payload = None;
                    if let Some(ref cp) = rec.checkpoint_path {
                        cps_to_clean.push(cp.clone());
                    }
                } else {
                    rec.snapshot.current_file_name =
                        "Cancelling & cleaning up destination…".to_string();
                    rec.snapshot.speed_bytes_per_sec = 0.0;
                    rec.snapshot.eta_secs = None;
                }
            }
        }
        inner.pending_order.clear();
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        for cp in &cps_to_clean {
            cleanup_checkpoint_files(Some(cp));
        }
        fire_repaint(repaint);
    }

    pub fn dismiss_task(&self, id: u64) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .retain(|t| !(t.snapshot.id == id && t.snapshot.status.is_terminal()));
        let repaint = inner.repaint_cb.clone();
        drop(inner);
        fire_repaint(repaint);
    }

    pub fn dismiss_completed(&self) {
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.tasks.retain(|t| !t.snapshot.status.is_terminal());
        let repaint = inner.repaint_cb.clone();
        drop(inner);
        fire_repaint(repaint);
    }

    fn set_control(&self, id: u64, control: TaskControl) {
        let (lock, cv) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == id) {
            rec.control = control;
            rec.control_flag.store(control.to_u8(), Ordering::Release);
        }
        let repaint = inner.repaint_cb.clone();
        cv.notify_all();
        drop(inner);
        fire_repaint(repaint);
    }

    #[must_use]
    pub fn poll_completed_deletes(&self) -> Vec<DeleteBatchReport> {
        if !self.has_completed_deletes.load(Ordering::Acquire) {
            return Vec::new();
        }
        let (lock, _) = &*self.shared;
        let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.has_completed_deletes.store(false, Ordering::Release);
        std::mem::take(&mut inner.completed_deletes)
    }

    #[must_use]
    pub fn has_uncancelled_active_tasks(&self) -> bool {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .iter()
            .any(|t| t.snapshot.status.is_active_or_queued() && t.control != TaskControl::Cancel)
    }

    #[must_use]
    pub fn has_active_or_cleaning_up_tasks(&self) -> bool {
        let active_count = *self.active_jobs.0.lock().unwrap_or_else(|e| e.into_inner());
        if active_count > 0 {
            return true;
        }
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .iter()
            .any(|t| t.snapshot.status.is_active_or_queued())
    }

    #[must_use]
    pub fn task_skipped_items(&self, id: u64) -> Vec<SkippedItemRecord> {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .iter()
            .find(|t| t.snapshot.id == id)
            .map(|t| t.skipped_items.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn task_rich_error(&self, id: u64) -> Option<RichError> {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .tasks
            .iter()
            .find(|t| t.snapshot.id == id)
            .and_then(|t| t.rich_error.clone())
    }

    #[must_use]
    pub fn active_target_paths(&self) -> Vec<PathBuf> {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner.busy_targets.iter().cloned().collect()
    }

    #[must_use]
    pub fn snapshot(&self) -> TaskQueueSnapshot {
        let (lock, _) = &*self.shared;
        let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
        let tasks: Vec<TaskProgressSnapshot> =
            inner.tasks.iter().map(|t| t.snapshot.clone()).collect();

        let mut agg = AggregateTaskProgress::default();
        for t in &tasks {
            if t.status.is_active_or_queued() {
                agg.total_bytes = agg.total_bytes.saturating_add(t.total_bytes);
                agg.completed_bytes = agg.completed_bytes.saturating_add(t.completed_bytes);
                match &t.status {
                    TaskStatus::Queued => agg.queued_count += 1,
                    TaskStatus::PausedWithError(_) => agg.errored_count += 1,
                    TaskStatus::Preparing
                    | TaskStatus::Running
                    | TaskStatus::Reconnecting { .. }
                    | TaskStatus::Paused => {
                        agg.active_count += 1;
                        agg.speed_bytes_per_sec += t.speed_bytes_per_sec;
                    }
                    _ => {}
                }
            }
        }
        agg.remaining_bytes = agg.total_bytes.saturating_sub(agg.completed_bytes);
        if agg.speed_bytes_per_sec > 1.0 && agg.remaining_bytes > 0 {
            agg.eta_secs = Some(agg.remaining_bytes as f64 / agg.speed_bytes_per_sec);
        }

        TaskQueueSnapshot {
            tasks,
            aggregate: agg,
        }
    }

    pub fn shutdown_gracefully(&self) {
        self.shutdown_flag.store(true, Ordering::Release);
        {
            let (lock, cv) = &*self.shared;
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            inner.shutdown = true;
            for t in &mut inner.tasks {
                t.control = TaskControl::Cancel;
                t.control_flag.store(CTRL_CANCEL, Ordering::Release);
            }
            cv.notify_all();
        }
        let worker_handle = self
            .worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = worker_handle {
            let _ = h.join();
        }
        let handles: Vec<thread::JoinHandle<()>> = {
            let mut guard = self.job_handles.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for h in handles {
            let _ = h.join();
        }
    }
}

impl Drop for TaskQueueManager {
    fn drop(&mut self) {
        self.shutdown_gracefully();
    }
}

fn normalize_target_lock_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

fn collect_hdd_disks_with_probe(paths: &[PathBuf], probe: &dyn DeviceProbe) -> Vec<String> {
    let mut disks: Vec<String> = Vec::new();
    let mut seen_ancestors: HashSet<PathBuf> = HashSet::new();
    for p in paths {
        let anc = nearest_existing_ancestor(p);
        if !seen_ancestors.insert(anc.clone()) {
            continue;
        }
        let media = probe.probe_media_type(&anc);
        if ScanScheduler::is_sequential_media(media) {
            let disk_id = probe.physical_disk_id(&anc);
            if !disks.contains(&disk_id) {
                disks.push(disk_id);
            }
        }
    }
    disks.sort();
    disks
}

fn payload_probe_paths(payload: &QueuedJobPayload) -> Vec<PathBuf> {
    match payload {
        QueuedJobPayload::Backup { req, .. } => {
            let mut out = Vec::with_capacity(1 + req.sources.len().min(16));
            out.push(req.destination_dir.clone());
            for src in req.sources.iter().take(16) {
                out.push(src.path.clone());
            }
            out
        }
        QueuedJobPayload::Delete { items, .. } => items
            .iter()
            .take(16)
            .map(|(p, _)| p.parent().unwrap_or(p).to_path_buf())
            .collect(),
        QueuedJobPayload::BackendBackup { .. } | QueuedJobPayload::BackendDelete { .. } => {
            Vec::new()
        }
    }
}

fn find_next_runnable_pending(inner: &QueueInner) -> Option<usize> {
    for (idx, &task_id) in inner.pending_order.iter().enumerate() {
        let Some(rec) = inner.tasks.iter().find(|t| t.snapshot.id == task_id) else {
            return Some(idx);
        };
        if rec.control == TaskControl::Cancel {
            return Some(idx);
        }
        if inner.active_job_count >= MAX_CONCURRENT_ACTIVE_JOBS {
            return None;
        }
        let Some(ref disks) = rec.hdd_disks else {
            continue;
        };
        if !disks.iter().all(|d| !inner.busy_hdd_disks.contains(d)) {
            continue;
        }
        if let Some(ref tgt) = rec.target_lock_key {
            if inner.busy_targets.contains(tgt) {
                continue;
            }
        }
        if let Some(ref host) = rec.network_host {
            let cur = inner.active_network_hosts.get(host).copied().unwrap_or(0);
            if cur >= MAX_CONCURRENT_PER_NETWORK_HOST {
                continue;
            }
        }
        return Some(idx);
    }
    None
}

struct RunningSlotGuard {
    shared: Arc<(Mutex<QueueInner>, Condvar)>,
    hdd_disks: Vec<String>,
    target_lock_key: Option<PathBuf>,
    network_host: Option<String>,
    holds_hdd_slot: AtomicBool,
    holds_job_slot: AtomicBool,
}

impl RunningSlotGuard {
    fn new(
        shared: Arc<(Mutex<QueueInner>, Condvar)>,
        hdd_disks: Vec<String>,
        target_lock_key: Option<PathBuf>,
        network_host: Option<String>,
    ) -> Self {
        let holds_hdd = !hdd_disks.is_empty();
        Self {
            shared,
            hdd_disks,
            target_lock_key,
            network_host,
            holds_hdd_slot: AtomicBool::new(holds_hdd),
            holds_job_slot: AtomicBool::new(true),
        }
    }

    fn release_hdd_locked(&self, inner: &mut QueueInner) {
        if self.hdd_disks.is_empty() {
            return;
        }
        if self.holds_hdd_slot.swap(false, Ordering::AcqRel) {
            for d in &self.hdd_disks {
                inner.busy_hdd_disks.remove(d);
            }
            self.shared.1.notify_all();
        }
    }

    fn acquire_hdd_locked<'a>(
        &self,
        mut inner: std::sync::MutexGuard<'a, QueueInner>,
    ) -> std::sync::MutexGuard<'a, QueueInner> {
        if self.hdd_disks.is_empty() || self.holds_hdd_slot.load(Ordering::Acquire) {
            return inner;
        }
        while self
            .hdd_disks
            .iter()
            .any(|d| inner.busy_hdd_disks.contains(d))
            && !inner.shutdown
        {
            inner = self.shared.1.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
        if !inner.shutdown && !self.holds_hdd_slot.swap(true, Ordering::AcqRel) {
            for d in &self.hdd_disks {
                inner.busy_hdd_disks.insert(d.clone());
            }
        }
        inner
    }
}

impl Drop for RunningSlotGuard {
    fn drop(&mut self) {
        let mut inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if !self.hdd_disks.is_empty() && self.holds_hdd_slot.swap(false, Ordering::AcqRel) {
            for d in &self.hdd_disks {
                inner.busy_hdd_disks.remove(d);
            }
        }
        if self.holds_job_slot.swap(false, Ordering::AcqRel) {
            inner.active_job_count = inner.active_job_count.saturating_sub(1);
            if let Some(ref tgt) = self.target_lock_key {
                inner.busy_targets.remove(tgt);
            }
            if let Some(ref host) = self.network_host {
                if let Some(cnt) = inner.active_network_hosts.get_mut(host) {
                    *cnt = cnt.saturating_sub(1);
                    if *cnt == 0 {
                        inner.active_network_hosts.remove(host);
                    }
                }
            }
        }
        self.shared.1.notify_all();
    }
}

struct TaskCtx<'a> {
    shared: &'a (Mutex<QueueInner>, Condvar),
    shutdown: &'a AtomicBool,
    has_completed_deletes: &'a AtomicBool,
    task_id: u64,
    control: &'a AtomicU8,
    slot: &'a RunningSlotGuard,
    checkpoint_dir: &'a Path,
}

impl TaskCtx<'_> {
    fn update(&self, f: impl FnOnce(&mut TaskProgressSnapshot)) {
        update_task(self.shared, self.task_id, f);
    }

    fn is_cancelled(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
            || self.control.load(Ordering::Acquire) == CTRL_CANCEL
    }

    fn check_control(&self) -> Result<(), ()> {
        if !self.shutdown.load(Ordering::Relaxed)
            && self.control.load(Ordering::Acquire) == CTRL_RUN
        {
            return Ok(());
        }
        wait_if_paused_or_cancelled(self.shared, self.task_id, self.slot)
    }

    fn wait_error(&self, detail: BackupErrorDetail) -> ErrorDecision {
        wait_on_error(self.shared, self.task_id, detail, self.slot)
    }

    fn wait_retry_or_abort(&self, path: &Path, err: &io::Error) -> bool {
        matches!(self.wait_error(classify_io_error(path, err)), ErrorDecision::Retry)
    }

    fn record_io_skip(
        &self,
        path: &Path,
        err: &io::Error,
        subsystem: ErrorSubsystem,
        stage: OperationStage,
        side: FailureSide,
    ) -> SkippedItemRecord {
        let rich = classify_io_error_rich(path, err, subsystem, stage, side);
        let rec = SkippedItemRecord {
            path: path.to_path_buf(),
            reason: err.to_string(),
            stage,
            rich_error: Some(rich),
        };
        self.record_skipped(rec.clone());
        rec
    }

    fn record_skipped(&self, item: SkippedItemRecord) {
        let mut inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner
            .tasks
            .iter_mut()
            .find(|t| t.snapshot.id == self.task_id)
        {
            rec.skipped_items.push(item);
        }
    }

    fn fail_task(&self, rich: RichError) {
        let repaint = {
            let mut inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(rec) = inner
                .tasks
                .iter_mut()
                .find(|t| t.snapshot.id == self.task_id)
            {
                rec.rich_error = Some(rich.clone());
                rec.snapshot.status = TaskStatus::Failed(Box::new(rich.clone()));
                rec.snapshot.ram_batch_active = false;
                rec.snapshot.speed_bytes_per_sec = 0.0;
                rec.snapshot.eta_secs = None;
                rec.snapshot.current_file_name = format!("Failed: {}", rich.technical_detail);
            }
            inner.repaint_cb.clone()
        };
        fire_repaint(repaint);
    }

    fn push_completed_delete(&self, report: DeleteBatchReport) {
        let repaint = {
            let mut inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            inner.completed_deletes.push(report);
            self.has_completed_deletes.store(true, Ordering::Release);
            inner.repaint_cb.clone()
        };
        fire_repaint(repaint);
    }

    fn janitor(&self) -> Option<CrashRecoveryJanitor> {
        let inner = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
        inner.janitor.clone()
    }
}

struct ActiveJobGuard {
    counter: Arc<(Mutex<usize>, Condvar)>,
}

impl ActiveJobGuard {
    fn enter(counter: Arc<(Mutex<usize>, Condvar)>) -> Self {
        {
            let mut c = counter.0.lock().unwrap_or_else(|e| e.into_inner());
            *c += 1;
        }
        Self { counter }
    }
}

impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        let mut c = self.counter.0.lock().unwrap_or_else(|e| e.into_inner());
        *c = c.saturating_sub(1);
        if *c == 0 {
            self.counter.1.notify_all();
        }
    }
}

fn worker_loop(
    shared: Arc<(Mutex<QueueInner>, Condvar)>,
    shutdown_flag: Arc<AtomicBool>,
    has_completed_deletes: Arc<AtomicBool>,
    active_jobs: Arc<(Mutex<usize>, Condvar)>,
    job_handles: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
    checkpoint_dir: PathBuf,
) {
    let (lock, cv) = &*shared;
    loop {
        {
            let mut handles = job_handles.lock().unwrap_or_else(|e| e.into_inner());
            let mut remaining = Vec::with_capacity(handles.len());
            for h in handles.drain(..) {
                if h.is_finished() {
                    let _ = h.join();
                } else {
                    remaining.push(h);
                }
            }
            *handles = remaining;
        }

        let unprobed: Vec<(u64, Vec<PathBuf>)> = {
            let inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            if inner.shutdown {
                return;
            }
            inner
                .pending_order
                .iter()
                .filter_map(|&tid| {
                    let rec = inner.tasks.iter().find(|t| t.snapshot.id == tid)?;
                    if rec.hdd_disks.is_none() {
                        rec.payload.as_ref().map(|p| (tid, payload_probe_paths(p)))
                    } else {
                        None
                    }
                })
                .collect()
        };
        if !unprobed.is_empty() {
            let probe = OsDeviceProbe;
            let resolved: Vec<(u64, Vec<String>)> = unprobed
                .into_iter()
                .map(|(tid, paths)| (tid, collect_hdd_disks_with_probe(&paths, &probe)))
                .collect();
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            for (tid, disks) in resolved {
                if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == tid) {
                    rec.hdd_disks = Some(disks);
                }
            }
        }

        let (next_job, repaint) = {
            let mut inner = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if inner.shutdown {
                    return;
                }
                let has_unprobed = inner.pending_order.iter().any(|&tid| {
                    inner
                        .tasks
                        .iter()
                        .find(|t| t.snapshot.id == tid)
                        .is_some_and(|r| r.hdd_disks.is_none() && r.payload.is_some())
                });
                if has_unprobed {
                    break (None, None);
                }

                if let Some(runnable_idx) = find_next_runnable_pending(&inner) {
                    let Some(task_id) = inner.pending_order.remove(runnable_idx) else {
                        continue;
                    };
                    let Some(rec_idx) = inner.tasks.iter().position(|t| t.snapshot.id == task_id)
                    else {
                        continue;
                    };
                    if inner.tasks[rec_idx].control == TaskControl::Cancel {
                        inner.tasks[rec_idx].snapshot.status = TaskStatus::Cancelled;
                        inner.tasks[rec_idx].payload = None;
                        let cb = inner.repaint_cb.clone();
                        break (None, cb);
                    }
                    inner.tasks[rec_idx].snapshot.status = TaskStatus::Preparing;
                    let payload = inner.tasks[rec_idx].payload.take();
                    let cp_path = inner.tasks[rec_idx].checkpoint_path.clone();
                    let control_flag = Arc::clone(&inner.tasks[rec_idx].control_flag);
                    let hdd_disks = inner.tasks[rec_idx].hdd_disks.clone().unwrap_or_default();
                    let target_lock_key = inner.tasks[rec_idx].target_lock_key.clone();
                    let network_host = inner.tasks[rec_idx].network_host.clone();
                    let job = payload.map(|p| {
                        for d in &hdd_disks {
                            inner.busy_hdd_disks.insert(d.clone());
                        }
                        if let Some(ref tgt) = target_lock_key {
                            inner.busy_targets.insert(tgt.clone());
                        }
                        if let Some(ref host) = network_host {
                            *inner.active_network_hosts.entry(host.clone()).or_insert(0) += 1;
                        }
                        inner.active_job_count += 1;
                        (
                            task_id,
                            control_flag,
                            p,
                            cp_path,
                            hdd_disks,
                            target_lock_key,
                            network_host,
                        )
                    });
                    let cb = inner.repaint_cb.clone();
                    break (job, cb);
                }

                let mut updated_wait_msg = false;
                let pending_ids: Vec<u64> = inner.pending_order.iter().copied().collect();
                for tid in pending_ids {
                    if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == tid) {
                        if rec.snapshot.status == TaskStatus::Queued
                            && rec.snapshot.current_file_name == "Preparing…"
                        {
                            rec.snapshot.current_file_name =
                                "Queued (waiting for busy target or disk slot)…".to_string();
                            updated_wait_msg = true;
                        }
                    }
                }
                if updated_wait_msg {
                    let cb = inner.repaint_cb.clone();
                    drop(inner);
                    fire_repaint(cb);
                    inner = lock.lock().unwrap_or_else(|e| e.into_inner());
                    continue;
                }

                inner = cv.wait(inner).unwrap_or_else(|e| e.into_inner());
            }
        };
        fire_repaint(repaint);

        let Some((task_id, control_flag, payload, cp_path, hdd_disks, target_lock_key, net_host)) =
            next_job
        else {
            continue;
        };

        let slot =
            RunningSlotGuard::new(Arc::clone(&shared), hdd_disks, target_lock_key, net_host);
        let active_guard = ActiveJobGuard::enter(Arc::clone(&active_jobs));
        let job_shared = Arc::clone(&shared);
        let job_shutdown = Arc::clone(&shutdown_flag);
        let job_has_deletes = Arc::clone(&has_completed_deletes);
        let job_cp_dir = checkpoint_dir.clone();

        let spawn_res = thread::Builder::new()
            .name(format!("troy-task-{task_id}"))
            .spawn(move || {
                let _active_guard = active_guard;
                let _slot_guard = slot;
                let ctx = TaskCtx {
                    shared: &job_shared,
                    shutdown: &job_shutdown,
                    has_completed_deletes: &job_has_deletes,
                    task_id,
                    control: &control_flag,
                    slot: &_slot_guard,
                    checkpoint_dir: &job_cp_dir,
                };
                let panic_res = catch_unwind(AssertUnwindSafe(|| match payload {
                    QueuedJobPayload::Backup { req, options } => {
                        run_backup_job(&ctx, req, options, cp_path.as_deref());
                    }
                    QueuedJobPayload::BackendBackup {
                        req,
                        options,
                        source_backend,
                        dest_backend,
                    } => {
                        run_backend_backup_job(
                            &ctx,
                            req,
                            options,
                            source_backend,
                            dest_backend,
                        );
                    }
                    QueuedJobPayload::Delete {
                        items,
                        mode,
                        policy,
                        trash,
                    } => {
                        run_delete_job(&ctx, items, mode, policy.as_ref(), trash.as_ref());
                    }
                    QueuedJobPayload::BackendDelete {
                        items,
                        mode,
                        backend,
                    } => {
                        run_backend_delete_job(&ctx, items, mode, backend.as_ref());
                    }
                }));
                if let Err(panic_payload) = panic_res {
                    let msg = panic_payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_string())
                        .or_else(|| panic_payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "unknown worker panic".to_string());
                    let rich = RichError::new(
                        RichErrorCode::WorkerThreadPanicked,
                        ErrorSubsystem::BackupCopy,
                        OperationStage::WriteStagingStream,
                        FailureSide::InternalWorker,
                        "err.worker.panicked",
                        "remediation.worker.retry_or_report",
                    )
                    .with_technical_detail(msg)
                    .with_timestamp_unix_ms(now_unix_ms());
                    ctx.fail_task(rich);
                }
            });

        match spawn_res {
            Ok(handle) => {
                job_handles
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(handle);
            }
            Err(err) => record_spawn_failure(&shared, task_id, &err),
        }
    }
}

fn record_spawn_failure(
    shared: &(Mutex<QueueInner>, Condvar),
    task_id: u64,
    err: &io::Error,
) {
    let rich = RichError::new(
        RichErrorCode::WorkerThreadSpawnFailed,
        ErrorSubsystem::BackupCopy,
        OperationStage::PreflightValidation,
        FailureSide::InternalWorker,
        "err.worker.spawn_failed",
        "remediation.worker.free_resources_and_retry",
    )
    .with_technical_detail(err.to_string())
    .with_timestamp_unix_ms(now_unix_ms());
    let repaint = {
        let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) {
            rec.rich_error = Some(rich.clone());
            rec.snapshot.status = TaskStatus::Failed(Box::new(rich));
        }
        inner.repaint_cb.clone()
    };
    fire_repaint(repaint);
}

fn update_task(
    shared: &(Mutex<QueueInner>, Condvar),
    task_id: u64,
    f: impl FnOnce(&mut TaskProgressSnapshot),
) {
    let repaint = {
        let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) {
            f(&mut rec.snapshot);
        }
        inner.repaint_cb.clone()
    };
    fire_repaint(repaint);
}

fn wait_if_paused_or_cancelled(
    shared: &(Mutex<QueueInner>, Condvar),
    task_id: u64,
    slot: &RunningSlotGuard,
) -> Result<(), ()> {
    let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if inner.shutdown {
            return Err(());
        }
        let Some(rec_idx) = inner.tasks.iter().position(|t| t.snapshot.id == task_id) else {
            return Err(());
        };
        match inner.tasks[rec_idx].control {
            TaskControl::Cancel => {
                let rec = &mut inner.tasks[rec_idx];
                if matches!(rec.snapshot.status, TaskStatus::Paused) {
                    rec.snapshot.status = TaskStatus::Running;
                }
                rec.snapshot.current_file_name =
                    "Cancelling & cleaning up destination…".to_string();
                rec.snapshot.speed_bytes_per_sec = 0.0;
                rec.snapshot.eta_secs = None;
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                return Err(());
            }
            TaskControl::Pause => {
                inner.tasks[rec_idx].snapshot.status = TaskStatus::Paused;
                inner.tasks[rec_idx].snapshot.speed_bytes_per_sec = 0.0;
                inner.tasks[rec_idx].snapshot.eta_secs = None;
                slot.release_hdd_locked(&mut inner);
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
                if !inner.shutdown
                    && inner
                        .tasks
                        .iter()
                        .any(|t| t.snapshot.id == task_id && t.control == TaskControl::Pause)
                {
                    inner = shared.1.wait(inner).unwrap_or_else(|e| e.into_inner());
                }
            }
            TaskControl::Run | TaskControl::Retry | TaskControl::Skip => {
                inner = slot.acquire_hdd_locked(inner);
                if inner.shutdown {
                    return Err(());
                }
                let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) else {
                    return Err(());
                };
                if rec.control == TaskControl::Cancel || rec.control == TaskControl::Pause {
                    continue;
                }
                rec.control = TaskControl::Run;
                rec.control_flag.store(CTRL_RUN, Ordering::Release);
                if rec.snapshot.status == TaskStatus::Paused {
                    rec.snapshot.status = TaskStatus::Running;
                }
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                return Ok(());
            }
        }
    }
}

enum ErrorDecision {
    Retry,
    Skip,
    Cancel,
}

fn wait_on_error(
    shared: &(Mutex<QueueInner>, Condvar),
    task_id: u64,
    detail: BackupErrorDetail,
    slot: &RunningSlotGuard,
) -> ErrorDecision {
    {
        let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) {
            rec.snapshot.status = TaskStatus::PausedWithError(detail);
            rec.snapshot.speed_bytes_per_sec = 0.0;
            rec.snapshot.eta_secs = None;
            rec.control = TaskControl::Pause;
            rec.control_flag.store(CTRL_PAUSE, Ordering::Release);
        }
        slot.release_hdd_locked(&mut inner);
        let repaint = inner.repaint_cb.clone();
        drop(inner);
        fire_repaint(repaint);
    }
    let mut inner = shared.0.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if inner.shutdown {
            return ErrorDecision::Cancel;
        }
        let Some(ctrl) = inner
            .tasks
            .iter()
            .find(|t| t.snapshot.id == task_id)
            .map(|t| t.control)
        else {
            return ErrorDecision::Cancel;
        };
        match ctrl {
            TaskControl::Retry | TaskControl::Run | TaskControl::Skip => {
                let want_skip = ctrl == TaskControl::Skip;
                inner = slot.acquire_hdd_locked(inner);
                if inner.shutdown {
                    return ErrorDecision::Cancel;
                }
                let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) else {
                    return ErrorDecision::Cancel;
                };
                if rec.control == TaskControl::Cancel || rec.control == TaskControl::Pause {
                    continue;
                }
                rec.control = TaskControl::Run;
                rec.control_flag.store(CTRL_RUN, Ordering::Release);
                rec.snapshot.status = TaskStatus::Running;
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                return if want_skip {
                    ErrorDecision::Skip
                } else {
                    ErrorDecision::Retry
                };
            }
            TaskControl::Cancel => {
                if let Some(rec) = inner.tasks.iter_mut().find(|t| t.snapshot.id == task_id) {
                    rec.snapshot.status = TaskStatus::Running;
                    rec.snapshot.current_file_name =
                        "Cancelling & cleaning up destination…".to_string();
                    rec.snapshot.speed_bytes_per_sec = 0.0;
                    rec.snapshot.eta_secs = None;
                }
                let repaint = inner.repaint_cb.clone();
                drop(inner);
                fire_repaint(repaint);
                return ErrorDecision::Cancel;
            }
            TaskControl::Pause => {
                inner = shared.1.wait(inner).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

fn nearest_existing_ancestor(path: &Path) -> PathBuf {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    probe
}

fn dest_sync_interval_bytes(path: &Path) -> u64 {
    let probe_path = nearest_existing_ancestor(path);
    let media = OsDeviceProbe.probe_media_type(&probe_path);
    if media == DriveMediaType::Ssd {
        32 * 1024 * 1024
    } else {
        8 * 1024 * 1024
    }
}

fn clear_readonly_attribute(path: &Path) {
    let os_path = prepare_os_path(path);
    if let Ok(meta) = fs::symlink_metadata(&os_path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = meta.permissions().mode();
            if mode & 0o200 == 0 {
                let _ = fs::set_permissions(&os_path, fs::Permissions::from_mode(mode | 0o200));
            }
        }
        #[cfg(not(unix))]
        {
            #[allow(clippy::permissions_set_readonly_false)]
            {
                let mut perms = meta.permissions();
                if perms.readonly() {
                    perms.set_readonly(false);
                    let _ = fs::set_permissions(&os_path, perms);
                }
            }
        }
    }
}

fn force_remove_file_with_retry(path: &Path) -> Result<(), String> {
    let os_path = prepare_os_path(path);
    let never_cancel = AtomicBool::new(false);
    clear_readonly_attribute(&os_path);
    let outcome = execute_with_retry(
        OperationStage::UnlinkPermanent,
        RetryProfile::P2LocalLock,
        &never_cancel,
        None,
        |_| match fs::remove_file(&os_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => {
                clear_readonly_attribute(&os_path);
                Err(e)
            }
        },
    );
    outcome
        .result
        .map_err(|e| format!("failed to remove {}: {e}", path.display()))
}

fn force_remove_empty_dir_with_retry(dir: &Path) -> Result<(), String> {
    let os_dir = prepare_os_path(dir);
    let never_cancel = AtomicBool::new(false);
    clear_readonly_attribute(&os_dir);
    let outcome = execute_with_retry(
        OperationStage::UnlinkPermanent,
        RetryProfile::P2LocalLock,
        &never_cancel,
        None,
        |_| match fs::remove_dir(&os_dir) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
    );
    outcome
        .result
        .map_err(|e| format!("failed to remove directory {}: {e}", dir.display()))
}

fn collect_missing_ancestors(target: &Path) -> Vec<PathBuf> {
    let mut missing = Vec::new();
    let mut cur = target.to_path_buf();
    while !cur.as_os_str().is_empty() && !cur.exists() {
        missing.push(cur.clone());
        if !cur.pop() {
            break;
        }
    }
    missing
}

fn cleanup_empty_ancestors(ancestors: &[PathBuf]) {
    for dir in ancestors {
        if force_remove_empty_dir_with_retry(dir).is_err() {
            break;
        }
    }
}

fn cleanup_checkpoint_files(cp_path: Option<&Path>) {
    if let Some(cp) = cp_path {
        let _ = force_remove_file_with_retry(cp);
        let _ = force_remove_file_with_retry(&cp.with_extension("json.tmp"));
    }
}

fn open_source_sequential(path: &Path) -> io::Result<File> {
    let os_path = prepare_os_path(path);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
            .open(&os_path)
    }
    #[cfg(not(windows))]
    {
        File::open(&os_path)
    }
}

fn cooperative_io_retry<T>(
    ctx: &TaskCtx<'_>,
    stage: OperationStage,
    display_label: &str,
    mut op: impl FnMut(u8) -> io::Result<T>,
) -> Result<T, (io::Error, bool)> {
    let mut attempt = 0u8;
    loop {
        if ctx.check_control().is_err() {
            return Err((
                io::Error::new(io::ErrorKind::Interrupted, "cancelled"),
                true,
            ));
        }
        match op(attempt) {
            Ok(v) => return Ok(v),
            Err(err) => {
                let classified = classify_os_io_error(&err, stage);
                let max_attempts = classified.profile.max_attempts().min(4);
                if !classified.is_transient || attempt + 1 >= max_attempts {
                    return Err((err, false));
                }
                let delay_ms = classified.profile.compute_delay_ms(attempt, u64::from(attempt) + 1);
                attempt += 1;
                ctx.update(|s| {
                    s.status = TaskStatus::Reconnecting {
                        attempt,
                        max_attempts,
                        reason: format!("Retrying {display_label} ({attempt}/{max_attempts}): {err}"),
                    };
                    s.current_file_name =
                        format!("Reconnecting ({attempt}/{max_attempts}): {display_label}");
                });
                let cancel_flag = AtomicBool::new(false);
                if delay_ms > 0 {
                    let deadline = Instant::now() + Duration::from_millis(delay_ms);
                    while Instant::now() < deadline {
                        if ctx.is_cancelled() {
                            cancel_flag.store(true, Ordering::Release);
                            return Err((
                                io::Error::new(io::ErrorKind::Interrupted, "cancelled"),
                                true,
                            ));
                        }
                        let rem = deadline.saturating_duration_since(Instant::now());
                        let step = rem.min(Duration::from_millis(25));
                        if !interruptible_wait(step, &cancel_flag) {
                            return Err((io::Error::new(io::ErrorKind::Interrupted, "cancelled"), true));
                        }
                    }
                }
                ctx.update(|s| {
                    if matches!(s.status, TaskStatus::Reconnecting { .. }) {
                        s.status = TaskStatus::Running;
                    }
                });
            }
        }
    }
}

struct PacedFileWriter {
    file: File,
    buf: Vec<u8>,
    unsynced_bytes: u64,
    sync_interval: u64,
}

impl PacedFileWriter {
    const BUF_CAP: usize = 512 * 1024;

    fn new(file: File, sync_interval: u64) -> Self {
        Self {
            file,
            buf: Vec::with_capacity(Self::BUF_CAP),
            unsynced_bytes: 0,
            sync_interval,
        }
    }

    fn flush_buf(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            self.file.write_all(&self.buf)?;
            self.unsynced_bytes = self.unsynced_bytes.saturating_add(self.buf.len() as u64);
            self.buf.clear();
            self.maybe_sync()?;
        }
        Ok(())
    }

    fn maybe_sync(&mut self) -> io::Result<()> {
        if self.sync_interval > 0 && self.unsynced_bytes >= self.sync_interval {
            self.file.sync_data()?;
            self.unsynced_bytes = 0;
        }
        Ok(())
    }

    fn discard_and_truncate(&mut self, pos: u64) -> io::Result<()> {
        self.buf.clear();
        self.unsynced_bytes = 0;
        self.file.seek(SeekFrom::Start(pos))?;
        self.file.set_len(pos)?;
        Ok(())
    }

    fn sync_all_final(&mut self) -> io::Result<()> {
        self.flush_buf()?;
        self.file.flush()?;
        self.file.sync_all()?;
        self.unsynced_bytes = 0;
        Ok(())
    }
}

impl Write for PacedFileWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() >= Self::BUF_CAP {
            self.flush_buf()?;
            self.file.write_all(data)?;
            self.unsynced_bytes = self.unsynced_bytes.saturating_add(data.len() as u64);
            self.maybe_sync()?;
            return Ok(data.len());
        }
        if self.buf.len() + data.len() > Self::BUF_CAP {
            self.flush_buf()?;
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buf()
    }
}

impl Seek for PacedFileWriter {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.flush_buf()?;
        self.unsynced_bytes = 0;
        self.file.seek(pos)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct FileIdentitySnapshot {
    len: u64,
    modified_unix_secs: Option<i64>,
    modified_nanos: u32,
    unix_mode: Option<u32>,
    file_id: Option<(u64, u64)>,
}

fn system_time_to_unix_pair(t: SystemTime) -> (Option<i64>, u32) {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => (i64::try_from(d.as_secs()).ok(), d.subsec_nanos()),
        Err(e) => {
            let d = e.duration();
            let secs = i64::try_from(d.as_secs()).ok().map(|s| -s);
            (secs, d.subsec_nanos())
        }
    }
}

fn capture_file_identity(path: &Path) -> io::Result<(fs::Metadata, FileIdentitySnapshot)> {
    let os_path = prepare_os_path(path);
    let meta = fs::symlink_metadata(&os_path)?;
    let (modified_unix_secs, modified_nanos) = meta
        .modified()
        .ok()
        .map_or((None, 0), system_time_to_unix_pair);

    #[cfg(unix)]
    let (unix_mode, file_id) = {
        use std::os::unix::fs::MetadataExt;
        (Some(meta.mode()), Some((meta.dev(), meta.ino())))
    };

    #[cfg(windows)]
    let (unix_mode, file_id) = {
        let fid = query_windows_file_id(&os_path);
        (None, fid)
    };

    #[cfg(not(any(unix, windows)))]
    let (unix_mode, file_id) = (None, None);

    Ok((
        meta.clone(),
        FileIdentitySnapshot {
            len: meta.len(),
            modified_unix_secs,
            modified_nanos,
            unix_mode,
            file_id,
        },
    ))
}

#[cfg(windows)]
fn query_windows_file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };

    let file = File::open(path).ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) };
    if ok == 0 {
        return None;
    }
    let idx = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((u64::from(info.dwVolumeSerialNumber), idx))
}

fn identity_matches(before: &FileIdentitySnapshot, after: &FileIdentitySnapshot) -> bool {
    if before.len != after.len
        || before.modified_unix_secs != after.modified_unix_secs
        || before.modified_nanos != after.modified_nanos
    {
        return false;
    }
    if let (Some(a), Some(b)) = (before.file_id, after.file_id) {
        return a == b;
    }
    true
}

#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub source_path: PathBuf,
    pub relative_path: PathBuf,
    pub expected_bytes: u64,
    identity: FileIdentitySnapshot,
}

#[derive(Debug, Clone, Default)]
struct DiscoveryResult {
    files: Vec<DiscoveredFile>,
    empty_dirs: Vec<PathBuf>,
    symlinks: Vec<BackupSymlinkEntry>,
    source_dirs: Vec<PathBuf>,
    skipped_items: Vec<SkippedItemRecord>,
    cloud_placeholders_skipped: Vec<PathBuf>,
}

fn record_discovery_skip(
    ctx: &TaskCtx<'_>,
    result: &mut DiscoveryResult,
    path: PathBuf,
    reason: &str,
) {
    let rec = SkippedItemRecord {
        path,
        reason: reason.to_string(),
        stage: OperationStage::SourceDiscoveryWalk,
        rich_error: None,
    };
    ctx.record_skipped(rec.clone());
    result.skipped_items.push(rec);
}

#[allow(clippy::too_many_arguments)]
fn classify_discovered_entry(
    ctx: &TaskCtx<'_>,
    path: PathBuf,
    rel: PathBuf,
    meta: &fs::Metadata,
    identity: FileIdentitySnapshot,
    options: &BackupOptions,
    result: &mut DiscoveryResult,
    dir_queue: &mut VecDeque<(PathBuf, PathBuf)>,
) -> bool {
    if is_reparse_or_symlink(meta) {
        if let Ok(target) = fs::read_link(&path) {
            result.symlinks.push(BackupSymlinkEntry {
                relative_path: rel.to_string_lossy().replace('\\', "/"),
                link_target: target.to_string_lossy().into_owned(),
            });
        } else {
            record_discovery_skip(ctx, result, path, "unreadable symlink/reparse target");
        }
        return false;
    }

    if meta.is_dir() {
        result.source_dirs.push(path.clone());
        dir_queue.push_back((path, rel));
        return false;
    }

    if meta.is_file() {
        if !options.hydrate_cloud_placeholders && is_cloud_placeholder_metadata(meta) {
            result.cloud_placeholders_skipped.push(path.clone());
            record_discovery_skip(
                ctx,
                result,
                path,
                "cloud placeholder skipped (hydrate_cloud_placeholders=false)",
            );
            return false;
        }
        result.files.push(DiscoveredFile {
            source_path: path,
            relative_path: rel,
            expected_bytes: identity.len,
            identity,
        });
        return true;
    }

    record_discovery_skip(ctx, result, path, "special non-regular filesystem object skipped");
    false
}

fn expand_sources_to_manifest_detailed(
    ctx: &TaskCtx<'_>,
    sources: &[BackupSourceItem],
    options: &BackupOptions,
) -> Result<DiscoveryResult, ()> {
    let mut result = DiscoveryResult::default();
    let mut dir_queue: VecDeque<(PathBuf, PathBuf)> = VecDeque::new();
    let mut used_roots_lower: HashMap<String, usize> = HashMap::new();

    for src in sources {
        ctx.check_control()?;
        let raw_name = if src.name.is_empty() {
            src.path
                .file_name()
                .map_or_else(|| "item".to_string(), |s| s.to_string_lossy().into_owned())
        } else {
            src.name.clone()
        };
        let unique_root = deduplicate_root_name(&raw_name, src.is_dir, &mut used_roots_lower);

        let stat_res = loop {
            match cooperative_io_retry(
                ctx,
                OperationStage::SourceDiscoveryWalk,
                &unique_root,
                |_| capture_file_identity(&src.path),
            ) {
                Ok(v) => break Some(v),
                Err((_, true)) => return Err(()),
                Err((err, false)) => {
                    if !src.is_dir && err.kind() == io::ErrorKind::NotFound {
                        result.files.push(DiscoveredFile {
                            source_path: src.path.clone(),
                            relative_path: PathBuf::from(&unique_root),
                            expected_bytes: src.allocated_bytes,
                            identity: FileIdentitySnapshot::default(),
                        });
                        break None;
                    }
                    let detail = classify_io_error(&src.path, &err);
                    match ctx.wait_error(detail) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            let rec = ctx.record_io_skip(
                                &src.path,
                                &err,
                                ErrorSubsystem::BackupCopy,
                                OperationStage::SourceDiscoveryWalk,
                                FailureSide::Source,
                            );
                            result.skipped_items.push(rec);
                            break None;
                        }
                        ErrorDecision::Cancel => return Err(()),
                    }
                }
            }
        };

        let Some((meta, identity)) = stat_res else {
            continue;
        };

        classify_discovered_entry(
            ctx,
            src.path.clone(),
            PathBuf::from(&unique_root),
            &meta,
            identity,
            options,
            &mut result,
            &mut dir_queue,
        );
    }

    let mut discovered_count = result.files.len();
    let mut last_ui = Instant::now() - Duration::from_millis(100);

    while let Some((dir_path, rel_dir)) = dir_queue.pop_front() {
        ctx.check_control()?;
        let read_dir_res = loop {
            match cooperative_io_retry(
                ctx,
                OperationStage::SourceDiscoveryWalk,
                &rel_dir.to_string_lossy(),
                |_| fs::read_dir(prepare_os_path(&dir_path)),
            ) {
                Ok(rd) => break Some(rd),
                Err((_, true)) => return Err(()),
                Err((err, false)) => {
                    let detail = classify_io_error(&dir_path, &err);
                    match ctx.wait_error(detail) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            let rec = ctx.record_io_skip(&dir_path, &err, ErrorSubsystem::BackupCopy, OperationStage::SourceDiscoveryWalk, FailureSide::Source);
                            result.skipped_items.push(rec);
                            break None;
                        }
                        ErrorDecision::Cancel => return Err(()),
                    }
                }
            }
        };

        let Some(entries) = read_dir_res else {
            continue;
        };

        let mut had_child = false;
        for entry_res in entries {
            ctx.check_control()?;
            let entry = match entry_res {
                Ok(e) => e,
                Err(err) => {
                    let rec = ctx.record_io_skip(&dir_path, &err, ErrorSubsystem::BackupCopy, OperationStage::SourceDiscoveryWalk, FailureSide::Source);
                    result.skipped_items.push(rec);
                    continue;
                }
            };
            had_child = true;
            let child_path = entry.path();
            let child_rel = rel_dir.join(entry.file_name());
            let (meta, identity) = match capture_file_identity(&child_path) {
                Ok(v) => v,
                Err(err) => {
                    let rec = ctx.record_io_skip(&child_path, &err, ErrorSubsystem::BackupCopy, OperationStage::SourceDiscoveryWalk, FailureSide::Source);
                    result.skipped_items.push(rec);
                    continue;
                }
            };

            if classify_discovered_entry(
                ctx,
                child_path,
                child_rel,
                &meta,
                identity,
                options,
                &mut result,
                &mut dir_queue,
            ) {
                discovered_count += 1;
                if last_ui.elapsed() >= Duration::from_millis(60) {
                    ctx.update(|s| {
                        s.current_file_name =
                            format!("Scanning source files ({discovered_count})…");
                        s.total_files = discovered_count;
                    });
                    last_ui = Instant::now();
                }
            }
        }

        if !had_child {
            result.empty_dirs.push(rel_dir);
        }
    }

    Ok(result)
}

struct SpeedMeter {
    started: Instant,
    last_sample: Instant,
    pending_bytes: u64,
    window_bytes: u64,
    samples: VecDeque<(Instant, u64)>,
    smoothed_bps: f64,
}

impl SpeedMeter {
    fn new() -> Self {
        let now = Instant::now();
        let mut samples = VecDeque::with_capacity(24);
        samples.push_back((now, 0));
        Self {
            started: now,
            last_sample: now,
            pending_bytes: 0,
            window_bytes: 0,
            samples,
            smoothed_bps: 0.0,
        }
    }

    fn record(&mut self, bytes: u64) -> f64 {
        self.pending_bytes = self.pending_bytes.saturating_add(bytes);
        let now = Instant::now();
        if now.duration_since(self.last_sample) >= Duration::from_millis(80) {
            let chunk = self.pending_bytes;
            self.pending_bytes = 0;
            self.last_sample = now;
            self.window_bytes = self.window_bytes.saturating_add(chunk);
            self.samples.push_back((now, chunk));

            while self.samples.len() > 2 {
                if let Some(&(oldest_t, oldest_b)) = self.samples.front() {
                    if now.duration_since(oldest_t) > Duration::from_millis(1500) {
                        self.samples.pop_front();
                        self.window_bytes = self.window_bytes.saturating_sub(oldest_b);
                        continue;
                    }
                }
                break;
            }

            let anchor = self.samples.front().map_or(self.started, |(t, _)| *t);
            let span = now.duration_since(anchor).as_secs_f64().max(0.02);
            let window_bps = self.window_bytes as f64 / span;
            self.smoothed_bps = if self.smoothed_bps <= 1.0 {
                window_bps
            } else {
                self.smoothed_bps * 0.35 + window_bps * 0.65
            };
        } else if self.smoothed_bps <= 1.0 {
            let total_elapsed = now.duration_since(self.started).as_secs_f64().max(0.02);
            return (self.window_bytes.saturating_add(self.pending_bytes)) as f64 / total_elapsed;
        }
        self.smoothed_bps
    }
}

fn record_first_err(slot: &mut Option<String>, msg: String) {
    if slot.is_none() {
        *slot = Some(msg);
    }
}

struct CopyTransactionGuard {
    dest_root: PathBuf,
    prev_backup_dir: PathBuf,
    created_root: bool,
    created_ancestors: Vec<PathBuf>,
    created_subdirs: Vec<PathBuf>,
    created_files: Vec<PathBuf>,
    overwritten_files: Vec<(PathBuf, PathBuf)>,
    committed: bool,
}

impl CopyTransactionGuard {
    fn new(dest_root: PathBuf, task_id: u64) -> Self {
        let created_root = !dest_root.exists();
        let created_ancestors = if created_root {
            collect_missing_ancestors(&dest_root)
        } else {
            Vec::new()
        };
        let prev_backup_dir = dest_root.join(format!(
            ".troy_prev_backup_{}_{}",
            std::process::id(),
            task_id
        ));
        Self {
            dest_root,
            prev_backup_dir,
            created_root,
            created_ancestors,
            created_subdirs: Vec::new(),
            created_files: Vec::new(),
            overwritten_files: Vec::new(),
            committed: false,
        }
    }

    fn record_missing_subdirs(&mut self, parent: &Path) {
        if self.created_root {
            return;
        }
        let mut cur = parent.to_path_buf();
        while cur != self.dest_root && !cur.exists() {
            if !self.created_subdirs.contains(&cur) {
                self.created_subdirs.push(cur.clone());
            }
            if !cur.pop() {
                break;
            }
        }
    }

    fn backup_existing_before_overwrite(
        &mut self,
        dest_file: &Path,
        rel_path: &Path,
    ) -> io::Result<()> {
        if self.created_root || fs::symlink_metadata(prepare_os_path(dest_file)).is_err() {
            if !self.created_root && !self.created_files.contains(&dest_file.to_path_buf()) {
                self.created_files.push(dest_file.to_path_buf());
            }
            return Ok(());
        }
        if self
            .overwritten_files
            .iter()
            .any(|(orig, _)| orig == dest_file)
        {
            return Ok(());
        }
        let bak_dest = self.prev_backup_dir.join(rel_path);
        if let Some(parent) = bak_dest.parent() {
            fs::create_dir_all(prepare_os_path(parent))?;
        }
        fs::rename(prepare_os_path(dest_file), prepare_os_path(&bak_dest))?;
        self.overwritten_files
            .push((dest_file.to_path_buf(), bak_dest));
        Ok(())
    }

    fn cleanup_prev_backup_dir(&self) {
        if !self.prev_backup_dir.exists() {
            return;
        }
        let mut dirs = Vec::new();
        for (_, bak) in &self.overwritten_files {
            let _ = force_remove_file_with_retry(bak);
            let mut cur = bak.parent();
            while let Some(d) = cur {
                if d == self.prev_backup_dir {
                    break;
                }
                dirs.push(d.to_path_buf());
                cur = d.parent();
            }
        }
        dirs.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
        dirs.dedup();
        for d in dirs {
            let _ = force_remove_empty_dir_with_retry(&d);
        }
        let _ = force_remove_empty_dir_with_retry(&self.prev_backup_dir);
    }

    fn commit(&mut self) {
        self.committed = true;
        self.cleanup_prev_backup_dir();
    }

    fn rollback(&mut self) -> Result<(), String> {
        let mut first_err: Option<String> = None;
        let never_cancel = AtomicBool::new(false);

        for (orig, bak) in self.overwritten_files.iter().rev() {
            let os_bak = prepare_os_path(bak);
            let os_orig = prepare_os_path(orig);
            if fs::symlink_metadata(&os_bak).is_ok() {
                let _ = force_remove_file_with_retry(&os_orig);
                let outcome = execute_with_retry(
                    OperationStage::RollbackStagedOriginals,
                    RetryProfile::P2StageRollback,
                    &never_cancel,
                    None,
                    |_| fs::rename(&os_bak, &os_orig),
                );
                if let Err(e) = outcome.result {
                    record_first_err(&mut first_err, format!("restore {} failed: {e}", orig.display()));
                }
            }
        }

        self.cleanup_prev_backup_dir();

        if self.created_root {
            if self.dest_root.exists() {
                if let Err(e) = remove_created_tree_bottom_up(&self.dest_root) {
                    record_first_err(&mut first_err, e);
                }
            }
            if self.created_ancestors.len() > 1 {
                cleanup_empty_ancestors(&self.created_ancestors[1..]);
            }
        } else {
            for f in self.created_files.iter().rev() {
                if let Err(e) = force_remove_file_with_retry(f) {
                    record_first_err(&mut first_err, e);
                }
            }
            let mut subdirs = self.created_subdirs.clone();
            subdirs.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
            subdirs.dedup();
            for dir in subdirs {
                if dir != self.dest_root {
                    let _ = force_remove_empty_dir_with_retry(&dir);
                }
            }
        }

        self.committed = true;
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Drop for CopyTransactionGuard {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.rollback();
        }
    }
}

fn remove_created_tree_bottom_up(root: &Path) -> Result<(), String> {
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let os_cur = prepare_os_path(&cur);
        if let Ok(entries) = fs::read_dir(&os_cur) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Ok(meta) = fs::symlink_metadata(&p) {
                    if meta.is_dir() && !is_reparse_or_symlink(&meta) {
                        stack.push(p);
                    } else {
                        let _ = force_remove_file_with_retry(&p);
                    }
                }
            }
        }
        dirs.push(cur);
    }
    dirs.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
    let mut first_err = None;
    for d in dirs {
        if let Err(e) = force_remove_empty_dir_with_retry(&d) {
            record_first_err(&mut first_err, e);
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn apply_file_metadata(dest: &Path, identity: &FileIdentitySnapshot) {
    let os_dest = prepare_os_path(dest);
    if let Some(secs) = identity.modified_unix_secs {
        let st = if secs >= 0 {
            UNIX_EPOCH + Duration::new(secs as u64, identity.modified_nanos)
        } else {
            UNIX_EPOCH
        };
        if let Ok(f) = OpenOptions::new().write(true).open(&os_dest) {
            let _ = f.set_modified(st);
        }
    }
    #[cfg(unix)]
    if let Some(mode) = identity.unix_mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&os_dest, fs::Permissions::from_mode(mode));
    }
}

fn verify_file_readback(
    path: &Path,
    expected_bytes: u64,
    expected_crc32: u32,
    expected_sha256_hex: &str,
) -> io::Result<()> {
    let os_path = prepare_os_path(path);
    let mut f = File::open(&os_path)?;
    let mut crc = Crc32Hasher::new();
    let mut sha = Sha256Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    let got_crc = crc.finalize();
    let got_sha = sha.finalize_hex();
    if total != expected_bytes || got_crc != expected_crc32 || got_sha != expected_sha256_hex {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "read-back verification mismatch for {}: bytes={total}/{expected_bytes}, crc={got_crc:08x}/{expected_crc32:08x}",
                path.display()
            ),
        ));
    }
    Ok(())
}

fn compute_file_crc32_and_len(path: &Path) -> io::Result<(u64, u32)> {
    let mut f = File::open(prepare_os_path(path))?;
    let mut crc = Crc32Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        crc.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, crc.finalize()))
}

struct CopyFileOutput {
    bytes_written: u64,
    crc32: u32,
    sha256_hex: String,
    modified_during_read: bool,
    final_identity: FileIdentitySnapshot,
}

#[allow(clippy::too_many_arguments)]
fn copy_single_file_transactional(
    ctx: &TaskCtx<'_>,
    file_idx: u32,
    item: &DiscoveredFile,
    dest_file: &Path,
    read_back_verify: bool,
    sync_interval: u64,
    wal: &mut Option<WalJournal>,
    on_progress: &mut dyn FnMut(u64) -> io::Result<()>,
) -> Result<CopyFileOutput, (PathBuf, FailureSide, io::Error)> {
    copy_single_file_transactional_with_threshold(
        ctx,
        file_idx,
        item,
        dest_file,
        read_back_verify,
        sync_interval,
        LARGE_FILE_RESUME_THRESHOLD,
        wal,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn copy_single_file_transactional_with_threshold(
    ctx: &TaskCtx<'_>,
    file_idx: u32,
    item: &DiscoveredFile,
    dest_file: &Path,
    read_back_verify: bool,
    sync_interval: u64,
    resume_threshold: u64,
    wal: &mut Option<WalJournal>,
    on_progress: &mut dyn FnMut(u64) -> io::Result<()>,
) -> Result<CopyFileOutput, (PathBuf, FailureSide, io::Error)> {
    let mut torn_attempts = 0u8;
    let mut modified_during_read = false;

    loop {
        let before_id = capture_file_identity(&item.source_path)
            .map(|(_, id)| id)
            .unwrap_or(item.identity);

        let mut reader = open_source_sequential(&item.source_path)
            .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;

        let parent = dest_file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(prepare_os_path(parent))
            .map_err(|e| (parent.to_path_buf(), FailureSide::Destination, e))?;

        let resume_part = if before_id.len >= resume_threshold {
            Some(part_file_path_for_task(dest_file, ctx.task_id))
        } else {
            None
        };

        let mut crc = Crc32Hasher::new();
        let mut sha = Sha256Hasher::new();
        let mut bytes_written = 0u64;

        let temp_path_used = if let Some(ref part_path) = resume_part {
            let os_part = prepare_os_path(part_path);
            let existing_len = fs::symlink_metadata(&os_part).map_or(0, |m| m.len());
            let mut resume_offset = 0u64;
            if existing_len > 0 && existing_len <= before_id.len {
                let mut existing_file = File::open(&os_part)
                    .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
                let mut buf = [0u8; 64 * 1024];
                loop {
                    let n = existing_file
                        .read(&mut buf)
                        .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
                    if n == 0 {
                        break;
                    }
                    crc.update(&buf[..n]);
                    sha.update(&buf[..n]);
                    resume_offset = resume_offset.saturating_add(n as u64);
                }
                reader
                    .seek(SeekFrom::Start(resume_offset))
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
                bytes_written = resume_offset;
                on_progress(resume_offset)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
            }
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&os_part)
                .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
            file.seek(SeekFrom::Start(resume_offset))
                .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
            file.set_len(resume_offset)
                .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;

            let mut writer = PacedFileWriter::new(file, sync_interval);
            let mut buf = vec![0u8; 256 * 1024];
            let mut next_wal_mark = bytes_written.saturating_add(resume_threshold);
            loop {
                let n = reader
                    .read(&mut buf)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
                if n == 0 {
                    break;
                }
                writer
                    .write_all(&buf[..n])
                    .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
                crc.update(&buf[..n]);
                sha.update(&buf[..n]);
                bytes_written = bytes_written.saturating_add(n as u64);
                on_progress(n as u64)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
                if bytes_written >= next_wal_mark {
                    writer
                        .sync_all_final()
                        .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
                    if let Some(ref mut wj) = wal {
                        let _ = wj.append(WalRecord {
                            file_idx,
                            state: WalRecord::STATE_IN_PROGRESS,
                            synced_offset: bytes_written,
                            crc32: crc.clone().finalize(),
                            flags: 0,
                        });
                    }
                    next_wal_mark = bytes_written.saturating_add(resume_threshold);
                }
            }
            writer
                .sync_all_final()
                .map_err(|e| (part_path.clone(), FailureSide::Destination, e))?;
            drop(writer);
            part_path.clone()
        } else {
            let mut tx = AtomicFileTransaction::create(dest_file)
                .map_err(|e| (dest_file.to_path_buf(), FailureSide::Destination, e))?;
            let mut buf = vec![0u8; 128 * 1024];
            loop {
                let n = reader
                    .read(&mut buf)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
                if n == 0 {
                    break;
                }
                tx.write_all(&buf[..n])
                    .map_err(|e| (dest_file.to_path_buf(), FailureSide::Destination, e))?;
                crc.update(&buf[..n]);
                sha.update(&buf[..n]);
                bytes_written = bytes_written.saturating_add(n as u64);
                on_progress(n as u64)
                    .map_err(|e| (item.source_path.clone(), FailureSide::Source, e))?;
            }
            let receipt = tx
                .commit(AtomicCommitOptions {
                    read_back_verify,
                    retry_profile: RetryProfile::P2LocalLock,
                    cancel: None,
                })
                .map_err(|e| (dest_file.to_path_buf(), FailureSide::Destination, e))?;
            apply_file_metadata(dest_file, &before_id);

            let after_id = capture_file_identity(&item.source_path)
                .map(|(_, id)| id)
                .unwrap_or(before_id);
            if !identity_matches(&before_id, &after_id) {
                if torn_attempts < MAX_TORN_READ_RETRIES {
                    torn_attempts += 1;
                    continue;
                }
                modified_during_read = true;
            }
            return Ok(CopyFileOutput {
                bytes_written: receipt.bytes_written,
                crc32: receipt.crc32,
                sha256_hex: receipt.sha256_hex,
                modified_during_read,
                final_identity: after_id,
            });
        };

        let expected_crc = crc.finalize();
        let expected_sha = sha.finalize_hex();
        if read_back_verify {
            verify_file_readback(&temp_path_used, bytes_written, expected_crc, &expected_sha)
                .map_err(|e| (temp_path_used.clone(), FailureSide::Destination, e))?;
        }
        three_phase_swap_file(&temp_path_used, dest_file)
            .map_err(|e| (dest_file.to_path_buf(), FailureSide::Destination, e))?;
        apply_file_metadata(dest_file, &before_id);

        let after_id = capture_file_identity(&item.source_path)
            .map(|(_, id)| id)
            .unwrap_or(before_id);
        if !identity_matches(&before_id, &after_id) {
            if torn_attempts < MAX_TORN_READ_RETRIES {
                torn_attempts += 1;
                continue;
            }
            modified_during_read = true;
        }

        return Ok(CopyFileOutput {
            bytes_written,
            crc32: expected_crc,
            sha256_hex: expected_sha,
            modified_during_read,
            final_identity: after_id,
        });
    }
}

fn three_phase_swap_file(part_path: &Path, final_path: &Path) -> io::Result<()> {
    let parent = final_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let final_name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let bak_name = build_staging_filename(&final_name, std::process::id(), now_unix_ms(), "prev_bak");
    let prev_bak = parent.join(bak_name);

    let os_final = prepare_os_path(final_path);
    let os_part = prepare_os_path(part_path);
    let os_bak = prepare_os_path(&prev_bak);
    let never_cancel = AtomicBool::new(false);

    let moved_existing = if fs::symlink_metadata(&os_final).is_ok() {
        execute_with_retry(
            OperationStage::ThreePhaseAtomicSwap,
            RetryProfile::P2LocalLock,
            &never_cancel,
            None,
            |_| fs::rename(&os_final, &os_bak),
        )
        .result?;
        true
    } else {
        false
    };

    let swap_res = execute_with_retry(
        OperationStage::ThreePhaseAtomicSwap,
        RetryProfile::P2LocalLock,
        &never_cancel,
        None,
        |_| fs::rename(&os_part, &os_final),
    )
    .result;

    if let Err(err) = swap_res {
        if moved_existing {
            let _ = execute_with_retry(
                OperationStage::RollbackStagedOriginals,
                RetryProfile::P2StageRollback,
                &never_cancel,
                None,
                |_| fs::rename(&os_bak, &os_final),
            );
        }
        return Err(err);
    }

    let _ = sync_parent_dir(parent);
    if moved_existing {
        let _ = force_remove_file_with_retry(&prev_bak);
    }
    Ok(())
}

struct BackupRunReport {
    skipped_files: usize,
    modified_during_read: usize,
    verified_files: Vec<(PathBuf, FileIdentitySnapshot, u64)>,
    manifest_entries: Vec<BackupManifestEntry>,
    read_back_verified: bool,
}

enum BackupRunFailure {
    Cancelled(Option<String>),
    Failed(Box<RichError>),
}

fn fail_io(
    path: &Path,
    err: &io::Error,
    subsystem: ErrorSubsystem,
    stage: OperationStage,
    side: FailureSide,
    override_code: Option<RichErrorCode>,
) -> BackupRunFailure {
    let mut rich = classify_io_error_rich(path, err, subsystem, stage, side);
    if let Some(code) = override_code {
        rich.code = code;
    }
    BackupRunFailure::Failed(Box::new(rich))
}

fn run_copy_backup(
    ctx: &TaskCtx<'_>,
    dest_root: &Path,
    discovery: &DiscoveryResult,
    req: &BackupRequest,
    options: &BackupOptions,
) -> Result<BackupRunReport, BackupRunFailure> {
    let mut guard = CopyTransactionGuard::new(dest_root.to_path_buf(), ctx.task_id);
    let read_back_verify = options.read_back_verify || req.delete_originals_after;
    let sync_interval = dest_sync_interval_bytes(dest_root);

    loop {
        if ctx.check_control().is_err() {
            let warn = guard.rollback().err();
            return Err(BackupRunFailure::Cancelled(warn));
        }
        match fs::create_dir_all(prepare_os_path(dest_root)) {
            Ok(()) => break,
            Err(e) if ctx.wait_retry_or_abort(dest_root, &e) => continue,
            Err(_) => {
                let warn = guard.rollback().err();
                return Err(BackupRunFailure::Cancelled(warn));
            }
        }
    }

    for empty_rel in &discovery.empty_dirs {
        let full = dest_root.join(empty_rel);
        guard.record_missing_subdirs(&full);
        let _ = fs::create_dir_all(prepare_os_path(&full));
    }

    let mut wal = WalJournal::create(ctx.checkpoint_dir, ctx.task_id, &discovery.files).ok();
    let wal_existing = wal
        .as_ref()
        .map(|w| WalJournal::load_wal_records(w.wal_path()))
        .unwrap_or_default();

    let mut meter = SpeedMeter::new();
    let mut total_bytes: u64 = discovery
        .files
        .iter()
        .map(|f| f.expected_bytes)
        .fold(0u64, u64::saturating_add);
    let mut completed_bytes = 0u64;
    let mut completed_files = 0usize;
    let mut skipped_files = 0usize;
    let mut modified_during_read = 0usize;
    let mut verified_files = Vec::with_capacity(discovery.files.len());
    let mut manifest_entries = Vec::with_capacity(discovery.files.len());
    let mut last_ui = Instant::now() - Duration::from_millis(100);

    for (idx, item) in discovery.files.iter().enumerate() {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;

        let rel_display = item.relative_path.to_string_lossy().into_owned();
        let dest_file = dest_root.join(&item.relative_path);
        if let Some(parent) = dest_file.parent() {
            guard.record_missing_subdirs(parent);
        }

        if let Some(prev_rec) = wal_existing.get(&(idx as u32)) {
            if prev_rec.state == WalRecord::STATE_COMPLETED {
                if let Ok((len, crc)) = compute_file_crc32_and_len(&dest_file) {
                    if len == item.expected_bytes && crc == prev_rec.crc32 {
                        completed_bytes = completed_bytes.saturating_add(len);
                        completed_files += 1;
                        verified_files.push((item.source_path.clone(), item.identity, len));
                        continue;
                    }
                }
            }
        }

        if let Err(err) = guard.backup_existing_before_overwrite(&dest_file, &item.relative_path) {
            return Err(fail_io(&dest_file, &err, ErrorSubsystem::BackupCopy, OperationStage::CreateStagingTemp, FailureSide::Destination, None));
        }

        ctx.update(|s| {
            s.current_file_name = rel_display.clone();
            s.current_file_bytes = 0;
            s.current_file_total = item.expected_bytes;
        });

        loop {
            ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
            let mut file_done = 0u64;
            let res = copy_single_file_transactional(
                ctx,
                idx as u32,
                item,
                &dest_file,
                read_back_verify,
                sync_interval,
                &mut wal,
                &mut |delta| {
                    if ctx.check_control().is_err() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    file_done = file_done.saturating_add(delta);
                    let total_done = completed_bytes.saturating_add(file_done);
                    if total_done > total_bytes {
                        total_bytes = total_done;
                    }
                    let bps = meter.record(delta);
                    if last_ui.elapsed() >= Duration::from_millis(50) {
                        let rem = total_bytes.saturating_sub(total_done);
                        let eta = if bps > 1.0 {
                            Some(rem as f64 / bps)
                        } else {
                            None
                        };
                        ctx.update(|s| {
                            s.total_bytes = total_bytes;
                            s.completed_bytes = total_done;
                            s.buffered_bytes = total_done;
                            s.current_file_bytes = file_done;
                            s.speed_bytes_per_sec = bps;
                            s.eta_secs = eta;
                        });
                        last_ui = Instant::now();
                    }
                    Ok(())
                },
            );

            match res {
                Ok(out) => {
                    if out.modified_during_read {
                        modified_during_read += 1;
                    }
                    completed_bytes = completed_bytes.saturating_add(out.bytes_written);
                    if completed_bytes > total_bytes {
                        total_bytes = completed_bytes;
                    }
                    completed_files += 1;
                    if let Some(ref mut wj) = wal {
                        let _ = wj.append(WalRecord {
                            file_idx: idx as u32,
                            state: WalRecord::STATE_COMPLETED,
                            synced_offset: out.bytes_written,
                            crc32: out.crc32,
                            flags: u32::from(out.modified_during_read),
                        });
                    }
                    manifest_entries.push(BackupManifestEntry {
                        relative_path: rel_display.replace('\\', "/"),
                        size_bytes: out.bytes_written,
                        modified_unix_secs: out.final_identity.modified_unix_secs,
                        crc32: out.crc32,
                        sha256_hex: out.sha256_hex,
                    });
                    verified_files.push((
                        item.source_path.clone(),
                        out.final_identity,
                        out.bytes_written,
                    ));
                    ctx.update(|s| {
                        s.total_bytes = total_bytes;
                        s.completed_bytes = completed_bytes;
                        s.buffered_bytes = completed_bytes;
                        s.completed_files = completed_files;
                        s.current_file_bytes = out.bytes_written;
                    });
                    break;
                }
                Err((_, _, err)) if err.kind() == io::ErrorKind::Interrupted => {
                    return Err(BackupRunFailure::Cancelled(None));
                }
                Err((err_path, side, err)) if err.kind() == io::ErrorKind::InvalidData => {
                    return Err(fail_io(&err_path, &err, ErrorSubsystem::BackupCopy, OperationStage::VerifyArtifactIntegrity, side, Some(RichErrorCode::CorruptArchiveOrChecksumMismatch)));
                }
                Err((err_path, side, err)) => {
                    let classified = classify_os_io_error(&err, OperationStage::WriteStagingStream);
                    let report_path = if classified.is_disk_full {
                        &dest_file
                    } else {
                        &err_path
                    };
                    let detail = classify_io_error(report_path, &err);
                    match ctx.wait_error(detail) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            skipped_files += 1;
                            completed_files += 1;
                            let _ = ctx.record_io_skip(
                                report_path,
                                &err,
                                ErrorSubsystem::BackupCopy,
                                OperationStage::WriteStagingStream,
                                side,
                            );
                            if let Some(ref mut wj) = wal {
                                let _ = wj.append(WalRecord {
                                    file_idx: idx as u32,
                                    state: WalRecord::STATE_SKIPPED,
                                    synced_offset: 0,
                                    crc32: 0,
                                    flags: 0,
                                });
                            }
                            ctx.update(|s| {
                                s.completed_files = completed_files;
                                s.skipped_files = skipped_files;
                            });
                            break;
                        }
                        ErrorDecision::Cancel => {
                            return Err(BackupRunFailure::Cancelled(None));
                        }
                    }
                }
            }
        }
    }

    if options.write_manifest {
        let doc = BackupManifestDocument {
            version: 1,
            created_unix_ms: now_unix_ms(),
            mode: req.mode,
            read_back_verified: read_back_verify,
            files: manifest_entries.clone(),
            empty_dirs: discovery
                .empty_dirs
                .iter()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect(),
            symlinks: discovery.symlinks.clone(),
            skipped_items: discovery.skipped_items.clone(),
            cloud_placeholders_skipped: discovery.cloud_placeholders_skipped.clone(),
        };
        if let Ok(json) = serde_json::to_vec_pretty(&doc) {
            let manifest_path = dest_root.join(BACKUP_MANIFEST_FILENAME);
            if let Ok(mut tx) = AtomicFileTransaction::create(&manifest_path) {
                if tx.write_all(&json).is_ok() {
                    let _ = tx.commit(AtomicCommitOptions::default());
                }
            }
        }
    }

    if let Some(mut wj) = wal.take() {
        let _ = wj.flush_sync();
        wj.cleanup();
    }
    guard.commit();

    if let Some(keep) = options.keep_generations {
        prune_old_backup_generations(dest_root, req.mode, keep);
    }

    Ok(BackupRunReport {
        skipped_files,
        modified_during_read,
        verified_files,
        manifest_entries,
        read_back_verified: read_back_verify,
    })
}

fn verify_zip_readback_integrity(
    zip_path: &Path,
    expected_bytes: u64,
    expected_entry_count: u64,
) -> io::Result<()> {
    let os_path = prepare_os_path(zip_path);
    let summary = verify_zip_archive_structure(&os_path, expected_entry_count)?;
    if summary.file_size != expected_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "ZIP size mismatch after sync: expected {expected_bytes}, got {}",
                summary.file_size
            ),
        ));
    }
    if summary.entry_count != expected_entry_count {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("ZIP entry count mismatch: expected {expected_entry_count}, got {}", summary.entry_count)));
    }
    Ok(())
}

struct ZipPartScopeGuard {
    part_guard: TempFileCommitGuard,
    created_ancestors: Vec<PathBuf>,
}

impl ZipPartScopeGuard {
    fn new(part_path: PathBuf, created_ancestors: Vec<PathBuf>) -> Self {
        Self {
            part_guard: TempFileCommitGuard::new(part_path),
            created_ancestors,
        }
    }

    fn disarm(&mut self) {
        self.part_guard.disarm();
    }
}

impl Drop for ZipPartScopeGuard {
    fn drop(&mut self) {
        if !self.part_guard.is_committed() {
            let _ = force_remove_file_with_retry(self.part_guard.temp_path());
            cleanup_empty_ancestors(&self.created_ancestors);
        }
    }
}

fn run_zip_backup(
    ctx: &TaskCtx<'_>,
    dest_zip: &Path,
    discovery: &DiscoveryResult,
    level: ZipCompressionLevel,
    req: &BackupRequest,
    options: &BackupOptions,
) -> Result<BackupRunReport, BackupRunFailure> {
    let read_back_verify = options.read_back_verify || req.delete_originals_after;
    let parent = dest_zip
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let created_ancestors = collect_missing_ancestors(parent);

    loop {
        if ctx.check_control().is_err() {
            cleanup_empty_ancestors(&created_ancestors);
            return Err(BackupRunFailure::Cancelled(None));
        }
        match fs::create_dir_all(prepare_os_path(parent)) {
            Ok(()) => break,
            Err(e) if ctx.wait_retry_or_abort(parent, &e) => continue,
            Err(_) => {
                cleanup_empty_ancestors(&created_ancestors);
                return Err(BackupRunFailure::Cancelled(None));
            }
        }
    }

    let final_name = dest_zip
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive.zip".to_string());
    let part_name = build_staging_filename(&final_name, std::process::id(), ctx.task_id, "troy_part");
    let part_zip = parent.join(part_name);
    let mut part_guard = ZipPartScopeGuard::new(part_zip.clone(), created_ancestors);

    let zip_file = loop {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        match OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(prepare_os_path(&part_zip))
        {
            Ok(f) => break f,
            Err(e) if ctx.wait_retry_or_abort(&part_zip, &e) => continue,
            Err(_) => return Err(BackupRunFailure::Cancelled(None)),
        }
    };

    let sync_interval = dest_sync_interval_bytes(&part_zip);
    let mut zip_writer = ZipStreamWriter::new(PacedFileWriter::new(zip_file, sync_interval));
    let mut meter = SpeedMeter::new();
    let mut total_bytes: u64 = discovery
        .files
        .iter()
        .map(|f| f.expected_bytes)
        .fold(0u64, u64::saturating_add);
    let mut completed_bytes = 0u64;
    let mut completed_files = 0usize;
    let mut skipped_files = 0usize;
    let mut modified_during_read = 0usize;
    let mut verified_files = Vec::with_capacity(discovery.files.len());
    let mut manifest_entries = Vec::with_capacity(discovery.files.len());
    let mut last_ui = Instant::now() - Duration::from_millis(100);

    for empty_dir in &discovery.empty_dirs {
        let dir_str = empty_dir.to_string_lossy().replace('\\', "/");
        let meta = ZipEntryMetadata::default();
        let _ = zip_writer.write_directory_with_metadata(&dir_str, &meta);
    }
    for sym in &discovery.symlinks {
        let meta = ZipEntryMetadata::default();
        let _ = zip_writer.write_symlink(&sym.relative_path, &sym.link_target, &meta);
    }

    for item in &discovery.files {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        let rel_str = item.relative_path.to_string_lossy().replace('\\', "/");
        ctx.update(|s| {
            s.current_file_name = rel_str.clone();
            s.current_file_bytes = 0;
            s.current_file_total = item.expected_bytes;
        });

        let mut torn_attempts = 0u8;
        loop {
            ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
            let before_id = capture_file_identity(&item.source_path)
                .map(|(_, id)| id)
                .unwrap_or(item.identity);
            let start_pos = zip_writer.position().unwrap_or(0);

            let open_res = cooperative_io_retry(
                ctx,
                OperationStage::OpenSourceFile,
                &rel_str,
                |_| open_source_sequential(&item.source_path),
            );
            let mut src_file = match open_res {
                Ok(f) => f,
                Err((_, true)) => return Err(BackupRunFailure::Cancelled(None)),
                Err((err, false)) => {
                    match ctx.wait_error(classify_io_error(&item.source_path, &err)) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            skipped_files += 1;
                            completed_files += 1;
                            let _ = ctx.record_io_skip(
                                &item.source_path,
                                &err,
                                ErrorSubsystem::BackupZip64,
                                OperationStage::OpenSourceFile,
                                FailureSide::Source,
                            );
                            ctx.update(|s| {
                                s.completed_files = completed_files;
                                s.skipped_files = skipped_files;
                            });
                            break;
                        }
                        ErrorDecision::Cancel => return Err(BackupRunFailure::Cancelled(None)),
                    }
                }
            };

            let entry_meta = ZipEntryMetadata {
                modified_unix_secs: before_id.modified_unix_secs,
                unix_mode: before_id.unix_mode,
                dos_attrs: 0,
                preserve_backslash: cfg!(unix),
                compute_sha256: true,
            };

            let mut file_copied = 0u64;
            let write_res = zip_writer.write_stream_with_metadata(
                &rel_str,
                &mut src_file,
                level,
                &entry_meta,
                |chunk| {
                    if ctx.check_control().is_err() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    file_copied = file_copied.saturating_add(chunk);
                    let total_done = completed_bytes.saturating_add(file_copied);
                    if total_done > total_bytes {
                        total_bytes = total_done;
                    }
                    let bps = meter.record(chunk);
                    if last_ui.elapsed() >= Duration::from_millis(50) {
                        let rem = total_bytes.saturating_sub(total_done);
                        let eta = if bps > 1.0 {
                            Some(rem as f64 / bps)
                        } else {
                            None
                        };
                        ctx.update(|s| {
                            s.total_bytes = total_bytes;
                            s.completed_bytes = total_done;
                            s.buffered_bytes = total_done;
                            s.current_file_bytes = file_copied;
                            s.speed_bytes_per_sec = bps;
                            s.eta_secs = eta;
                        });
                        last_ui = Instant::now();
                    }
                    Ok(())
                },
            );

            match write_res {
                Ok(digest) => {
                    let after_id = capture_file_identity(&item.source_path)
                        .map(|(_, id)| id)
                        .unwrap_or(before_id);
                    if !identity_matches(&before_id, &after_id) {
                        if torn_attempts < MAX_TORN_READ_RETRIES {
                            torn_attempts += 1;
                            if zip_writer
                                .rollback_to_with(start_pos, |pw, pos| pw.discard_and_truncate(pos))
                                .is_ok()
                            {
                                continue;
                            }
                        }
                        modified_during_read += 1;
                    }
                    completed_bytes = completed_bytes.saturating_add(digest.uncompressed_size);
                    if completed_bytes > total_bytes {
                        total_bytes = completed_bytes;
                    }
                    completed_files += 1;
                    let sha_hex = digest
                        .sha256
                        .map(bytes_to_hex)
                        .unwrap_or_default();
                    manifest_entries.push(BackupManifestEntry {
                        relative_path: rel_str.clone(),
                        size_bytes: digest.uncompressed_size,
                        modified_unix_secs: after_id.modified_unix_secs,
                        crc32: digest.crc32,
                        sha256_hex: sha_hex,
                    });
                    verified_files.push((
                        item.source_path.clone(),
                        after_id,
                        digest.uncompressed_size,
                    ));
                    ctx.update(|s| {
                        s.total_bytes = total_bytes;
                        s.completed_bytes = completed_bytes;
                        s.buffered_bytes = completed_bytes;
                        s.completed_files = completed_files;
                        s.current_file_bytes = digest.uncompressed_size;
                    });
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted && e.to_string() == "cancelled" => {
                    return Err(BackupRunFailure::Cancelled(None));
                }
                Err(e) => {
                    if let Err(rb_err) = zip_writer
                        .rollback_to_with(start_pos, |pw, pos| pw.discard_and_truncate(pos))
                    {
                        return Err(fail_io(&part_zip, &rb_err, ErrorSubsystem::BackupZip64, OperationStage::RollbackArchiveStream, FailureSide::Destination, None));
                    }
                    let classified = classify_os_io_error(&e, OperationStage::WriteStagingStream);
                    let report_path = if classified.is_disk_full {
                        &part_zip
                    } else {
                        &item.source_path
                    };
                    let side = if classified.is_disk_full {
                        FailureSide::Destination
                    } else {
                        FailureSide::Source
                    };
                    match ctx.wait_error(classify_io_error(report_path, &e)) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            skipped_files += 1;
                            completed_files += 1;
                            let _ = ctx.record_io_skip(
                                report_path,
                                &e,
                                ErrorSubsystem::BackupZip64,
                                OperationStage::WriteStagingStream,
                                side,
                            );
                            ctx.update(|s| {
                                s.completed_files = completed_files;
                                s.skipped_files = skipped_files;
                            });
                            break;
                        }
                        ErrorDecision::Cancel => return Err(BackupRunFailure::Cancelled(None)),
                    }
                }
            }
        }
    }

    ctx.update(|s| {
        s.current_file_name = "Finalizing & verifying ZIP archive…".to_string();
    });

    let expected_entry_count = zip_writer.entry_count() as u64;
    loop {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        match zip_writer.try_finish() {
            Ok(()) => break,
            Err(e) if ctx.wait_retry_or_abort(&part_zip, &e) => continue,
            Err(_) => return Err(BackupRunFailure::Cancelled(None)),
        }
    }

    let expected_archive_bytes = loop {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        match zip_writer.inner_mut().sync_all_final() {
            Ok(()) => {
                let len = zip_writer.position().unwrap_or_else(|_| {
                    fs::symlink_metadata(prepare_os_path(&part_zip)).map_or(0, |m| m.len())
                });
                break len;
            }
            Err(e) if ctx.wait_retry_or_abort(&part_zip, &e) => continue,
            Err(_) => return Err(BackupRunFailure::Cancelled(None)),
        }
    };
    drop(zip_writer);

    let verify_res = if read_back_verify {
        verify_zip_readback_integrity(&part_zip, expected_archive_bytes, expected_entry_count)
    } else {
        verify_zip_archive_structure(&prepare_os_path(&part_zip), expected_entry_count).map(|_| ())
    };
    if let Err(err) = verify_res {
        return Err(fail_io(&part_zip, &err, ErrorSubsystem::BackupZip64, OperationStage::VerifyArtifactIntegrity, FailureSide::Destination, Some(RichErrorCode::CorruptArchiveOrChecksumMismatch)));
    }

    loop {
        ctx.check_control().map_err(|()| BackupRunFailure::Cancelled(None))?;
        match three_phase_swap_file(&part_zip, dest_zip) {
            Ok(()) => {
                part_guard.disarm();
                break;
            }
            Err(e) if ctx.wait_retry_or_abort(dest_zip, &e) => continue,
            Err(_) => return Err(BackupRunFailure::Cancelled(None)),
        }
    }

    if let Some(keep) = options.keep_generations {
        prune_old_backup_generations(dest_zip, req.mode, keep);
    }

    Ok(BackupRunReport {
        skipped_files,
        modified_during_read,
        verified_files,
        manifest_entries,
        read_back_verified: read_back_verify,
    })
}

fn bytes_to_hex(bytes: [u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

#[must_use]
pub fn extract_generation_prefix(name: &str, mode: BackupMode) -> Option<String> {
    let trimmed = match mode {
        BackupMode::Zip(_) => name.strip_suffix(".zip").unwrap_or(name),
        BackupMode::Copy => name,
    };
    if let Some(pos) = trimmed.rfind("_gen_") {
        return Some(trimmed[..pos].to_string());
    }
    if let Some(pos) = trimmed.find("_TroyBackup_") {
        return Some(trimmed[..pos + "_TroyBackup_".len()].to_string());
    }
    if trimmed.starts_with("TroyBackup_") {
        return Some("TroyBackup_".to_string());
    }
    None
}

pub fn prune_old_backup_generations(
    newly_committed: &Path,
    mode: BackupMode,
    keep_generations: u16,
) -> Vec<PathBuf> {
    let mut pruned = Vec::new();
    let keep = usize::from(keep_generations);
    if keep == 0 {
        return pruned;
    }
    let Some(parent) = newly_committed.parent() else {
        return pruned;
    };
    let Some(new_name) = newly_committed.file_name().and_then(|n| n.to_str()) else {
        return pruned;
    };
    let Some(prefix) = extract_generation_prefix(new_name, mode) else {
        return pruned;
    };

    let Ok(entries) = fs::read_dir(parent) else {
        return pruned;
    };
    let mut candidates: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let matches_mode = match mode {
            BackupMode::Zip(_) => name.ends_with(".zip"),
            BackupMode::Copy => entry.path().is_dir(),
        };
        if !matches_mode {
            continue;
        }
        if extract_generation_prefix(&name, mode).as_deref() == Some(prefix.as_str()) {
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            candidates.push((mtime, name, entry.path()));
        }
    }

    if candidates.len() <= keep {
        return pruned;
    }

    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let to_remove = candidates.len().saturating_sub(keep);
    for (_, _, path) in candidates.into_iter().take(to_remove) {
        if path == newly_committed {
            continue;
        }
        let ok = if path.is_dir() {
            remove_created_tree_bottom_up(&path).is_ok()
        } else {
            force_remove_file_with_retry(&path).is_ok()
        };
        if ok {
            pruned.push(path);
        }
    }
    pruned
}

fn run_backup_job(
    ctx: &TaskCtx<'_>,
    req: BackupRequest,
    options: BackupOptions,
    cp_path: Option<&Path>,
) {
    let target_path = resolve_backup_target_path(&req);
    ctx.update(|s| {
        s.current_file_name = "Scanning files to back up…".to_string();
    });

    let Ok(discovery) = expand_sources_to_manifest_detailed(ctx, &req.sources, &options) else {
        cleanup_checkpoint_files(cp_path);
        ctx.update(|s| {
            s.status = TaskStatus::Cancelled;
            s.completed_bytes = 0;
            s.buffered_bytes = 0;
            s.ram_batch_active = false;
            s.completed_files = 0;
            s.speed_bytes_per_sec = 0.0;
            s.eta_secs = None;
            s.current_file_name = match req.mode {
                BackupMode::Copy => "Incomplete copy cleaned up — source files untouched",
                BackupMode::Zip(_) => "Incomplete archive cleaned up — source files untouched",
            }
            .to_string();
        });
        return;
    };

    let discovery_skipped = discovery.skipped_items.len();
    let total_bytes: u64 = discovery
        .files
        .iter()
        .map(|f| f.expected_bytes)
        .fold(0u64, u64::saturating_add);
    let total_files = discovery.files.len();

    ctx.update(|s| {
        s.status = TaskStatus::Running;
        s.total_bytes = total_bytes;
        s.total_files = total_files;
        s.completed_bytes = 0;
        s.buffered_bytes = 0;
        s.ram_batch_active = false;
        s.completed_files = 0;
        s.skipped_files = discovery_skipped;
    });

    let outcome = match req.mode {
        BackupMode::Copy => run_copy_backup(ctx, &target_path, &discovery, &req, &options),
        BackupMode::Zip(level) => {
            run_zip_backup(ctx, &target_path, &discovery, level, &req, &options)
        }
    };

    match outcome {
        Ok(report) => {
            cleanup_checkpoint_files(cp_path);
            let total_skipped = discovery_skipped.saturating_add(report.skipped_files);
            let mut post_delete_note: Option<String> = None;

            if req.delete_originals_after {
                let gate_open = total_skipped == 0
                    && report.modified_during_read == 0
                    && !ctx.is_cancelled()
                    && report.read_back_verified;
                if !gate_open {
                    post_delete_note = Some(format!(
                        "Completed — originals kept (All-or-Nothing gate: skipped={total_skipped}, modified_during_read={})",
                        report.modified_during_read
                    ));
                } else {
                    ctx.update(|s| {
                        s.current_file_name = "Removing verified original files…".to_string();
                    });
                    let policy = crate::safety::OsSystemPathsPolicy::current();
                    let del_report = delete_verified_originals_post_backup(
                        ctx,
                        &report.verified_files,
                        &discovery.source_dirs,
                        &policy,
                    );
                    let failed_n = del_report.failed.len();
                    ctx.push_completed_delete(del_report);
                    post_delete_note = Some(if failed_n == 0 {
                        "Completed — originals deleted".to_string()
                    } else {
                        format!(
                            "Completed — backup saved ({failed_n} original(s) kept or could not be deleted)"
                        )
                    });
                }
            }

            let _ = report.manifest_entries.len();
            ctx.update(|s| {
                s.status = if total_skipped == 0 {
                    TaskStatus::Completed
                } else {
                    TaskStatus::CompletedWithSkipped {
                        skipped: total_skipped,
                    }
                };
                s.completed_bytes = s.total_bytes;
                s.buffered_bytes = s.total_bytes;
                s.skipped_files = total_skipped;
                s.ram_batch_active = false;
                s.current_file_bytes = s.current_file_total;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = Some(0.0);
                s.current_file_name = post_delete_note.unwrap_or_else(|| {
                    if total_skipped == 0 {
                        "Completed successfully".to_string()
                    } else {
                        format!("Completed ({total_skipped} item(s) skipped)")
                    }
                });
            });
        }
        Err(BackupRunFailure::Cancelled(cleanup_warning)) => {
            cleanup_checkpoint_files(cp_path);
            ctx.update(|s| {
                s.status = TaskStatus::Cancelled;
                s.completed_bytes = 0;
                s.buffered_bytes = 0;
                s.ram_batch_active = false;
                s.completed_files = 0;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = None;
                s.current_file_name = match cleanup_warning {
                    Some(warn) => format!("Cancelled — cleanup warning: {warn}"),
                    None => match req.mode {
                        BackupMode::Copy => "Incomplete copy cleaned up — source files untouched",
                        BackupMode::Zip(_) => {
                            "Incomplete archive cleaned up — source files untouched"
                        }
                    }
                    .to_string(),
                };
            });
        }
        Err(BackupRunFailure::Failed(rich)) => {
            cleanup_checkpoint_files(cp_path);
            ctx.fail_task(*rich);
        }
    }
}

fn delete_verified_originals_post_backup(
    ctx: &TaskCtx<'_>,
    verified_files: &[(PathBuf, FileIdentitySnapshot, u64)],
    source_dirs: &[PathBuf],
    policy: &dyn SystemPathsPolicy,
) -> DeleteBatchReport {
    let mut report = DeleteBatchReport::default();

    for (path, expected_id, bytes) in verified_files {
        if ctx.is_cancelled() {
            report
                .failed
                .push((path.clone(), "cancelled before deleting original".to_string()));
            continue;
        }
        if let Err(reason) = policy.check(path) {
            report.failed.push((path.clone(), reason.to_string()));
            continue;
        }
        let Ok((meta, current_id)) = capture_file_identity(path) else {
            report
                .failed
                .push((path.clone(), "original vanished or unreadable".to_string()));
            continue;
        };
        if is_reparse_or_symlink(&meta) {
            report.failed.push((path.clone(), "original replaced by symlink — kept".to_string()));
            continue;
        }
        if !identity_matches(expected_id, &current_id) {
            report.failed.push((
                path.clone(),
                "original modified after backup verification — kept".to_string(),
            ));
            continue;
        }
        match force_remove_file_with_retry(path) {
            Ok(()) => {
                report.succeeded.push(path.clone());
                report.total_freed_bytes = report.total_freed_bytes.saturating_add(*bytes);
            }
            Err(e) => {
                report.failed.push((path.clone(), e));
            }
        }
    }

    let mut dirs_bottom_up = source_dirs.to_vec();
    dirs_bottom_up.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
    dirs_bottom_up.dedup();
    for dir in dirs_bottom_up {
        if policy.check(&dir).is_err() {
            continue;
        }
        let _ = fs::remove_dir(prepare_os_path(&dir));
    }

    report
}

fn run_backend_backup_job(
    ctx: &TaskCtx<'_>,
    req: BackupRequest,
    _options: BackupOptions,
    source_backend: Arc<dyn StorageOpsBackend>,
    dest_backend: Arc<dyn StorageOpsBackend>,
) {
    let target_path = resolve_backup_target_path(&req);
    ctx.update(|s| {
        s.current_file_name = "Scanning remote sources…".to_string();
    });

    let mut entries = Vec::new();
    let mut walk_skipped_sources = 0usize;
    for src in &req.sources {
        loop {
            if ctx.check_control().is_err() {
                ctx.update(|s| {
                    s.status = TaskStatus::Cancelled;
                    s.current_file_name = "Cancelled — source files untouched".to_string();
                });
                return;
            }
            match source_backend.walk_source(src) {
                Ok(mut walked) => {
                    entries.append(&mut walked);
                    break;
                }
                Err(err) => {
                    let detail = classify_io_error(&src.path, &err);
                    match ctx.wait_error(detail) {
                        ErrorDecision::Retry => continue,
                        ErrorDecision::Skip => {
                            walk_skipped_sources += 1;
                            let _ = ctx.record_io_skip(&src.path, &err, ErrorSubsystem::BackupCopy, OperationStage::SourceDiscoveryWalk, FailureSide::Source);
                            break;
                        }
                        ErrorDecision::Cancel => {
                            ctx.update(|s| {
                                s.status = TaskStatus::Cancelled;
                                s.current_file_name =
                                    "Cancelled — source files untouched".to_string();
                            });
                            return;
                        }
                    }
                }
            }
        }
    }

    let total_bytes: u64 = entries
        .iter()
        .map(|e| e.size_bytes)
        .fold(0u64, u64::saturating_add);
    let total_files = entries.len().saturating_add(walk_skipped_sources);

    ctx.update(|s| {
        s.status = TaskStatus::Running;
        s.total_bytes = total_bytes;
        s.total_files = total_files;
        s.completed_bytes = 0;
        s.completed_files = 0;
        s.skipped_files = walk_skipped_sources;
    });

    let same_endpoint = Arc::ptr_eq(&source_backend, &dest_backend);
    let mut meter = SpeedMeter::new();
    let mut completed_bytes = 0u64;
    let mut completed_files = 0usize;
    let mut skipped_files = walk_skipped_sources;

    let outcome: Result<(), ()> = match req.mode {
        BackupMode::Copy => (|| {
            loop {
                if ctx.check_control().is_err() {
                    return Err(());
                }
                match dest_backend.mkdir_all(&target_path) {
                    Ok(()) => break,
                    Err(err) if ctx.wait_retry_or_abort(&target_path, &err) => continue,
                    Err(_) => return Err(()),
                }
            }
            let mut buf = vec![0u8; 256 * 1024];
            for entry in &entries {
                if ctx.check_control().is_err() {
                    return Err(());
                }
                let rel_segments = match validate_relative_segments(&entry.relative_path) {
                    Ok(segs) => segs,
                    Err(err) => {
                        skipped_files += 1;
                        ctx.record_skipped(SkippedItemRecord {
                            path: entry.source_path.clone(),
                            reason: err.to_string(),
                            stage: OperationStage::WriteStagingStream,
                            rich_error: None,
                        });
                        continue;
                    }
                };
                let dst_path = troy_model::join_path_segments_preserving_style(
                    &target_path,
                    rel_segments.iter().map(String::as_str),
                    troy_model::SourceKind::Folder,
                );
                if entry.is_dir {
                    let _ = dest_backend.mkdir_all(&dst_path);
                    completed_files += 1;
                    continue;
                }
                let display_name = rel_segments.join("/");
                ctx.update(|s| {
                    s.current_file_name = display_name.clone();
                    s.current_file_bytes = 0;
                    s.current_file_total = entry.size_bytes;
                });

                loop {
                    if ctx.check_control().is_err() {
                        return Err(());
                    }
                    if let Some(parent) = dst_path.parent() {
                        let _ = dest_backend.mkdir_all(parent);
                    }
                    if same_endpoint {
                        if let Ok(ServerSideTransferOutcome::Completed) = dest_backend
                            .try_server_side_copy_or_move(&entry.source_path, &dst_path, false)
                        {
                            completed_bytes = completed_bytes.saturating_add(entry.size_bytes);
                            completed_files += 1;
                            let bps = meter.record(entry.size_bytes);
                            ctx.update(|s| {
                                s.completed_bytes = completed_bytes;
                                s.completed_files = completed_files;
                                s.current_file_bytes = entry.size_bytes;
                                s.speed_bytes_per_sec = bps;
                            });
                            break;
                        }
                    }

                    let xfer_res: io::Result<u64> = (|| {
                        let mut reader = source_backend.open_read(&entry.source_path)?;
                        let mut writer =
                            dest_backend.create_write_stream(&dst_path, Some(entry.size_bytes))?;
                        let mut file_done = 0u64;
                        loop {
                            if ctx.check_control().is_err() {
                                let _ = writer.abort();
                                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                            }
                            let n = reader.read(&mut buf)?;
                            if n == 0 {
                                break;
                            }
                            if let Err(werr) = writer.write_all(&buf[..n]) {
                                let _ = writer.abort();
                                return Err(werr);
                            }
                            file_done = file_done.saturating_add(n as u64);
                            completed_bytes = completed_bytes.saturating_add(n as u64);
                            let bps = meter.record(n as u64);
                            ctx.update(|s| {
                                s.completed_bytes = completed_bytes;
                                s.current_file_bytes = file_done;
                                s.speed_bytes_per_sec = bps;
                            });
                        }
                        writer.commit()?;
                        let ver = dest_backend.verify_target(&dst_path, Some(file_done))?;
                        if !ver.exists || ver.size_bytes != file_done {
                            return Err(io::Error::other(format!(
                                "target verification failed for {} (expected {} bytes, got {})",
                                dst_path.display(),
                                file_done,
                                ver.size_bytes
                            )));
                        }
                        Ok(file_done)
                    })();

                    match xfer_res {
                        Ok(_) => {
                            completed_files += 1;
                            ctx.update(|s| {
                                s.completed_files = completed_files;
                            });
                            break;
                        }
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => return Err(()),
                        Err(err) => {
                            let classified =
                                classify_os_io_error(&err, OperationStage::WriteStagingStream);
                            let report_path = if classified.is_disk_full {
                                &dst_path
                            } else {
                                &entry.source_path
                            };
                            match ctx.wait_error(classify_io_error(report_path, &err)) {
                                ErrorDecision::Retry => continue,
                                ErrorDecision::Skip => {
                                    skipped_files += 1;
                                    ctx.update(|s| {
                                        s.skipped_files = skipped_files;
                                    });
                                    break;
                                }
                                ErrorDecision::Cancel => return Err(()),
                            }
                        }
                    }
                }
            }
            Ok(())
        })(),
        BackupMode::Zip(level) => (|| {
            if let Some(parent) = target_path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = dest_backend.mkdir_all(parent);
                }
            }
            let stream = loop {
                if ctx.check_control().is_err() {
                    return Err(());
                }
                match dest_backend.create_write_stream(&target_path, None) {
                    Ok(s) => break s,
                    Err(err) if ctx.wait_retry_or_abort(&target_path, &err) => continue,
                    Err(_) => return Err(()),
                }
            };
            let mut zip = StreamingZipWriter::new(stream);

            for entry in &entries {
                if ctx.check_control().is_err() {
                    let _ = zip.into_inner().abort();
                    return Err(());
                }
                let rel_segs = match validate_relative_segments(&entry.relative_path) {
                    Ok(s) => s,
                    Err(_) => {
                        skipped_files += 1;
                        continue;
                    }
                };
                let archive_name = rel_segs.join("/");
                if entry.is_dir {
                    let _ = zip.write_directory(&archive_name);
                    completed_files += 1;
                    continue;
                }
                ctx.update(|s| {
                    s.current_file_name = archive_name.clone();
                    s.current_file_bytes = 0;
                    s.current_file_total = entry.size_bytes;
                });

                let mut reader = loop {
                    match source_backend.open_read(&entry.source_path) {
                        Ok(r) => break Some(r),
                        Err(err) => match ctx.wait_error(classify_io_error(&entry.source_path, &err))
                        {
                            ErrorDecision::Retry => continue,
                            ErrorDecision::Skip => {
                                skipped_files += 1;
                                ctx.update(|s| {
                                    s.skipped_files = skipped_files;
                                });
                                break None;
                            }
                            ErrorDecision::Cancel => {
                                let _ = zip.into_inner().abort();
                                return Err(());
                            }
                        },
                    }
                };
                let Some(ref mut reader) = reader else {
                    continue;
                };

                let mut file_done = 0u64;
                let write_res = zip.write_stream(&archive_name, reader, level, |delta| {
                    if ctx.check_control().is_err() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    file_done = file_done.saturating_add(delta);
                    completed_bytes = completed_bytes.saturating_add(delta);
                    let bps = meter.record(delta);
                    ctx.update(|s| {
                        s.completed_bytes = completed_bytes;
                        s.current_file_bytes = file_done;
                        s.speed_bytes_per_sec = bps;
                    });
                    Ok(())
                });

                if let Err(err) = write_res {
                    let _ = zip.into_inner().abort();
                    if err.kind() != io::ErrorKind::Interrupted {
                        let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                    }
                    return Err(());
                }

                completed_files += 1;
                ctx.update(|s| {
                    s.completed_files = completed_files;
                });
            }

            let stream = match zip.finish() {
                Ok(s) => s,
                Err(err) => {
                    let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                    return Err(());
                }
            };
            if let Err(err) = stream.commit() {
                let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                return Err(());
            }
            match dest_backend.verify_target(&target_path, None) {
                Ok(ver) if ver.exists && ver.size_bytes > 0 => Ok(()),
                Ok(_) => {
                    let err = io::Error::other("streaming archive verification failed");
                    let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                    Err(())
                }
                Err(err) => {
                    let _ = ctx.wait_error(classify_io_error(&target_path, &err));
                    Err(())
                }
            }
        })(),
    };

    match outcome {
        Ok(()) => {
            let mut note: Option<String> = None;
            if req.delete_originals_after {
                if skipped_files > 0 {
                    note = Some(format!(
                        "Completed ({skipped_files} file(s) skipped — originals kept)"
                    ));
                } else if ctx.check_control().is_err() {
                    note = Some("Completed — originals kept (cancelled)".to_string());
                } else {
                    ctx.update(|s| {
                        s.current_file_name = "Removing original files…".to_string();
                    });
                    let orig_items: Vec<(PathBuf, u64)> = req
                        .sources
                        .iter()
                        .map(|s| (s.path.clone(), s.allocated_bytes))
                        .collect();
                    let mut allowed = Vec::new();
                    let mut protected_failed = Vec::new();
                    for (p, sz) in orig_items {
                        match source_backend.is_protected_path(&p) {
                            Ok(()) => allowed.push((p, sz)),
                            Err(reason) => protected_failed.push((p, reason)),
                        }
                    }
                    let mut report = if allowed.is_empty() {
                        DeleteBatchReport::default()
                    } else {
                        source_backend.delete_batch(&allowed, DeleteMode::Permanent)
                    };
                    report.failed.extend(protected_failed);
                    let failed_n = report.failed.len();
                    ctx.push_completed_delete(report);
                    note = Some(if failed_n == 0 {
                        "Completed — originals deleted".to_string()
                    } else {
                        format!(
                            "Completed — backup saved ({failed_n} original(s) could not be deleted)"
                        )
                    });
                }
            }
            ctx.update(|s| {
                s.status = if skipped_files > 0 {
                    TaskStatus::CompletedWithSkipped {
                        skipped: skipped_files,
                    }
                } else {
                    TaskStatus::Completed
                };
                s.completed_bytes = s.total_bytes.max(completed_bytes);
                s.completed_files = total_files.saturating_sub(skipped_files);
                s.skipped_files = skipped_files;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = Some(0.0);
                s.current_file_name = note.unwrap_or_else(|| "Completed".to_string());
            });
        }
        Err(()) => {
            ctx.update(|s| {
                s.status = TaskStatus::Cancelled;
                s.speed_bytes_per_sec = 0.0;
                s.eta_secs = None;
                s.current_file_name =
                    "Cancelled — source files and existing target untouched".to_string();
            });
        }
    }
}

fn run_backend_delete_job(
    ctx: &TaskCtx<'_>,
    items: Vec<(PathBuf, u64)>,
    mode: DeleteMode,
    backend: &dyn StorageOpsBackend,
) {
    let total_items = items.len();
    ctx.update(|s| {
        s.status = TaskStatus::Running;
        s.total_files = total_items;
    });

    let mut report = DeleteBatchReport::default();
    let mut completed_bytes = 0u64;
    let mut completed_files = 0usize;
    let mut skipped_files = 0usize;

    for (path, bytes) in items {
        if ctx.check_control().is_err() {
            ctx.push_completed_delete(report);
            ctx.update(|s| {
                s.status = TaskStatus::Cancelled;
                s.current_file_name = "Cancelled".to_string();
            });
            return;
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("item")
            .to_string();
        ctx.update(|s| {
            s.current_file_name = name;
            s.current_file_total = bytes;
        });

        if let Err(reason) = backend.is_protected_path(&path) {
            report.failed.push((path, reason));
            skipped_files += 1;
        } else {
            let batch_res = backend.delete_batch(&[(path.clone(), bytes)], mode);
            report.total_freed_bytes = report
                .total_freed_bytes
                .saturating_add(batch_res.total_freed_bytes);
            if !batch_res.succeeded.is_empty() {
                report.succeeded.extend(batch_res.succeeded);
                completed_bytes = completed_bytes.saturating_add(bytes);
                completed_files += 1;
            } else {
                report.failed.extend(batch_res.failed);
                skipped_files += 1;
            }
        }
        ctx.update(|s| {
            s.completed_bytes = completed_bytes;
            s.completed_files = completed_files;
            s.skipped_files = skipped_files;
            s.current_file_bytes = bytes;
        });
    }

    ctx.push_completed_delete(report);
    ctx.update(|s| {
        s.status = if skipped_files > 0 {
            TaskStatus::CompletedWithSkipped {
                skipped: skipped_files,
            }
        } else {
            TaskStatus::Completed
        };
        s.eta_secs = Some(0.0);
        s.current_file_name = "Completed".to_string();
    });
}

struct StagedDeleteEntry {
    original: PathBuf,
    staged: PathBuf,
    staged_name: String,
    stage_dir: PathBuf,
    size: u64,
}

fn build_conflict_restore_path(original: &Path) -> PathBuf {
    let ts = now_unix_secs();
    let parent = original
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = original
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "restored".to_string());
    if let Some(ext) = original.extension() {
        parent.join(format!("{stem}.troy_restored_{ts}.{}", ext.to_string_lossy()))
    } else {
        parent.join(format!("{stem}.troy_restored_{ts}"))
    }
}

fn write_stage_manifest_synced(
    stage_dir: &Path,
    entries: &[StageManifestEntry],
) -> io::Result<PathBuf> {
    let manifest_path = stage_dir.join(STAGE_MANIFEST_FILENAME);
    let manifest = StageManifest {
        pid: std::process::id(),
        created_unix_ms: now_unix_ms(),
        entries: entries.to_vec(),
    };
    let json = serde_json::to_vec(&manifest)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut tx = AtomicFileTransaction::create(&manifest_path)?;
    tx.write_all(&json)?;
    tx.commit(AtomicCommitOptions::default())?;
    Ok(manifest_path)
}

fn restore_single_staged_entry(entry: &StagedDeleteEntry) -> Result<PathBuf, (PathBuf, io::Error)> {
    let os_staged = prepare_os_path(&entry.staged);
    if fs::symlink_metadata(&os_staged).is_err() {
        return Ok(entry.original.clone());
    }
    let target = if fs::symlink_metadata(prepare_os_path(&entry.original)).is_ok() {
        build_conflict_restore_path(&entry.original)
    } else {
        entry.original.clone()
    };
    let os_target = prepare_os_path(&target);
    let never_cancel = AtomicBool::new(false);
    let outcome = execute_with_retry(
        OperationStage::RollbackStagedOriginals,
        RetryProfile::P2StageRollback,
        &never_cancel,
        None,
        |_| fs::rename(&os_staged, &os_target),
    );
    match outcome.result {
        Ok(()) => Ok(target),
        Err(e) => Err((entry.staged.clone(), e)),
    }
}

fn cleanup_empty_stage_dirs(stage_dirs: &[PathBuf]) -> Vec<(PathBuf, String)> {
    let mut leftovers = Vec::new();
    for dir in stage_dirs.iter().rev() {
        let manifest_path = dir.join(STAGE_MANIFEST_FILENAME);
        let has_data_files = fs::read_dir(prepare_os_path(dir))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy() != STAGE_MANIFEST_FILENAME);
        if !has_data_files {
            if manifest_path.exists() {
                let _ = force_remove_file_with_retry(&manifest_path);
            }
            if let Err(e) = fs::remove_dir(prepare_os_path(dir)) {
                leftovers.push((dir.clone(), e.to_string()));
            }
        } else {
            leftovers.push((
                dir.clone(),
                "stage directory retained because unrecovered user files remain inside".to_string(),
            ));
        }
    }
    leftovers
}

fn rollback_staged_deletes(
    ctx: &TaskCtx<'_>,
    remaining_items: &[StagedDeleteEntry],
    stage_dirs: &[PathBuf],
    partial_report: Option<DeleteBatchReport>,
) {
    ctx.update(|s| {
        s.current_file_name = "Restoring cancelled items…".to_string();
    });

    let mut restore_failures: Vec<(PathBuf, io::Error)> = Vec::new();
    let mut restored_count = 0u64;
    for entry in remaining_items.iter().rev() {
        match restore_single_staged_entry(entry) {
            Ok(_) => restored_count += 1,
            Err((staged_path, err)) => restore_failures.push((staged_path, err)),
        }
    }

    let leftovers = cleanup_empty_stage_dirs(stage_dirs);
    let deleted_so_far = partial_report
        .as_ref()
        .map_or(0, |r| r.succeeded.len());
    if let Some(report) = partial_report {
        if !report.succeeded.is_empty() || !report.failed.is_empty() {
            ctx.push_completed_delete(report);
        }
    }

    if !restore_failures.is_empty() || !leftovers.is_empty() {
        let remaining_paths: Vec<PathBuf> = restore_failures
            .iter()
            .map(|(p, _)| p.clone())
            .chain(leftovers.iter().map(|(p, _)| p.clone()))
            .collect();
        let first_err_msg = restore_failures
            .first()
            .map(|(p, e)| format!("{}: {e}", p.display()))
            .or_else(|| leftovers.first().map(|(p, m)| format!("{}: {m}", p.display())))
            .unwrap_or_else(|| "rollback leftover".to_string());
        let rich = RichError::new(
            RichErrorCode::SharingOrLockViolation,
            ErrorSubsystem::DeletionEngine,
            OperationStage::RollbackStagedOriginals,
            FailureSide::Source,
            "err.delete.rollback_partial",
            "remediation.delete.restore_from_stage_dir",
        )
        .with_technical_detail(first_err_msg)
        .with_cleanup(CleanupStatus::PartialLeftovers {
            remaining_paths,
            first_platform_code: None,
            manual_action_hint_key: "hint.stage_dir_retained".to_string(),
        })
        .with_timestamp_unix_ms(now_unix_ms());
        ctx.fail_task(rich);
        return;
    }

    let status_msg = if deleted_so_far > 0 {
        format!("Cancelled: {deleted_so_far} deleted, {restored_count} restored")
    } else {
        "All items restored".to_string()
    };
    ctx.update(|s| {
        s.status = TaskStatus::Cancelled;
        s.completed_bytes = 0;
        s.buffered_bytes = 0;
        s.ram_batch_active = false;
        s.completed_files = deleted_so_far;
        s.speed_bytes_per_sec = 0.0;
        s.eta_secs = None;
        s.current_file_name = status_msg;
    });
}

fn run_delete_job(
    ctx: &TaskCtx<'_>,
    items: Vec<(PathBuf, u64)>,
    mode: DeleteMode,
    policy: &dyn SystemPathsPolicy,
    trash: &dyn TrashProvider,
) {
    let total_files = items.len();
    let total_bytes: u64 = items.iter().map(|(_, s)| *s).fold(0u64, u64::saturating_add);
    ctx.update(|s| {
        s.status = TaskStatus::Running;
        s.total_files = total_files;
        s.total_bytes = total_bytes;
    });

    let mut combined = DeleteBatchReport::default();
    let mut staged_items: Vec<StagedDeleteEntry> = Vec::new();
    let mut stage_dirs: Vec<PathBuf> = Vec::new();
    let mut manifest_by_dir: HashMap<PathBuf, Vec<StageManifestEntry>> = HashMap::new();
    let mut janitor_tx_ids: Vec<String> = Vec::new();
    let janitor = ctx.janitor();
    let mut done_bytes = 0u64;
    let mut done_files = 0usize;
    let mut last_ui_push = Instant::now() - Duration::from_millis(100);

    for (idx, (path, size)) in items.into_iter().enumerate() {
        if ctx.check_control().is_err() {
            rollback_staged_deletes(ctx, &staged_items, &stage_dirs, None);
            return;
        }
        let name = path
            .file_name()
            .map_or_else(|| path.to_string_lossy().into_owned(), |s| s.to_string_lossy().into_owned());
        if last_ui_push.elapsed() >= Duration::from_millis(60) {
            ctx.update(|s| {
                s.current_file_name = name.clone();
                s.current_file_bytes = 0;
                s.current_file_total = size;
            });
            last_ui_push = Instant::now();
        }

        if let Err(reason) = policy.check(&path) {
            combined.failed.push((path, reason.to_string()));
            done_bytes = done_bytes.saturating_add(size);
            done_files += 1;
            continue;
        }
        match fs::symlink_metadata(prepare_os_path(&path)) {
            Ok(meta) => {
                if !is_reparse_or_symlink(&meta) {
                    if let Ok(canon) = fs::canonicalize(&path) {
                        if let Err(reason) = policy.check(&canon) {
                            combined.failed.push((path, reason.to_string()));
                            done_bytes = done_bytes.saturating_add(size);
                            done_files += 1;
                            continue;
                        }
                    }
                }
            }
            Err(e) => {
                combined
                    .failed
                    .push((path.clone(), format!("cannot stat {}: {e}", path.display())));
                done_bytes = done_bytes.saturating_add(size);
                done_files += 1;
                continue;
            }
        }

        let Some(parent) = path.parent() else {
            combined
                .failed
                .push((path.clone(), "cannot delete root path".to_string()));
            done_bytes = done_bytes.saturating_add(size);
            done_files += 1;
            continue;
        };
        let stage_dir = parent.join(format!(
            ".troy_delete_stage_{}_{}",
            std::process::id(),
            ctx.task_id
        ));
        if !stage_dirs.iter().any(|d| d == &stage_dir) {
            if let Err(e) = fs::create_dir_all(prepare_os_path(&stage_dir)) {
                combined.failed.push((path, e.to_string()));
                done_bytes = done_bytes.saturating_add(size);
                done_files += 1;
                continue;
            }
            stage_dirs.push(stage_dir.clone());
        }
        let staged_name = format!("s_{idx}.dat");
        let staged_path = stage_dir.join(&staged_name);
        match fs::rename(prepare_os_path(&path), prepare_os_path(&staged_path)) {
            Ok(()) => {
                manifest_by_dir
                    .entry(stage_dir.clone())
                    .or_default()
                    .push(StageManifestEntry {
                        staged_name: staged_name.clone(),
                        original_path: path.clone(),
                    });
                staged_items.push(StagedDeleteEntry {
                    original: path,
                    staged: staged_path,
                    staged_name,
                    stage_dir,
                    size,
                });
            }
            Err(e) => {
                combined.failed.push((path, e.to_string()));
            }
        }

        done_bytes = done_bytes.saturating_add(size);
        done_files += 1;
        if done_files == total_files || last_ui_push.elapsed() >= Duration::from_millis(60) {
            ctx.update(|s| {
                s.completed_bytes = done_bytes;
                s.completed_files = done_files;
                s.current_file_bytes = size;
            });
            last_ui_push = Instant::now();
        }
    }

    for (sdir, entries) in &manifest_by_dir {
        if let Ok(mpath) = write_stage_manifest_synced(sdir, entries) {
            if let Some(ref jan) = janitor {
                let tx_id = format!("del-{}-{}-{}", std::process::id(), ctx.task_id, janitor_tx_ids.len());
                let rec = ActiveTransactionRecord {
                    tx_id: tx_id.clone(),
                    pid: std::process::id(),
                    lock_file: jan.instance_lock_path(std::process::id()),
                    created_unix_ms: now_unix_ms(),
                    kind: TransactionKind::StagedDelete {
                        stage_dir: sdir.clone(),
                        manifest_path: mpath,
                    },
                };
                if jan.register_transaction(&rec).is_ok() {
                    janitor_tx_ids.push(tx_id);
                }
            }
        }
    }

    if ctx.check_control().is_err() {
        rollback_staged_deletes(ctx, &staged_items, &stage_dirs, None);
        return;
    }

    for (i, entry) in staged_items.iter().enumerate() {
        if ctx.check_control().is_err() {
            let partial = if i > 0 || !combined.failed.is_empty() {
                Some(combined)
            } else {
                None
            };
            rollback_staged_deletes(ctx, &staged_items[i..], &stage_dirs, partial);
            return;
        }
        let _ = (&entry.staged_name, &entry.stage_dir);
        let res = match mode {
            DeleteMode::Permanent => {
                let meta = fs::symlink_metadata(prepare_os_path(&entry.staged));
                match meta {
                    Ok(m) if m.is_dir() && !is_reparse_or_symlink(&m) => {
                        remove_created_tree_bottom_up(&entry.staged)
                    }
                    _ => force_remove_file_with_retry(&entry.staged),
                }
            }
            DeleteMode::SystemTrash => match restore_single_staged_entry(entry) {
                Ok(restored_path) => trash.move_to_trash(&restored_path),
                Err((_, e)) => Err(e.to_string()),
            },
        };
        match res {
            Ok(()) => {
                combined.succeeded.push(entry.original.clone());
                combined.total_freed_bytes =
                    combined.total_freed_bytes.saturating_add(entry.size);
            }
            Err(msg) => {
                let _ = restore_single_staged_entry(entry);
                combined.failed.push((entry.original.clone(), msg));
            }
        }
    }

    let leftovers = cleanup_empty_stage_dirs(&stage_dirs);
    if leftovers.is_empty() {
        if let Some(ref jan) = janitor {
            for tx_id in &janitor_tx_ids {
                let _ = jan.mark_committed(tx_id);
            }
        }
    }

    let failed_count = combined.failed.len();
    ctx.push_completed_delete(combined);
    ctx.update(|s| {
        s.completed_bytes = done_bytes;
        s.completed_files = done_files;
        s.status = if failed_count == 0 {
            TaskStatus::Completed
        } else {
            TaskStatus::CompletedWithSkipped {
                skipped: failed_count,
            }
        };
        s.current_file_name = if failed_count == 0 {
            "Deleted successfully".to_string()
        } else {
            format!("Deleted ({failed_count} failed)")
        };
    });
}

fn part_file_path_for_task(final_path: &Path, task_id: u64) -> PathBuf {
    let parent = final_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    parent.join(build_staging_filename(
        &name,
        std::process::id(),
        task_id,
        "troy_part",
    ))
}


