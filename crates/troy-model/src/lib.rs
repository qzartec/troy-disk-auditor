//! Core domain contracts and compact in-memory data model for Troy Disk Auditor.
//!
//! This crate intentionally stays dependency-light (`serde` + `thiserror` only)
//! so every downstream crate can build and test against frozen types quickly.

pub mod collector;
pub mod color;
pub mod disk;
pub mod format;
pub mod ipc;
pub mod tree;

pub use collector::{
    format_unix_timestamp, CollectorEntry, CollectorRejectReason, CollectorSummary,
};
pub use color::{
    child_hue, file_color, folder_color, top_level_hue, FileCategory, MotionPreset, OklchColor, Rgba8,
    ThemeMode, ThemePalette, TOP_LEVEL_HUES,
};
pub use disk::{DiskInfo, DriveMediaType, GaugeLevel, HiddenSpaceBreakdown, SourceKind};
pub use format::{format_count, format_percent, format_rate_files_per_sec, format_size, SizeUnit};
pub use ipc::{
    HelperNodeBatchItem, HelperRequest, ScanErrorKind, ScanProgress, ScanStreamEvent,
};
pub use tree::{
    is_posix_path_str, join_path_preserving_style, join_path_segments_preserving_style, ChildIter,
    NameSpan, NewNodeSpec, Node, NodeFlags, NodeId, ScanTree, StringArena, TreeError,
    OWNER_UNKNOWN,
};
