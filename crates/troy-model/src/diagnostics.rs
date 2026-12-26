use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ErrorSubsystem {
    PathValidator,
    ScannerEngine,
    HelperIpc,
    SafetyPolicy,
    DeletionEngine,
    SystemTrash,
    BackupCopy,
    BackupZip64,
    RestoreEngine,
    XlsxExporter,
    SmbNetwork,
    CloudTransport,
    OAuth2Coordinator,
    PreferencesStore,
    OwnerIndexer,
    VolumeMonitor,
    AppRuntime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OperationStage {
    CliParse,
    PreflightValidation,
    FreeSpaceProbe,
    SmbPreProbeTcp,
    SmbConnectSession,
    OAuthTokenRefresh,
    HelperSpawnElevate,
    HelperIpcHandshake,
    HelperIpcFrameIo,
    StatRoot,
    VolumeStatsQuery,
    OpenDirectory,
    QueryDirectoryEntries,
    FallbackDirectoryQuery,
    SourceDiscoveryWalk,
    OpenSourceFile,
    ReadSourceStream,
    CompressBlock,
    CreateStagingTemp,
    WriteStagingStream,
    RollbackArchiveStream,
    FlushAndSyncAll,
    VerifyArtifactIntegrity,
    ThreePhaseAtomicSwap,
    SyncParentDirectory,
    StageOriginalForDelete,
    MoveToSystemTrash,
    UnlinkPermanent,
    RollbackStagedOriginals,
    AbortCloudUploadSession,
    JanitorCrashRecovery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FailureSide {
    Source,
    Destination,
    Network,
    Cloud,
    HelperIpc,
    Config,
    InternalWorker,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlatformErrorCode {
    Win32 {
        code: u32,
        symbolic_name: String,
    },
    NtStatus {
        status: u32,
        symbolic_name: String,
    },
    PosixErrno {
        errno: i32,
        symbolic_name: String,
    },
    Http {
        status: u16,
        provider_code: Option<String>,
        request_id: Option<String>,
    },
    ComHresult {
        hresult: i32,
    },
}

impl fmt::Display for PlatformErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Win32 {
                code,
                symbolic_name,
            } => write!(f, "Win32({code} {symbolic_name})"),
            Self::NtStatus {
                status,
                symbolic_name,
            } => write!(f, "NTSTATUS(0x{status:08X} {symbolic_name})"),
            Self::PosixErrno {
                errno,
                symbolic_name,
            } => write!(f, "POSIX({errno} {symbolic_name})"),
            Self::Http {
                status,
                provider_code,
                request_id,
            } => {
                write!(f, "HTTP({status}")?;
                if let Some(code) = provider_code {
                    write!(f, " code={code}")?;
                }
                if let Some(req_id) = request_id {
                    write!(f, " req={req_id}")?;
                }
                write!(f, ")")
            }
            Self::ComHresult { hresult } => write!(f, "HRESULT(0x{:08X})", *hresult as u32),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RichErrorCode {
    InvalidPathSyntax,
    DeviceNamespaceBlocked,
    ProtectedSystemPath,
    SafetyVerificationFailed,
    AccessDenied,
    ElevationRequiredOrCancelled,
    ResourceNotFound,
    SharingOrLockViolation,
    DiskFullEnospc,
    TrashUnavailableOnVolume,
    RecursiveSelfTargetBlocked,
    TargetBusyInActiveTask,
    TransientNetworkFailure,
    HostUnreachableTimeout,
    SmbCredentialConflict1219,
    DevicePhysicallyDisconnected,
    CloudRateLimited,
    CloudAuthExpiredOrRevoked,
    CloudApiRejected,
    HelperUnexpectedDisconnect,
    IpcProtocolFrameViolation,
    CorruptArchiveOrChecksumMismatch,
    ZipEntryLimitExceeded,
    XlsxLimitExceeded,
    SourceModifiedDuringRead,
    CapacitySoftCapReached,
    PreferencesCorruptRecovered,
    WorkerThreadSpawnFailed,
    WorkerThreadPanicked,
    CancelledByUser,
    UnclassifiedIo,
}

impl RichErrorCode {
    #[must_use]
    pub const fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::SharingOrLockViolation
                | Self::TransientNetworkFailure
                | Self::HostUnreachableTimeout
                | Self::CloudRateLimited
                | Self::HelperUnexpectedDisconnect
        )
    }

    #[must_use]
    pub const fn cli_exit_code(self) -> i32 {
        match self {
            Self::AccessDenied | Self::ElevationRequiredOrCancelled => 3,
            Self::ResourceNotFound
            | Self::InvalidPathSyntax
            | Self::DeviceNamespaceBlocked => 4,
            Self::CapacitySoftCapReached | Self::DevicePhysicallyDisconnected => 5,
            Self::DiskFullEnospc => 6,
            Self::CancelledByUser => 130,
            _ => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryAttemptRecord {
    pub attempt_index: u8,
    pub delay_waited_ms: u64,
    pub elapsed_attempt_ms: u64,
    pub action_taken: String,
    pub observed_code: Option<PlatformErrorCode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DataIntegrityGuarantee {
    pub originals_intact: bool,
    pub previous_artifact_intact: bool,
    pub checkpoint_saved_resumable: bool,
    pub verified_committed_files: u64,
    pub verified_committed_bytes: u64,
}

impl DataIntegrityGuarantee {
    #[must_use]
    pub const fn all_intact() -> Self {
        Self {
            originals_intact: true,
            previous_artifact_intact: true,
            checkpoint_saved_resumable: false,
            verified_committed_files: 0,
            verified_committed_bytes: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CleanupStatus {
    #[default]
    NotApplicable,
    Clean,
    RestoredFromStaging {
        restored_count: u64,
    },
    PartialLeftovers {
        remaining_paths: Vec<PathBuf>,
        first_platform_code: Option<PlatformErrorCode>,
        manual_action_hint_key: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CauseChainNode {
    pub layer: String,
    pub summary: String,
    pub platform_code: Option<PlatformErrorCode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichError {
    pub code: RichErrorCode,
    pub subsystem: ErrorSubsystem,
    pub stage: OperationStage,
    pub side: FailureSide,
    pub affected_path_or_uri: Option<PathBuf>,
    pub secondary_path_or_uri: Option<PathBuf>,
    pub platform_code: Option<PlatformErrorCode>,
    pub cause_chain: Vec<CauseChainNode>,
    pub retry_history: Vec<RetryAttemptRecord>,
    pub fallback_applied: Option<String>,
    pub integrity: DataIntegrityGuarantee,
    pub cleanup: CleanupStatus,
    pub summary_i18n_key: String,
    pub remediation_i18n_key: String,
    pub technical_detail: String,
    pub timestamp_unix_ms: u64,
}

impl RichError {
    #[must_use]
    pub fn new(
        code: RichErrorCode,
        subsystem: ErrorSubsystem,
        stage: OperationStage,
        side: FailureSide,
        summary_i18n_key: impl Into<String>,
        remediation_i18n_key: impl Into<String>,
    ) -> Self {
        Self {
            code,
            subsystem,
            stage,
            side,
            affected_path_or_uri: None,
            secondary_path_or_uri: None,
            platform_code: None,
            cause_chain: Vec::new(),
            retry_history: Vec::new(),
            fallback_applied: None,
            integrity: DataIntegrityGuarantee::all_intact(),
            cleanup: CleanupStatus::NotApplicable,
            summary_i18n_key: summary_i18n_key.into(),
            remediation_i18n_key: remediation_i18n_key.into(),
            technical_detail: String::new(),
            timestamp_unix_ms: 0,
        }
    }

    #[must_use]
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.affected_path_or_uri = Some(path.into());
        self
    }

    #[must_use]
    pub fn with_secondary_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.secondary_path_or_uri = Some(path.into());
        self
    }

    #[must_use]
    pub fn with_platform_code(mut self, code: PlatformErrorCode) -> Self {
        self.platform_code = Some(code);
        self
    }

    #[must_use]
    pub fn with_technical_detail(mut self, detail: impl Into<String>) -> Self {
        self.technical_detail = redact_secrets(&detail.into());
        self
    }

    #[must_use]
    pub fn with_fallback(mut self, fallback: impl Into<String>) -> Self {
        self.fallback_applied = Some(fallback.into());
        self
    }

    #[must_use]
    pub fn with_integrity(mut self, integrity: DataIntegrityGuarantee) -> Self {
        self.integrity = integrity;
        self
    }

    #[must_use]
    pub fn with_cleanup(mut self, cleanup: CleanupStatus) -> Self {
        self.cleanup = cleanup;
        self
    }

    #[must_use]
    pub fn with_timestamp_unix_ms(mut self, timestamp_unix_ms: u64) -> Self {
        self.timestamp_unix_ms = timestamp_unix_ms;
        self
    }

    pub fn push_cause(
        &mut self,
        layer: impl Into<String>,
        summary: impl Into<String>,
        platform_code: Option<PlatformErrorCode>,
    ) {
        self.cause_chain.push(CauseChainNode {
            layer: layer.into(),
            summary: redact_secrets(&summary.into()),
            platform_code,
        });
    }

    pub fn push_retry_attempt(&mut self, mut record: RetryAttemptRecord) {
        record.action_taken = redact_secrets(&record.action_taken);
        self.retry_history.push(record);
    }

    #[must_use]
    pub const fn is_retryable(&self) -> bool {
        self.code.is_retryable()
    }

    #[must_use]
    pub const fn cli_exit_code(&self) -> i32 {
        if matches!(self.stage, OperationStage::CliParse) {
            return 2;
        }
        self.code.cli_exit_code()
    }

    #[must_use]
    pub fn redacted(&self, streamer_mode: bool) -> Self {
        let mut copy = self.clone();
        copy.technical_detail = redact_secrets(&copy.technical_detail);
        if let Some(ref fb) = copy.fallback_applied {
            copy.fallback_applied = Some(redact_secrets(fb));
        }
        for node in &mut copy.cause_chain {
            node.summary = redact_secrets(&node.summary);
        }
        for rec in &mut copy.retry_history {
            rec.action_taken = redact_secrets(&rec.action_taken);
        }
        if streamer_mode {
            copy.affected_path_or_uri = copy
                .affected_path_or_uri
                .as_deref()
                .map(mask_path_for_diagnostics)
                .map(PathBuf::from);
            copy.secondary_path_or_uri = copy
                .secondary_path_or_uri
                .as_deref()
                .map(mask_path_for_diagnostics)
                .map(PathBuf::from);
            if let CleanupStatus::PartialLeftovers {
                ref mut remaining_paths,
                ..
            } = copy.cleanup
            {
                for p in remaining_paths.iter_mut() {
                    *p = PathBuf::from(mask_path_for_diagnostics(p));
                }
            }
        } else {
            copy.affected_path_or_uri = copy
                .affected_path_or_uri
                .as_deref()
                .map(|p| PathBuf::from(redact_secrets(&p.to_string_lossy())));
            copy.secondary_path_or_uri = copy
                .secondary_path_or_uri
                .as_deref()
                .map(|p| PathBuf::from(redact_secrets(&p.to_string_lossy())));
        }
        copy
    }

    #[must_use]
    pub fn format_text_report(&self, streamer_mode: bool) -> String {
        let safe = self.redacted(streamer_mode);
        let mut out = String::new();
        out.push_str(&format!(
            "Code: {:?}\nSubsystem: {:?}\nStage: {:?}\nSide: {:?}\n",
            safe.code, safe.subsystem, safe.stage, safe.side
        ));
        if let Some(ref path) = safe.affected_path_or_uri {
            out.push_str(&format!("Path: {}\n", path.display()));
        }
        if let Some(ref secondary) = safe.secondary_path_or_uri {
            out.push_str(&format!("SecondaryPath: {}\n", secondary.display()));
        }
        if let Some(ref pcode) = safe.platform_code {
            out.push_str(&format!("PlatformCode: {pcode}\n"));
        }
        out.push_str(&format!("SummaryKey: {}\n", safe.summary_i18n_key));
        out.push_str(&format!("RemediationKey: {}\n", safe.remediation_i18n_key));
        if !safe.technical_detail.is_empty() {
            out.push_str(&format!("Detail: {}\n", safe.technical_detail));
        }
        if let Some(ref fb) = safe.fallback_applied {
            out.push_str(&format!("Fallback: {fb}\n"));
        }
        out.push_str(&format!(
            "Integrity: originals_intact={}, previous_artifact_intact={}, resumable={}, committed_files={}, committed_bytes={}\n",
            safe.integrity.originals_intact,
            safe.integrity.previous_artifact_intact,
            safe.integrity.checkpoint_saved_resumable,
            safe.integrity.verified_committed_files,
            safe.integrity.verified_committed_bytes
        ));
        out.push_str(&format!("Cleanup: {:?}\n", safe.cleanup));
        if !safe.retry_history.is_empty() {
            out.push_str("Retries:\n");
            for rec in &safe.retry_history {
                out.push_str(&format!(
                    "  #{} waited={}ms elapsed={}ms action={}",
                    rec.attempt_index,
                    rec.delay_waited_ms,
                    rec.elapsed_attempt_ms,
                    rec.action_taken
                ));
                if let Some(ref c) = rec.observed_code {
                    out.push_str(&format!(" code={c}"));
                }
                out.push('\n');
            }
        }
        if !safe.cause_chain.is_empty() {
            out.push_str("CauseChain:\n");
            for node in &safe.cause_chain {
                out.push_str(&format!("  [{}] {}", node.layer, node.summary));
                if let Some(ref c) = node.platform_code {
                    out.push_str(&format!(" ({c})"));
                }
                out.push('\n');
            }
        }
        out
    }

    #[must_use]
    pub fn format_json_report(&self, streamer_mode: bool) -> String {
        let safe = self.redacted(streamer_mode);
        let mut out = String::from("{");
        push_json_kv_str(&mut out, "code", &format!("{:?}", safe.code), true);
        push_json_kv_str(&mut out, "subsystem", &format!("{:?}", safe.subsystem), false);
        push_json_kv_str(&mut out, "stage", &format!("{:?}", safe.stage), false);
        push_json_kv_str(&mut out, "side", &format!("{:?}", safe.side), false);
        push_json_kv_opt_str(
            &mut out,
            "affected_path_or_uri",
            safe.affected_path_or_uri
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .as_deref(),
        );
        push_json_kv_opt_str(
            &mut out,
            "secondary_path_or_uri",
            safe.secondary_path_or_uri
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .as_deref(),
        );
        push_json_kv_opt_str(
            &mut out,
            "platform_code",
            safe.platform_code.as_ref().map(ToString::to_string).as_deref(),
        );
        push_json_kv_str(&mut out, "summary_i18n_key", &safe.summary_i18n_key, false);
        push_json_kv_str(
            &mut out,
            "remediation_i18n_key",
            &safe.remediation_i18n_key,
            false,
        );
        push_json_kv_str(&mut out, "technical_detail", &safe.technical_detail, false);
        push_json_kv_opt_str(&mut out, "fallback_applied", safe.fallback_applied.as_deref());
        out.push_str(&format!(
            ",\"timestamp_unix_ms\":{}",
            safe.timestamp_unix_ms
        ));
        out.push_str(&format!(
            ",\"integrity\":{{\"originals_intact\":{},\"previous_artifact_intact\":{},\"checkpoint_saved_resumable\":{},\"verified_committed_files\":{},\"verified_committed_bytes\":{}}}",
            safe.integrity.originals_intact,
            safe.integrity.previous_artifact_intact,
            safe.integrity.checkpoint_saved_resumable,
            safe.integrity.verified_committed_files,
            safe.integrity.verified_committed_bytes
        ));
        out.push_str(",\"retry_count\":");
        out.push_str(&safe.retry_history.len().to_string());
        out.push_str(",\"cause_count\":");
        out.push_str(&safe.cause_chain.len().to_string());
        out.push('}');
        out
    }
}

impl fmt::Display for RichError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{:?}/{:?}/{:?}] {}",
            self.subsystem, self.stage, self.code, self.summary_i18n_key
        )?;
        if let Some(ref pcode) = self.platform_code {
            write!(f, " ({pcode})")?;
        }
        if !self.technical_detail.is_empty() {
            write!(f, ": {}", self.technical_detail)?;
        }
        Ok(())
    }
}

impl std::error::Error for RichError {}

fn push_json_escaped(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_json_kv_str(out: &mut String, key: &str, val: &str, first: bool) {
    if !first {
        out.push(',');
    }
    push_json_escaped(out, key);
    out.push(':');
    push_json_escaped(out, val);
}

fn push_json_kv_opt_str(out: &mut String, key: &str, val: Option<&str>) {
    out.push(',');
    push_json_escaped(out, key);
    out.push(':');
    match val {
        Some(v) => push_json_escaped(out, v),
        None => out.push_str("null"),
    }
}

const REDACTED_MARKER: &str = "[REDACTED]";

const SECRET_PREFIXES: &[&str] = &[
    "bearer ",
    "basic ",
    "authorization:",
    "access_token=",
    "refresh_token=",
    "client_secret=",
    "password=",
    "passwd=",
    "pass=",
    "token=",
    "secret=",
    "api_key=",
    "apikey=",
    "x-api-key:",
];

#[must_use]
pub fn redact_secrets(input: &str) -> String {
    let url_redacted = redact_url_credentials(input);
    let mut out = String::with_capacity(url_redacted.len());
    let bytes = url_redacted.as_bytes();
    let lower = url_redacted.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let mut matched_len = None;
        for &prefix in SECRET_PREFIXES {
            if lower_bytes[i..].starts_with(prefix.as_bytes()) {
                let boundary_ok = i == 0
                    || !lower_bytes[i - 1].is_ascii_alphanumeric() && lower_bytes[i - 1] != b'_';
                if boundary_ok {
                    matched_len = Some(prefix.len());
                    break;
                }
            }
        }

        if let Some(plen) = matched_len {
            let prefix_end = i + plen;
            let matched_lower = &lower[i..prefix_end];
            out.push_str(&url_redacted[i..prefix_end]);
            let mut val_start = prefix_end;
            while val_start < bytes.len() && bytes[val_start] == b' ' {
                out.push(' ');
                val_start += 1;
            }
            if matched_lower == "authorization:" {
                for scheme in ["bearer ", "basic "] {
                    if lower_bytes[val_start..].starts_with(scheme.as_bytes()) {
                        let scheme_end = val_start + scheme.len();
                        out.push_str(&url_redacted[val_start..scheme_end]);
                        val_start = scheme_end;
                        while val_start < bytes.len() && bytes[val_start] == b' ' {
                            out.push(' ');
                            val_start += 1;
                        }
                        break;
                    }
                }
            }
            let mut val_end = val_start;
            while val_end < bytes.len()
                && !matches!(
                    bytes[val_end],
                    b' ' | b'\t' | b'\r' | b'\n' | b'&' | b';' | b',' | b'"' | b'\'' | b')' | b']' | b'}'
                )
            {
                val_end += 1;
            }
            if val_end > val_start {
                out.push_str(REDACTED_MARKER);
            }
            i = val_end;
        } else {
            let ch = url_redacted[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn redact_url_credentials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(scheme_pos) = rest.find("://") {
        let after_scheme = scheme_pos + 3;
        out.push_str(&rest[..after_scheme]);
        let tail = &rest[after_scheme..];
        let authority_end = tail
            .find(['/', '?', '#', ' ', '\t', '\r', '\n', '"', '\''])
            .unwrap_or(tail.len());
        let authority = &tail[..authority_end];
        if let Some(at_pos) = authority.rfind('@') {
            let userinfo = &authority[..at_pos];
            if let Some(colon_pos) = userinfo.find(':') {
                out.push_str(&userinfo[..colon_pos + 1]);
                out.push_str(REDACTED_MARKER);
            } else {
                out.push_str(REDACTED_MARKER);
            }
            out.push('@');
            out.push_str(&authority[at_pos + 1..]);
        } else {
            out.push_str(authority);
        }
        rest = &tail[authority_end..];
    }
    out.push_str(rest);
    out
}

#[must_use]
pub fn mask_path_for_diagnostics(path: &Path) -> String {
    let raw = redact_secrets(&path.to_string_lossy());
    if raw.is_empty() {
        return String::new();
    }
    let sep = if raw.contains('\\') && !raw.contains("://") {
        '\\'
    } else {
        '/'
    };
    let parts: Vec<&str> = raw.split(sep).filter(|s| !s.is_empty()).collect();
    if parts.len() <= 2 {
        return raw;
    }
    let prefix = if raw.starts_with("\\\\") {
        format!("\\\\{}\\{}", parts[0], parts[1])
    } else if raw.starts_with('/') {
        format!("/{}", parts[0])
    } else {
        parts[0].to_string()
    };
    let leaf = parts[parts.len() - 1];
    format!("{prefix}{sep}***{sep}{leaf}")
}

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
    0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
    0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
    0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
    0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
    0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
    0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
    0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
    0xc671_78f2,
];

#[derive(Debug, Clone)]
pub struct Sha256Hasher {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_bytes: u64,
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256Hasher {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: SHA256_INIT,
            buffer: [0u8; 64],
            buffer_len: 0,
            total_bytes: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.saturating_add(data.len() as u64);

        if self.buffer_len > 0 {
            let take = (64 - self.buffer_len).min(data.len());
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            data = &data[take..];
            if self.buffer_len == 64 {
                let block = self.buffer;
                self.compress_block(&block);
                self.buffer_len = 0;
            }
        }

        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress_block(&block);
            data = &data[64..];
        }

        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffer_len = data.len();
        }
    }

    #[must_use]
    pub fn finalize(mut self) -> [u8; 32] {
        let total_bits = self.total_bytes.wrapping_mul(8);
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;

        if self.buffer_len > 56 {
            for b in &mut self.buffer[self.buffer_len..] {
                *b = 0;
            }
            let block = self.buffer;
            self.compress_block(&block);
            self.buffer = [0u8; 64];
            self.buffer_len = 0;
        } else {
            for b in &mut self.buffer[self.buffer_len..56] {
                *b = 0;
            }
        }

        self.buffer[56..64].copy_from_slice(&total_bits.to_be_bytes());
        let final_block = self.buffer;
        self.compress_block(&final_block);

        let mut digest = [0u8; 32];
        for (i, &word) in self.state.iter().enumerate() {
            digest[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        digest
    }

    #[must_use]
    pub fn finalize_hex(self) -> String {
        encode_hex_lower(&self.finalize())
    }

    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    fn compress_block(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, slot) in w.iter_mut().enumerate().take(16) {
            let j = i * 4;
            *slot = u32::from_be_bytes([block[j], block[j + 1], block[j + 2], block[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let mut a = self.state[0];
        let mut b = self.state[1];
        let mut c = self.state[2];
        let mut d = self.state[3];
        let mut e = self.state[4];
        let mut f = self.state[5];
        let mut g = self.state[6];
        let mut h = self.state[7];

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

impl io::Write for Sha256Hasher {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[must_use]
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256Hasher::new();
    hasher.update(data);
    hasher.finalize()
}

#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    encode_hex_lower(&sha256_bytes(data))
}

#[must_use]
fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}


