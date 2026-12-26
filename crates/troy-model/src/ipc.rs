use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::diagnostics::RichErrorCode;
use crate::disk::HiddenSpaceBreakdown;
use crate::tree::NodeFlags;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ScanProgress {
    pub scanned_files: u64,
    pub scanned_dirs: u64,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files_per_sec: f64,
    pub current_path: String,
    pub restricted_count: u64,
    #[serde(default)]
    pub protocol_mode: Option<String>,
    #[serde(default)]
    pub node_cap_reached: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScanErrorKind {
    AccessDenied,
    NotFound,
    Io,
    Cancelled,
    Protocol,
    PermissionRequired,
    InvalidPath,
    DeviceDisconnected,
    HelperDisconnected,
    CapacityCapReached,
    TransientNetwork,
    Timeout,
}

impl ScanErrorKind {
    #[must_use]
    pub const fn from_rich_code(code: RichErrorCode) -> Self {
        match code {
            RichErrorCode::AccessDenied => Self::AccessDenied,
            RichErrorCode::ElevationRequiredOrCancelled => Self::PermissionRequired,
            RichErrorCode::ResourceNotFound => Self::NotFound,
            RichErrorCode::CancelledByUser => Self::Cancelled,
            RichErrorCode::IpcProtocolFrameViolation => Self::Protocol,
            RichErrorCode::InvalidPathSyntax
            | RichErrorCode::DeviceNamespaceBlocked
            | RichErrorCode::ProtectedSystemPath => Self::InvalidPath,
            RichErrorCode::DevicePhysicallyDisconnected => Self::DeviceDisconnected,
            RichErrorCode::HelperUnexpectedDisconnect => Self::HelperDisconnected,
            RichErrorCode::CapacitySoftCapReached => Self::CapacityCapReached,
            RichErrorCode::TransientNetworkFailure | RichErrorCode::CloudRateLimited => {
                Self::TransientNetwork
            }
            RichErrorCode::HostUnreachableTimeout => Self::Timeout,
            _ => Self::Io,
        }
    }

    #[must_use]
    pub const fn to_rich_code(self) -> RichErrorCode {
        match self {
            Self::AccessDenied => RichErrorCode::AccessDenied,
            Self::NotFound => RichErrorCode::ResourceNotFound,
            Self::Io => RichErrorCode::UnclassifiedIo,
            Self::Cancelled => RichErrorCode::CancelledByUser,
            Self::Protocol => RichErrorCode::IpcProtocolFrameViolation,
            Self::PermissionRequired => RichErrorCode::ElevationRequiredOrCancelled,
            Self::InvalidPath => RichErrorCode::InvalidPathSyntax,
            Self::DeviceDisconnected => RichErrorCode::DevicePhysicallyDisconnected,
            Self::HelperDisconnected => RichErrorCode::HelperUnexpectedDisconnect,
            Self::CapacityCapReached => RichErrorCode::CapacitySoftCapReached,
            Self::TransientNetwork => RichErrorCode::TransientNetworkFailure,
            Self::Timeout => RichErrorCode::HostUnreachableTimeout,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VolumeStatsPayload {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub purgeable_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperNodeBatchItem {
    pub parent_index: u32,
    pub name: String,
    pub flags: NodeFlags,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
}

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


