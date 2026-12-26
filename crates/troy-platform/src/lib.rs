pub mod atomic_tx;
pub mod backup;
pub mod deletion;
pub mod integration;
pub mod ipc;
pub mod janitor;
pub mod network;
pub mod owners;
pub mod restore;
pub mod retry_engine;
pub mod safety;
pub mod storage_ops;
pub mod volumes;
pub mod xlsx;
pub mod zip_writer;

pub use atomic_tx::{
    build_staging_filename, sync_parent_dir, to_extended_windows_path, AtomicCommitOptions,
    AtomicCommitReceipt, AtomicFileTransaction, TempFileCommitGuard,
};
pub use backup::{
    classify_io_error, default_backup_name, default_backup_name_for_sources,
    default_checkpoint_dir, query_available_space, resolve_backup_target_path,
    resolve_backup_target_path_for_kind, validate_backup_request,
    validate_backup_request_with_disk_info, validate_backup_request_with_endpoint_info,
    AggregateTaskProgress, BackupCheckpoint, BackupErrorDetail, BackupMode, BackupRequest,
    BackupSourceItem, BackupValidation, TaskKindSummary, TaskProgressSnapshot, TaskQueueManager,
    TaskQueueSnapshot, TaskStatus, MAX_NAMED_BACKUP_LEN_CHARS,
};
pub use deletion::{
    format_trashinfo_contents, is_recycle_unavailable_hresult, percent_encode_trash_path,
    safe_remove_tree, DeleteBatchReport, DeleteMode, DeletionService, MockTrashProvider,
    OsTrashProvider, SafeRemoveReport, TrashProvider, TRASH_UNAVAILABLE_PREFIX,
};
pub use integration::{
    build_reveal_command, detect_image_info, parse_gif_dimensions, parse_gnome_enable_animations,
    parse_jpeg_dimensions, parse_png_dimensions, parse_power_supply_online, parse_webp_dimensions,
    percent_encode_file_uri, FileManagerBridge, FileManagerCommandSpec, MockFileManagerBridge,
    MockMotionPreferencesProvider, MockPreviewProvider, MotionPreferencesProvider,
    OsFileManagerBridge, OsMotionPreferencesProvider, OsPreviewProvider, PreviewContent,
    PreviewKind, PreviewProvider, MAX_TEXT_PREVIEW_BYTES,
};
pub use ipc::{
    read_frame, write_frame, ElevationCommandSpec, MockPrivilegeHelper, PrivilegeHelper,
    SubprocessPrivilegeHelper, LINUX_HELPER_PATH, MAX_IPC_FRAME_BYTES, WINDOWS_PIPE_SDDL,
};
pub use janitor::{
    is_instance_lock_alive, ActiveTransactionRecord, CrashRecoveryJanitor, InstanceLockGuard,
    JanitorRecoveryReport, ResumableWalBackup, StageManifest, StageManifestEntry, TransactionKind,
    ACTIVE_TRANSACTIONS_FILENAME, STAGE_MANIFEST_FILENAME,
};
pub use network::{
    connect_network_folder, extract_unc_host, extract_unc_share_root, format_network_connect_error,
    is_auth_required_os_error, probe_smb_tcp_port_445, NetworkConnectResult, SmbSessionRegistry,
    ZeroizingWideVec, DEFAULT_SMB_PRE_PROBE_TIMEOUT, SMB_TCP_PORT,
};
pub use owners::{
    extract_domain_sid_prefix, format_sid_fallback, index_tree_owners, index_tree_owners_for_media,
    lookup_path_owner, should_auto_index_owners,
};
pub use restore::{
    execute_restore, preflight_restore, RestoreBackupManifest, RestoreConflictPolicy,
    RestoreLimits, RestoreManifestEntry, RestorePreflightReport, RestoreProgress, RestoreRequest,
    RestoreSecurityThreat, RestoreSecurityThreatKind, RestoreSource, RestoreSummary,
    BACKUP_MANIFEST_FILENAME, DEFAULT_MAX_COMPRESSION_RATIO, DEFAULT_MAX_ENTRY_COUNT,
    DEFAULT_MAX_UNCOMPRESSED_BYTES, DEFAULT_MIN_BYTES_FOR_RATIO_CHECK,
};
pub use retry_engine::{
    classify_io_error_kind, classify_os_io_error, classify_unix_errno, classify_windows_error_code,
    execute_with_retry, execute_with_retry_config, interruptible_wait, write_startup_error_log,
    ClassifiedIoError, DiagnosticsLogWriter, RetryOutcome, RetryProfile,
    DEFAULT_DIAGNOSTICS_MAX_BYTES, DEFAULT_DIAGNOSTICS_MAX_FILES, DIAGNOSTICS_LOG_FILENAME,
    STARTUP_ERROR_LOG_FILENAME, WAIT_QUANTUM_MS,
};
pub use safety::{
    check_protected_path, normalize_linux_path, normalize_windows_path, MockSystemPathsPolicy,
    OsSystemPathsPolicy, SystemPathsPolicy, TargetOs,
};
pub use storage_ops::{
    is_cloud_placeholder_metadata, DetailedWalkReport, FileWriteStream, LocalStorageOpsBackend,
    MemoryStorageOpsBackend, ServerSideTransferOutcome, StorageOpsBackend, StorageWalkEntry,
    StorageWriteStream, TargetVerification, PREVIEW_HEAD_BYTES,
};
pub use volumes::{
    build_disk_info, build_disk_info_with_total_free, deduplicate_btrfs_mounts,
    is_network_or_fuse_filesystem, is_real_filesystem, parse_drive_strings_utf16, parse_mountinfo,
    resolve_windows_system_drive_prefix, unescape_mountinfo_field, MockVolumeMonitor, MountEntry,
    OsVolumeMonitor, VolumeMonitor,
};
pub use xlsx::{
    export_collector_to_xlsx, export_collector_to_xlsx_with_sheet_limit, ooxml_sanitize_and_escape,
    MAX_DATA_ROWS_PER_SHEET, MAX_EXCEL_CELL_UTF16_UNITS,
};
pub use zip_writer::{StreamingZipWriter, ZipCompressionLevel, ZipStreamWriter};

#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-platform"
}


