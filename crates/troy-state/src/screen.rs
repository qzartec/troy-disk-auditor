//! UI screen/state identifiers, active scan sessions, breadcrumbs, and toast messages.

use std::path::PathBuf;

use troy_model::{NodeId, ScanProgress};

/// All 18 headless UI screen states of the disk auditor application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiStateKind {
    OverviewIdle,
    Scanning,
    BlossomTransition,
    DiskMapNormal,
    DiskMapAdmin,
    EmptyFolder,
    PermissionDeniedRestricted,
    HiddenSpaceView,
    SmallerObjectsExpanded,
    CollectorStaged,
    CollectorExpanded,
    CollectorRejectedDrop,
    DeletingCountdown,
    DeleteCancelled,
    DeletingInProgress,
    PostDeleteRefresh,
    QuickPreviewOpen,
    ErrorBanner,
}

impl UiStateKind {
    /// Returns a complete list of all 18 UI states in canonical order.
    #[must_use]
    pub const fn all() -> [Self; 18] {
        [
            Self::OverviewIdle,
            Self::Scanning,
            Self::BlossomTransition,
            Self::DiskMapNormal,
            Self::DiskMapAdmin,
            Self::EmptyFolder,
            Self::PermissionDeniedRestricted,
            Self::HiddenSpaceView,
            Self::SmallerObjectsExpanded,
            Self::CollectorStaged,
            Self::CollectorExpanded,
            Self::CollectorRejectedDrop,
            Self::DeletingCountdown,
            Self::DeleteCancelled,
            Self::DeletingInProgress,
            Self::PostDeleteRefresh,
            Self::QuickPreviewOpen,
            Self::ErrorBanner,
        ]
    }
}

/// Active or queued scan session (supports multiple parallel scans).
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveScanSession {
    pub id: u64,
    pub target_path: PathBuf,
    pub label: String,
    pub is_admin: bool,
    pub progress: ScanProgress,
    pub started_at_sec: f64,
    pub is_hdd_queued: bool,
}

impl ActiveScanSession {
    /// Creates a new scan session with empty initial progress.
    #[must_use]
    pub fn new(
        id: u64,
        target_path: impl Into<PathBuf>,
        label: impl Into<String>,
        is_admin: bool,
        started_at_sec: f64,
        is_hdd_queued: bool,
    ) -> Self {
        Self {
            id,
            target_path: target_path.into(),
            label: label.into(),
            is_admin,
            progress: ScanProgress::default(),
            started_at_sec,
            is_hdd_queued,
        }
    }
}

/// Clickable pill-breadcrumb segment representing an ancestor of `current_root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreadcrumbSegment {
    pub node_id: NodeId,
    pub label: String,
    pub bytes: u64,
}

/// Transient toast banner displayed at the top/bottom of the UI.
#[derive(Debug, Clone, PartialEq)]
pub struct ToastMessage {
    pub text: String,
    pub is_error: bool,
    pub remaining_sec: f32,
}

impl ToastMessage {
    /// Default auto-dismiss duration for informational toasts (seconds).
    pub const DEFAULT_INFO_SECS: f32 = 3.5;
    /// Default auto-dismiss duration for error toasts (seconds).
    pub const DEFAULT_ERROR_SECS: f32 = 5.0;

    /// Creates an informational toast message.
    #[must_use]
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
            remaining_sec: Self::DEFAULT_INFO_SECS,
        }
    }

    /// Creates an error toast message.
    #[must_use]
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
            remaining_sec: Self::DEFAULT_ERROR_SECS,
        }
    }

    /// Advances the toast timer by `dt_sec`. Returns `true` when the toast has expired.
    pub fn tick(&mut self, dt_sec: f32) -> bool {
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return self.remaining_sec <= 0.0;
        }
        self.remaining_sec = (self.remaining_sec - dt_sec).max(0.0);
        self.remaining_sec <= 0.0
    }
}


