//! Collector staging types, rejection reasons, and aggregate summaries.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::tree::{NodeFlags, NodeId};

/// Item staged inside the Collector dock for deferred deletion or backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectorEntry {
    pub node_id: Option<NodeId>,
    pub path: PathBuf,
    pub name: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub is_dir: bool,
    pub flags: NodeFlags,
    #[serde(default)]
    pub created_unix_secs: Option<i64>,
    #[serde(default)]
    pub modified_unix_secs: Option<i64>,
}

/// Formats a Unix timestamp (seconds since 1970-01-01 UTC) as `DD.MM.YYYY HH:MM:SS`,
/// or `"—"` when unavailable.
#[must_use]
pub fn format_unix_timestamp(unix_secs: Option<i64>) -> String {
    let Some(secs) = unix_secs else {
        return "—".to_string();
    };
    let days = secs.div_euclid(86_400);
    let sec_of_day = secs.rem_euclid(86_400);
    let hour = sec_of_day / 3_600;
    let minute = (sec_of_day % 3_600) / 60;
    let second = sec_of_day % 60;

    // Howard Hinnant's civil_from_days algorithm (valid for all proleptic Gregorian dates).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };

    format!("{d:02}.{m:02}.{year:04} {hour:02}:{minute:02}:{second:02}")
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


