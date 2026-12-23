//! Cross-platform high-speed filesystem scanner for Troy Disk Auditor.

pub mod driver;
pub mod engine;
pub mod mock;
pub mod scheduler;
pub mod traits;
pub mod unix;
pub mod win32;

pub use driver::{
    run_scan_driver, LiveSnapshotCallback, ScanDriver, ScanSink, StreamScanConfig,
    StreamScanEntry, StreamScanMetadata, TreeStreamSink, DEFAULT_SOFT_NODE_CAP,
};
pub use engine::{rescan_node, scan, CancellationToken, ScanOptions, ScanResult};
pub use mock::{MockDeviceProbe, MockFs};
pub use scheduler::{
    NetworkPermit, NetworkThrottleController, ScanScheduler, ScanTask, ScheduledPlan,
    NETWORK_DEFAULT_CONCURRENCY, NETWORK_MAX_CONCURRENCY, NETWORK_MIN_CONCURRENCY,
    NETWORK_STALL_THRESHOLD,
};
pub use traits::{
    CompactDirEntry, DeviceProbe, DirEntryMeta, DirListingBatch, FileIdentity, FsBackend,
    ScanError, VolumeStats,
};

#[cfg(windows)]
pub use win32::{Win32DeviceProbe as OsDeviceProbe, Win32FsBackend as OsFsBackend};
#[cfg(unix)]
pub use unix::{UnixDeviceProbe as OsDeviceProbe, UnixFsBackend as OsFsBackend};

/// Returns the crate identifier for workspace bootstrap checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-scanner"
}


