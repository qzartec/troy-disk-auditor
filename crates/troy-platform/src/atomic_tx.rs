use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crc32fast::Hasher as Crc32Hasher;
use troy_model::diagnostics::{OperationStage, RetryAttemptRecord};
use troy_model::path_norm::{classify_windows_path_bytes, WindowsPathKind};
use troy_model::Sha256Hasher;

use crate::retry_engine::{execute_with_retry, RetryProfile};

const MAX_COMPONENT_UTF8_BYTES: usize = 255;
const WINDOWS_EXTENDED_PATH_THRESHOLD: usize = 240;
static TX_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy)]
pub struct AtomicCommitOptions<'a> {
    pub read_back_verify: bool,
    pub retry_profile: RetryProfile,
    pub cancel: Option<&'a AtomicBool>,
}

impl Default for AtomicCommitOptions<'_> {
    fn default() -> Self {
        Self {
            read_back_verify: false,
            retry_profile: RetryProfile::P2LocalLock,
            cancel: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtomicCommitReceipt {
    pub final_path: PathBuf,
    pub bytes_written: u64,
    pub crc32: u32,
    pub sha256_hex: String,
    pub read_back_verified: bool,
    pub retry_history: Vec<RetryAttemptRecord>,
}

#[derive(Debug)]
pub struct TempFileCommitGuard {
    temp_path: PathBuf,
    committed: bool,
}

impl TempFileCommitGuard {
    #[must_use]
    pub fn new(temp_path: PathBuf) -> Self {
        Self {
            temp_path,
            committed: false,
        }
    }

    #[must_use]
    pub fn temp_path(&self) -> &Path {
        &self.temp_path
    }

    pub fn disarm(&mut self) {
        self.committed = true;
    }

    #[must_use]
    pub const fn is_committed(&self) -> bool {
        self.committed
    }
}

impl Drop for TempFileCommitGuard {
    fn drop(&mut self) {
        if !self.committed {
            let never_cancel = AtomicBool::new(false);
            let _ = remove_file_with_retry(&self.temp_path, RetryProfile::P2LocalLock, &never_cancel);
        }
    }
}

#[must_use]
pub fn to_extended_windows_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw.len() < WINDOWS_EXTENDED_PATH_THRESHOLD {
        return path.to_path_buf();
    }
    match classify_windows_path_bytes(&raw) {
        WindowsPathKind::ExtendedDrive { .. }
        | WindowsPathKind::ExtendedUnc { .. }
        | WindowsPathKind::ExtendedVolumeGuid { .. }
        | WindowsPathKind::BlockedDeviceNamespace { .. }
        | WindowsPathKind::MalformedExtendedEmpty => path.to_path_buf(),
        WindowsPathKind::StandardUnc {
            server_and_share_tail,
        } => PathBuf::from(format!(
            "\\\\?\\UNC\\{}",
            server_and_share_tail.replace('/', "\\")
        )),
        WindowsPathKind::StandardLocalOrRelative { raw } => {
            let b = raw.as_bytes();
            if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
                PathBuf::from(format!("\\\\?\\{}", raw.replace('/', "\\")))
            } else {
                path.to_path_buf()
            }
        }
    }
}

#[must_use]
pub fn build_staging_filename(final_name: &str, pid: u32, seq: u64, suffix: &str) -> String {
    let tail = format!(".{pid}-{seq}.{suffix}");
    let max_stem_bytes = MAX_COMPONENT_UTF8_BYTES
        .saturating_sub(1)
        .saturating_sub(tail.len());
    let sanitized_stem: String = final_name
        .chars()
        .filter(|&c| c != '/' && c != '\\' && c != '\0')
        .collect();
    let stem = if sanitized_stem.is_empty() {
        "file"
    } else {
        sanitized_stem.as_str()
    };
    let truncated = truncate_utf8_bytes(stem, max_stem_bytes);
    format!(".{truncated}{tail}")
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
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

pub fn sync_parent_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let dir_file = File::open(dir)?;
        dir_file.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

pub struct AtomicFileTransaction {
    file: Option<File>,
    guard: TempFileCommitGuard,
    final_path: PathBuf,
    prev_bak_path: PathBuf,
    crc32: Crc32Hasher,
    sha256: Sha256Hasher,
    bytes_written: u64,
}

impl AtomicFileTransaction {
    pub fn create(final_path: &Path) -> io::Result<Self> {
        let parent = final_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(prepare_os_path(parent))?;

        let final_name = final_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let pid = std::process::id();

        for _ in 0..16 {
            let seq = TX_SEQ.fetch_add(1, Ordering::Relaxed);
            let temp_name = build_staging_filename(&final_name, pid, seq, "troy_part");
            let bak_name = build_staging_filename(&final_name, pid, seq, "prev_bak");
            let temp_path = parent.join(temp_name);
            let prev_bak_path = parent.join(bak_name);
            let open_path = prepare_os_path(&temp_path);

            match OpenOptions::new().write(true).create_new(true).open(&open_path) {
                Ok(file) => {
                    return Ok(Self {
                        file: Some(file),
                        guard: TempFileCommitGuard::new(temp_path),
                        final_path: final_path.to_path_buf(),
                        prev_bak_path,
                        crc32: Crc32Hasher::new(),
                        sha256: Sha256Hasher::new(),
                        bytes_written: 0,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }

        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "unable to allocate unique staging file name",
        ))
    }

    #[must_use]
    pub fn temp_path(&self) -> &Path {
        self.guard.temp_path()
    }

    #[must_use]
    pub fn final_path(&self) -> &Path {
        &self.final_path
    }

    #[must_use]
    pub fn prev_bak_path(&self) -> &Path {
        &self.prev_bak_path
    }

    #[must_use]
    pub const fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    pub fn commit(mut self, options: AtomicCommitOptions<'_>) -> io::Result<AtomicCommitReceipt> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
            file.sync_all()?;
        } else {
            return Err(io::Error::other("atomic transaction already finalized"));
        }

        let expected_crc = self.crc32.clone().finalize();
        let expected_sha = self.sha256.clone().finalize_hex();
        let expected_bytes = self.bytes_written;

        if options.read_back_verify {
            verify_file_hashes(
                &prepare_os_path(self.guard.temp_path()),
                expected_bytes,
                expected_crc,
                &expected_sha,
            )?;
        }

        let default_cancel = AtomicBool::new(false);
        let cancel = options.cancel.unwrap_or(&default_cancel);
        let mut retry_history = Vec::new();

        let os_final = prepare_os_path(&self.final_path);
        let os_temp = prepare_os_path(self.guard.temp_path());
        let os_bak = prepare_os_path(&self.prev_bak_path);

        let moved_existing_to_bak = if fs::symlink_metadata(&os_final).is_ok() {
            let outcome = execute_with_retry(
                OperationStage::ThreePhaseAtomicSwap,
                options.retry_profile,
                cancel,
                None,
                |_| fs::rename(&os_final, &os_bak),
            );
            retry_history.extend(outcome.attempts);
            outcome.result?;
            true
        } else {
            false
        };

        let swap_outcome = execute_with_retry(
            OperationStage::ThreePhaseAtomicSwap,
            options.retry_profile,
            cancel,
            None,
            |_| fs::rename(&os_temp, &os_final),
        );
        retry_history.extend(swap_outcome.attempts);

        if let Err(swap_err) = swap_outcome.result {
            if moved_existing_to_bak {
                let no_cancel = AtomicBool::new(false);
                let _ = execute_with_retry(
                    OperationStage::RollbackStagedOriginals,
                    RetryProfile::P2StageRollback,
                    &no_cancel,
                    None,
                    |_| fs::rename(&os_bak, &os_final),
                );
            }
            return Err(swap_err);
        }

        self.guard.disarm();

        if let Some(parent) = self.final_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = sync_parent_dir(parent);
        }

        if moved_existing_to_bak {
            let no_cancel = AtomicBool::new(false);
            let _ = remove_file_with_retry(&os_bak, RetryProfile::P2LocalLock, &no_cancel);
        }

        Ok(AtomicCommitReceipt {
            final_path: self.final_path.clone(),
            bytes_written: expected_bytes,
            crc32: expected_crc,
            sha256_hex: expected_sha,
            read_back_verified: options.read_back_verify,
            retry_history,
        })
    }

    pub fn abort(mut self) -> io::Result<()> {
        drop(self.file.take());
        let no_cancel = AtomicBool::new(false);
        let res = remove_file_with_retry(
            &prepare_os_path(self.guard.temp_path()),
            RetryProfile::P2LocalLock,
            &no_cancel,
        );
        self.guard.disarm();
        res
    }
}

impl Write for AtomicFileTransaction {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("atomic transaction already finalized"))?;
        let n = file.write(buf)?;
        if n > 0 {
            self.crc32.update(&buf[..n]);
            self.sha256.update(&buf[..n]);
            self.bytes_written = self.bytes_written.saturating_add(n as u64);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

impl Seek for AtomicFileTransaction {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("atomic transaction already finalized"))?;
        file.seek(pos)
    }
}

fn verify_file_hashes(
    path: &Path,
    expected_bytes: u64,
    expected_crc32: u32,
    expected_sha256_hex: &str,
) -> io::Result<()> {
    let mut file = File::open(path)?;
    let mut crc = Crc32Hasher::new();
    let mut sha = Sha256Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;

    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }

    let actual_crc = crc.finalize();
    let actual_sha = sha.finalize_hex();
    if total != expected_bytes || actual_crc != expected_crc32 || actual_sha != expected_sha256_hex {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "read-back integrity mismatch: bytes={total}/{expected_bytes} crc={actual_crc:08x}/{expected_crc32:08x}"
            ),
        ));
    }
    Ok(())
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


