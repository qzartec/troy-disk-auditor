pub mod collector;
pub mod color;
pub mod diagnostics;
pub mod disk;
pub mod format;
pub mod ipc;
pub mod ipc_codec;
pub mod path_norm;
pub mod tree;

pub use collector::{
    format_unix_timestamp, CollectorEntry, CollectorRejectReason, CollectorSummary,
};
pub use color::{
    child_hue, file_color, folder_color, top_level_hue, FileCategory, MotionPreset, OklchColor,
    Rgba8, ThemeMode, ThemePalette, TOP_LEVEL_HUES,
};
pub use diagnostics::{
    mask_path_for_diagnostics, redact_secrets, sha256_bytes, sha256_hex, CauseChainNode,
    CleanupStatus, DataIntegrityGuarantee, ErrorSubsystem, FailureSide, OperationStage,
    PlatformErrorCode, RetryAttemptRecord, RichError, RichErrorCode, Sha256Hasher,
};
pub use disk::{DiskInfo, DriveMediaType, GaugeLevel, HiddenSpaceBreakdown, SourceKind};
pub use format::{format_count, format_percent, format_rate_files_per_sec, format_size, SizeUnit};
pub use ipc::{
    HelperNodeBatchItem, HelperRequest, ScanErrorKind, ScanProgress, ScanStreamEvent,
    VolumeStatsPayload,
};
pub use ipc_codec::{
    decode_frame_header, encode_frame_header, validate_protocol_version, HelperRequestV2,
    IpcCodecError, IpcEnvelope, ScanStreamEventV2, IPC_FRAME_HEADER_LEN,
    IPC_LEGACY_PROTOCOL_VERSION, IPC_MAX_FRAME_BYTES, IPC_PROTOCOL_VERSION,
};
pub use path_norm::{
    classify_windows_path_bytes, extract_unc_share_root_safe, has_windows_drive_prefix,
    is_blocked_windows_device_path, is_safe_path_segment, sanitize_path_segment,
    split_relative_path_segments, strip_windows_verbatim_prefix, WindowsPathKind,
};
pub use tree::{
    is_posix_path_str, join_path_preserving_style, join_path_segments_preserving_style, ChildIter,
    NameSpan, NewNodeSpec, Node, NodeFlags, NodeId, RawOsName, ScanTree, StringArena, TreeError,
    OWNER_UNKNOWN,
};
