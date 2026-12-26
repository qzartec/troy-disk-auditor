use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crc32fast::Hasher as Crc32Hasher;
use flate2::read::DeflateDecoder;
use serde::{Deserialize, Serialize};
use troy_model::diagnostics::{
    CleanupStatus, DataIntegrityGuarantee, ErrorSubsystem, FailureSide, OperationStage, RichError,
    RichErrorCode, Sha256Hasher,
};
use troy_model::path_norm::{classify_windows_path_bytes, WindowsPathKind};

use crate::atomic_tx::{
    build_staging_filename, sync_parent_dir, to_extended_windows_path, AtomicCommitOptions,
    AtomicFileTransaction,
};
use crate::retry_engine::{classify_os_io_error, execute_with_retry, RetryProfile};

pub const BACKUP_MANIFEST_FILENAME: &str = "troy_backup_manifest.json";
pub const DEFAULT_MAX_COMPRESSION_RATIO: f64 = 100.0;
pub const DEFAULT_MIN_BYTES_FOR_RATIO_CHECK: u64 = 64 * 1024;
pub const DEFAULT_MAX_UNCOMPRESSED_BYTES: u64 = 64 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_ENTRY_COUNT: usize = 500_000;

const SIG_LFH: u32 = 0x0403_4b50;
const SIG_CD: u32 = 0x0201_4b50;
const SIG_ZIP64_EOCD: u32 = 0x0606_4b50;
const SIG_ZIP64_LOCATOR: u32 = 0x0706_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;

const EXTRA_ID_ZIP64: u16 = 0x0001;
const EXTRA_ID_EXTENDED_TIMESTAMP: u16 = 0x5455;

const METHOD_STORE: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

const UNIX_TYPE_MASK: u32 = 0o170_000;
const UNIX_TYPE_DIR: u32 = 0o040_000;
const UNIX_TYPE_SYMLINK: u32 = 0o120_000;
const DOS_ATTR_DIRECTORY: u32 = 0x10;

const STREAM_BUF_SIZE: usize = 64 * 1024;
static RESTORE_BAK_SEQ: AtomicU64 = AtomicU64::new(1);

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreSource {
    ZipArchive(PathBuf),
    CopyDirectory(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RestoreConflictPolicy {
    #[default]
    SkipExisting,
    RestoreToNewSubfolder,
    KeepBothRenamed,
    TransactionalOverwrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RestoreLimits {
    pub max_compression_ratio: f64,
    pub min_bytes_for_ratio_check: u64,
    pub max_uncompressed_bytes: u64,
    pub max_entry_count: usize,
}

impl Default for RestoreLimits {
    fn default() -> Self {
        Self {
            max_compression_ratio: DEFAULT_MAX_COMPRESSION_RATIO,
            min_bytes_for_ratio_check: DEFAULT_MIN_BYTES_FOR_RATIO_CHECK,
            max_uncompressed_bytes: DEFAULT_MAX_UNCOMPRESSED_BYTES,
            max_entry_count: DEFAULT_MAX_ENTRY_COUNT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestoreRequest {
    pub source: RestoreSource,
    pub destination_dir: PathBuf,
    #[serde(default)]
    pub conflict_policy: RestoreConflictPolicy,
    #[serde(default)]
    pub subfolder_name: Option<String>,
    #[serde(default = "default_true")]
    pub verify_checksums: bool,
    #[serde(default)]
    pub read_back_verify: bool,
    #[serde(default = "default_true")]
    pub restore_metadata: bool,
    #[serde(default)]
    pub limits: RestoreLimits,
    #[serde(default)]
    pub available_space_override: Option<u64>,
}

impl RestoreRequest {
    #[must_use]
    pub fn new(source: RestoreSource, destination_dir: PathBuf) -> Self {
        Self {
            source,
            destination_dir,
            conflict_policy: RestoreConflictPolicy::default(),
            subfolder_name: None,
            verify_checksums: true,
            read_back_verify: false,
            restore_metadata: true,
            limits: RestoreLimits::default(),
            available_space_override: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreSecurityThreatKind {
    ZipSlipPathTraversal,
    AbsoluteOrDrivePath,
    NulByteInPath,
    ZipBombCompressionRatio,
    ZipBombSizeLimitExceeded,
    ZipBombEntryCountExceeded,
    InsufficientDiskSpace,
    MaliciousSymlinkTarget,
    ChecksumMismatch,
    UnsupportedCompressionMethod,
    CorruptArchiveStructure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreSecurityThreat {
    pub kind: RestoreSecurityThreatKind,
    pub entry_path: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreManifestEntry {
    pub relative_path: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub crc32: Option<u32>,
    #[serde(default)]
    pub sha256_hex: Option<String>,
    #[serde(default)]
    pub modified_unix_secs: Option<i64>,
    #[serde(default)]
    pub unix_mode: Option<u32>,
    #[serde(default)]
    pub symlink_target: Option<String>,
    #[serde(default)]
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RestoreBackupManifest {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<RestoreManifestEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePreflightReport {
    pub effective_destination: PathBuf,
    pub file_count: u64,
    pub dir_count: u64,
    pub symlink_count: u64,
    pub total_uncompressed_bytes: u64,
    pub total_compressed_bytes: u64,
    pub available_space_bytes: Option<u64>,
    pub conflicting_files: Vec<PathBuf>,
    pub threats: Vec<RestoreSecurityThreat>,
    pub manifest_present: bool,
    pub checksums_verified: bool,
}

impl RestorePreflightReport {
    #[must_use]
    pub fn is_safe(&self) -> bool {
        self.threats.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreProgress {
    pub total_files: u64,
    pub completed_files: u64,
    pub skipped_files: u64,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub current_entry: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreSummary {
    pub effective_destination: PathBuf,
    pub restored_files: u64,
    pub restored_dirs: u64,
    pub restored_symlinks: u64,
    pub skipped_files: u64,
    pub renamed_files: u64,
    pub overwritten_files: u64,
    pub total_bytes_restored: u64,
    pub restored_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlannedEntryKind {
    File,
    Directory,
    Symlink,
}

#[derive(Debug, Clone)]
enum PlannedPayload {
    Zip {
        data_offset: u64,
        compressed_size: u64,
        method: u16,
        expected_crc32: u32,
    },
    CopyFile {
        source_path: PathBuf,
    },
    Symlink {
        target: String,
    },
    Directory,
}

#[derive(Debug, Clone)]
struct PlannedEntry {
    relative_path: String,
    relative_segments: Vec<String>,
    kind: PlannedEntryKind,
    uncompressed_size: u64,
    modified_unix_secs: Option<i64>,
    unix_mode: Option<u32>,
    expected_sha256_hex: Option<String>,
    payload: PlannedPayload,
}

struct RestorePlan {
    report: RestorePreflightReport,
    entries: Vec<PlannedEntry>,
}

#[derive(Debug)]
struct OverwrittenBackup {
    final_path: PathBuf,
    prev_bak_path: PathBuf,
}

struct RestoreRollbackJournal {
    overwritten: Vec<OverwrittenBackup>,
    created_files: Vec<PathBuf>,
    created_dirs: Vec<PathBuf>,
}

impl RestoreRollbackJournal {
    fn new() -> Self {
        Self {
            overwritten: Vec::new(),
            created_files: Vec::new(),
            created_dirs: Vec::new(),
        }
    }

    fn record_created_dir_chain(&mut self, root: &Path, target_dir: &Path) {
        let mut missing = Vec::new();
        let mut cur = target_dir.to_path_buf();
        while cur != root {
            if fs::symlink_metadata(&cur).is_ok() {
                break;
            }
            missing.push(cur.clone());
            let Some(parent) = cur.parent() else {
                break;
            };
            if parent.as_os_str().is_empty() {
                break;
            }
            cur = parent.to_path_buf();
        }
        if fs::symlink_metadata(root).is_err() && !self.created_dirs.iter().any(|d| d == root) {
            missing.push(root.to_path_buf());
        }
        for dir in missing.into_iter().rev() {
            if !self.created_dirs.iter().any(|d| d == &dir) {
                self.created_dirs.push(dir);
            }
        }
    }

    fn commit_cleanup(&mut self) {
        let no_cancel = AtomicBool::new(false);
        for item in self.overwritten.drain(..) {
            let os_bak = prepare_os_path(&item.prev_bak_path);
            let _ = remove_file_with_retry(&os_bak, RetryProfile::P2LocalLock, &no_cancel);
        }
        self.created_files.clear();
        self.created_dirs.clear();
    }

    fn rollback_all(&mut self) -> CleanupStatus {
        let no_cancel = AtomicBool::new(false);
        let mut remaining = Vec::new();
        let mut restored_count = 0u64;

        for path in self.created_files.drain(..).rev() {
            let os_path = prepare_os_path(&path);
            if remove_file_with_retry(&os_path, RetryProfile::P2LocalLock, &no_cancel).is_err()
                && fs::symlink_metadata(&os_path).is_ok()
            {
                remaining.push(path);
            }
        }

        for item in self.overwritten.drain(..).rev() {
            let os_final = prepare_os_path(&item.final_path);
            let os_bak = prepare_os_path(&item.prev_bak_path);
            if fs::symlink_metadata(&os_bak).is_err() {
                continue;
            }
            if fs::symlink_metadata(&os_final).is_ok() {
                let _ = remove_file_with_retry(&os_final, RetryProfile::P2LocalLock, &no_cancel);
            }
            let outcome = execute_with_retry(
                OperationStage::RollbackStagedOriginals,
                RetryProfile::P2StageRollback,
                &no_cancel,
                None,
                |_| fs::rename(&os_bak, &os_final),
            );
            match outcome.result {
                Ok(()) => {
                    restored_count = restored_count.saturating_add(1);
                    if let Some(parent) = item
                        .final_path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                    {
                        let _ = sync_parent_dir(parent);
                    }
                }
                Err(_) => {
                    remaining.push(item.prev_bak_path);
                }
            }
        }

        for dir in self.created_dirs.drain(..).rev() {
            let os_dir = prepare_os_path(&dir);
            let _ = fs::remove_dir(&os_dir);
        }

        if !remaining.is_empty() {
            CleanupStatus::PartialLeftovers {
                remaining_paths: remaining,
                first_platform_code: None,
                manual_action_hint_key: "restore.cleanup.partial_leftovers".to_string(),
            }
        } else if restored_count > 0 {
            CleanupStatus::RestoredFromStaging { restored_count }
        } else {
            CleanupStatus::Clean
        }
    }
}

pub fn preflight_restore(req: &RestoreRequest) -> Result<RestorePreflightReport, Box<RichError>> {
    let plan = build_restore_plan(req)?;
    Ok(plan.report)
}

pub fn execute_restore<F>(
    req: &RestoreRequest,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<RestoreSummary, Box<RichError>>
where
    F: FnMut(&RestoreProgress),
{
    execute_restore_impl(req, cancel, &mut on_progress)
}

fn execute_restore_impl(
    req: &RestoreRequest,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&RestoreProgress),
) -> Result<RestoreSummary, Box<RichError>> {
    if cancel.load(Ordering::Acquire) {
        return Err(make_cancelled_error(
            &req.destination_dir,
            CleanupStatus::Clean,
        ));
    }

    let plan = build_restore_plan(req)?;
    if !plan.report.threats.is_empty() {
        return Err(threat_list_to_rich_error(
            &req.destination_dir,
            &plan.report.threats,
        ));
    }

    let effective_dest = plan.report.effective_destination.clone();
    let total_files = plan.report.file_count;
    let total_bytes = plan.report.total_uncompressed_bytes;

    let mut journal = RestoreRollbackJournal::new();
    let mut summary = RestoreSummary {
        effective_destination: effective_dest.clone(),
        restored_files: 0,
        restored_dirs: 0,
        restored_symlinks: 0,
        skipped_files: 0,
        renamed_files: 0,
        overwritten_files: 0,
        total_bytes_restored: 0,
        restored_paths: Vec::new(),
    };

    let mut progress = RestoreProgress {
        total_files,
        completed_files: 0,
        skipped_files: 0,
        total_bytes,
        completed_bytes: 0,
        current_entry: String::new(),
    };

    let mut zip_file = match &req.source {
        RestoreSource::ZipArchive(path) => Some(
            File::open(prepare_os_path(path))
                .map_err(|e| map_src_io(e, OperationStage::OpenSourceFile, path))?,
        ),
        RestoreSource::CopyDirectory(_) => None,
    };

    if fs::symlink_metadata(prepare_os_path(&effective_dest)).is_err() {
        journal.record_created_dir_chain(&effective_dest, &effective_dest);
        if let Err(e) = fs::create_dir_all(prepare_os_path(&effective_dest)) {
            let cleanup = journal.rollback_all();
            return Err(io_error_to_rich_error(
                &e,
                OperationStage::CreateStagingTemp,
                FailureSide::Destination,
                Some(&effective_dest),
                cleanup,
            ));
        }
    }

    let exec_result: Result<(), Box<RichError>> = (|| {
        for entry in &plan.entries {
            if cancel.load(Ordering::Acquire) {
                return Err(make_cancelled_error(&effective_dest, CleanupStatus::Clean));
            }

            progress.current_entry = entry.relative_path.clone();
            on_progress(&progress);

            let raw_target = join_segments(&effective_dest, &entry.relative_segments);
            verify_target_within_dest(&effective_dest, &raw_target, &entry.relative_path)?;

            match entry.kind {
                PlannedEntryKind::Directory => {
                    if fs::symlink_metadata(prepare_os_path(&raw_target)).is_err() {
                        journal.record_created_dir_chain(&effective_dest, &raw_target);
                        fs::create_dir_all(prepare_os_path(&raw_target))
                            .map_err(|e| map_dest_io(e, OperationStage::CreateStagingTemp, &raw_target))?;
                        if req.restore_metadata {
                            apply_unix_permissions(&raw_target, entry.unix_mode, true);
                        }
                        summary.restored_dirs = summary.restored_dirs.saturating_add(1);
                        summary.restored_paths.push(raw_target);
                    }
                }
                PlannedEntryKind::Symlink => {
                    let PlannedPayload::Symlink { ref target } = entry.payload else {
                        continue;
                    };
                    let Some(resolved_target) = resolve_conflict_target(
                        &raw_target,
                        req.conflict_policy,
                        &mut summary,
                        &mut journal,
                    )?
                    else {
                        progress.skipped_files = progress.skipped_files.saturating_add(1);
                        on_progress(&progress);
                        continue;
                    };

                    ensure_parent_dir(&effective_dest, &resolved_target, &mut journal)?;
                    let is_overwriting = journal
                        .overwritten
                        .iter()
                        .any(|b| b.final_path == resolved_target);
                    create_validated_symlink(&resolved_target, target)?;
                    if !is_overwriting {
                        journal.created_files.push(resolved_target.clone());
                    }
                    summary.restored_symlinks = summary.restored_symlinks.saturating_add(1);
                    summary.restored_paths.push(resolved_target);
                }
                PlannedEntryKind::File => {
                    let Some(resolved_target) = resolve_conflict_target(
                        &raw_target,
                        req.conflict_policy,
                        &mut summary,
                        &mut journal,
                    )?
                    else {
                        progress.skipped_files = progress.skipped_files.saturating_add(1);
                        on_progress(&progress);
                        continue;
                    };

                    ensure_parent_dir(&effective_dest, &resolved_target, &mut journal)?;
                    let is_overwriting = journal
                        .overwritten
                        .iter()
                        .any(|b| b.final_path == resolved_target);

                    let written = write_entry_atomically(
                        entry,
                        &resolved_target,
                        zip_file.as_mut(),
                        req,
                        cancel,
                        &mut progress,
                        on_progress,
                    )?;

                    if !is_overwriting {
                        journal.created_files.push(resolved_target.clone());
                    }

                    if req.restore_metadata {
                        apply_file_metadata(
                            &resolved_target,
                            entry.modified_unix_secs,
                            entry.unix_mode,
                        );
                    }

                    summary.restored_files = summary.restored_files.saturating_add(1);
                    summary.total_bytes_restored =
                        summary.total_bytes_restored.saturating_add(written);
                    summary.restored_paths.push(resolved_target);
                    progress.completed_files = progress.completed_files.saturating_add(1);
                    on_progress(&progress);
                }
            }
        }
        Ok(())
    })();

    if let Err(mut err) = exec_result {
        let cleanup = journal.rollback_all();
        err.cleanup = cleanup;
        err.integrity.originals_intact = true;
        err.integrity.previous_artifact_intact = true;
        return Err(err);
    }

    journal.commit_cleanup();
    Ok(summary)
}

fn build_restore_plan(req: &RestoreRequest) -> Result<RestorePlan, Box<RichError>> {
    validate_destination_root(&req.destination_dir)?;

    let effective_destination = resolve_effective_destination(req)?;

    let mut report = RestorePreflightReport {
        effective_destination: effective_destination.clone(),
        file_count: 0,
        dir_count: 0,
        symlink_count: 0,
        total_uncompressed_bytes: 0,
        total_compressed_bytes: 0,
        available_space_bytes: None,
        conflicting_files: Vec::new(),
        threats: Vec::new(),
        manifest_present: false,
        checksums_verified: req.verify_checksums,
    };

    let entries = match &req.source {
        RestoreSource::ZipArchive(zip_path) => {
            plan_zip_source(zip_path, req, &effective_destination, &mut report)?
        }
        RestoreSource::CopyDirectory(dir_path) => {
            plan_copy_dir_source(dir_path, req, &effective_destination, &mut report)?
        }
    };

    let avail = req
        .available_space_override
        .or_else(|| probe_available_space_for_dest(&effective_destination));
    report.available_space_bytes = avail;

    if let Some(free) = avail {
        if report.total_uncompressed_bytes > free {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::InsufficientDiskSpace,
                entry_path: effective_destination.to_string_lossy().into_owned(),
                detail: format!(
                    "required {} bytes exceeds available {} bytes",
                    report.total_uncompressed_bytes, free
                ),
            });
        }
    }

    for entry in &entries {
        if entry.kind == PlannedEntryKind::Directory {
            continue;
        }
        let target = join_segments(&effective_destination, &entry.relative_segments);
        if fs::symlink_metadata(prepare_os_path(&target)).is_ok() {
            report.conflicting_files.push(target);
        }
    }

    Ok(RestorePlan { report, entries })
}

fn validate_destination_root(dest: &Path) -> Result<(), Box<RichError>> {
    let raw = dest.to_string_lossy();
    if raw.trim().is_empty() || raw.as_bytes().contains(&0) {
        return Err(Box::new(
            RichError::new(
                RichErrorCode::InvalidPathSyntax,
                ErrorSubsystem::RestoreEngine,
                OperationStage::PreflightValidation,
                FailureSide::Destination,
                "restore.error.invalid_destination",
                "restore.remediation.choose_valid_destination",
            )
            .with_path(dest)
            .with_technical_detail("destination directory is empty or contains NUL byte"),
        ));
    }

    match classify_windows_path_bytes(&raw) {
        WindowsPathKind::BlockedDeviceNamespace { .. }
        | WindowsPathKind::MalformedExtendedEmpty => {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::DeviceNamespaceBlocked,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::PreflightValidation,
                    FailureSide::Destination,
                    "restore.error.device_namespace_blocked",
                    "restore.remediation.choose_valid_destination",
                )
                .with_path(dest)
                .with_technical_detail("Windows device namespace path is blocked"),
            ));
        }
        _ => {}
    }

    if let Ok(meta) = fs::symlink_metadata(prepare_os_path(dest)) {
        if !meta.is_dir() {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::InvalidPathSyntax,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::PreflightValidation,
                    FailureSide::Destination,
                    "restore.error.destination_not_directory",
                    "restore.remediation.choose_valid_destination",
                )
                .with_path(dest)
                .with_technical_detail("destination path exists and is not a directory"),
            ));
        }
    }

    Ok(())
}

fn resolve_effective_destination(req: &RestoreRequest) -> Result<PathBuf, Box<RichError>> {
    if req.conflict_policy != RestoreConflictPolicy::RestoreToNewSubfolder {
        return Ok(req.destination_dir.clone());
    }

    let base_name = if let Some(ref custom) = req.subfolder_name {
        let trimmed = custom.trim();
        if trimmed.is_empty()
            || trimmed == "."
            || trimmed == ".."
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed.contains('\0')
            || has_drive_prefix_bytes(trimmed.as_bytes())
        {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::InvalidPathSyntax,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::PreflightValidation,
                    FailureSide::Destination,
                    "restore.error.invalid_subfolder",
                    "restore.remediation.choose_valid_subfolder",
                )
                .with_path(&req.destination_dir)
                .with_technical_detail(format!("invalid restore subfolder name: {custom}")),
            ));
        }
        trimmed.to_string()
    } else {
        let src_path = match &req.source {
            RestoreSource::ZipArchive(p) | RestoreSource::CopyDirectory(p) => p,
        };
        let stem = src_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "backup".to_string());
        format!("{stem}_restored")
    };

    let candidate = req.destination_dir.join(&base_name);
    if fs::symlink_metadata(prepare_os_path(&candidate)).is_err() {
        return Ok(candidate);
    }
    for idx in 1u32..10_000 {
        let next = req.destination_dir.join(format!("{base_name}_{idx}"));
        if fs::symlink_metadata(prepare_os_path(&next)).is_err() {
            return Ok(next);
        }
    }
    let seq = RESTORE_BAK_SEQ.fetch_add(1, Ordering::Relaxed);
    Ok(req.destination_dir.join(format!("{base_name}_{seq}")))
}

fn probe_available_space_for_dest(dest: &Path) -> Option<u64> {
    let mut cursor = Some(dest);
    while let Some(path) = cursor {
        if path.exists() {
            if let Ok(avail) = crate::backup::query_available_space(path) {
                return Some(avail);
            }
        }
        cursor = path.parent();
    }
    None
}

fn plan_zip_source(
    zip_path: &Path,
    req: &RestoreRequest,
    effective_dest: &Path,
    report: &mut RestorePreflightReport,
) -> Result<Vec<PlannedEntry>, Box<RichError>> {
    let mut file = File::open(prepare_os_path(zip_path))
        .map_err(|e| map_src_io(e, OperationStage::OpenSourceFile, zip_path))?;
    let file_size = file
        .metadata()
        .map_err(|e| map_src_io(e, OperationStage::OpenSourceFile, zip_path))?
        .len();

    let parsed = match parse_zip_central_directory(&mut file, file_size, req.limits.max_entry_count)
    {
        Ok(p) => p,
        Err(ZipParseFailure::EntryCountExceeded { found, limit }) => {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::ZipBombEntryCountExceeded,
                entry_path: zip_path.to_string_lossy().into_owned(),
                detail: format!("archive contains {found} entries, exceeding limit {limit}"),
            });
            return Ok(Vec::new());
        }
        Err(ZipParseFailure::Corrupt(detail)) => {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::CorruptArchiveStructure,
                entry_path: zip_path.to_string_lossy().into_owned(),
                detail,
            });
            return Ok(Vec::new());
        }
    };

    let mut manifest_map: HashMap<String, RestoreManifestEntry> = HashMap::new();
    for raw_rec in &parsed {
        if raw_rec.name == BACKUP_MANIFEST_FILENAME {
            if let Ok(data_offset) = read_lfh_data_offset(&mut file, raw_rec.local_header_offset) {
                if let Ok((bytes, crc, _)) = read_zip_entry_to_vec(
                    &mut file,
                    data_offset,
                    raw_rec.compressed_size,
                    raw_rec.method,
                    16 * 1024 * 1024,
                ) {
                    if crc == raw_rec.crc32 {
                        if let Ok(manifest) = serde_json::from_slice::<RestoreBackupManifest>(&bytes)
                        {
                            report.manifest_present = true;
                            for m in manifest.entries {
                                manifest_map.insert(m.relative_path.clone(), m);
                            }
                        }
                    }
                }
            }
        }
    }

    let mut planned = Vec::with_capacity(parsed.len());
    let mut running_uncompressed = 0u64;
    let mut running_compressed = 0u64;

    for raw_rec in parsed {
        if raw_rec.name == BACKUP_MANIFEST_FILENAME {
            continue;
        }

        let is_dir_flag = raw_rec.name.ends_with('/')
            || ((raw_rec.unix_mode.unwrap_or(0) & UNIX_TYPE_MASK) == UNIX_TYPE_DIR)
            || (raw_rec.external_attrs & DOS_ATTR_DIRECTORY) != 0;
        let is_symlink = (raw_rec.unix_mode.unwrap_or(0) & UNIX_TYPE_MASK) == UNIX_TYPE_SYMLINK;

        let segments = match validate_relative_entry_path(&raw_rec.name, is_dir_flag) {
            Ok(segs) => segs,
            Err(threat) => {
                report.threats.push(threat);
                continue;
            }
        };

        let target_path = join_segments(effective_dest, &segments);
        if let Err(threat) = check_lexical_and_canonical_containment(
            effective_dest,
            &target_path,
            &raw_rec.name,
        ) {
            report.threats.push(threat);
            continue;
        }

        if raw_rec.method != METHOD_STORE && raw_rec.method != METHOD_DEFLATE {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::UnsupportedCompressionMethod,
                entry_path: raw_rec.name.clone(),
                detail: format!("unsupported ZIP compression method {}", raw_rec.method),
            });
            continue;
        }

        running_uncompressed = running_uncompressed.saturating_add(raw_rec.uncompressed_size);
        running_compressed = running_compressed.saturating_add(raw_rec.compressed_size);

        if running_uncompressed > req.limits.max_uncompressed_bytes {
            report.threats.push(RestoreSecurityThreat {
                kind: RestoreSecurityThreatKind::ZipBombSizeLimitExceeded,
                entry_path: raw_rec.name.clone(),
                detail: format!(
                    "cumulative uncompressed size {running_uncompressed} exceeds limit {}",
                    req.limits.max_uncompressed_bytes
                ),
            });
            continue;
        }

        if let Some(threat) = check_compression_ratio(
            &raw_rec.name,
            raw_rec.uncompressed_size,
            raw_rec.compressed_size,
            &req.limits,
        ) {
            report.threats.push(threat);
            continue;
        }

        let data_offset = match read_lfh_data_offset(&mut file, raw_rec.local_header_offset) {
            Ok(off) => off,
            Err(detail) => {
                report.threats.push(make_threat(
                    RestoreSecurityThreatKind::CorruptArchiveStructure,
                    raw_rec.name.clone(),
                    detail,
                ));
                continue;
            }
        };

        let data_end = data_offset.saturating_add(raw_rec.compressed_size);
        if data_end > file_size {
            report.threats.push(make_threat(
                RestoreSecurityThreatKind::CorruptArchiveStructure,
                raw_rec.name.clone(),
                "entry compressed payload extends past archive EOF",
            ));
            continue;
        }

        let manifest_entry = manifest_map.get(&raw_rec.name);

        if is_symlink {
            let link_cap = raw_rec.uncompressed_size.clamp(4096, 64 * 1024);
            match read_zip_entry_to_vec(
                &mut file,
                data_offset,
                raw_rec.compressed_size,
                raw_rec.method,
                link_cap,
            ) {
                Ok((bytes, crc, _)) => {
                    if req.verify_checksums && crc != raw_rec.crc32 {
                        report.threats.push(make_threat(
                            RestoreSecurityThreatKind::ChecksumMismatch,
                            raw_rec.name.clone(),
                            format!(
                                "symlink CRC32 mismatch: expected {:08x}, got {:08x}",
                                raw_rec.crc32, crc
                            ),
                        ));
                        continue;
                    }
                    let Ok(target_str) = String::from_utf8(bytes) else {
                        report.threats.push(make_threat(
                            RestoreSecurityThreatKind::MaliciousSymlinkTarget,
                            raw_rec.name.clone(),
                            "symlink target is not valid UTF-8",
                        ));
                        continue;
                    };
                    register_planned_symlink(
                        raw_rec.name,
                        segments,
                        target_str,
                        raw_rec.modified_unix_secs,
                        raw_rec.unix_mode,
                        report,
                        &mut planned,
                    );
                }
                Err(detail) => {
                    report.threats.push(make_threat(
                        RestoreSecurityThreatKind::CorruptArchiveStructure,
                        raw_rec.name.clone(),
                        detail,
                    ));
                }
            }
        } else if is_dir_flag {
            report.dir_count = report.dir_count.saturating_add(1);
            planned.push(PlannedEntry {
                relative_path: raw_rec.name,
                relative_segments: segments,
                kind: PlannedEntryKind::Directory,
                uncompressed_size: 0,
                modified_unix_secs: raw_rec.modified_unix_secs,
                unix_mode: raw_rec.unix_mode,
                expected_sha256_hex: None,
                payload: PlannedPayload::Directory,
            });
        } else {
            let expected_sha256 = manifest_entry.and_then(|m| m.sha256_hex.clone());
            if req.verify_checksums {
                let entry_cap = req
                    .limits
                    .max_uncompressed_bytes
                    .min(raw_rec.uncompressed_size.saturating_add(1));
                match verify_zip_entry_stream(
                    &mut file,
                    data_offset,
                    raw_rec.compressed_size,
                    raw_rec.method,
                    entry_cap,
                ) {
                    Ok((actual_size, actual_crc, actual_sha)) => {
                        if actual_size != raw_rec.uncompressed_size {
                            report.threats.push(RestoreSecurityThreat {
                                kind: RestoreSecurityThreatKind::ZipBombSizeLimitExceeded,
                                entry_path: raw_rec.name.clone(),
                                detail: format!(
                                    "actual decompressed size {actual_size} differs from header {}",
                                    raw_rec.uncompressed_size
                                ),
                            });
                            continue;
                        }
                        if actual_crc != raw_rec.crc32 {
                            report.threats.push(RestoreSecurityThreat {
                                kind: RestoreSecurityThreatKind::ChecksumMismatch,
                                entry_path: raw_rec.name.clone(),
                                detail: format!(
                                    "CRC32 mismatch: expected {:08x}, got {:08x}",
                                    raw_rec.crc32, actual_crc
                                ),
                            });
                            continue;
                        }
                        if let Some(ref exp_sha) = expected_sha256 {
                            if !exp_sha.eq_ignore_ascii_case(&actual_sha) {
                                report.threats.push(RestoreSecurityThreat {
                                    kind: RestoreSecurityThreatKind::ChecksumMismatch,
                                    entry_path: raw_rec.name.clone(),
                                    detail: format!(
                                        "SHA-256 mismatch: expected {exp_sha}, got {actual_sha}"
                                    ),
                                });
                                continue;
                            }
                        }
                    }
                    Err(StreamVerifyError::SizeCapExceeded { limit }) => {
                        report.threats.push(RestoreSecurityThreat {
                            kind: RestoreSecurityThreatKind::ZipBombSizeLimitExceeded,
                            entry_path: raw_rec.name.clone(),
                            detail: format!("decompressed stream exceeded cap of {limit} bytes"),
                        });
                        continue;
                    }
                    Err(StreamVerifyError::Io(detail)) => {
                        report.threats.push(make_threat(
                            RestoreSecurityThreatKind::CorruptArchiveStructure,
                            raw_rec.name.clone(),
                            detail,
                        ));
                        continue;
                    }
                }
            }

            report.file_count = report.file_count.saturating_add(1);
            planned.push(PlannedEntry {
                relative_path: raw_rec.name,
                relative_segments: segments,
                kind: PlannedEntryKind::File,
                uncompressed_size: raw_rec.uncompressed_size,
                modified_unix_secs: raw_rec.modified_unix_secs,
                unix_mode: raw_rec.unix_mode,
                expected_sha256_hex: expected_sha256,
                payload: PlannedPayload::Zip {
                    data_offset,
                    compressed_size: raw_rec.compressed_size,
                    method: raw_rec.method,
                    expected_crc32: raw_rec.crc32,
                },
            });
        }
    }

    report.total_uncompressed_bytes = running_uncompressed;
    report.total_compressed_bytes = running_compressed;
    Ok(planned)
}

fn plan_copy_dir_source(
    dir_path: &Path,
    req: &RestoreRequest,
    effective_dest: &Path,
    report: &mut RestorePreflightReport,
) -> Result<Vec<PlannedEntry>, Box<RichError>> {
    let meta = fs::symlink_metadata(prepare_os_path(dir_path)).map_err(|e| {
        io_error_to_rich_error(
            &e,
            OperationStage::OpenSourceFile,
            FailureSide::Source,
            Some(dir_path),
            CleanupStatus::Clean,
        )
    })?;
    if !meta.is_dir() {
        return Err(Box::new(
            RichError::new(
                RichErrorCode::InvalidPathSyntax,
                ErrorSubsystem::RestoreEngine,
                OperationStage::PreflightValidation,
                FailureSide::Source,
                "restore.error.source_not_directory",
                "restore.remediation.choose_valid_source",
            )
            .with_path(dir_path)
            .with_technical_detail("copy restore source is not a directory"),
        ));
    }

    let manifest_path = dir_path.join(BACKUP_MANIFEST_FILENAME);
    let mut manifest_map: HashMap<String, RestoreManifestEntry> = HashMap::new();
    let mut manifest_symlinks: Vec<RestoreManifestEntry> = Vec::new();
    if fs::symlink_metadata(prepare_os_path(&manifest_path)).is_ok() {
        match fs::read(prepare_os_path(&manifest_path))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<RestoreBackupManifest>(&bytes).ok())
        {
            Some(manifest) => {
                report.manifest_present = true;
                for entry in manifest.entries {
                    if entry.symlink_target.is_some() {
                        manifest_symlinks.push(entry);
                    } else {
                        manifest_map.insert(entry.relative_path.clone(), entry);
                    }
                }
            }
            None => {
                report.threats.push(RestoreSecurityThreat {
                    kind: RestoreSecurityThreatKind::CorruptArchiveStructure,
                    entry_path: BACKUP_MANIFEST_FILENAME.to_string(),
                    detail: "troy_backup_manifest.json is unreadable or malformed JSON".to_string(),
                });
                return Ok(Vec::new());
            }
        }
    }

    let mut planned = Vec::new();
    let mut running_uncompressed = 0u64;
    let mut stack: Vec<(PathBuf, Vec<String>)> = vec![(dir_path.to_path_buf(), Vec::new())];

    while let Some((cur_dir, rel_segs)) = stack.pop() {
        let read_dir = fs::read_dir(prepare_os_path(&cur_dir))
            .map_err(|e| map_src_io(e, OperationStage::SourceDiscoveryWalk, &cur_dir))?;

        let mut children: Vec<fs::DirEntry> = Vec::new();
        for item in read_dir {
            let entry =
                item.map_err(|e| map_src_io(e, OperationStage::SourceDiscoveryWalk, &cur_dir))?;
            children.push(entry);
        }
        children.sort_by_key(fs::DirEntry::file_name);

        for child in children {
            if planned.len() >= req.limits.max_entry_count {
                report.threats.push(RestoreSecurityThreat {
                    kind: RestoreSecurityThreatKind::ZipBombEntryCountExceeded,
                    entry_path: cur_dir.to_string_lossy().into_owned(),
                    detail: format!(
                        "copy directory exceeds entry count limit {}",
                        req.limits.max_entry_count
                    ),
                });
                return Ok(planned);
            }

            let name = child.file_name().to_string_lossy().into_owned();
            if rel_segs.is_empty() && name == BACKUP_MANIFEST_FILENAME {
                continue;
            }
            let child_path = child.path();
            let child_meta = fs::symlink_metadata(prepare_os_path(&child_path))
                .map_err(|e| map_src_io(e, OperationStage::SourceDiscoveryWalk, &child_path))?;

            let mut next_segs = rel_segs.clone();
            next_segs.push(name);
            let rel_path_str = next_segs.join("/");

            let validated_segs =
                match validate_relative_entry_path(&rel_path_str, child_meta.is_dir()) {
                    Ok(s) => s,
                    Err(threat) => {
                        report.threats.push(threat);
                        continue;
                    }
                };
            let target_path = join_segments(effective_dest, &validated_segs);
            if let Err(threat) = check_lexical_and_canonical_containment(
                effective_dest,
                &target_path,
                &rel_path_str,
            ) {
                report.threats.push(threat);
                continue;
            }

            let mtime = child_meta.modified().ok().and_then(system_time_to_unix_secs);
            let unix_mode = extract_unix_mode(&child_meta);

            if child_meta.file_type().is_symlink() {
                match fs::read_link(prepare_os_path(&child_path)) {
                    Ok(link_target) => register_planned_symlink(
                        rel_path_str,
                        validated_segs,
                        link_target.to_string_lossy().into_owned(),
                        mtime,
                        unix_mode,
                        report,
                        &mut planned,
                    ),
                    Err(e) => report.threats.push(make_threat(
                        RestoreSecurityThreatKind::MaliciousSymlinkTarget,
                        rel_path_str,
                        format!("unable to read symlink target: {e}"),
                    )),
                }
            } else if child_meta.is_dir() {
                report.dir_count = report.dir_count.saturating_add(1);
                planned.push(PlannedEntry {
                    relative_path: rel_path_str,
                    relative_segments: validated_segs,
                    kind: PlannedEntryKind::Directory,
                    uncompressed_size: 0,
                    modified_unix_secs: mtime,
                    unix_mode,
                    expected_sha256_hex: None,
                    payload: PlannedPayload::Directory,
                });
                stack.push((child_path, next_segs));
            } else if child_meta.is_file() {
                let len = child_meta.len();
                running_uncompressed = running_uncompressed.saturating_add(len);
                if running_uncompressed > req.limits.max_uncompressed_bytes {
                    report.threats.push(RestoreSecurityThreat {
                        kind: RestoreSecurityThreatKind::ZipBombSizeLimitExceeded,
                        entry_path: rel_path_str,
                        detail: format!(
                            "total copy size {running_uncompressed} exceeds limit {}",
                            req.limits.max_uncompressed_bytes
                        ),
                    });
                    continue;
                }

                let m_entry = manifest_map.get(&rel_path_str);
                let expected_sha256 = m_entry.and_then(|m| m.sha256_hex.clone());
                if req.verify_checksums {
                    if let Some(m) = m_entry {
                        if let Err(threat) = verify_copy_file_against_manifest(
                            &child_path,
                            &rel_path_str,
                            m,
                        ) {
                            report.threats.push(threat);
                            continue;
                        }
                    }
                }

                report.file_count = report.file_count.saturating_add(1);
                planned.push(PlannedEntry {
                    relative_path: rel_path_str,
                    relative_segments: validated_segs,
                    kind: PlannedEntryKind::File,
                    uncompressed_size: len,
                    modified_unix_secs: m_entry.and_then(|m| m.modified_unix_secs).or(mtime),
                    unix_mode: m_entry.and_then(|m| m.unix_mode).or(unix_mode),
                    expected_sha256_hex: expected_sha256,
                    payload: PlannedPayload::CopyFile {
                        source_path: child_path,
                    },
                });
            }
        }
    }

    for m_sym in manifest_symlinks {
        let Some(ref target_str) = m_sym.symlink_target else {
            continue;
        };
        if planned
            .iter()
            .any(|p| p.relative_path == m_sym.relative_path)
        {
            continue;
        }
        let validated_segs = match validate_relative_entry_path(&m_sym.relative_path, false) {
            Ok(s) => s,
            Err(threat) => {
                report.threats.push(threat);
                continue;
            }
        };
        register_planned_symlink(
            m_sym.relative_path,
            validated_segs,
            target_str.clone(),
            m_sym.modified_unix_secs,
            m_sym.unix_mode,
            report,
            &mut planned,
        );
    }

    report.total_uncompressed_bytes = running_uncompressed;
    report.total_compressed_bytes = running_uncompressed;
    Ok(planned)
}

fn register_planned_symlink(
    relative_path: String,
    relative_segments: Vec<String>,
    target_str: String,
    modified_unix_secs: Option<i64>,
    unix_mode: Option<u32>,
    report: &mut RestorePreflightReport,
    planned: &mut Vec<PlannedEntry>,
) {
    if let Err(threat) = validate_symlink_target(&relative_path, &relative_segments, &target_str) {
        report.threats.push(threat);
        return;
    }
    report.symlink_count = report.symlink_count.saturating_add(1);
    planned.push(PlannedEntry {
        relative_path,
        relative_segments,
        kind: PlannedEntryKind::Symlink,
        uncompressed_size: target_str.len() as u64,
        modified_unix_secs,
        unix_mode,
        expected_sha256_hex: None,
        payload: PlannedPayload::Symlink { target: target_str },
    });
}

fn verify_copy_file_against_manifest(
    path: &Path,
    rel_path: &str,
    manifest: &RestoreManifestEntry,
) -> Result<(), RestoreSecurityThreat> {
    let mut file = File::open(prepare_os_path(path)).map_err(|e| {
        make_threat(
            RestoreSecurityThreatKind::CorruptArchiveStructure,
            rel_path,
            format!("failed to open source file for verification: {e}"),
        )
    })?;
    let (total, act_crc, act_sha) = drain_zip_stream(&mut file, u64::MAX, None).map_err(|e| {
        let msg = match e {
            StreamVerifyError::Io(m) => m,
            StreamVerifyError::SizeCapExceeded { limit } => format!("exceeded {limit}"),
        };
        make_threat(
            RestoreSecurityThreatKind::CorruptArchiveStructure,
            rel_path,
            format!("failed to read source file for verification: {msg}"),
        )
    })?;

    if manifest.size_bytes > 0 && total != manifest.size_bytes {
        return Err(make_threat(
            RestoreSecurityThreatKind::ChecksumMismatch,
            rel_path,
            format!(
                "file size mismatch: manifest={} actual={total}",
                manifest.size_bytes
            ),
        ));
    }
    if let Some(exp_crc) = manifest.crc32 {
        if act_crc != exp_crc {
            return Err(make_threat(
                RestoreSecurityThreatKind::ChecksumMismatch,
                rel_path,
                format!("CRC32 mismatch: expected {exp_crc:08x}, got {act_crc:08x}"),
            ));
        }
    }
    if let Some(ref exp_sha) = manifest.sha256_hex {
        if !exp_sha.eq_ignore_ascii_case(&act_sha) {
            return Err(make_threat(
                RestoreSecurityThreatKind::ChecksumMismatch,
                rel_path,
                format!("SHA-256 mismatch: expected {exp_sha}, got {act_sha}"),
            ));
        }
    }
    Ok(())
}

fn make_threat(
    kind: RestoreSecurityThreatKind,
    entry_path: impl Into<String>,
    detail: impl Into<String>,
) -> RestoreSecurityThreat {
    RestoreSecurityThreat {
        kind,
        entry_path: entry_path.into(),
        detail: detail.into(),
    }
}

fn validate_relative_entry_path(
    raw: &str,
    is_dir: bool,
) -> Result<Vec<String>, RestoreSecurityThreat> {
    if raw.is_empty() {
        return Err(make_threat(
            RestoreSecurityThreatKind::ZipSlipPathTraversal,
            raw,
            "archive entry path is empty",
        ));
    }
    if raw.as_bytes().contains(&0) {
        return Err(make_threat(
            RestoreSecurityThreatKind::NulByteInPath,
            raw,
            "archive entry path contains NUL byte",
        ));
    }

    if raw.starts_with('/')
        || raw.starts_with('\\')
        || raw.starts_with(r"\\?\")
        || raw.starts_with(r"\\.\")
    {
        return Err(make_threat(
            RestoreSecurityThreatKind::AbsoluteOrDrivePath,
            raw,
            "archive entry path is absolute or uses device prefix",
        ));
    }

    if has_drive_prefix_bytes(raw.as_bytes()) {
        return Err(make_threat(
            RestoreSecurityThreatKind::AbsoluteOrDrivePath,
            raw,
            "archive entry path contains Windows drive letter prefix",
        ));
    }

    let normalized = raw.replace('\\', "/");
    let trimmed = if is_dir {
        normalized.trim_end_matches('/')
    } else {
        normalized.as_str()
    };

    let mut segments = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(make_threat(
                RestoreSecurityThreatKind::ZipSlipPathTraversal,
                raw,
                "archive entry path contains parent directory traversal '..'",
            ));
        }
        if has_drive_prefix_bytes(seg.as_bytes()) {
            return Err(make_threat(
                RestoreSecurityThreatKind::AbsoluteOrDrivePath,
                raw,
                "archive entry segment contains drive prefix",
            ));
        }
        segments.push(seg.to_string());
    }

    if segments.is_empty() {
        return Err(make_threat(
            RestoreSecurityThreatKind::ZipSlipPathTraversal,
            raw,
            "archive entry path has no valid path components",
        ));
    }

    Ok(segments)
}

fn validate_symlink_target(
    entry_path: &str,
    entry_segments: &[String],
    target: &str,
) -> Result<(), RestoreSecurityThreat> {
    if target.is_empty() || target.as_bytes().contains(&0) {
        return Err(make_threat(
            RestoreSecurityThreatKind::MaliciousSymlinkTarget,
            entry_path,
            "symlink target is empty or contains NUL byte",
        ));
    }
    if target.starts_with('/')
        || target.starts_with('\\')
        || has_drive_prefix_bytes(target.as_bytes())
    {
        return Err(make_threat(
            RestoreSecurityThreatKind::MaliciousSymlinkTarget,
            entry_path,
            format!("symlink target must be relative, got: {target}"),
        ));
    }

    let mut depth: isize = entry_segments.len().saturating_sub(1) as isize;
    for seg in target.replace('\\', "/").split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            depth -= 1;
            if depth < 0 {
                return Err(make_threat(
                    RestoreSecurityThreatKind::MaliciousSymlinkTarget,
                    entry_path,
                    format!("symlink target escapes destination root: {target}"),
                ));
            }
        } else {
            if has_drive_prefix_bytes(seg.as_bytes()) {
                return Err(make_threat(
                    RestoreSecurityThreatKind::MaliciousSymlinkTarget,
                    entry_path,
                    format!("symlink target contains drive prefix: {target}"),
                ));
            }
            depth += 1;
        }
    }

    Ok(())
}

fn check_lexical_and_canonical_containment(
    dest_root: &Path,
    target_path: &Path,
    entry_name: &str,
) -> Result<(), RestoreSecurityThreat> {
    if let Ok(canon_root) = fs::canonicalize(prepare_os_path(dest_root)) {
        if let Some(resolved) = canonicalize_nearest_existing_ancestor(target_path) {
            if !resolved.starts_with(&canon_root) {
                return Err(RestoreSecurityThreat {
                    kind: RestoreSecurityThreatKind::ZipSlipPathTraversal,
                    entry_path: entry_name.to_string(),
                    detail: "canonical target path escapes destination root".to_string(),
                });
            }
        }
    }
    Ok(())
}

fn verify_target_within_dest(
    dest_root: &Path,
    target_path: &Path,
    entry_name: &str,
) -> Result<(), Box<RichError>> {
    check_lexical_and_canonical_containment(dest_root, target_path, entry_name).map_err(|threat| {
        Box::new(
            RichError::new(
                RichErrorCode::InvalidPathSyntax,
                ErrorSubsystem::RestoreEngine,
                OperationStage::PreflightValidation,
                FailureSide::Destination,
                "restore.error.zip_slip_blocked",
                "restore.remediation.inspect_archive",
            )
            .with_path(target_path)
            .with_technical_detail(threat.detail),
        )
    })
}

fn canonicalize_nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    if let Ok(c) = fs::canonicalize(prepare_os_path(path)) {
        return Some(c);
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let parent = cur.parent()?;
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(canon_parent) = fs::canonicalize(prepare_os_path(parent)) {
            let mut out = canon_parent;
            for seg in tail.into_iter().rev() {
                out.push(seg);
            }
            return Some(out);
        }
        cur = parent;
    }
    None
}

fn check_compression_ratio(
    entry_name: &str,
    uncompressed: u64,
    compressed: u64,
    limits: &RestoreLimits,
) -> Option<RestoreSecurityThreat> {
    if uncompressed < limits.min_bytes_for_ratio_check {
        return None;
    }
    let ratio = if compressed == 0 {
        f64::INFINITY
    } else {
        uncompressed as f64 / compressed as f64
    };
    if ratio > limits.max_compression_ratio {
        Some(RestoreSecurityThreat {
            kind: RestoreSecurityThreatKind::ZipBombCompressionRatio,
            entry_path: entry_name.to_string(),
            detail: format!(
                "compression ratio {ratio:.1}:1 exceeds limit {:.1}:1 ({uncompressed} / {compressed} bytes)",
                limits.max_compression_ratio
            ),
        })
    } else {
        None
    }
}

fn resolve_conflict_target(
    raw_target: &Path,
    policy: RestoreConflictPolicy,
    summary: &mut RestoreSummary,
    journal: &mut RestoreRollbackJournal,
) -> Result<Option<PathBuf>, Box<RichError>> {
    let exists = fs::symlink_metadata(prepare_os_path(raw_target)).is_ok();
    if !exists {
        return Ok(Some(raw_target.to_path_buf()));
    }

    match policy {
        RestoreConflictPolicy::SkipExisting => {
            summary.skipped_files = summary.skipped_files.saturating_add(1);
            Ok(None)
        }
        RestoreConflictPolicy::RestoreToNewSubfolder => Ok(Some(raw_target.to_path_buf())),
        RestoreConflictPolicy::KeepBothRenamed => {
            let renamed = allocate_non_colliding_sibling(raw_target);
            summary.renamed_files = summary.renamed_files.saturating_add(1);
            Ok(Some(renamed))
        }
        RestoreConflictPolicy::TransactionalOverwrite => {
            let parent = raw_target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let final_name = raw_target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".to_string());
            let pid = std::process::id();
            let seq = RESTORE_BAK_SEQ.fetch_add(1, Ordering::Relaxed);
            let bak_name = build_staging_filename(&final_name, pid, seq, "prev_bak");
            let prev_bak_path = parent.join(bak_name);

            let os_final = prepare_os_path(raw_target);
            let os_bak = prepare_os_path(&prev_bak_path);
            let no_cancel = AtomicBool::new(false);
            let outcome = execute_with_retry(
                OperationStage::ThreePhaseAtomicSwap,
                RetryProfile::P2LocalLock,
                &no_cancel,
                None,
                |_| fs::rename(&os_final, &os_bak),
            );
            outcome
                .result
                .map_err(|e| map_dest_io(e, OperationStage::ThreePhaseAtomicSwap, raw_target))?;

            journal.overwritten.push(OverwrittenBackup {
                final_path: raw_target.to_path_buf(),
                prev_bak_path,
            });
            summary.overwritten_files = summary.overwritten_files.saturating_add(1);
            Ok(Some(raw_target.to_path_buf()))
        }
    }
}

fn allocate_non_colliding_sibling(path: &Path) -> PathBuf {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "restored".to_string());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned());

    for idx in 1u32..100_000 {
        let name = match &ext {
            Some(e) => format!("{stem} ({idx}).{e}"),
            None => format!("{stem} ({idx})"),
        };
        let candidate = parent.join(name);
        if fs::symlink_metadata(prepare_os_path(&candidate)).is_err() {
            return candidate;
        }
    }
    let seq = RESTORE_BAK_SEQ.fetch_add(1, Ordering::Relaxed);
    parent.join(format!("{stem} ({seq})"))
}

#[allow(clippy::too_many_arguments)]
fn write_entry_atomically(
    entry: &PlannedEntry,
    dest_path: &Path,
    zip_file: Option<&mut File>,
    req: &RestoreRequest,
    cancel: &AtomicBool,
    progress: &mut RestoreProgress,
    on_progress: &mut dyn FnMut(&RestoreProgress),
) -> Result<u64, Box<RichError>> {
    let mut tx = AtomicFileTransaction::create(dest_path)
        .map_err(|e| map_dest_io(e, OperationStage::CreateStagingTemp, dest_path))?;

    let mut expected_crc: Option<u32> = None;

    let written = match &entry.payload {
        PlannedPayload::Zip {
            data_offset,
            compressed_size,
            method,
            expected_crc32,
        } => {
            expected_crc = Some(*expected_crc32);
            let zf = zip_file.ok_or_else(|| {
                map_src_io(
                    io::Error::other("missing zip handle"),
                    OperationStage::ReadSourceStream,
                    dest_path,
                )
            })?;
            zf.seek(SeekFrom::Start(*data_offset))
                .map_err(|e| map_src_io(e, OperationStage::ReadSourceStream, dest_path))?;
            let mut limited = zf.take(*compressed_size);
            if *method == METHOD_STORE {
                stream_copy_checked(
                    &mut limited,
                    &mut tx,
                    entry.uncompressed_size,
                    cancel,
                    progress,
                    on_progress,
                    dest_path,
                )?
            } else {
                let mut decoder = DeflateDecoder::new(limited);
                stream_copy_checked(
                    &mut decoder,
                    &mut tx,
                    entry.uncompressed_size,
                    cancel,
                    progress,
                    on_progress,
                    dest_path,
                )?
            }
        }
        PlannedPayload::CopyFile { source_path } => {
            let mut src = File::open(prepare_os_path(source_path))
                .map_err(|e| map_src_io(e, OperationStage::OpenSourceFile, source_path))?;
            stream_copy_checked(
                &mut src,
                &mut tx,
                entry.uncompressed_size,
                cancel,
                progress,
                on_progress,
                dest_path,
            )?
        }
        PlannedPayload::Symlink { .. } | PlannedPayload::Directory => 0,
    };

    if cancel.load(Ordering::Acquire) {
        let _ = tx.abort();
        return Err(make_cancelled_error(dest_path, CleanupStatus::NotApplicable));
    }

    let receipt = tx
        .commit(AtomicCommitOptions {
            read_back_verify: req.read_back_verify,
            retry_profile: RetryProfile::P2LocalLock,
            cancel: Some(cancel),
        })
        .map_err(|e| {
            if cancel.load(Ordering::Acquire) {
                make_cancelled_error(dest_path, CleanupStatus::NotApplicable)
            } else {
                map_dest_io(e, OperationStage::ThreePhaseAtomicSwap, dest_path)
            }
        })?;

    if req.verify_checksums {
        verify_written_receipt(
            dest_path,
            receipt.crc32,
            &receipt.sha256_hex,
            expected_crc,
            entry.expected_sha256_hex.as_deref(),
        )?;
    }

    Ok(written)
}

fn verify_written_receipt(
    dest_path: &Path,
    actual_crc: u32,
    actual_sha: &str,
    expected_crc: Option<u32>,
    expected_sha: Option<&str>,
) -> Result<(), Box<RichError>> {
    if let Some(exp_crc) = expected_crc {
        if actual_crc != exp_crc {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::CorruptArchiveOrChecksumMismatch,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::VerifyArtifactIntegrity,
                    FailureSide::Source,
                    "restore.error.checksum_mismatch",
                    "restore.remediation.verify_backup",
                )
                .with_path(dest_path)
                .with_technical_detail(format!(
                    "post-write CRC32 mismatch: expected {exp_crc:08x}, got {actual_crc:08x}"
                )),
            ));
        }
    }
    if let Some(exp_sha) = expected_sha {
        if !exp_sha.eq_ignore_ascii_case(actual_sha) {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::CorruptArchiveOrChecksumMismatch,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::VerifyArtifactIntegrity,
                    FailureSide::Source,
                    "restore.error.checksum_mismatch",
                    "restore.remediation.verify_backup",
                )
                .with_path(dest_path)
                .with_technical_detail(format!(
                    "post-write SHA-256 mismatch: expected {exp_sha}, got {actual_sha}"
                )),
            ));
        }
    }
    Ok(())
}

fn ensure_parent_dir(
    effective_dest: &Path,
    resolved_target: &Path,
    journal: &mut RestoreRollbackJournal,
) -> Result<(), Box<RichError>> {
    if let Some(parent) = resolved_target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        if fs::symlink_metadata(prepare_os_path(parent)).is_err() {
            journal.record_created_dir_chain(effective_dest, parent);
            fs::create_dir_all(prepare_os_path(parent))
                .map_err(|e| map_dest_io(e, OperationStage::CreateStagingTemp, parent))?;
        }
    }
    Ok(())
}

fn map_src_io(err: io::Error, stage: OperationStage, path: &Path) -> Box<RichError> {
    io_error_to_rich_error(
        &err,
        stage,
        FailureSide::Source,
        Some(path),
        CleanupStatus::NotApplicable,
    )
}

fn map_dest_io(err: io::Error, stage: OperationStage, path: &Path) -> Box<RichError> {
    io_error_to_rich_error(
        &err,
        stage,
        FailureSide::Destination,
        Some(path),
        CleanupStatus::NotApplicable,
    )
}

fn stream_copy_checked(
    reader: &mut dyn Read,
    tx: &mut AtomicFileTransaction,
    expected_bytes: u64,
    cancel: &AtomicBool,
    progress: &mut RestoreProgress,
    on_progress: &mut dyn FnMut(&RestoreProgress),
    dest_path: &Path,
) -> Result<u64, Box<RichError>> {
    let mut buf = [0u8; STREAM_BUF_SIZE];
    let mut written = 0u64;

    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(make_cancelled_error(dest_path, CleanupStatus::NotApplicable));
        }

        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(map_src_io(e, OperationStage::ReadSourceStream, dest_path)),
        };

        written = written.saturating_add(n as u64);
        if written > expected_bytes {
            return Err(Box::new(
                RichError::new(
                    RichErrorCode::CorruptArchiveOrChecksumMismatch,
                    ErrorSubsystem::RestoreEngine,
                    OperationStage::WriteStagingStream,
                    FailureSide::Source,
                    "restore.error.zip_bomb_detected",
                    "restore.remediation.inspect_archive",
                )
                .with_path(dest_path)
                .with_technical_detail(format!(
                    "decompressed stream exceeded declared size {expected_bytes}"
                )),
            ));
        }

        tx.write_all(&buf[..n])
            .map_err(|e| map_dest_io(e, OperationStage::WriteStagingStream, dest_path))?;

        progress.completed_bytes = progress.completed_bytes.saturating_add(n as u64);
        on_progress(progress);
    }

    Ok(written)
}

fn create_validated_symlink(link_path: &Path, target: &str) -> Result<(), Box<RichError>> {
    let os_link = prepare_os_path(link_path);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, &os_link).map_err(|e| {
            io_error_to_rich_error(
                &e,
                OperationStage::WriteStagingStream,
                FailureSide::Destination,
                Some(link_path),
                CleanupStatus::NotApplicable,
            )
        })
    }
    #[cfg(windows)]
    {
        let res = std::os::windows::fs::symlink_file(target, &os_link);
        res.map_err(|e| {
            if e.raw_os_error() == Some(1314) {
                Box::new(
                    RichError::new(
                        RichErrorCode::ElevationRequiredOrCancelled,
                        ErrorSubsystem::RestoreEngine,
                        OperationStage::WriteStagingStream,
                        FailureSide::Destination,
                        "restore.error.symlink_privilege_required",
                        "restore.remediation.enable_developer_mode_or_admin",
                    )
                    .with_path(link_path)
                    .with_technical_detail(e.to_string()),
                )
            } else {
                map_dest_io(e, OperationStage::WriteStagingStream, link_path)
            }
        })
    }
}

fn apply_file_metadata(path: &Path, modified_unix_secs: Option<i64>, unix_mode: Option<u32>) {
    if let Some(secs) = modified_unix_secs {
        if let Some(st) = unix_secs_to_system_time(secs) {
            if let Ok(file) = OpenOptions::new().write(true).open(prepare_os_path(path)) {
                let _ = file.set_modified(st);
            }
        }
    }
    apply_unix_permissions(path, unix_mode, false);
}

fn apply_unix_permissions(path: &Path, unix_mode: Option<u32>, is_dir: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(mode) = unix_mode {
            let perm_bits = mode & 0o7777;
            if perm_bits != 0 {
                let effective = if is_dir {
                    perm_bits | 0o700
                } else {
                    perm_bits
                };
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(effective));
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, unix_mode, is_dir);
    }
}

fn extract_unix_mode(meta: &fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

fn unix_secs_to_system_time(secs: i64) -> Option<SystemTime> {
    if secs >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_secs(secs as u64))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_secs(secs.unsigned_abs()))
    }
}

fn system_time_to_unix_secs(st: SystemTime) -> Option<i64> {
    match st.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).ok(),
        Err(e) => i64::try_from(e.duration().as_secs()).ok().map(|v| -v),
    }
}

struct RawZipCdRecord {
    name: String,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    crc32: u32,
    method: u16,
    external_attrs: u32,
    unix_mode: Option<u32>,
    modified_unix_secs: Option<i64>,
}

enum ZipParseFailure {
    EntryCountExceeded { found: u64, limit: usize },
    Corrupt(String),
}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

fn parse_zip_central_directory(
    reader: &mut dyn ReadSeek,
    file_size: u64,
    max_entry_count: usize,
) -> Result<Vec<RawZipCdRecord>, ZipParseFailure> {
    if file_size < 22 {
        return Err(ZipParseFailure::Corrupt(
            "ZIP archive is smaller than minimum 22-byte EOCD record".to_string(),
        ));
    }

    let tail_len = file_size.min(65_577) as usize;
    let tail_start = file_size - tail_len as u64;
    reader
        .seek(SeekFrom::Start(tail_start))
        .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
    let mut tail = vec![0u8; tail_len];
    reader
        .read_exact(&mut tail)
        .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;

    let eocd_sig_bytes = SIG_EOCD.to_le_bytes();
    let mut eocd_rel = None;
    let mut idx = tail_len.saturating_sub(22);
    loop {
        if tail[idx..idx + 4] == eocd_sig_bytes {
            let comment_len = usize::from(
                read_u16_le(&tail, idx + 20)
                    .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?,
            );
            if idx + 22 + comment_len == tail_len {
                eocd_rel = Some(idx);
                break;
            }
        }
        if idx == 0 {
            break;
        }
        idx -= 1;
    }

    let eocd_rel = eocd_rel.ok_or_else(|| {
        ZipParseFailure::Corrupt("ZIP End of Central Directory (EOCD) not found".to_string())
    })?;
    let eocd_abs = tail_start + eocd_rel as u64;

    let eocd_entries = u64::from(
        read_u16_le(&tail, eocd_rel + 10).map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?,
    );
    let eocd_cd_size = u64::from(
        read_u32_le(&tail, eocd_rel + 12).map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?,
    );
    let eocd_cd_offset = u64::from(
        read_u32_le(&tail, eocd_rel + 16).map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?,
    );

    let needs_zip64 = eocd_entries == u64::from(u16::MAX)
        || eocd_cd_size == u64::from(u32::MAX)
        || eocd_cd_offset == u64::from(u32::MAX);

    let (entry_count, cd_size, cd_offset, cd_end_limit) = if eocd_abs >= 20 {
        let locator_abs = eocd_abs - 20;
        let loc_rel = (locator_abs - tail_start) as usize;
        let locator = &tail[loc_rel..loc_rel + 20];
        let sig = le_u32(locator, 0);
        if sig == SIG_ZIP64_LOCATOR {
            let z64_offset = le_u64(locator, 8);
            if z64_offset.saturating_add(56) > locator_abs {
                return Err(ZipParseFailure::Corrupt(
                    "ZIP64 EOCD offset points past ZIP64 locator".to_string(),
                ));
            }
            reader
                .seek(SeekFrom::Start(z64_offset))
                .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
            let mut z64 = [0u8; 56];
            reader
                .read_exact(&mut z64)
                .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
            if le_u32(&z64, 0) != SIG_ZIP64_EOCD {
                return Err(ZipParseFailure::Corrupt(
                    "invalid ZIP64 EOCD signature".to_string(),
                ));
            }
            let z64_entries = le_u64(&z64, 32);
            let z64_cd_size = le_u64(&z64, 40);
            let z64_cd_offset = le_u64(&z64, 48);
            (z64_entries, z64_cd_size, z64_cd_offset, z64_offset)
        } else if needs_zip64 {
            return Err(ZipParseFailure::Corrupt(
                "EOCD has ZIP64 sentinels but ZIP64 locator is missing".to_string(),
            ));
        } else {
            (eocd_entries, eocd_cd_size, eocd_cd_offset, eocd_abs)
        }
    } else if needs_zip64 {
        return Err(ZipParseFailure::Corrupt(
            "EOCD has ZIP64 sentinels in archive too small for ZIP64 locator".to_string(),
        ));
    } else {
        (eocd_entries, eocd_cd_size, eocd_cd_offset, eocd_abs)
    };

    if entry_count > max_entry_count as u64 {
        return Err(ZipParseFailure::EntryCountExceeded {
            found: entry_count,
            limit: max_entry_count,
        });
    }

    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or_else(|| ZipParseFailure::Corrupt("ZIP Central Directory overflow".to_string()))?;
    if cd_end > cd_end_limit || cd_end > file_size {
        return Err(ZipParseFailure::Corrupt(
            "ZIP Central Directory extends past EOCD or file end".to_string(),
        ));
    }

    reader
        .seek(SeekFrom::Start(cd_offset))
        .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;

    let mut records = Vec::with_capacity(entry_count as usize);
    let mut consumed = 0u64;
    let mut fixed = [0u8; 46];
    let mut var_buf = Vec::new();

    for _ in 0..entry_count {
        if consumed.saturating_add(46) > cd_size {
            return Err(ZipParseFailure::Corrupt(
                "ZIP Central Directory truncated mid-record".to_string(),
            ));
        }
        reader
            .read_exact(&mut fixed)
            .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
        if le_u32(&fixed, 0) != SIG_CD {
            return Err(ZipParseFailure::Corrupt(
                "invalid Central Directory entry signature".to_string(),
            ));
        }

        let version_made_by = le_u16(&fixed, 4);
        let method = le_u16(&fixed, 10);
        let dos_time = le_u16(&fixed, 12);
        let dos_date = le_u16(&fixed, 14);
        let crc32 = le_u32(&fixed, 16);
        let comp32 = le_u32(&fixed, 20);
        let uncomp32 = le_u32(&fixed, 24);
        let name_len = usize::from(le_u16(&fixed, 28));
        let extra_len = usize::from(le_u16(&fixed, 30));
        let comment_len = usize::from(le_u16(&fixed, 32));
        let external_attrs = le_u32(&fixed, 38);
        let lfh_offset32 = le_u32(&fixed, 42);

        let var_len = name_len + extra_len + comment_len;
        if consumed.saturating_add(46 + var_len as u64) > cd_size {
            return Err(ZipParseFailure::Corrupt(
                "ZIP Central Directory variable fields exceed cd_size".to_string(),
            ));
        }
        var_buf.resize(var_len, 0);
        reader
            .read_exact(&mut var_buf)
            .map_err(|e| ZipParseFailure::Corrupt(e.to_string()))?;
        consumed += 46 + var_len as u64;

        let name_slice = &var_buf[..name_len];
        let name = String::from_utf8(name_slice.to_vec())
            .map_err(|_| ZipParseFailure::Corrupt("ZIP entry filename is not valid UTF-8".to_string()))?;
        let extra_slice = &var_buf[name_len..name_len + extra_len];

        let need_uncomp = uncomp32 == u32::MAX;
        let need_comp = comp32 == u32::MAX;
        let need_offset = lfh_offset32 == u32::MAX;
        let (uncompressed_size, compressed_size, local_header_offset) =
            if need_uncomp || need_comp || need_offset {
                let z64 = parse_zip64_extra(extra_slice, need_uncomp, need_comp, need_offset)
                    .map_err(ZipParseFailure::Corrupt)?;
                (
                    z64.uncompressed.unwrap_or_else(|| u64::from(uncomp32)),
                    z64.compressed.unwrap_or_else(|| u64::from(comp32)),
                    z64.offset.unwrap_or_else(|| u64::from(lfh_offset32)),
                )
            } else {
                (
                    u64::from(uncomp32),
                    u64::from(comp32),
                    u64::from(lfh_offset32),
                )
            };

        let host_os = version_made_by >> 8;
        let unix_mode = if host_os == 3 {
            Some(external_attrs >> 16)
        } else {
            let candidate = external_attrs >> 16;
            if candidate != 0 {
                Some(candidate)
            } else {
                None
            }
        };

        let modified_unix_secs = parse_extended_timestamp_extra(extra_slice)
            .or_else(|| dos_datetime_to_unix_secs(dos_time, dos_date));

        records.push(RawZipCdRecord {
            name,
            compressed_size,
            uncompressed_size,
            local_header_offset,
            crc32,
            method,
            external_attrs,
            unix_mode,
            modified_unix_secs,
        });
    }

    Ok(records)
}

fn read_lfh_data_offset(reader: &mut dyn ReadSeek, lfh_offset: u64) -> Result<u64, String> {
    reader
        .seek(SeekFrom::Start(lfh_offset))
        .map_err(|e| format!("failed to seek to LFH at {lfh_offset}: {e}"))?;
    let mut lfh = [0u8; 30];
    reader
        .read_exact(&mut lfh)
        .map_err(|e| format!("truncated LFH at {lfh_offset}: {e}"))?;
    let sig = read_u32_le(&lfh, 0).map_err(|e| e.to_string())?;
    if sig != SIG_LFH {
        return Err(format!("invalid LFH signature at offset {lfh_offset}"));
    }
    let name_len = u64::from(read_u16_le(&lfh, 26).map_err(|e| e.to_string())?);
    let extra_len = u64::from(read_u16_le(&lfh, 28).map_err(|e| e.to_string())?);
    Ok(lfh_offset
        .saturating_add(30)
        .saturating_add(name_len)
        .saturating_add(extra_len))
}

fn drain_zip_stream(
    reader: &mut dyn Read,
    max_bytes: u64,
    mut collect: Option<&mut Vec<u8>>,
) -> Result<(u64, u32, String), StreamVerifyError> {
    let mut crc = Crc32Hasher::new();
    let mut sha = Sha256Hasher::new();
    let mut buf = [0u8; STREAM_BUF_SIZE];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| StreamVerifyError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            return Err(StreamVerifyError::SizeCapExceeded { limit: max_bytes });
        }
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
        if let Some(ref mut out) = collect {
            out.extend_from_slice(&buf[..n]);
        }
    }
    Ok((total, crc.finalize(), sha.finalize_hex()))
}

fn read_zip_entry_to_vec(
    reader: &mut dyn ReadSeek,
    data_offset: u64,
    compressed_size: u64,
    method: u16,
    max_bytes: u64,
) -> Result<(Vec<u8>, u32, String), String> {
    reader
        .seek(SeekFrom::Start(data_offset))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut limited = reader.take(compressed_size);
    let res = if method == METHOD_STORE {
        drain_zip_stream(&mut limited, max_bytes, Some(&mut out))
    } else {
        let mut dec = DeflateDecoder::new(limited);
        drain_zip_stream(&mut dec, max_bytes, Some(&mut out))
    };
    match res {
        Ok((_, crc, sha)) => Ok((out, crc, sha)),
        Err(StreamVerifyError::SizeCapExceeded { limit }) => {
            Err(format!("entry exceeded max buffer size {limit}"))
        }
        Err(StreamVerifyError::Io(msg)) => Err(msg),
    }
}

enum StreamVerifyError {
    SizeCapExceeded { limit: u64 },
    Io(String),
}

fn verify_zip_entry_stream(
    reader: &mut dyn ReadSeek,
    data_offset: u64,
    compressed_size: u64,
    method: u16,
    max_bytes: u64,
) -> Result<(u64, u32, String), StreamVerifyError> {
    reader
        .seek(SeekFrom::Start(data_offset))
        .map_err(|e| StreamVerifyError::Io(e.to_string()))?;
    let mut limited = reader.take(compressed_size);
    if method == METHOD_STORE {
        drain_zip_stream(&mut limited, max_bytes, None)
    } else {
        let mut dec = DeflateDecoder::new(limited);
        drain_zip_stream(&mut dec, max_bytes, None)
    }
}

struct Zip64ExtraFields {
    uncompressed: Option<u64>,
    compressed: Option<u64>,
    offset: Option<u64>,
}

fn parse_zip64_extra(
    extra: &[u8],
    need_uncomp: bool,
    need_comp: bool,
    need_offset: bool,
) -> Result<Zip64ExtraFields, String> {
    let mut cursor = 0usize;
    while cursor + 4 <= extra.len() {
        let header_id = read_u16_le(extra, cursor).map_err(|e| e.to_string())?;
        let data_size = usize::from(read_u16_le(extra, cursor + 2).map_err(|e| e.to_string())?);
        let data_start = cursor + 4;
        let data_end = data_start.saturating_add(data_size);
        if data_end > extra.len() {
            return Err("truncated ZIP extra field in Central Directory".to_string());
        }
        if header_id == EXTRA_ID_ZIP64 {
            let payload = &extra[data_start..data_end];
            let mut pos = 0usize;
            let uncompressed = if need_uncomp {
                let v = read_u64_le(payload, pos).map_err(|e| e.to_string())?;
                pos += 8;
                Some(v)
            } else {
                None
            };
            let compressed = if need_comp {
                let v = read_u64_le(payload, pos).map_err(|e| e.to_string())?;
                pos += 8;
                Some(v)
            } else {
                None
            };
            let offset = if need_offset {
                let v = read_u64_le(payload, pos).map_err(|e| e.to_string())?;
                Some(v)
            } else {
                None
            };
            return Ok(Zip64ExtraFields {
                uncompressed,
                compressed,
                offset,
            });
        }
        cursor = data_end;
    }
    Err("missing 0x0001 ZIP64 extra field for 32-bit sentinel".to_string())
}

fn parse_extended_timestamp_extra(extra: &[u8]) -> Option<i64> {
    let mut cursor = 0usize;
    while cursor + 4 <= extra.len() {
        let header_id = read_u16_le(extra, cursor).ok()?;
        let data_size = usize::from(read_u16_le(extra, cursor + 2).ok()?);
        let data_start = cursor + 4;
        let data_end = data_start.saturating_add(data_size);
        if data_end > extra.len() {
            return None;
        }
        if header_id == EXTRA_ID_EXTENDED_TIMESTAMP && data_size >= 5 {
            let flags = extra[data_start];
            if (flags & 0x01) != 0 {
                let mtime_raw = read_u32_le(extra, data_start + 1).ok()? as i32;
                return Some(i64::from(mtime_raw));
            }
        }
        cursor = data_end;
    }
    None
}

fn dos_datetime_to_unix_secs(dos_time: u16, dos_date: u16) -> Option<i64> {
    let day = i64::from(dos_date & 0x1F);
    let month = i64::from((dos_date >> 5) & 0x0F);
    let year = i64::from((dos_date >> 9) & 0x7F) + 1980;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let second = i64::from((dos_time & 0x1F) * 2);
    let minute = i64::from((dos_time >> 5) & 0x3F);
    let hour = i64::from((dos_time >> 11) & 0x1F);
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m_adj = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

fn has_drive_prefix_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn join_segments(root: &Path, segments: &[String]) -> PathBuf {
    let mut out = root.to_path_buf();
    for seg in segments {
        out.push(seg);
    }
    out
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

fn remove_file_with_retry(
    path: &Path,
    profile: RetryProfile,
    cancel: &AtomicBool,
) -> io::Result<()> {
    let outcome = execute_with_retry(
        OperationStage::UnlinkPermanent,
        profile,
        cancel,
        None,
        |_| match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
    );
    outcome.result
}

fn le_u16(slice: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([slice[offset], slice[offset + 1]])
}

fn le_u32(slice: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        slice[offset],
        slice[offset + 1],
        slice[offset + 2],
        slice[offset + 3],
    ])
}

fn le_u64(slice: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        slice[offset],
        slice[offset + 1],
        slice[offset + 2],
        slice[offset + 3],
        slice[offset + 4],
        slice[offset + 5],
        slice[offset + 6],
        slice[offset + 7],
    ])
}

fn read_u16_le(slice: &[u8], offset: usize) -> io::Result<u16> {
    let bytes: [u8; 2] = slice
        .get(offset..offset + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated u16"))?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32_le(slice: &[u8], offset: usize) -> io::Result<u32> {
    let bytes: [u8; 4] = slice
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated u32"))?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64_le(slice: &[u8], offset: usize) -> io::Result<u64> {
    let bytes: [u8; 8] = slice
        .get(offset..offset + 8)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "truncated u64"))?;
    Ok(u64::from_le_bytes(bytes))
}

fn make_cancelled_error(path: &Path, cleanup: CleanupStatus) -> Box<RichError> {
    Box::new(
        RichError::new(
            RichErrorCode::CancelledByUser,
            ErrorSubsystem::RestoreEngine,
            OperationStage::WriteStagingStream,
            FailureSide::Destination,
            "restore.error.cancelled",
            "restore.remediation.retry",
        )
        .with_path(path)
        .with_integrity(DataIntegrityGuarantee::all_intact())
        .with_cleanup(cleanup)
        .with_technical_detail("restore operation cancelled by user"),
    )
}

fn io_error_to_rich_error(
    err: &io::Error,
    stage: OperationStage,
    side: FailureSide,
    path: Option<&Path>,
    cleanup: CleanupStatus,
) -> Box<RichError> {
    let classified = classify_os_io_error(err, stage);
    let mut rich = RichError::new(
        classified.code,
        ErrorSubsystem::RestoreEngine,
        stage,
        side,
        "restore.error.io_failed",
        "restore.remediation.check_permissions_and_space",
    )
    .with_integrity(DataIntegrityGuarantee::all_intact())
    .with_cleanup(cleanup)
    .with_technical_detail(err.to_string());
    if let Some(p) = path {
        rich = rich.with_path(p);
    }
    if let Some(pcode) = classified.platform_code {
        rich = rich.with_platform_code(pcode);
    }
    Box::new(rich)
}

fn threat_list_to_rich_error(dest: &Path, threats: &[RestoreSecurityThreat]) -> Box<RichError> {
    let first = &threats[0];
    let code = match first.kind {
        RestoreSecurityThreatKind::ZipSlipPathTraversal
        | RestoreSecurityThreatKind::AbsoluteOrDrivePath
        | RestoreSecurityThreatKind::NulByteInPath
        | RestoreSecurityThreatKind::MaliciousSymlinkTarget => RichErrorCode::InvalidPathSyntax,
        RestoreSecurityThreatKind::InsufficientDiskSpace => RichErrorCode::DiskFullEnospc,
        RestoreSecurityThreatKind::ZipBombEntryCountExceeded => RichErrorCode::ZipEntryLimitExceeded,
        RestoreSecurityThreatKind::ZipBombCompressionRatio
        | RestoreSecurityThreatKind::ZipBombSizeLimitExceeded
        | RestoreSecurityThreatKind::ChecksumMismatch
        | RestoreSecurityThreatKind::UnsupportedCompressionMethod
        | RestoreSecurityThreatKind::CorruptArchiveStructure => {
            RichErrorCode::CorruptArchiveOrChecksumMismatch
        }
    };
    let side = if first.kind == RestoreSecurityThreatKind::InsufficientDiskSpace {
        FailureSide::Destination
    } else {
        FailureSide::Source
    };
    let detail = threats
        .iter()
        .map(|t| format!("[{:?}] {}: {}", t.kind, t.entry_path, t.detail))
        .collect::<Vec<_>>()
        .join("; ");
    Box::new(
        RichError::new(
            code,
            ErrorSubsystem::RestoreEngine,
            OperationStage::PreflightValidation,
            side,
            "restore.error.preflight_blocked",
            "restore.remediation.inspect_archive",
        )
        .with_path(dest)
        .with_integrity(DataIntegrityGuarantee::all_intact())
        .with_cleanup(CleanupStatus::Clean)
        .with_technical_detail(detail),
    )
}


