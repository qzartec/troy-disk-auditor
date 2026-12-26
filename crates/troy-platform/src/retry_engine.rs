use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use troy_model::diagnostics::{
    redact_secrets, OperationStage, PlatformErrorCode, RetryAttemptRecord, RichError,
    RichErrorCode,
};

pub const WAIT_QUANTUM_MS: u64 = 25;
pub const DEFAULT_DIAGNOSTICS_MAX_FILES: usize = 5;
pub const DEFAULT_DIAGNOSTICS_MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const DIAGNOSTICS_LOG_FILENAME: &str = "diagnostics.jsonl";
pub const STARTUP_ERROR_LOG_FILENAME: &str = "startup-error.log";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RetryProfile {
    None,
    P1Instant,
    P2LocalLock,
    P2StageRollback,
    P3NetworkSmb,
}

impl RetryProfile {
    #[must_use]
    pub const fn max_attempts(self) -> u8 {
        match self {
            Self::None => 1,
            Self::P1Instant => 2,
            Self::P2LocalLock => 7,
            Self::P2StageRollback => 15,
            Self::P3NetworkSmb => 8,
        }
    }

    #[must_use]
    pub const fn base_delay_ms(self, attempt_index: u8) -> u64 {
        match self {
            Self::None | Self::P1Instant => 0,
            Self::P2LocalLock | Self::P2StageRollback => match attempt_index {
                0 => 0,
                1 => 20,
                2 => 60,
                3 => 180,
                4 => 500,
                5 => 1200,
                _ => 2000,
            },
            Self::P3NetworkSmb => match attempt_index {
                0 => 0,
                1 => 250,
                2 => 500,
                3 => 1000,
                4 => 2000,
                5 => 4000,
                6 => 8000,
                _ => 15000,
            },
        }
    }

    #[must_use]
    pub fn compute_delay_ms(self, attempt_index: u8, jitter_seed: u64) -> u64 {
        let base = self.base_delay_ms(attempt_index);
        if base == 0 {
            return 0;
        }
        let mixed = xorshift64(jitter_seed ^ (u64::from(attempt_index).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
        match self {
            Self::None | Self::P1Instant => 0,
            Self::P2LocalLock | Self::P2StageRollback => {
                let quarter = (base / 4).max(1);
                let span = quarter.saturating_mul(2).saturating_add(1);
                let offset = mixed % span;
                base.saturating_sub(quarter).saturating_add(offset)
            }
            Self::P3NetworkSmb => mixed % base.saturating_add(1),
        }
    }
}

#[inline]
const fn xorshift64(mut x: u64) -> u64 {
    if x == 0 {
        x = 0x517C_C1B7_2722_0A95;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassifiedIoError {
    pub code: RichErrorCode,
    pub platform_code: Option<PlatformErrorCode>,
    pub profile: RetryProfile,
    pub is_transient: bool,
    pub is_device_disconnect: bool,
    pub is_disk_full: bool,
}

#[must_use]
pub fn classify_windows_error_code(code: u32, stage: OperationStage) -> ClassifiedIoError {
    let pcode = |sym: &str| {
        Some(PlatformErrorCode::Win32 {
            code,
            symbolic_name: sym.to_string(),
        })
    };
    let is_swap_or_unlink = matches!(
        stage,
        OperationStage::ThreePhaseAtomicSwap
            | OperationStage::RollbackStagedOriginals
            | OperationStage::StageOriginalForDelete
            | OperationStage::UnlinkPermanent
    );

    match code {
        2 => ClassifiedIoError {
            code: RichErrorCode::ResourceNotFound,
            platform_code: pcode("ERROR_FILE_NOT_FOUND"),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        3 => ClassifiedIoError {
            code: RichErrorCode::ResourceNotFound,
            platform_code: pcode("ERROR_PATH_NOT_FOUND"),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        5 if is_swap_or_unlink => ClassifiedIoError {
            code: RichErrorCode::SharingOrLockViolation,
            platform_code: pcode("ERROR_ACCESS_DENIED"),
            profile: RetryProfile::P2LocalLock,
            is_transient: true,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        5 => ClassifiedIoError {
            code: RichErrorCode::AccessDenied,
            platform_code: pcode("ERROR_ACCESS_DENIED"),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        21 | 55 | 433 | 1006 | 1167 => {
            let sym = match code {
                21 => "ERROR_NOT_READY",
                55 => "ERROR_DEV_NOT_EXIST",
                433 => "ERROR_NO_SUCH_DEVICE",
                1006 => "ERROR_FILE_INVALID",
                _ => "ERROR_DEVICE_NOT_CONNECTED",
            };
            ClassifiedIoError {
                code: RichErrorCode::DevicePhysicallyDisconnected,
                platform_code: pcode(sym),
                profile: RetryProfile::None,
                is_transient: false,
                is_device_disconnect: true,
                is_disk_full: false,
            }
        }
        32 | 33 | 170 => {
            let sym = match code {
                32 => "ERROR_SHARING_VIOLATION",
                33 => "ERROR_LOCK_VIOLATION",
                _ => "ERROR_BUSY",
            };
            ClassifiedIoError {
                code: RichErrorCode::SharingOrLockViolation,
                platform_code: pcode(sym),
                profile: RetryProfile::P2LocalLock,
                is_transient: true,
                is_device_disconnect: false,
                is_disk_full: false,
            }
        }
        39 | 112 => {
            let sym = if code == 39 {
                "ERROR_HANDLE_DISK_FULL"
            } else {
                "ERROR_DISK_FULL"
            };
            ClassifiedIoError {
                code: RichErrorCode::DiskFullEnospc,
                platform_code: pcode(sym),
                profile: RetryProfile::None,
                is_transient: false,
                is_device_disconnect: false,
                is_disk_full: true,
            }
        }
        53 | 54 | 58 | 59 | 64 | 67 | 121 | 240 | 1231 | 1232 | 1236 => {
            let sym = match code {
                53 => "ERROR_BAD_NETPATH",
                54 => "ERROR_NETWORK_BUSY",
                58 => "ERROR_BAD_NET_RESP",
                59 => "ERROR_UNEXP_NET_ERR",
                64 => "ERROR_NETNAME_DELETED",
                67 => "ERROR_BAD_NET_NAME",
                121 => "ERROR_SEM_TIMEOUT",
                240 => "ERROR_VC_DISCONNECTED",
                1231 => "ERROR_NETWORK_UNREACHABLE",
                1232 => "ERROR_HOST_UNREACHABLE",
                _ => "ERROR_CONNECTION_ABORTED",
            };
            ClassifiedIoError {
                code: if code == 121 {
                    RichErrorCode::HostUnreachableTimeout
                } else {
                    RichErrorCode::TransientNetworkFailure
                },
                platform_code: pcode(sym),
                profile: RetryProfile::P3NetworkSmb,
                is_transient: true,
                is_device_disconnect: false,
                is_disk_full: false,
            }
        }
        1219 => ClassifiedIoError {
            code: RichErrorCode::SmbCredentialConflict1219,
            platform_code: pcode("ERROR_SESSION_CREDENTIAL_CONFLICT"),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        1237 | 1453 => {
            let sym = if code == 1237 {
                "ERROR_RETRY"
            } else {
                "ERROR_WORKING_SET_QUOTA"
            };
            ClassifiedIoError {
                code: RichErrorCode::TransientNetworkFailure,
                platform_code: pcode(sym),
                profile: RetryProfile::P1Instant,
                is_transient: true,
                is_device_disconnect: false,
                is_disk_full: false,
            }
        }
        _ => ClassifiedIoError {
            code: RichErrorCode::UnclassifiedIo,
            platform_code: pcode("WIN32_ERROR"),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
    }
}

#[must_use]
pub fn classify_unix_errno(errno: i32, _stage: OperationStage) -> ClassifiedIoError {
    let pcode = |sym: &str| {
        Some(PlatformErrorCode::PosixErrno {
            errno,
            symbolic_name: sym.to_string(),
        })
    };

    const EPERM: i32 = 1;
    const ENOENT: i32 = 2;
    const EINTR: i32 = 4;
    const ENXIO: i32 = 6;
    const EAGAIN: i32 = 11;
    const EACCES: i32 = 13;
    const EBUSY: i32 = 16;
    const ENODEV: i32 = 19;
    const ENOTDIR: i32 = 20;
    const ENOSPC: i32 = 28;
    const EPIPE: i32 = 32;
    const ENETUNREACH: i32 = 101;
    const ECONNRESET: i32 = 104;
    const ETIMEDOUT: i32 = 110;
    const EHOSTDOWN: i32 = 112;
    const EHOSTUNREACH: i32 = 113;
    const ESTALE: i32 = 116;
    const EDQUOT: i32 = 122;

    match errno {
        EINTR => ClassifiedIoError {
            code: RichErrorCode::TransientNetworkFailure,
            platform_code: pcode("EINTR"),
            profile: RetryProfile::P1Instant,
            is_transient: true,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        EBUSY | EAGAIN => ClassifiedIoError {
            code: RichErrorCode::SharingOrLockViolation,
            platform_code: pcode(if errno == EBUSY { "EBUSY" } else { "EAGAIN" }),
            profile: RetryProfile::P2LocalLock,
            is_transient: true,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        ENOSPC | EDQUOT => ClassifiedIoError {
            code: RichErrorCode::DiskFullEnospc,
            platform_code: pcode(if errno == ENOSPC { "ENOSPC" } else { "EDQUOT" }),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: true,
        },
        ENODEV | ENXIO => ClassifiedIoError {
            code: RichErrorCode::DevicePhysicallyDisconnected,
            platform_code: pcode(if errno == ENODEV { "ENODEV" } else { "ENXIO" }),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: true,
            is_disk_full: false,
        },
        ESTALE | ETIMEDOUT | ENETUNREACH | EHOSTUNREACH | EHOSTDOWN | ECONNRESET | EPIPE => {
            let sym = match errno {
                ESTALE => "ESTALE",
                ETIMEDOUT => "ETIMEDOUT",
                ENETUNREACH => "ENETUNREACH",
                EHOSTUNREACH => "EHOSTUNREACH",
                EHOSTDOWN => "EHOSTDOWN",
                ECONNRESET => "ECONNRESET",
                _ => "EPIPE",
            };
            ClassifiedIoError {
                code: if errno == ETIMEDOUT {
                    RichErrorCode::HostUnreachableTimeout
                } else {
                    RichErrorCode::TransientNetworkFailure
                },
                platform_code: pcode(sym),
                profile: RetryProfile::P3NetworkSmb,
                is_transient: true,
                is_device_disconnect: false,
                is_disk_full: false,
            }
        }
        EACCES | EPERM => ClassifiedIoError {
            code: RichErrorCode::AccessDenied,
            platform_code: pcode(if errno == EACCES { "EACCES" } else { "EPERM" }),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        ENOENT | ENOTDIR => ClassifiedIoError {
            code: RichErrorCode::ResourceNotFound,
            platform_code: pcode(if errno == ENOENT { "ENOENT" } else { "ENOTDIR" }),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        _ => ClassifiedIoError {
            code: RichErrorCode::UnclassifiedIo,
            platform_code: pcode("POSIX_ERRNO"),
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
    }
}

#[must_use]
pub fn classify_io_error_kind(kind: io::ErrorKind) -> ClassifiedIoError {
    match kind {
        io::ErrorKind::Interrupted => ClassifiedIoError {
            code: RichErrorCode::TransientNetworkFailure,
            platform_code: None,
            profile: RetryProfile::P1Instant,
            is_transient: true,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        io::ErrorKind::WouldBlock => ClassifiedIoError {
            code: RichErrorCode::SharingOrLockViolation,
            platform_code: None,
            profile: RetryProfile::P2LocalLock,
            is_transient: true,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        io::ErrorKind::TimedOut => ClassifiedIoError {
            code: RichErrorCode::HostUnreachableTimeout,
            platform_code: None,
            profile: RetryProfile::P3NetworkSmb,
            is_transient: true,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe => ClassifiedIoError {
            code: RichErrorCode::TransientNetworkFailure,
            platform_code: None,
            profile: RetryProfile::P3NetworkSmb,
            is_transient: true,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        io::ErrorKind::PermissionDenied => ClassifiedIoError {
            code: RichErrorCode::AccessDenied,
            platform_code: None,
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        io::ErrorKind::NotFound => ClassifiedIoError {
            code: RichErrorCode::ResourceNotFound,
            platform_code: None,
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
        io::ErrorKind::StorageFull => ClassifiedIoError {
            code: RichErrorCode::DiskFullEnospc,
            platform_code: None,
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: true,
        },
        _ => ClassifiedIoError {
            code: RichErrorCode::UnclassifiedIo,
            platform_code: None,
            profile: RetryProfile::None,
            is_transient: false,
            is_device_disconnect: false,
            is_disk_full: false,
        },
    }
}

#[must_use]
pub fn classify_os_io_error(err: &io::Error, stage: OperationStage) -> ClassifiedIoError {
    if let Some(raw) = err.raw_os_error() {
        #[cfg(windows)]
        {
            if raw >= 0 {
                let classified = classify_windows_error_code(raw as u32, stage);
                if classified.code != RichErrorCode::UnclassifiedIo {
                    return classified;
                }
            }
        }
        #[cfg(unix)]
        {
            let errno = rustix::io::Errno::from_raw_os_error(raw).raw_os_error();
            let classified = classify_unix_errno(errno, stage);
            if classified.code != RichErrorCode::UnclassifiedIo {
                return classified;
            }
        }
    }
    classify_io_error_kind(err.kind())
}

#[must_use]
pub fn interruptible_wait(duration: Duration, cancel: &AtomicBool) -> bool {
    if cancel.load(Ordering::Acquire) {
        return false;
    }
    if duration.is_zero() {
        return true;
    }
    let deadline = Instant::now() + duration;
    let quantum = Duration::from_millis(WAIT_QUANTUM_MS);
    loop {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let remaining = deadline.saturating_duration_since(now);
        thread::sleep(remaining.min(quantum));
    }
}

#[derive(Debug)]
pub struct RetryOutcome<T> {
    pub result: Result<T, io::Error>,
    pub attempts: Vec<RetryAttemptRecord>,
    pub cancelled: bool,
}

static JITTER_COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn execute_with_retry<T, F>(
    stage: OperationStage,
    profile: RetryProfile,
    cancel: &AtomicBool,
    reconnect_hook: Option<&mut dyn FnMut(u8) -> Result<(), String>>,
    mut op: F,
) -> RetryOutcome<T>
where
    F: FnMut(u8) -> io::Result<T>,
{
    execute_with_retry_config(stage, profile, profile.max_attempts(), cancel, true, reconnect_hook, &mut op)
}

pub fn execute_with_retry_config<T>(
    stage: OperationStage,
    profile: RetryProfile,
    max_attempts: u8,
    cancel: &AtomicBool,
    use_real_wait: bool,
    mut reconnect_hook: Option<&mut dyn FnMut(u8) -> Result<(), String>>,
    op: &mut dyn FnMut(u8) -> io::Result<T>,
) -> RetryOutcome<T> {
    let limit = max_attempts.max(1);
    let mut attempts = Vec::new();
    let seed = JITTER_COUNTER.fetch_add(1, Ordering::Relaxed);

    for attempt_index in 0..limit {
        if cancel.load(Ordering::Acquire) {
            return RetryOutcome {
                result: Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "cancelled before retry attempt",
                )),
                attempts,
                cancelled: true,
            };
        }

        let started = Instant::now();
        match op(attempt_index) {
            Ok(val) => {
                return RetryOutcome {
                    result: Ok(val),
                    attempts,
                    cancelled: false,
                };
            }
            Err(err) => {
                let elapsed_attempt_ms = started.elapsed().as_millis() as u64;
                let classified = classify_os_io_error(&err, stage);
                let is_last = attempt_index + 1 >= limit;

                if !classified.is_transient || is_last {
                    attempts.push(RetryAttemptRecord {
                        attempt_index,
                        delay_waited_ms: 0,
                        elapsed_attempt_ms,
                        action_taken: if is_last {
                            "exhausted_retries".to_string()
                        } else {
                            "non_transient_abort".to_string()
                        },
                        observed_code: classified.platform_code,
                    });
                    return RetryOutcome {
                        result: Err(err),
                        attempts,
                        cancelled: false,
                    };
                }

                let effective_profile = if profile == RetryProfile::None {
                    classified.profile
                } else {
                    profile
                };
                let delay_ms = effective_profile.compute_delay_ms(attempt_index, seed);

                let mut action = format!("retry_{effective_profile:?}");
                if let Some(hook) = reconnect_hook.as_deref_mut() {
                    match hook(attempt_index) {
                        Ok(()) => action.push_str("+reconnect_ok"),
                        Err(msg) => {
                            action.push_str("+reconnect_err:");
                            action.push_str(&redact_secrets(&msg));
                        }
                    }
                }

                if use_real_wait
                    && delay_ms > 0
                    && !interruptible_wait(Duration::from_millis(delay_ms), cancel)
                {
                    attempts.push(RetryAttemptRecord {
                        attempt_index,
                        delay_waited_ms: delay_ms,
                        elapsed_attempt_ms,
                        action_taken: "cancelled_during_backoff".to_string(),
                        observed_code: classified.platform_code,
                    });
                    return RetryOutcome {
                        result: Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "cancelled during retry backoff",
                        )),
                        attempts,
                        cancelled: true,
                    };
                }

                attempts.push(RetryAttemptRecord {
                    attempt_index,
                    delay_waited_ms: delay_ms,
                    elapsed_attempt_ms,
                    action_taken: action,
                    observed_code: classified.platform_code,
                });
            }
        }
    }

    RetryOutcome {
        result: Err(io::Error::other("retry loop terminated unexpectedly")),
        attempts,
        cancelled: false,
    }
}

pub struct DiagnosticsLogWriter {
    dir: PathBuf,
    max_files: usize,
    max_bytes: u64,
    lock: Mutex<()>,
}

impl DiagnosticsLogWriter {
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            max_files: DEFAULT_DIAGNOSTICS_MAX_FILES,
            max_bytes: DEFAULT_DIAGNOSTICS_MAX_BYTES,
            lock: Mutex::new(()),
        }
    }

    #[must_use]
    pub fn with_limits(dir: PathBuf, max_files: usize, max_bytes: u64) -> Self {
        Self {
            dir,
            max_files: max_files.max(1),
            max_bytes: max_bytes.max(128),
            lock: Mutex::new(()),
        }
    }

    #[must_use]
    pub fn active_log_path(&self) -> PathBuf {
        self.dir.join(DIAGNOSTICS_LOG_FILENAME)
    }

    #[must_use]
    pub fn rotated_log_path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("{DIAGNOSTICS_LOG_FILENAME}.{index}"))
    }

    pub fn append_rich_error(&self, err: &RichError, streamer_mode: bool) -> io::Result<()> {
        let json_line = err.format_json_report(streamer_mode);
        self.append_raw_line(&json_line)
    }

    pub fn append_raw_line(&self, line: &str) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        fs::create_dir_all(&self.dir)?;

        let sanitized = redact_secrets(line).replace(['\r', '\n'], " ");
        let payload_len = (sanitized.len() + 1) as u64;
        let active_path = self.active_log_path();

        let current_len = fs::metadata(&active_path).map_or(0, |m| m.len());
        if current_len > 0 && current_len.saturating_add(payload_len) > self.max_bytes {
            self.rotate_locked()?;
        }

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active_path)?;
        file.write_all(sanitized.as_bytes())?;
        file.write_all(b"\n")?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    }

    fn rotate_locked(&self) -> io::Result<()> {
        let max_backup_idx = self.max_files.saturating_sub(1);
        if max_backup_idx == 0 {
            let active = self.active_log_path();
            if active.exists() {
                let _ = fs::remove_file(&active);
            }
            return Ok(());
        }

        let oldest = self.rotated_log_path(max_backup_idx);
        if oldest.exists() {
            let _ = fs::remove_file(&oldest);
        }

        for idx in (1..max_backup_idx).rev() {
            let src = self.rotated_log_path(idx);
            let dst = self.rotated_log_path(idx + 1);
            if src.exists() {
                if dst.exists() {
                    let _ = fs::remove_file(&dst);
                }
                let _ = fs::rename(&src, &dst);
            }
        }

        let active = self.active_log_path();
        if active.exists() {
            let first_backup = self.rotated_log_path(1);
            if first_backup.exists() {
                let _ = fs::remove_file(&first_backup);
            }
            fs::rename(&active, &first_backup)?;
        }

        Ok(())
    }
}

pub fn write_startup_error_log(dir: &Path, message: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let log_path = dir.join(STARTUP_ERROR_LOG_FILENAME);
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let sanitized = redact_secrets(message);
    let content = format!("[{ts_ms}] STARTUP_ERROR: {sanitized}\n");

    let mut file = File::create(&log_path)?;
    file.write_all(content.as_bytes())?;
    file.flush()?;
    file.sync_all()?;
    Ok(log_path)
}


