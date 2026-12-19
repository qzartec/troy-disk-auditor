//! Collector staging types, rejection reasons, and aggregate summaries.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::tree::{NodeFlags, NodeId};

/// Item staged inside the Collector dock for deferred deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectorEntry {
    pub node_id: Option<NodeId>,
    pub path: PathBuf,
    pub name: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub is_dir: bool,
    pub flags: NodeFlags,
}

/// Reason why a candidate item was rejected from entering the Collector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CollectorRejectReason {
    ProtectedSystemPath,
    HiddenSpaceVirtual,
    SmallerObjectsGroup,
    SecondaryHardLink,
    AlreadyCoveredByAncestor,
    NotFound,
}

impl CollectorRejectReason {
    /// Human-readable explanation suitable for status banners or tooltips.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::ProtectedSystemPath => "Protected system path cannot be deleted",
            Self::HiddenSpaceVirtual => "Virtual Hidden Space cannot be added to Collector",
            Self::SmallerObjectsGroup => {
                "Open the group to select individual files instead of deleting all smaller objects"
            }
            Self::SecondaryHardLink => {
                "Secondary hard link accounts for 0 B; remove the primary entry or inspect links"
            }
            Self::AlreadyCoveredByAncestor => "Item is already covered by a parent folder in Collector",
            Self::NotFound => "Item no longer exists in the scan tree",
        }
    }
}

impl fmt::Display for CollectorRejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.description())
    }
}

/// Aggregate summary displayed inside the Collector pill and expanded drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CollectorSummary {
    pub item_count: usize,
    pub total_allocated_bytes: u64,
    pub total_logical_bytes: u64,
    pub dir_count: usize,
    pub file_count: usize,
}

impl CollectorSummary {
    /// Computes aggregate counts and sizes from a slice of staged entries.
    #[must_use]
    pub fn from_entries(entries: &[CollectorEntry]) -> Self {
        let mut summary = Self::default();
        for entry in entries {
            summary.item_count += 1;
            summary.total_allocated_bytes = summary
                .total_allocated_bytes
                .saturating_add(entry.allocated_bytes);
            summary.total_logical_bytes = summary
                .total_logical_bytes
                .saturating_add(entry.logical_bytes);
            if entry.is_dir {
                summary.dir_count += 1;
            } else {
                summary.file_count += 1;
            }
        }
        summary
    }

    /// Returns `true` when no entries are staged.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.item_count == 0
    }
}


