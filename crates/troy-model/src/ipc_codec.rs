use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::diagnostics::{RichError, RichErrorCode};
use crate::disk::HiddenSpaceBreakdown;
use crate::ipc::{
    HelperNodeBatchItem, HelperRequest, ScanErrorKind, ScanProgress, ScanStreamEvent,
    VolumeStatsPayload,
};

pub const IPC_LEGACY_PROTOCOL_VERSION: u16 = 1;
pub const IPC_PROTOCOL_VERSION: u16 = 2;
pub const IPC_FRAME_HEADER_LEN: usize = 4;
pub const IPC_MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum IpcCodecError {
    #[error("IPC frame length {len} exceeds maximum {max} bytes")]
    FrameTooLarge { len: usize, max: usize },
    #[error("IPC frame length cannot be zero")]
    ZeroLengthFrame,
    #[error("unsupported IPC protocol version {found} (expected {expected})")]
    UnsupportedProtocolVersion { found: u16, expected: u16 },
    #[error("truncated IPC frame header")]
    TruncatedHeader,
    #[error("truncated IPC frame body: expected {expected} bytes, got {actual}")]
    TruncatedBody { expected: usize, actual: usize },
    #[error("invalid IPC payload: {0}")]
    InvalidPayload(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcEnvelope<T> {
    pub version: u16,
    pub request_id: u64,
    pub payload: T,
}

impl<T> IpcEnvelope<T> {
    #[must_use]
    pub const fn new(request_id: u64, payload: T) -> Self {
        Self {
            version: IPC_PROTOCOL_VERSION,
            request_id,
            payload,
        }
    }

    pub fn validate_version(&self) -> Result<(), IpcCodecError> {
        validate_protocol_version(self.version)
    }
}

pub fn validate_protocol_version(version: u16) -> Result<(), IpcCodecError> {
    if version == IPC_PROTOCOL_VERSION || version == IPC_LEGACY_PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(IpcCodecError::UnsupportedProtocolVersion {
            found: version,
            expected: IPC_PROTOCOL_VERSION,
        })
    }
}

pub fn encode_frame_header(payload_len: usize) -> Result<[u8; IPC_FRAME_HEADER_LEN], IpcCodecError> {
    if payload_len == 0 {
        return Err(IpcCodecError::ZeroLengthFrame);
    }
    if payload_len > IPC_MAX_FRAME_BYTES {
        return Err(IpcCodecError::FrameTooLarge {
            len: payload_len,
            max: IPC_MAX_FRAME_BYTES,
        });
    }
    let len_u32 = u32::try_from(payload_len).map_err(|_| IpcCodecError::FrameTooLarge {
        len: payload_len,
        max: IPC_MAX_FRAME_BYTES,
    })?;
    Ok(len_u32.to_le_bytes())
}

pub fn decode_frame_header(header: [u8; IPC_FRAME_HEADER_LEN]) -> Result<usize, IpcCodecError> {
    let len = u32::from_le_bytes(header) as usize;
    if len == 0 {
        return Err(IpcCodecError::ZeroLengthFrame);
    }
    if len > IPC_MAX_FRAME_BYTES {
        return Err(IpcCodecError::FrameTooLarge {
            len,
            max: IPC_MAX_FRAME_BYTES,
        });
    }
    Ok(len)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelperRequestV2 {
    Handshake {
        request_id: u64,
        protocol_version: u16,
    },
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
    Ping {
        request_id: u64,
    },
    Shutdown {
        request_id: u64,
    },
}

impl HelperRequestV2 {
    #[must_use]
    pub const fn request_id(&self) -> u64 {
        match self {
            Self::Handshake { request_id, .. }
            | Self::ScanPath { request_id, .. }
            | Self::Cancel { request_id }
            | Self::GetVolumeStats { request_id, .. }
            | Self::Ping { request_id }
            | Self::Shutdown { request_id } => *request_id,
        }
    }
}

impl From<HelperRequest> for HelperRequestV2 {
    fn from(req: HelperRequest) -> Self {
        match req {
            HelperRequest::ScanPath {
                request_id,
                path,
                follow_volume_boundary,
            } => Self::ScanPath {
                request_id,
                path,
                follow_volume_boundary,
            },
            HelperRequest::Cancel { request_id } => Self::Cancel { request_id },
            HelperRequest::GetVolumeStats { request_id, path } => {
                Self::GetVolumeStats { request_id, path }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ScanStreamEventV2 {
    HandshakeAck {
        request_id: u64,
        protocol_version: u16,
        is_admin: bool,
    },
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
    VolumeStats {
        request_id: u64,
        stats: VolumeStatsPayload,
    },
    Completed {
        request_id: u64,
        total_files: u64,
        total_dirs: u64,
        total_allocated_bytes: u64,
        volume_used_bytes: u64,
        volume_total_bytes: u64,
        hidden_space: HiddenSpaceBreakdown,
        #[serde(default)]
        is_partial: bool,
        #[serde(default)]
        degraded_reason: Option<RichErrorCode>,
    },
    Error {
        request_id: u64,
        kind: ScanErrorKind,
        message: String,
        #[serde(default)]
        rich_error: Option<Box<RichError>>,
    },
    Cancelled {
        request_id: u64,
    },
    Pong {
        request_id: u64,
    },
}

impl ScanStreamEventV2 {
    #[must_use]
    pub const fn request_id(&self) -> u64 {
        match self {
            Self::HandshakeAck { request_id, .. }
            | Self::Started { request_id, .. }
            | Self::Progress { request_id, .. }
            | Self::BatchNodes { request_id, .. }
            | Self::AccessDenied { request_id, .. }
            | Self::VolumeStats { request_id, .. }
            | Self::Completed { request_id, .. }
            | Self::Error { request_id, .. }
            | Self::Cancelled { request_id }
            | Self::Pong { request_id } => *request_id,
        }
    }

    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed { .. }
                | Self::Error { .. }
                | Self::Cancelled { .. }
                | Self::VolumeStats { .. }
                | Self::HandshakeAck { .. }
                | Self::Pong { .. }
        )
    }

    #[must_use]
    pub fn to_legacy(&self) -> Option<ScanStreamEvent> {
        match self {
            Self::Started {
                request_id,
                root_path,
                is_admin,
            } => Some(ScanStreamEvent::Started {
                request_id: *request_id,
                root_path: root_path.clone(),
                is_admin: *is_admin,
            }),
            Self::Progress {
                request_id,
                progress,
            } => Some(ScanStreamEvent::Progress {
                request_id: *request_id,
                progress: progress.clone(),
            }),
            Self::BatchNodes { request_id, nodes } => Some(ScanStreamEvent::BatchNodes {
                request_id: *request_id,
                nodes: nodes.clone(),
            }),
            Self::AccessDenied { request_id, path } => Some(ScanStreamEvent::AccessDenied {
                request_id: *request_id,
                path: path.clone(),
            }),
            Self::Completed {
                request_id,
                total_files,
                total_dirs,
                total_allocated_bytes,
                volume_used_bytes,
                volume_total_bytes,
                hidden_space,
                ..
            } => Some(ScanStreamEvent::Completed {
                request_id: *request_id,
                total_files: *total_files,
                total_dirs: *total_dirs,
                total_allocated_bytes: *total_allocated_bytes,
                volume_used_bytes: *volume_used_bytes,
                volume_total_bytes: *volume_total_bytes,
                hidden_space: *hidden_space,
            }),
            Self::Error {
                request_id,
                kind,
                message,
                ..
            } => Some(ScanStreamEvent::Error {
                request_id: *request_id,
                kind: *kind,
                message: message.clone(),
            }),
            Self::Cancelled { request_id } => Some(ScanStreamEvent::Cancelled {
                request_id: *request_id,
            }),
            Self::VolumeStats { .. }
            | Self::HandshakeAck { .. }
            | Self::Pong { .. } => None,
        }
    }
}

impl From<ScanStreamEvent> for ScanStreamEventV2 {
    fn from(ev: ScanStreamEvent) -> Self {
        match ev {
            ScanStreamEvent::Started {
                request_id,
                root_path,
                is_admin,
            } => Self::Started {
                request_id,
                root_path,
                is_admin,
            },
            ScanStreamEvent::Progress {
                request_id,
                progress,
            } => Self::Progress {
                request_id,
                progress,
            },
            ScanStreamEvent::BatchNodes { request_id, nodes } => {
                Self::BatchNodes { request_id, nodes }
            }
            ScanStreamEvent::AccessDenied { request_id, path } => {
                Self::AccessDenied { request_id, path }
            }
            ScanStreamEvent::Completed {
                request_id,
                total_files,
                total_dirs,
                total_allocated_bytes,
                volume_used_bytes,
                volume_total_bytes,
                hidden_space,
            } => Self::Completed {
                request_id,
                total_files,
                total_dirs,
                total_allocated_bytes,
                volume_used_bytes,
                volume_total_bytes,
                hidden_space,
                is_partial: false,
                degraded_reason: None,
            },
            ScanStreamEvent::Error {
                request_id,
                kind,
                message,
            } => Self::Error {
                request_id,
                kind,
                message,
                rich_error: None,
            },
            ScanStreamEvent::Cancelled { request_id } => Self::Cancelled { request_id },
        }
    }
}


