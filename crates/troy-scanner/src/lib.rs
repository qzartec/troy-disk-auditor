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
pub use engine::{
    adaptive_soft_node_cap, rescan_node, rescan_node_with_options, scan, CancellationToken,
    ScanOptions, ScanResult, DEFAULT_ENGINE_SOFT_NODE_CAP,
};
pub use mock::{MockDeviceProbe, MockFs};
pub use scheduler::{
    network_host_key, network_throttle_for_path, NetworkPermit, NetworkThrottleController,
    ScanScheduler, ScanTask, ScheduledPlan, NETWORK_DEFAULT_CONCURRENCY, NETWORK_MAX_CONCURRENCY,
    NETWORK_MIN_CONCURRENCY, NETWORK_STALL_THRESHOLD,
};
pub use traits::{
    CompactDirEntry, DeviceProbe, DirEntryMeta, DirListingBatch, FileIdentity, FsBackend,
    SameFsMatcher, ScanError, VolumeStats,
};

#[cfg(windows)]
pub use win32::{Win32DeviceProbe as OsDeviceProbe, Win32FsBackend as OsFsBackend};
#[cfg(unix)]
pub use unix::{UnixDeviceProbe as OsDeviceProbe, UnixFsBackend as OsFsBackend};

#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-scanner"
}


