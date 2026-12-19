//! SSD-parallel / HDD-FIFO scan task scheduler.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rayon::prelude::*;
use troy_model::DriveMediaType;

use crate::traits::DeviceProbe;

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


