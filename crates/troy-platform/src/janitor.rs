use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use troy_model::diagnostics::OperationStage;

use crate::atomic_tx::{AtomicCommitOptions, AtomicFileTransaction};
use crate::retry_engine::{execute_with_retry, RetryProfile};

pub const ACTIVE_TRANSACTIONS_FILENAME: &str = "active-transactions.jsonl";
pub const STAGE_MANIFEST_FILENAME: &str = "stage_manifest.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageManifestEntry {
    pub staged_name: String,
    pub original_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageManifest {
    pub pid: u32,
    pub created_unix_ms: u64,
    pub entries: Vec<StageManifestEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransactionKind {
    StagedDelete {
        stage_dir: PathBuf,
        manifest_path: PathBuf,
    },
    AtomicFileSwap {
        temp_path: PathBuf,
        final_path: PathBuf,
        prev_bak_path: Option<PathBuf>,
    },
    ResumableCopyWal {
        job_id: String,
        manifest_path: PathBuf,
        wal_path: PathBuf,
        current_part_path: Option<PathBuf>,
    },
    StandaloneTemp {
        temp_path: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTransactionRecord {
    pub tx_id: String,
    pub pid: u32,
    pub lock_file: PathBuf,
    pub created_unix_ms: u64,
    pub kind: TransactionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum JournalEvent {
    Begin(ActiveTransactionRecord),
    Commit { tx_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumableWalBackup {
    pub job_id: String,
    pub manifest_path: PathBuf,
    pub wal_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JanitorRecoveryReport {
    pub restored_from_staging: Vec<PathBuf>,
    pub restored_prev_bak: Vec<PathBuf>,
    pub removed_temp_files: Vec<PathBuf>,
    pub removed_stale_locks: Vec<PathBuf>,
    pub resumable_wal_backups: Vec<ResumableWalBackup>,
    pub reclaimed_bytes: u64,
    pub failed_cleanups: Vec<(PathBuf, String)>,
    pub active_other_instances: usize,
}

impl JanitorRecoveryReport {
    #[must_use]
    pub fn has_recovered_items(&self) -> bool {
        !self.restored_from_staging.is_empty()
            || !self.restored_prev_bak.is_empty()
            || !self.removed_temp_files.is_empty()
            || !self.resumable_wal_backups.is_empty()
    }
}

pub struct InstanceLockGuard {
    lock_path: PathBuf,
    _file: File,
}

impl InstanceLockGuard {
    #[must_use]
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }
}

impl Drop for InstanceLockGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            unlock_file_windows(&self._file);
        }
        #[cfg(unix)]
        {
            let _ = rustix::fs::flock(&self._file, rustix::fs::FlockOperation::Unlock);
        }
    }
}

#[cfg(windows)]
fn try_lock_file_exclusive(file: &File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_IO_PENDING, ERROR_LOCK_VIOLATION, HANDLE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        LockFileEx(
            file.as_raw_handle() as HANDLE,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    };
    if ok != 0 {
        return Ok(true);
    }
    let err = unsafe { GetLastError() };
    if err == ERROR_LOCK_VIOLATION || err == ERROR_IO_PENDING {
        Ok(false)
    } else {
        Err(io::Error::from_raw_os_error(err as i32))
    }
}

#[cfg(windows)]
fn unlock_file_windows(file: &File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    let _ = unsafe {
        UnlockFileEx(
            file.as_raw_handle() as HANDLE,
            0,
            u32::MAX,
            u32::MAX,
            &mut overlapped,
        )
    };
}

#[cfg(unix)]
fn try_lock_file_exclusive(file: &File) -> io::Result<bool> {
    match rustix::fs::flock(file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(false),
        Err(e) => Err(io::Error::from_raw_os_error(e.raw_os_error())),
    }
}

#[must_use]
pub fn is_instance_lock_alive(lock_path: &Path) -> bool {
    let Ok(file) = OpenOptions::new().read(true).write(true).open(lock_path) else {
        return false;
    };
    match try_lock_file_exclusive(&file) {
        Ok(true) => {
            #[cfg(windows)]
            {
                unlock_file_windows(&file);
            }
            #[cfg(unix)]
            {
                let _ = rustix::fs::flock(&file, rustix::fs::FlockOperation::Unlock);
            }
            false
        }
        Ok(false) => true,
        Err(_) => false,
    }
}

#[derive(Debug, Clone)]
pub struct CrashRecoveryJanitor {
    state_dir: PathBuf,
}

impl CrashRecoveryJanitor {
    #[must_use]
    pub fn new(state_dir: PathBuf) -> Self {
        Self { state_dir }
    }

    #[must_use]
    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    #[must_use]
    pub fn journal_path(&self) -> PathBuf {
        self.state_dir.join(ACTIVE_TRANSACTIONS_FILENAME)
    }

    #[must_use]
    pub fn instance_lock_path(&self, pid: u32) -> PathBuf {
        self.state_dir.join(format!(".instance.{pid}.lock"))
    }

    pub fn acquire_instance_lock(&self) -> io::Result<InstanceLockGuard> {
        fs::create_dir_all(&self.state_dir)?;
        let pid = std::process::id();
        let lock_path = self.instance_lock_path(pid);
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        if !try_lock_file_exclusive(&file)? {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("instance lock already held: {}", lock_path.display()),
            ));
        }
        Ok(InstanceLockGuard {
            lock_path,
            _file: file,
        })
    }

    pub fn register_transaction(&self, record: &ActiveTransactionRecord) -> io::Result<()> {
        self.append_event(&JournalEvent::Begin(record.clone()))
    }

    pub fn mark_committed(&self, tx_id: &str) -> io::Result<()> {
        self.append_event(&JournalEvent::Commit {
            tx_id: tx_id.to_string(),
        })
    }

    fn append_event(&self, event: &JournalEvent) -> io::Result<()> {
        fs::create_dir_all(&self.state_dir)?;
        let line = serde_json::to_string(event)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.journal_path())?;
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    }

    pub fn run_startup_sweep(&self) -> io::Result<JanitorRecoveryReport> {
        let mut report = JanitorRecoveryReport::default();
        if !self.state_dir.exists() {
            return Ok(report);
        }

        let journal_path = self.journal_path();
        let mut live_records: Vec<ActiveTransactionRecord> = Vec::new();

        if journal_path.exists() {
            let contents = fs::read_to_string(&journal_path)?;
            let mut active: HashMap<String, ActiveTransactionRecord> = HashMap::new();
            for line in contents.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<JournalEvent>(trimmed) {
                    Ok(JournalEvent::Begin(rec)) => {
                        active.insert(rec.tx_id.clone(), rec);
                    }
                    Ok(JournalEvent::Commit { tx_id }) => {
                        active.remove(&tx_id);
                    }
                    Err(_) => {}
                }
            }

            let mut ordered: Vec<ActiveTransactionRecord> = active.into_values().collect();
            ordered.sort_by_key(|a| a.created_unix_ms);

            for rec in ordered {
                if is_instance_lock_alive(&rec.lock_file) {
                    report.active_other_instances += 1;
                    live_records.push(rec);
                    continue;
                }

                match &rec.kind {
                    TransactionKind::StagedDelete {
                        stage_dir,
                        manifest_path,
                    } => {
                        recover_staged_delete(stage_dir, manifest_path, &mut report);
                    }
                    TransactionKind::AtomicFileSwap {
                        temp_path,
                        final_path,
                        prev_bak_path,
                    } => {
                        recover_atomic_swap(
                            temp_path,
                            final_path,
                            prev_bak_path.as_deref(),
                            &mut report,
                        );
                    }
                    TransactionKind::ResumableCopyWal {
                        job_id,
                        manifest_path,
                        wal_path,
                        current_part_path,
                    } => {
                        if let Some(part) = current_part_path {
                            remove_dead_temp(part, &mut report);
                        }
                        if manifest_path.exists() && wal_path.exists() {
                            report.resumable_wal_backups.push(ResumableWalBackup {
                                job_id: job_id.clone(),
                                manifest_path: manifest_path.clone(),
                                wal_path: wal_path.clone(),
                            });
                            live_records.push(rec);
                        }
                    }
                    TransactionKind::StandaloneTemp { temp_path } => {
                        remove_dead_temp(temp_path, &mut report);
                    }
                }
            }

            rewrite_journal_atomic(&journal_path, &live_records)?;
        }

        sweep_stale_instance_locks(&self.state_dir, &mut report);
        Ok(report)
    }
}

fn recover_staged_delete(
    stage_dir: &Path,
    manifest_path: &Path,
    report: &mut JanitorRecoveryReport,
) {
    let cancel = AtomicBool::new(false);
    if let Ok(raw) = fs::read_to_string(manifest_path) {
        if let Ok(manifest) = serde_json::from_str::<StageManifest>(&raw) {
            for entry in &manifest.entries {
                let staged_path = stage_dir.join(&entry.staged_name);
                if fs::symlink_metadata(&staged_path).is_err() {
                    continue;
                }
                let target = if fs::symlink_metadata(&entry.original_path).is_ok() {
                    build_conflict_restore_path(&entry.original_path)
                } else {
                    entry.original_path.clone()
                };
                if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
                    let _ = fs::create_dir_all(parent);
                }
                let outcome = execute_with_retry(
                    OperationStage::RollbackStagedOriginals,
                    RetryProfile::P2StageRollback,
                    &cancel,
                    None,
                    |_| fs::rename(&staged_path, &target),
                );
                match outcome.result {
                    Ok(()) => report.restored_from_staging.push(target),
                    Err(e) => report
                        .failed_cleanups
                        .push((staged_path, format!("restore failed: {e}"))),
                }
            }
        }
    }

    if manifest_path.exists() {
        let _ = fs::remove_file(manifest_path);
    }
    if stage_dir.exists() {
        if let Err(e) = fs::remove_dir(stage_dir) {
            report.failed_cleanups.push((
                stage_dir.to_path_buf(),
                format!("stage directory not empty or locked: {e}"),
            ));
        }
    }
}

fn build_conflict_restore_path(original: &Path) -> PathBuf {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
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

fn recover_atomic_swap(
    temp_path: &Path,
    final_path: &Path,
    prev_bak_path: Option<&Path>,
    report: &mut JanitorRecoveryReport,
) {
    let cancel = AtomicBool::new(false);
    remove_dead_temp(temp_path, report);

    if let Some(bak) = prev_bak_path {
        if fs::symlink_metadata(bak).is_ok() {
            if fs::symlink_metadata(final_path).is_err() {
                let outcome = execute_with_retry(
                    OperationStage::JanitorCrashRecovery,
                    RetryProfile::P2StageRollback,
                    &cancel,
                    None,
                    |_| fs::rename(bak, final_path),
                );
                match outcome.result {
                    Ok(()) => report.restored_prev_bak.push(final_path.to_path_buf()),
                    Err(e) => report
                        .failed_cleanups
                        .push((bak.to_path_buf(), format!("prev_bak restore failed: {e}"))),
                }
            } else {
                remove_dead_temp(bak, report);
            }
        }
    }
}

fn remove_dead_temp(path: &Path, report: &mut JanitorRecoveryReport) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    let size = meta.len();
    match fs::remove_file(path) {
        Ok(()) => {
            report.removed_temp_files.push(path.to_path_buf());
            report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(size);
        }
        Err(e) => {
            report
                .failed_cleanups
                .push((path.to_path_buf(), format!("remove temp failed: {e}")));
        }
    }
}

fn rewrite_journal_atomic(
    journal_path: &Path,
    live_records: &[ActiveTransactionRecord],
) -> io::Result<()> {
    let mut tx = AtomicFileTransaction::create(journal_path)?;
    for rec in live_records {
        let line = serde_json::to_string(&JournalEvent::Begin(rec.clone()))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        tx.write_all(line.as_bytes())?;
        tx.write_all(b"\n")?;
    }
    tx.commit(AtomicCommitOptions::default())?;
    Ok(())
}

fn sweep_stale_instance_locks(state_dir: &Path, report: &mut JanitorRecoveryReport) {
    let Ok(entries) = fs::read_dir(state_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".instance.") && name.ends_with(".lock") {
            let path = entry.path();
            if !is_instance_lock_alive(&path) && fs::remove_file(&path).is_ok() {
                report.removed_stale_locks.push(path);
            }
        }
    }
}


