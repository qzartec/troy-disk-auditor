use std::path::PathBuf;

use troy_model::{NodeId, RichError, ScanProgress};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreadcrumbSegment {
    pub node_id: NodeId,
    pub label: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationFailureItem {
    pub path: PathBuf,
    pub reason: String,
    pub rich_error: Option<RichError>,
}

impl OperationFailureItem {
    #[must_use]
    pub fn new(
        path: impl Into<PathBuf>,
        reason: impl Into<String>,
        rich_error: Option<RichError>,
    ) -> Self {
        Self {
            path: path.into(),
            reason: reason.into(),
            rich_error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationFailureReport {
    pub id: u64,
    pub operation: String,
    pub succeeded_count: usize,
    pub freed_bytes: u64,
    pub failed_items: Vec<OperationFailureItem>,
    pub summary_error: Option<RichError>,
}

impl OperationFailureReport {
    #[must_use]
    pub fn failed_count(&self) -> usize {
        self.failed_items.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.failed_items.is_empty() && self.summary_error.is_none()
    }

    #[must_use]
    pub fn first_error_summary(&self) -> Option<&str> {
        if let Some(item) = self.failed_items.first() {
            return Some(item.reason.as_str());
        }
        self.summary_error
            .as_ref()
            .map(|e| e.technical_detail.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToastMessage {
    pub text: String,
    pub is_error: bool,
    pub remaining_sec: f32,
}

impl ToastMessage {
    pub const DEFAULT_INFO_SECS: f32 = 3.5;
    pub const DEFAULT_ERROR_SECS: f32 = 5.0;

    #[must_use]
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
            remaining_sec: Self::DEFAULT_INFO_SECS,
        }
    }

    #[must_use]
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
            remaining_sec: Self::DEFAULT_ERROR_SECS,
        }
    }

    pub fn tick(&mut self, dt_sec: f32) -> bool {
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return self.remaining_sec <= 0.0;
        }
        self.remaining_sec = (self.remaining_sec - dt_sec).max(0.0);
        self.remaining_sec <= 0.0
    }
}


