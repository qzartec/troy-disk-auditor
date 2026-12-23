//! SSD-parallel / HDD-FIFO scan task scheduler.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use troy_model::DriveMediaType;

use crate::traits::DeviceProbe;

/// Default bounded worker concurrency for [`DriveMediaType::Network`] (SMB/NAS/remote shares).
pub const NETWORK_DEFAULT_CONCURRENCY: usize = 6;
/// Minimum worker concurrency when [`NetworkThrottleController`] auto-throttles on stalls/errors.
pub const NETWORK_MIN_CONCURRENCY: usize = 2;
/// Maximum worker concurrency for [`DriveMediaType::Network`].
pub const NETWORK_MAX_CONCURRENCY: usize = 6;
/// Directory read latency above which a network share is treated as stalled.
pub const NETWORK_STALL_THRESHOLD: Duration = Duration::from_millis(750);

/// Adaptive concurrency limiter for [`DriveMediaType::Network`] scans.
///
/// Starts at `4..=6` concurrent directory queries (default `6`) to hide LAN/VPN RTT,
/// automatically throttling down to `2` on stalls or transient errors, and gently
/// recovering back upward after consecutive fast completions.
pub struct NetworkThrottleController {
    min_concurrency: usize,
    max_concurrency: usize,
    stall_threshold: Duration,
    state: Mutex<ThrottleState>,
    cv: Condvar,
}

struct ThrottleState {
    limit: usize,
    in_flight: usize,
    clean_streak: u32,
}

impl Default for NetworkThrottleController {
    fn default() -> Self {
        Self::new(
            NETWORK_DEFAULT_CONCURRENCY,
            NETWORK_MIN_CONCURRENCY,
            NETWORK_MAX_CONCURRENCY,
            NETWORK_STALL_THRESHOLD,
        )
    }
}

impl NetworkThrottleController {
    /// Creates a new network throttle controller clamped to valid bounds.
    #[must_use]
    pub fn new(
        initial: usize,
        min_concurrency: usize,
        max_concurrency: usize,
        stall_threshold: Duration,
    ) -> Self {
        let min_c = min_concurrency.max(1);
        let max_c = max_concurrency.max(min_c);
        let init = initial.clamp(min_c, max_c);
        Self {
            min_concurrency: min_c,
            max_concurrency: max_c,
            stall_threshold,
            state: Mutex::new(ThrottleState {
                limit: init,
                in_flight: 0,
                clean_streak: 0,
            }),
            cv: Condvar::new(),
        }
    }

    /// Returns the currently permitted concurrency level.
    #[must_use]
    pub fn current_limit(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .limit
    }

    /// Records a network stall or transient error, throttling concurrency down toward `min_concurrency`.
    pub fn record_stall_or_error(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.clean_streak = 0;
        st.limit = st.limit.saturating_sub(2).max(self.min_concurrency);
    }

    /// Records a fast, error-free directory read, gradually restoring concurrency toward `max_concurrency`.
    pub fn record_fast_success(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.clean_streak = st.clean_streak.saturating_add(1);
        if st.clean_streak >= 16 && st.limit < self.max_concurrency {
            st.limit += 1;
            st.clean_streak = 0;
            self.cv.notify_one();
        }
    }

    /// Acquires a concurrency permit, blocking while at the active limit unless `is_stopping` returns `true`.
    pub fn acquire(&self, is_stopping: impl Fn() -> bool) -> Option<NetworkPermit<'_>> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while st.in_flight >= st.limit {
            if is_stopping() {
                return None;
            }
            let (guard, _) = self
                .cv
                .wait_timeout(st, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
        }
        if is_stopping() {
            return None;
        }
        st.in_flight += 1;
        Some(NetworkPermit {
            ctrl: self,
            started: Instant::now(),
            released: false,
        })
    }

    fn release_inner(&self, elapsed: Duration, had_error: bool) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.in_flight = st.in_flight.saturating_sub(1);
        if had_error {
            st.clean_streak = 0;
            st.limit = st.limit.saturating_sub(2).max(self.min_concurrency);
        } else if elapsed >= self.stall_threshold {
            st.clean_streak = 0;
            st.limit = st.limit.saturating_sub(1).max(self.min_concurrency);
        } else {
            st.clean_streak = st.clean_streak.saturating_add(1);
            if st.clean_streak >= 16 && st.limit < self.max_concurrency {
                st.limit += 1;
                st.clean_streak = 0;
            }
        }
        self.cv.notify_all();
    }
}

/// RAII concurrency permit issued by [`NetworkThrottleController::acquire`].
pub struct NetworkPermit<'a> {
    ctrl: &'a NetworkThrottleController,
    started: Instant,
    released: bool,
}

impl NetworkPermit<'_> {
    /// Marks the network operation complete, updating the adaptive concurrency window.
    pub fn finish(mut self, had_error: bool) {
        self.released = true;
        self.ctrl.release_inner(self.started.elapsed(), had_error);
    }
}

impl Drop for NetworkPermit<'_> {
    fn drop(&mut self) {
        if !self.released {
            self.released = true;
            self.ctrl.release_inner(self.started.elapsed(), false);
        }
    }
}

/// A unit of work targeting a filesystem path on a probed drive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanTask<T> {
    pub id: u64,
    pub path: PathBuf,
    pub payload: T,
}

/// Partitioned execution plan produced by [`ScanScheduler::plan`].
#[derive(Debug)]
pub struct ScheduledPlan<T> {
    /// Tasks targeting SSD/NVMe, network, cloud, or unknown media; executed in parallel.
    pub parallel_tasks: Vec<ScanTask<T>>,
    /// Per-physical-HDD FIFO queues keyed by `physical_disk_id`.
    /// Different queues run in parallel, but tasks inside one queue run strictly in order.
    pub hdd_queues: BTreeMap<String, Vec<ScanTask<T>>>,
}

/// Media-aware scheduler that avoids seek thrashing on rotational HDDs.
#[derive(Debug, Default, Clone, Copy)]
pub struct ScanScheduler;

impl ScanScheduler {
    /// Creates a new [`ScanScheduler`].
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Returns `true` if `media_type` requires sequential FIFO scheduling per physical disk.
    #[must_use]
    pub const fn is_sequential_media(media_type: DriveMediaType) -> bool {
        matches!(media_type, DriveMediaType::Hdd)
    }

    /// Returns `true` if `media_type` uses the bounded, auto-throttling network profile.
    #[must_use]
    pub const fn is_network_media(media_type: DriveMediaType) -> bool {
        matches!(media_type, DriveMediaType::Network)
    }

    /// Recommended worker concurrency for a given [`DriveMediaType`].
    ///
    /// - `Hdd`: `1` (strict FIFO, zero seek thrashing)
    /// - `Network`: `6` (bounded 4..=6 with auto-throttle down to 2)
    /// - `Ssd` / `Cloud` / `Unknown`: host parallelism clamped to `4..=16`
    #[must_use]
    pub fn recommended_concurrency(media_type: DriveMediaType) -> usize {
        match media_type {
            DriveMediaType::Hdd => 1,
            DriveMediaType::Network => NETWORK_DEFAULT_CONCURRENCY,
            DriveMediaType::Ssd | DriveMediaType::Cloud | DriveMediaType::Unknown => {
                std::thread::available_parallelism()
                    .map(std::num::NonZeroUsize::get)
                    .unwrap_or(4)
                    .clamp(4, 16)
            }
        }
    }

    /// Partitions `tasks` into parallel lanes and per-HDD FIFO queues using `probe`.
    #[must_use]
    pub fn plan<T>(tasks: Vec<ScanTask<T>>, probe: &dyn DeviceProbe) -> ScheduledPlan<T> {
        let mut parallel_tasks = Vec::new();
        let mut hdd_queues: BTreeMap<String, Vec<ScanTask<T>>> = BTreeMap::new();

        for task in tasks {
            let media = probe.probe_media_type(&task.path);
            if Self::is_sequential_media(media) {
                let disk_id = probe.physical_disk_id(&task.path);
                hdd_queues.entry(disk_id).or_default().push(task);
            } else {
                parallel_tasks.push(task);
            }
        }

        ScheduledPlan {
            parallel_tasks,
            hdd_queues,
        }
    }

    /// Executes `tasks` according to their media classification and returns `(task_id, result)`.
    ///
    /// - Tasks on SSD/NVMe/non-HDD run in parallel via `rayon`.
    /// - Different physical HDDs run in parallel with each other and with SSDs.
    /// - Tasks sharing the same physical HDD (`DriveMediaType::Hdd` + same `physical_disk_id`)
    ///   execute strictly sequentially in FIFO order.
    pub fn execute<T, R, F>(
        tasks: Vec<ScanTask<T>>,
        probe: &dyn DeviceProbe,
        f: F,
    ) -> Vec<(u64, R)>
    where
        T: Send,
        R: Send,
        F: Fn(ScanTask<T>) -> R + Send + Sync,
    {
        let plan = Self::plan(tasks, probe);
        let hdd_groups: Vec<Vec<ScanTask<T>>> = plan.hdd_queues.into_values().collect();
        let parallel_tasks = plan.parallel_tasks;

        let (mut par_results, hdd_results) = rayon::join(
            || {
                parallel_tasks
                    .into_par_iter()
                    .map(|task| {
                        let id = task.id;
                        (id, f(task))
                    })
                    .collect::<Vec<_>>()
            },
            || {
                hdd_groups
                    .into_par_iter()
                    .flat_map(|queue| {
                        let mut out = Vec::with_capacity(queue.len());
                        for task in queue {
                            let id = task.id;
                            out.push((id, f(task)));
                        }
                        out
                    })
                    .collect::<Vec<_>>()
            },
        );

        par_results.extend(hdd_results);
        par_results
    }
}


