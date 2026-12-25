use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SourceKind {
    #[default]
    LocalVolume,
    Folder,
    CloudRemote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DriveMediaType {
    Ssd,
    Hdd,
    Network,
    Cloud,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GaugeLevel {
    Green,
    Yellow,
    Orange,
    Red,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HiddenSpaceBreakdown {
    pub purgeable_bytes: u64,
    pub other_volumes_bytes: u64,
    pub still_hidden_bytes: u64,
}

impl HiddenSpaceBreakdown {
    #[must_use]
    pub fn compute(
        volume_used_bytes: u64,
        scanned_unique_bytes: u64,
        purgeable_bytes: u64,
        other_volumes_bytes: u64,
    ) -> Self {
        let total_hidden = volume_used_bytes.saturating_sub(scanned_unique_bytes);
        let accounted = purgeable_bytes.saturating_add(other_volumes_bytes);
        let still_hidden_bytes = total_hidden.saturating_sub(accounted);
        Self {
            purgeable_bytes,
            other_volumes_bytes,
            still_hidden_bytes,
        }
    }

    #[must_use]
    pub fn total(&self) -> u64 {
        self.purgeable_bytes
            .saturating_add(self.other_volumes_bytes)
            .saturating_add(self.still_hidden_bytes)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskInfo {
    pub id: String,
    pub name: String,
    pub mount_path: PathBuf,
    pub source_kind: SourceKind,
    pub media_type: DriveMediaType,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub purgeable_bytes: u64,
    pub is_system: bool,
    pub is_removable: bool,
    pub is_starred: bool,
    pub filesystem: String,
}

impl DiskInfo {
    #[must_use]
    pub fn usage_ratio(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.used_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
    }

    #[must_use]
    pub fn free_ratio(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.available_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
    }

    #[must_use]
    pub fn effective_available_bytes(&self) -> u64 {
        let combined = self.available_bytes.saturating_add(self.purgeable_bytes);
        if self.total_bytes == 0 {
            combined
        } else {
            combined.min(self.total_bytes)
        }
    }

    #[must_use]
    pub fn gauge_level(&self) -> GaugeLevel {
        if self.total_bytes == 0 {
            return GaugeLevel::Green;
        }
        let free_pct = (self.effective_available_bytes() as f64 / self.total_bytes as f64) * 100.0;
        if free_pct >= 50.0 {
            GaugeLevel::Green
        } else if free_pct >= 30.0 {
            GaugeLevel::Yellow
        } else if free_pct >= 15.0 {
            GaugeLevel::Orange
        } else {
            GaugeLevel::Red
        }
    }
}


