//! Platform integration layer for Windows and Linux (Fedora).

pub mod deletion;
pub mod integration;
pub mod ipc;
pub mod safety;
pub mod volumes;

pub use deletion::{
    DeleteBatchReport, DeleteMode, DeletionService, MockTrashProvider, OsTrashProvider,
    TrashProvider,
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


