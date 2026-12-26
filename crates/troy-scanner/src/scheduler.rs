use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
use std::time::{Duration, Instant};

use rayon::prelude::*;
use troy_model::path_norm::{classify_windows_path_bytes, WindowsPathKind};
use troy_model::DriveMediaType;

use crate::engine::CancellationToken;
use crate::traits::DeviceProbe;

pub const NETWORK_DEFAULT_CONCURRENCY: usize = 6;
pub const NETWORK_MIN_CONCURRENCY: usize = 2;
pub const NETWORK_MAX_CONCURRENCY: usize = 6;
pub const NETWORK_STALL_THRESHOLD: Duration = Duration::from_millis(750);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PermitOutcome {
    Success,
    Error,
    Abandoned,
}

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

    #[must_use]
    pub fn current_limit(&self) -> usize {
        lock_unpoisoned(&self.state).limit
    }

    pub fn record_stall_or_error(&self) {
        let mut st = lock_unpoisoned(&self.state);
        st.clean_streak = 0;
        st.limit = st.limit.saturating_sub(2).max(self.min_concurrency);
    }

    pub fn record_fast_success(&self) {
        let mut st = lock_unpoisoned(&self.state);
        st.clean_streak = st.clean_streak.saturating_add(1);
        if st.clean_streak >= 16 && st.limit < self.max_concurrency {
            st.limit += 1;
            st.clean_streak = 0;
            self.cv.notify_one();
        }
    }

    pub fn acquire(&self, is_stopping: impl Fn() -> bool) -> Option<NetworkPermit<'_>> {
        let mut st = lock_unpoisoned(&self.state);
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

    fn release_inner(&self, elapsed: Duration, outcome: PermitOutcome) {
        let mut st = lock_unpoisoned(&self.state);
        st.in_flight = st.in_flight.saturating_sub(1);
        match outcome {
            PermitOutcome::Error => {
                st.clean_streak = 0;
                st.limit = st.limit.saturating_sub(2).max(self.min_concurrency);
            }
            PermitOutcome::Abandoned => {
                st.clean_streak = 0;
                if elapsed >= self.stall_threshold {
                    st.limit = st.limit.saturating_sub(1).max(self.min_concurrency);
                }
            }
            PermitOutcome::Success => {
                if elapsed >= self.stall_threshold {
                    st.clean_streak = 0;
                    st.limit = st.limit.saturating_sub(1).max(self.min_concurrency);
                } else {
                    st.clean_streak = st.clean_streak.saturating_add(1);
                    if st.clean_streak >= 16 && st.limit < self.max_concurrency {
                        st.limit += 1;
                        st.clean_streak = 0;
                    }
                }
            }
        }
        self.cv.notify_all();
    }
}

pub struct NetworkPermit<'a> {
    ctrl: &'a NetworkThrottleController,
    started: Instant,
    released: bool,
}

impl NetworkPermit<'_> {
    pub fn finish(mut self, had_error: bool) {
        self.released = true;
        let outcome = if had_error {
            PermitOutcome::Error
        } else {
            PermitOutcome::Success
        };
        self.ctrl.release_inner(self.started.elapsed(), outcome);
    }
}

impl Drop for NetworkPermit<'_> {
    fn drop(&mut self) {
        if !self.released {
            self.released = true;
            self.ctrl
                .release_inner(self.started.elapsed(), PermitOutcome::Abandoned);
        }
    }
}

#[must_use]
pub fn network_host_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    match classify_windows_path_bytes(&raw) {
        WindowsPathKind::ExtendedUnc {
            server_and_share_tail,
        }
        | WindowsPathKind::StandardUnc {
            server_and_share_tail,
        } => {
            if let Some(host) = server_and_share_tail
                .split(['\\', '/'])
                .find(|seg| !seg.is_empty())
            {
                return format!("unc:{}", host.to_ascii_lowercase());
            }
        }
        WindowsPathKind::ExtendedDrive { drive_letter, .. } => {
            return format!("drive:{}", (drive_letter as char).to_ascii_lowercase());
        }
        _ => {}
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("drive:{}", (bytes[0] as char).to_ascii_lowercase());
    }
    if let Some(scheme_pos) = raw.find("://") {
        let tail = &raw[scheme_pos + 3..];
        let host = tail.split(['/', '\\']).next().unwrap_or(tail);
        if !host.is_empty() {
            return format!("uri:{}", host.to_ascii_lowercase());
        }
    }
    raw.to_ascii_lowercase()
}

pub fn network_throttle_for_path(path: &Path) -> Arc<NetworkThrottleController> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<NetworkThrottleController>>>> =
        OnceLock::new();
    let key = network_host_key(path);
    let mut map = lock_unpoisoned(REGISTRY.get_or_init(|| Mutex::new(HashMap::new())));
    if map.len() >= 128 && !map.contains_key(&key) {
        map.retain(|_, v| Arc::strong_count(v) > 1);
    }
    map.entry(key)
        .or_insert_with(|| Arc::new(NetworkThrottleController::default()))
        .clone()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanTask<T> {
    pub id: u64,
    pub path: PathBuf,
    pub payload: T,
}

#[derive(Debug)]
pub struct ScheduledPlan<T> {
    pub parallel_tasks: Vec<ScanTask<T>>,
    pub hdd_queues: BTreeMap<String, Vec<ScanTask<T>>>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ScanScheduler;

impl ScanScheduler {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[must_use]
    pub const fn is_sequential_media(media_type: DriveMediaType) -> bool {
        matches!(media_type, DriveMediaType::Hdd)
    }

    #[must_use]
    pub const fn is_network_media(media_type: DriveMediaType) -> bool {
        matches!(media_type, DriveMediaType::Network)
    }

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
        let never_cancelled = CancellationToken::new();
        Self::execute_cancellable(tasks, probe, &never_cancelled, f)
    }

    pub fn execute_cancellable<T, R, F>(
        tasks: Vec<ScanTask<T>>,
        probe: &dyn DeviceProbe,
        cancel: &CancellationToken,
        f: F,
    ) -> Vec<(u64, R)>
    where
        T: Send,
        R: Send,
        F: Fn(ScanTask<T>) -> R + Send + Sync,
    {
        if cancel.is_stopping() {
            return Vec::new();
        }
        let plan = Self::plan(tasks, probe);
        let hdd_groups: Vec<Vec<ScanTask<T>>> = plan.hdd_queues.into_values().collect();
        let parallel_tasks = plan.parallel_tasks;

        let (mut par_results, hdd_results) = rayon::join(
            || {
                parallel_tasks
                    .into_par_iter()
                    .filter_map(|task| {
                        if cancel.is_stopping() {
                            return None;
                        }
                        let id = task.id;
                        Some((id, f(task)))
                    })
                    .collect::<Vec<_>>()
            },
            || {
                hdd_groups
                    .into_par_iter()
                    .flat_map(|queue| {
                        let mut out = Vec::with_capacity(queue.len());
                        for task in queue {
                            if cancel.is_stopping() {
                                break;
                            }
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


