//! Platform integration layer for Windows and Linux (Fedora).

pub mod backup;
pub mod deletion;
pub mod integration;
pub mod ipc;
pub mod network;
pub mod owners;
pub mod safety;
pub mod storage_ops;
pub mod volumes;
pub mod xlsx;
pub mod zip_writer;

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
    DeleteBatchReport, DeleteMode, DeletionService, MockTrashProvider, OsTrashProvider,
    TrashProvider,
};
pub use network::{
    connect_network_folder, extract_unc_share_root, format_network_connect_error,
    is_auth_required_os_error, NetworkConnectResult,
};
pub use owners::{
    index_tree_owners, index_tree_owners_for_media, lookup_path_owner, should_auto_index_owners,
};
pub use storage_ops::{
    FileWriteStream, LocalStorageOpsBackend, MemoryStorageOpsBackend, ServerSideTransferOutcome,
    StorageOpsBackend, StorageWalkEntry, StorageWriteStream, TargetVerification,
    PREVIEW_HEAD_BYTES,
};
pub use xlsx::export_collector_to_xlsx;
pub use zip_writer::{StreamingZipWriter, ZipCompressionLevel, ZipStreamWriter};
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
pub use safety::{
    check_protected_path, normalize_linux_path, normalize_windows_path, MockSystemPathsPolicy,
    OsSystemPathsPolicy, SystemPathsPolicy, TargetOs,
};
pub use volumes::{
    build_disk_info, is_real_filesystem, parse_drive_strings_utf16, parse_mountinfo,
    unescape_mountinfo_field, MockVolumeMonitor, MountEntry, OsVolumeMonitor, VolumeMonitor,
};

/// Returns the crate identifier for workspace bootstrap checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-platform"
}


