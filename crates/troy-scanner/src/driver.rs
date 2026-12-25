use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use troy_model::{
    HiddenSpaceBreakdown, NodeFlags, NodeId, ScanProgress, ScanStreamEvent, ScanTree, SourceKind,
};

use crate::engine::{
    CancellationToken, FxHashMap, HardlinkTracker, ScanResult, PRIMARY_ALREADY_MARKED,
};
use crate::traits::{FileIdentity, ScanError, VolumeStats};

pub const DEFAULT_SOFT_NODE_CAP: usize = 2_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamScanEntry {
    pub relative_path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_cloud_only: bool,
    pub is_restricted: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub file_id: Option<FileIdentity>,
    pub nlink: u32,
    pub owner: Option<String>,
}

impl StreamScanEntry {
    #[must_use]
    pub fn file(relative_path: impl Into<String>, allocated_bytes: u64, logical_bytes: u64) -> Self {
        Self {
            relative_path: relative_path.into(),
            is_dir: false,
            is_symlink: false,
            is_cloud_only: false,
            is_restricted: false,
            allocated_bytes,
            logical_bytes,
            file_id: None,
            nlink: 1,
            owner: None,
        }
    }

    #[must_use]
    pub fn dir(relative_path: impl Into<String>) -> Self {
        Self {
            relative_path: relative_path.into(),
            is_dir: true,
            is_symlink: false,
            is_cloud_only: false,
            is_restricted: false,
            allocated_bytes: 0,
            logical_bytes: 0,
            file_id: None,
            nlink: 1,
            owner: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamScanMetadata {
    pub protocol_mode: String,
    pub volume_stats: Option<VolumeStats>,
    pub is_admin: bool,
    pub logical_size_only: bool,
}

#[derive(Debug, Clone)]
pub struct StreamScanConfig {
    pub request_id: u64,
    pub root_path: PathBuf,
    pub source_kind: SourceKind,
    pub soft_node_cap: usize,
    pub tail_label: String,
    pub progress_interval: Duration,
    pub snapshot_interval: Duration,
}

impl Default for StreamScanConfig {
    fn default() -> Self {
        Self {
            request_id: 1,
            root_path: PathBuf::from("/"),
            source_kind: SourceKind::CloudRemote,
            soft_node_cap: DEFAULT_SOFT_NODE_CAP,
            tail_label: "(other small files)".to_string(),
            progress_interval: Duration::from_millis(33),
            snapshot_interval: Duration::from_millis(250),
        }
    }
}

pub trait ScanSink: Send {
    fn set_metadata(&mut self, meta: StreamScanMetadata);

    fn push_entry(&mut self, entry: StreamScanEntry) -> Result<(), ScanError>;

    fn push_batch(&mut self, entries: &[StreamScanEntry]) -> Result<(), ScanError> {
        for entry in entries {
            self.push_entry(entry.clone())?;
        }
        Ok(())
    }

    fn report_access_denied(&mut self, path: PathBuf);

    fn report_current_path(&mut self, path: &str);

    fn is_cancelled(&self) -> bool;

    fn is_partial_stop(&self) -> bool;

    fn is_stopping(&self) -> bool {
        self.is_cancelled() || self.is_partial_stop()
    }

    fn node_count(&self) -> usize;

    fn node_cap_reached(&self) -> bool;
}

pub trait ScanDriver: Send + Sync {
    fn driver_name(&self) -> &str;

    fn scan_stream(
        &self,
        root: &Path,
        cancel: &CancellationToken,
        sink: &mut dyn ScanSink,
    ) -> Result<(), ScanError>;
}

pub type LiveSnapshotCallback<'a> = &'a mut (dyn FnMut(&ScanTree) + Send);

pub struct TreeStreamSink<'a> {
    config: StreamScanConfig,
    tree: ScanTree,
    dir_index: FxHashMap<String, NodeId>,
    tail_nodes: FxHashMap<NodeId, NodeId>,
    hardlinks: HardlinkTracker,
    cancel: &'a CancellationToken,
    events: Option<&'a Sender<ScanStreamEvent>>,
    on_live_snapshot: Option<LiveSnapshotCallback<'a>>,
    volume_stats: VolumeStats,
    protocol_mode: Option<String>,
    access_denied_count: u32,
    scanned_files: u64,
    scanned_dirs: u64,
    allocated_bytes: u64,
    logical_bytes: u64,
    current_path: String,
    started_at: Instant,
    last_progress: Instant,
    last_snapshot: Instant,
}

impl<'a> TreeStreamSink<'a> {
    #[must_use]
    pub fn new(
        config: StreamScanConfig,
        cancel: &'a CancellationToken,
        events: Option<&'a Sender<ScanStreamEvent>>,
        on_live_snapshot: Option<LiveSnapshotCallback<'a>>,
    ) -> Self {
        let now = Instant::now();
        let tree = ScanTree::new(&config.root_path, config.source_kind);
        let mut dir_index = FxHashMap::default();
        dir_index.insert(String::new(), NodeId::ROOT);
        Self {
            config,
            tree,
            dir_index,
            tail_nodes: FxHashMap::default(),
            hardlinks: HardlinkTracker::new(None),
            cancel,
            events,
            on_live_snapshot,
            volume_stats: VolumeStats::default(),
            protocol_mode: None,
            access_denied_count: 0,
            scanned_files: 0,
            scanned_dirs: 0,
            allocated_bytes: 0,
            logical_bytes: 0,
            current_path: String::new(),
            started_at: now,
            last_progress: now,
            last_snapshot: now,
        }
    }

    fn emit(&self, ev: ScanStreamEvent) {
        if let Some(tx) = self.events {
            let _ = tx.send(ev);
        }
    }

    fn maybe_emit_progress(&mut self, force: bool) {
        let now = Instant::now();
        if self.events.is_some()
            && (force || now.duration_since(self.last_progress) >= self.config.progress_interval)
        {
            self.last_progress = now;
            let secs = self.started_at.elapsed().as_secs_f64().max(1e-6);
            self.emit(ScanStreamEvent::Progress {
                request_id: self.config.request_id,
                progress: ScanProgress {
                    scanned_files: self.scanned_files,
                    scanned_dirs: self.scanned_dirs,
                    allocated_bytes: self.allocated_bytes,
                    logical_bytes: self.logical_bytes,
                    files_per_sec: self.scanned_files as f64 / secs,
                    current_path: self.current_path.clone(),
                    restricted_count: u64::from(self.access_denied_count),
                    protocol_mode: self.protocol_mode.clone(),
                    node_cap_reached: self.tree.node_cap_reached,
                },
            });
        }
        if let Some(cb) = self.on_live_snapshot.as_mut() {
            if force || now.duration_since(self.last_snapshot) >= self.config.snapshot_interval {
                self.last_snapshot = now;
                self.tree.recompute_aggregates();
                cb(&self.tree);
            }
        }
    }

    fn split_relative_segments(raw: &str) -> Vec<&str> {
        raw.split(['/', '\\'])
            .filter(|s| !s.is_empty() && *s != ".")
            .collect()
    }

    fn resolve_or_create_dir(&mut self, segments: &[&str], allow_create: bool) -> NodeId {
        if segments.is_empty() {
            return NodeId::ROOT;
        }
        let mut key = String::new();
        let mut parent = NodeId::ROOT;
        for seg in segments {
            if !key.is_empty() {
                key.push('/');
            }
            key.push_str(seg);
            if let Some(&existing) = self.dir_index.get(&key) {
                parent = existing;
                continue;
            }
            if !allow_create || self.tree.len() >= self.config.soft_node_cap {
                self.tree.node_cap_reached = true;
                return parent;
            }
            match self.tree.add_child(parent, seg, NodeFlags::DIR, 0, 0) {
                Ok(cid) => {
                    self.scanned_dirs = self.scanned_dirs.saturating_add(1);
                    self.dir_index.insert(key.clone(), cid);
                    parent = cid;
                }
                Err(_) => return parent,
            }
        }
        parent
    }

    fn fold_file_into_parent_tail(&mut self, parent: NodeId, alloc: u64, logical: u64) {
        self.tree.node_cap_reached = true;
        let tail_id = if let Some(&existing) = self.tail_nodes.get(&parent) {
            existing
        } else {
            let tail_flags = NodeFlags::from_bits_truncate(
                NodeFlags::FILE.bits() | NodeFlags::AGGREGATED_TAIL.bits(),
            );
            let label = self.config.tail_label.clone();
            match self.tree.add_child(parent, &label, tail_flags, 0, 0) {
                Ok(tid) => {
                    if let Some(node) = self.tree.node_mut(tid) {
                        node.file_count = 0;
                    }
                    self.tail_nodes.insert(parent, tid);
                    tid
                }
                Err(_) => return,
            }
        };
        let _ = self.tree.fold_into_tail_node(tail_id, alloc, logical, 1);
    }

    fn classify_stream_entry(&mut self, entry: &StreamScanEntry) -> (NodeFlags, u64, u64) {
        let mut flags = if entry.is_dir {
            NodeFlags::DIR
        } else {
            NodeFlags::FILE
        };
        if entry.is_symlink {
            flags.insert(NodeFlags::SYMLINK);
        }
        if entry.is_restricted {
            flags.insert(NodeFlags::RESTRICTED);
        }
        if entry.is_cloud_only {
            flags.insert(NodeFlags::CLOUD_ONLY);
            return (flags, 0, entry.logical_bytes);
        }
        if !entry.is_dir && entry.nlink != 1 {
            if let Some(fid) = entry.file_id.filter(|f| f.is_valid_for_hardlink_dedup()) {
                let first = if entry.nlink == 0 && self.tree.len() < self.config.soft_node_cap {
                    NodeId(self.tree.len() as u32)
                } else {
                    PRIMARY_ALREADY_MARKED
                };
                if let Some(prev) = self.hardlinks.record(fid, first) {
                    if prev != PRIMARY_ALREADY_MARKED {
                        if let Some(node) = self.tree.node_mut(prev) {
                            node.flags.insert(NodeFlags::HARDLINK_PRIMARY);
                        }
                    }
                    flags.insert(NodeFlags::HARDLINK_SECONDARY);
                    return (flags, 0, entry.logical_bytes);
                }
                if entry.nlink > 1 {
                    flags.insert(NodeFlags::HARDLINK_PRIMARY);
                }
            }
        }
        (flags, entry.allocated_bytes, entry.logical_bytes)
    }

    #[must_use]
    pub fn finish(mut self, partial: bool) -> ScanResult {
        self.tree.is_partial = partial;
        self.tree.protocol_badge = self.protocol_mode.clone();
        self.tree.volume_used_bytes = self.volume_stats.used_bytes;
        self.tree.volume_total_bytes = self.volume_stats.total_bytes;
        self.tree.recompute_aggregates();
        self.maybe_emit_progress(true);

        let total_allocated = self
            .tree
            .node(NodeId::ROOT)
            .map_or(self.tree.scanned_unique_bytes, |n| n.allocated_bytes);
        self.emit(ScanStreamEvent::Completed {
            request_id: self.config.request_id,
            total_files: self.scanned_files,
            total_dirs: self.scanned_dirs,
            total_allocated_bytes: total_allocated,
            volume_used_bytes: self.volume_stats.used_bytes,
            volume_total_bytes: self.volume_stats.total_bytes,
            hidden_space: HiddenSpaceBreakdown::default(),
        });

        ScanResult {
            tree: self.tree,
            access_denied_count: self.access_denied_count,
            scanned_files: self.scanned_files,
            scanned_dirs: self.scanned_dirs,
            is_partial: partial,
        }
    }
}

impl ScanSink for TreeStreamSink<'_> {
    fn set_metadata(&mut self, meta: StreamScanMetadata) {
        if !meta.protocol_mode.is_empty() {
            self.protocol_mode = Some(meta.protocol_mode.clone());
            self.tree.protocol_badge = Some(meta.protocol_mode);
        }
        if let Some(stats) = meta.volume_stats {
            self.volume_stats = stats;
        }
        self.tree.is_admin = meta.is_admin;
    }

    fn push_entry(&mut self, entry: StreamScanEntry) -> Result<(), ScanError> {
        if self.cancel.is_stopping() {
            return Err(ScanError::Cancelled);
        }

        let segments = Self::split_relative_segments(&entry.relative_path);
        if segments.is_empty() {
            if entry.is_restricted {
                if let Some(root) = self.tree.node_mut(NodeId::ROOT) {
                    root.flags.insert(NodeFlags::RESTRICTED);
                }
            }
            return Ok(());
        }

        self.current_path.clear();
        self.current_path.push_str(&entry.relative_path);

        if entry.is_dir {
            let under_cap = self.tree.len() < self.config.soft_node_cap;
            let dir_id = self.resolve_or_create_dir(&segments, under_cap);
            if entry.is_restricted {
                self.access_denied_count = self.access_denied_count.saturating_add(1);
                if let Some(node) = self.tree.node_mut(dir_id) {
                    node.flags.insert(NodeFlags::RESTRICTED);
                }
            }
            self.maybe_emit_progress(false);
            return Ok(());
        }

        let (parent_segs, file_name) = (&segments[..segments.len() - 1], segments[segments.len() - 1]);
        let (flags, alloc, logical) = self.classify_stream_entry(&entry);
        let under_cap = self.tree.len() < self.config.soft_node_cap;
        let parent_id = self.resolve_or_create_dir(parent_segs, under_cap);

        if self.tree.len() >= self.config.soft_node_cap {
            self.fold_file_into_parent_tail(parent_id, alloc, logical);
        } else {
            let child_id = self
                .tree
                .add_child(parent_id, file_name, flags, alloc, logical)
                .map_err(|_| ScanError::InvalidNode(parent_id.0))?;
            if let Some(ref owner) = entry.owner {
                if !owner.is_empty() {
                    self.tree.set_node_owner(child_id, owner);
                }
            }
        }

        if entry.is_restricted {
            self.access_denied_count = self.access_denied_count.saturating_add(1);
        }
        self.scanned_files = self.scanned_files.saturating_add(1);
        self.allocated_bytes = self.allocated_bytes.saturating_add(alloc);
        self.logical_bytes = self.logical_bytes.saturating_add(logical);
        self.maybe_emit_progress(false);
        Ok(())
    }

    fn report_access_denied(&mut self, path: PathBuf) {
        self.access_denied_count = self.access_denied_count.saturating_add(1);
        self.emit(ScanStreamEvent::AccessDenied {
            request_id: self.config.request_id,
            path,
        });
    }

    fn report_current_path(&mut self, path: &str) {
        self.current_path.clear();
        self.current_path.push_str(path);
        self.maybe_emit_progress(false);
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn is_partial_stop(&self) -> bool {
        self.cancel.is_partial_stop()
    }

    fn node_count(&self) -> usize {
        self.tree.len()
    }

    fn node_cap_reached(&self) -> bool {
        self.tree.node_cap_reached
    }
}

pub fn run_scan_driver<'a>(
    driver: &dyn ScanDriver,
    config: StreamScanConfig,
    cancel: &'a CancellationToken,
    events: Option<&'a Sender<ScanStreamEvent>>,
    on_live_snapshot: Option<LiveSnapshotCallback<'a>>,
) -> Result<ScanResult, ScanError> {
    if cancel.is_cancelled() {
        if let Some(tx) = events {
            let _ = tx.send(ScanStreamEvent::Cancelled {
                request_id: config.request_id,
            });
        }
        return Err(ScanError::Cancelled);
    }

    let root = config.root_path.clone();
    let req_id = config.request_id;
    let mut sink = TreeStreamSink::new(config, cancel, events, on_live_snapshot);
    sink.protocol_mode = Some(driver.driver_name().to_string());
    sink.emit(ScanStreamEvent::Started {
        request_id: req_id,
        root_path: root.clone(),
        is_admin: false,
    });

    match driver.scan_stream(&root, cancel, &mut sink) {
        Ok(()) => Ok(sink.finish(cancel.is_partial_stop())),
        Err(ScanError::Cancelled) if cancel.is_partial_stop() && !cancel.is_cancelled() => {
            Ok(sink.finish(true))
        }
        Err(ScanError::Cancelled) => {
            sink.emit(ScanStreamEvent::Cancelled { request_id: req_id });
            Err(ScanError::Cancelled)
        }
        Err(err) => {
            sink.emit(ScanStreamEvent::Error {
                request_id: req_id,
                kind: match err {
                    ScanError::AccessDenied { .. } => troy_model::ScanErrorKind::AccessDenied,
                    ScanError::NotFound { .. } => troy_model::ScanErrorKind::NotFound,
                    ScanError::InvalidPath { .. } => troy_model::ScanErrorKind::InvalidPath,
                    _ => troy_model::ScanErrorKind::Io,
                },
                message: err.to_string(),
            });
            Err(err)
        }
    }
}


