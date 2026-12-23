//! Typed IPC contracts exchanged between the unprivileged GUI process and
//! the read-only privileged `troy-disk-helper` process.
//!
//! All types implement `serde::Serialize` and `serde::Deserialize` so they
//! work directly with both `postcard` (IPC frames) and `serde_json` (CLI).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::disk::HiddenSpaceBreakdown;
use crate::tree::NodeFlags;

/// Throttled scan progress snapshot emitted at ≤ 30 Hz.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ScanProgress {
    pub scanned_files: u64,
    pub scanned_dirs: u64,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files_per_sec: f64,
    pub current_path: String,
    pub restricted_count: u64,
    /// Optional active protocol/engine mode badge (e.g. `"SSH-exec"`, `"SFTP"`, `"S3-parallel"`).
    #[serde(default)]
    pub protocol_mode: Option<String>,
    /// `true` once the soft node memory cap was reached and trailing small files are folded.
    #[serde(default)]
    pub node_cap_reached: bool,
}

/// Categorized error kind reported over IPC or scanner channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScanErrorKind {
    AccessDenied,
    NotFound,
    Io,
    Cancelled,
    Protocol,
    PermissionRequired,
    InvalidPath,
}

/// Compact node record transmitted in `ScanStreamEvent::BatchNodes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperNodeBatchItem {
    pub parent_index: u32,
    pub name: String,
    pub flags: NodeFlags,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
}

/// Strict allow-listed commands accepted by `troy-disk-helper`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelperRequest {
    ScanPath {
        request_id: u64,
        path: PathBuf,
        follow_volume_boundary: bool,
    },
    Cancel {
        request_id: u64,
    },
    GetVolumeStats {
        request_id: u64,
        path: PathBuf,
    },
}

/// Streaming events emitted by the scanner or `troy-disk-helper`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ScanStreamEvent {
    Started {
        request_id: u64,
        root_path: PathBuf,
        is_admin: bool,
    },
    Progress {
        request_id: u64,
        progress: ScanProgress,
    },
    BatchNodes {
        request_id: u64,
        nodes: Vec<HelperNodeBatchItem>,
    },
    AccessDenied {
        request_id: u64,
        path: PathBuf,
    },
    Completed {
        request_id: u64,
        total_files: u64,
        total_dirs: u64,
        total_allocated_bytes: u64,
        volume_used_bytes: u64,
        volume_total_bytes: u64,
        hidden_space: HiddenSpaceBreakdown,
    },
    Error {
        request_id: u64,
        kind: ScanErrorKind,
        message: String,
    },
    Cancelled {
        request_id: u64,
    },
}


