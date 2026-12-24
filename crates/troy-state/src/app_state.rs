//! Central headless UI state machine for Troy Disk Auditor.

use std::collections::BTreeSet;
use std::path::PathBuf;

use troy_model::{
    format_size, CollectorRejectReason, DiskInfo, MotionPreset, NodeFlags, NodeId, Rgba8,
    ScanStreamEvent, ScanTree, SizeUnit, ThemeMode,
};
use troy_platform::{
    DeleteBatchReport, DeleteMode, DeletionService, MotionPreferencesProvider, PreviewContent,
    PreviewProvider, SystemPathsPolicy, TrashProvider, VolumeMonitor,
};
use troy_sunburst::Point2;

use crate::clock::{AnimationClock, RepaintSchedule};
use crate::collector::CollectorState;
use crate::screen::{ActiveScanSession, BreadcrumbSegment, ToastMessage, UiStateKind};
use crate::shortcuts::ShortcutAction;

/// Default threshold below which direct children are grouped into `…smaller objects…`
/// when computing the compact Sidebar list.
pub const SIDEBAR_SMALLER_RATIO: f64 = 0.005;

/// Minimum number of tiny trailing items required before forming a `…smaller objects…` group.
pub const SIDEBAR_SMALLER_MIN_COUNT: usize = 3;

/// Visual marker classification for a row in the Sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SidebarMarker {
    Folder,
    File,
    HardLinkPrimary,
    HardLinkSecondary,
    Symlink,
    HiddenSpace,
    Restricted,
    SmallerObjectsGroup,
}

impl SidebarMarker {
    /// Derives the canonical marker from a node's [`NodeFlags`].
    #[must_use]
    pub const fn from_flags(flags: NodeFlags) -> Self {
        if flags.is_hidden_space() {
            Self::HiddenSpace
        } else if flags.is_restricted() {
            Self::Restricted
        } else if flags.is_symlink() || flags.is_reparse() {
            Self::Symlink
        } else if flags.is_hardlink_secondary() {
            Self::HardLinkSecondary
        } else if flags.is_hardlink_primary() {
            Self::HardLinkPrimary
        } else if flags.is_dir() {
            Self::Folder
        } else {
            Self::File
        }
    }
}

/// View-model row produced by [`AppState::sidebar_items`].
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarItem {
    pub node_id: Option<NodeId>,
    pub name: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub fraction_of_root: f32,
    pub flags: NodeFlags,
    pub marker: SidebarMarker,
    pub is_smaller_group: bool,
    pub smaller_count: usize,
    pub is_staged: bool,
    pub is_hovered: bool,
    pub is_selected: bool,
}

/// Host side effect requested by [`AppState::apply_shortcut`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutEffect {
    None,
    Handled,
    NeedsQuickPreview,
    NeedsReveal,
    NeedsStageSelected,
    NeedsRescanCurrent,
    NeedsRescanAll,
}

/// Complete headless UI state machine for Troy Disk Auditor.
pub struct AppState {
    pub volumes: Vec<DiskInfo>,
    pub starred_folders: Vec<PathBuf>,
    pub active_scans: Vec<ActiveScanSession>,
    pub tree: Option<ScanTree>,
    pub tree_revision: u64,
    pub current_root: NodeId,
    pub history_back: Vec<NodeId>,
    pub history_forward: Vec<NodeId>,
    pub hovered_node: Option<NodeId>,
    pub selected_node: Option<NodeId>,
    pub smaller_objects_parent: Option<NodeId>,
    pub collector: CollectorState,
    pub preview: Option<PreviewContent>,
    pub theme_mode: ThemeMode,
    pub size_unit: SizeUnit,
    pub alt_purgeable_held: bool,
    pub clock: AnimationClock,
    pub toast: Option<ToastMessage>,
    pub last_error: Option<String>,
    pub selected_owners: BTreeSet<u16>,
    pub filtered_bytes: Option<Vec<u64>>,
    pub owner_totals: Vec<(u16, String, u64)>,
    pub owner_indexing: bool,

    blossom_active_flag: bool,
    deleting_in_progress: bool,
    post_delete_refresh_remaining_sec: f32,
    next_scan_id: u64,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(MotionPreset::FullMotion)
    }
}

impl AppState {
    /// Creates a fresh idle `AppState` on the Overview screen.
    #[must_use]
    pub fn new(preset: MotionPreset) -> Self {
        Self {
            volumes: Vec::new(),
            starred_folders: Vec::new(),
            active_scans: Vec::new(),
            tree: None,
            tree_revision: 0,
            current_root: NodeId::ROOT,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            hovered_node: None,
            selected_node: None,
            smaller_objects_parent: None,
            collector: CollectorState::new(),
            preview: None,
            theme_mode: ThemeMode::System,
            size_unit: SizeUnit::Si,
            alt_purgeable_held: false,
            clock: AnimationClock::new(preset),
            toast: None,
            last_error: None,
            selected_owners: BTreeSet::new(),
            filtered_bytes: None,
            owner_totals: Vec::new(),
            owner_indexing: false,
            blossom_active_flag: false,
            deleting_in_progress: false,
            post_delete_refresh_remaining_sec: 0.0,
            next_scan_id: 1,
        }
    }

    /// Detects and applies the OS-preferred [`MotionPreset`].
    pub fn sync_motion_preferences(&mut self, provider: &dyn MotionPreferencesProvider) {
        self.clock.set_preset(provider.detect_preset());
    }

    /// Computes the single canonical [`UiStateKind`] representing the current UI state.
    #[must_use]
    pub fn active_ui_state(&self) -> UiStateKind {
        if self.last_error.is_some() {
            return UiStateKind::ErrorBanner;
        }
        if self.deleting_in_progress {
            return UiStateKind::DeletingInProgress;
        }
        if self.collector.is_countdown_active() {
            return UiStateKind::DeletingCountdown;
        }
        if self.collector.delete_cancelled_flash() {
            return UiStateKind::DeleteCancelled;
        }
        if self.post_delete_refresh_remaining_sec > 0.0 {
            return UiStateKind::PostDeleteRefresh;
        }
        if self.preview.is_some() {
            return UiStateKind::QuickPreviewOpen;
        }
        if self.collector.last_rejected_reason().is_some() {
            return UiStateKind::CollectorRejectedDrop;
        }
        if self.collector.is_expanded() {
            return UiStateKind::CollectorExpanded;
        }
        if !self.collector.is_empty() {
            return UiStateKind::CollectorStaged;
        }
        if let Some(tree) = &self.tree {
            if self.blossom_active_flag {
                return UiStateKind::BlossomTransition;
            }
            if self.smaller_objects_parent == Some(self.current_root) {
                return UiStateKind::SmallerObjectsExpanded;
            }
            if let Some(node) = tree.node(self.current_root) {
                if node.flags.is_hidden_space() {
                    return UiStateKind::HiddenSpaceView;
                }
                if node.flags.is_restricted() {
                    return UiStateKind::PermissionDeniedRestricted;
                }
                if node.flags.is_dir()
                    && node.allocated_bytes == 0
                    && tree.children(self.current_root).next().is_none()
                {
                    return UiStateKind::EmptyFolder;
                }
            }
            if tree.is_admin {
                return UiStateKind::DiskMapAdmin;
            }
            return UiStateKind::DiskMapNormal;
        }
        if !self.active_scans.is_empty() {
            return UiStateKind::Scanning;
        }
        UiStateKind::OverviewIdle
    }

    /// Refreshes the list of mounted volumes from `monitor`.
    pub fn refresh_volumes(&mut self, monitor: &dyn VolumeMonitor) {
        self.volumes = monitor.list_volumes();
    }

    /// Pins a folder to the Overview screen (no-op if already pinned).
    pub fn star_folder(&mut self, path: PathBuf) {
        if !self.starred_folders.contains(&path) {
            self.starred_folders.push(path);
        }
    }

    /// Removes a pinned folder from the Overview screen.
    pub fn unstar_folder(&mut self, path: &PathBuf) -> bool {
        let before = self.starred_folders.len();
        self.starred_folders.retain(|p| p != path);
        self.starred_folders.len() != before
    }

    /// Begins a new scan session (supports parallel scans) and returns its session ID.
    pub fn start_scan(
        &mut self,
        target_path: impl Into<PathBuf>,
        label: impl Into<String>,
        is_admin: bool,
        started_at_sec: f64,
        is_hdd_queued: bool,
    ) -> u64 {
        let id = self.next_scan_id;
        self.next_scan_id += 1;
        let session = ActiveScanSession::new(
            id,
            target_path,
            label,
            is_admin,
            started_at_sec,
            is_hdd_queued,
        );
        self.active_scans.push(session);
        self.last_error = None;
        self.clock.motion.start_scan();
        id
    }

    /// Handles a streaming event from the scanner or privileged helper.
    pub fn on_scan_event(&mut self, event: ScanStreamEvent) {
        match event {
            ScanStreamEvent::Started {
                request_id,
                root_path,
                is_admin,
            } => {
                if let Some(session) = self.active_scans.iter_mut().find(|s| s.id == request_id) {
                    session.target_path = root_path;
                    session.is_admin = is_admin;
                } else {
                    let label = root_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Volume")
                        .to_string();
                    self.active_scans.push(ActiveScanSession::new(
                        request_id, root_path, label, is_admin, 0.0, false,
                    ));
                }
                self.clock.motion.start_scan();
            }
            ScanStreamEvent::Progress {
                request_id,
                progress,
            } => {
                let rate = progress.files_per_sec as f32;
                if let Some(session) = self.active_scans.iter_mut().find(|s| s.id == request_id) {
                    session.progress = progress;
                }
                self.clock.motion.set_rolling_rate(rate);
            }
            ScanStreamEvent::AccessDenied { request_id, .. } => {
                if let Some(session) = self.active_scans.iter_mut().find(|s| s.id == request_id) {
                    session.progress.restricted_count =
                        session.progress.restricted_count.saturating_add(1);
                }
            }
            ScanStreamEvent::Completed { request_id, .. } => {
                self.active_scans.retain(|s| s.id != request_id);
                if self.active_scans.is_empty() {
                    self.clock.motion.stop_scan();
                }
                self.trigger_blossom_transition();
            }
            ScanStreamEvent::Error {
                request_id,
                message,
                ..
            } => {
                self.active_scans.retain(|s| s.id != request_id);
                if self.active_scans.is_empty() {
                    self.clock.motion.stop_scan();
                }
                self.last_error = Some(message.clone());
                self.set_toast(ToastMessage::error(message));
            }
            ScanStreamEvent::Cancelled { request_id } => {
                self.active_scans.retain(|s| s.id != request_id);
                if self.active_scans.is_empty() {
                    self.clock.motion.stop_scan();
                }
                self.set_toast(ToastMessage::info("Scan cancelled"));
            }
            ScanStreamEvent::BatchNodes { .. } => {
                // Node batches are ingested into the ScanTree builder before completion.
            }
        }
    }

    /// Installs a finished [`ScanTree`], resets navigation to its root, and triggers Blossom Unfurl.
    pub fn complete_scan_with_tree(&mut self, session_id: u64, tree: ScanTree) {
        self.active_scans.retain(|s| s.id != session_id);
        if self.active_scans.is_empty() {
            self.clock.motion.stop_scan();
        }
        self.collector.rebind(&tree);
        let totals = tree.owner_byte_totals();
        self.selected_owners.clear();
        self.owner_totals = totals;
        self.filtered_bytes = None;
        self.owner_indexing = false;
        self.tree = Some(tree);
        self.tree_revision = self.tree_revision.wrapping_add(1);
        self.current_root = NodeId::ROOT;
        self.history_back.clear();
        self.history_forward.clear();
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.preview = None;
        self.last_error = None;
        if self.toast.as_ref().is_some_and(|t| t.is_error) {
            self.toast = None;
        }
        self.trigger_blossom_transition();
    }

    /// Cancels an active scan session by ID. Returns `true` if the session existed.
    pub fn cancel_scan(&mut self, session_id: u64) -> bool {
        let before = self.active_scans.len();
        self.active_scans.retain(|s| s.id != session_id);
        if self.active_scans.is_empty() {
            self.clock.motion.stop_scan();
        }
        self.active_scans.len() != before
    }

    /// Drills down into `node_id` (if it is a valid non-removed directory) and triggers
    /// Fluid Polar Morph Zoom.
    pub fn drill_down(&mut self, node_id: NodeId, from_arc: Option<(f32, f32, f32, f32)>) -> bool {
        let Some(tree) = &self.tree else {
            return false;
        };
        let Some(node) = tree.node(node_id) else {
            return false;
        };
        if node.flags.is_removed() || node_id == self.current_root {
            return false;
        }
        if !(node.flags.is_dir() || node.flags.is_hidden_space() || node.flags.is_restricted()) {
            return false;
        }
        self.history_back.push(self.current_root);
        self.history_forward.clear();
        self.current_root = node_id;
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.blossom_active_flag = false;

        let (s, e, r0, r1) = from_arc.unwrap_or((0.0, std::f32::consts::FRAC_PI_2, 60.0, 110.0));
        self.clock.motion.trigger_zoom_morph(s, e, r0, r1);
        true
    }

    /// Steps up to the parent directory of `current_root`.
    pub fn step_up(&mut self) -> bool {
        let Some(parent) = self
            .tree
            .as_ref()
            .and_then(|t| t.node(self.current_root))
            .and_then(|n| n.parent)
        else {
            return false;
        };
        self.history_back.push(self.current_root);
        self.history_forward.clear();
        self.current_root = parent;
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.clock.motion.trigger_zoom_morph(
            -std::f32::consts::FRAC_PI_2,
            std::f32::consts::TAU - std::f32::consts::FRAC_PI_2,
            90.0,
            140.0,
        );
        true
    }

    /// Navigates backward in folder history.
    pub fn go_back(&mut self) -> bool {
        let Some(prev) = self.history_back.pop() else {
            return false;
        };
        self.history_forward.push(self.current_root);
        self.current_root = prev;
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.clock.motion.trigger_blossom();
        true
    }

    /// Navigates forward in folder history.
    pub fn go_forward(&mut self) -> bool {
        let Some(next) = self.history_forward.pop() else {
            return false;
        };
        self.history_back.push(self.current_root);
        self.current_root = next;
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.clock.motion.trigger_blossom();
        true
    }

    /// Jumps directly to a breadcrumb ancestor node.
    pub fn jump_to_breadcrumb(&mut self, node_id: NodeId) -> bool {
        let Some(tree) = &self.tree else {
            return false;
        };
        if tree.node(node_id).is_none() || node_id == self.current_root {
            return false;
        }
        self.history_back.push(self.current_root);
        self.history_forward.clear();
        self.current_root = node_id;
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.clock.motion.trigger_blossom();
        true
    }

    /// Returns to the Disks Overview screen, clearing the current map view.
    pub fn return_to_overview(&mut self) {
        self.collector.cancel_delete();
        self.tree = None;
        self.current_root = NodeId::ROOT;
        self.history_back.clear();
        self.history_forward.clear();
        self.hover_node(None);
        self.selected_node = None;
        self.smaller_objects_parent = None;
        self.preview = None;
        self.blossom_active_flag = false;
        self.last_error = None;
        self.selected_owners.clear();
        self.filtered_bytes = None;
        self.owner_totals.clear();
        self.owner_indexing = false;
    }

    /// Bulk-installs owner metadata on the active scan tree with no filter active (all shown).
    pub fn install_tree_owners(&mut self, owners: Vec<String>, node_owners: Vec<u16>) {
        if let Some(tree) = &mut self.tree {
            tree.set_owner_table(owners, node_owners);
            let totals = tree.owner_byte_totals();
            self.selected_owners.clear();
            self.owner_totals = totals;
            self.filtered_bytes = None;
            self.owner_indexing = false;
            self.tree_revision = self.tree_revision.wrapping_add(1);
        }
    }

    /// Returns `true` when one or more owners are explicitly selected to filter the view.
    #[must_use]
    pub fn is_owner_filter_active(&self) -> bool {
        self.filtered_bytes.is_some()
    }

    /// Toggles `owner_idx` in the active owner filter ("whatever is selected is shown").
    ///
    /// When no filter is active (all files shown), clicking an owner selects ONLY that owner.
    /// Clicking additional owners adds them to the displayed set. Unchecking the last selected
    /// owner restores the full unfiltered view rather than showing an empty `0 B` screen.
    pub fn toggle_owner(&mut self, owner_idx: u16) {
        if !self.selected_owners.remove(&owner_idx) {
            self.selected_owners.insert(owner_idx);
        }
        self.recompute_owner_filter();
    }

    /// Clears the owner filter and shows all discovered owners (restoring the full view).
    pub fn select_all_owners(&mut self) {
        self.selected_owners.clear();
        self.recompute_owner_filter();
    }

    /// Clears the active owner selection, restoring the full unfiltered view.
    pub fn clear_all_owners(&mut self) {
        self.selected_owners.clear();
        self.recompute_owner_filter();
    }

    /// Recomputes `filtered_bytes` after owner selection or tree mutation, keeping `current_root`,
    /// `selected_node`, and `hovered_node` aligned with visible filtered files.
    pub fn recompute_owner_filter(&mut self) {
        let Some(tree) = &self.tree else {
            self.filtered_bytes = None;
            return;
        };
        if self.owner_totals.is_empty() || self.selected_owners.is_empty() {
            self.filtered_bytes = None;
        } else {
            let fb = tree.compute_filtered_bytes(&self.selected_owners);
            let root_has_bytes = fb.get(NodeId::ROOT.index()).copied().unwrap_or(0) > 0;
            if root_has_bytes {
                // If currently drilled into a folder that contains 0 bytes for the chosen owner(s),
                // automatically step up to the nearest ancestor containing their files.
                let mut target_root = self.current_root;
                while fb.get(target_root.index()).copied().unwrap_or(0) == 0
                    && target_root != NodeId::ROOT
                {
                    target_root = tree
                        .node(target_root)
                        .and_then(|n| n.parent)
                        .unwrap_or(NodeId::ROOT);
                }
                if target_root != self.current_root {
                    self.current_root = target_root;
                    self.history_forward.clear();
                    self.smaller_objects_parent = None;
                }
            }
            if let Some(sel) = self.selected_node {
                if fb.get(sel.index()).copied().unwrap_or(0) == 0 {
                    self.selected_node = None;
                }
            }
            if let Some(hov) = self.hovered_node {
                if fb.get(hov.index()).copied().unwrap_or(0) == 0 {
                    self.hover_node(None);
                }
            }
            self.smaller_objects_parent = None;
            self.filtered_bytes = Some(fb);
        }
        self.tree_revision = self.tree_revision.wrapping_add(1);
    }

    /// Returns `true` when `node_id` has at least one visible child under the active filter.
    #[must_use]
    pub fn has_visible_children(&self, node_id: NodeId) -> bool {
        let Some(tree) = &self.tree else {
            return false;
        };
        let filtering = self.filtered_bytes.is_some();
        tree.children(node_id).any(|cid| {
            tree.node(cid).is_some_and(|n| !n.flags.is_removed())
                && (!filtering || self.effective_node_bytes(cid) > 0)
        })
    }

    /// Returns the effective displayed byte size for `id`, honoring the active owner filter.
    #[must_use]
    pub fn effective_node_bytes(&self, id: NodeId) -> u64 {
        if let Some(fb) = &self.filtered_bytes {
            fb.get(id.index()).copied().unwrap_or(0)
        } else {
            self.tree
                .as_ref()
                .and_then(|t| t.node(id))
                .map_or(0, |n| n.allocated_bytes)
        }
    }

    /// Updates hovered node state and drives Magnetic Hover / Lineage Spotlight.
    pub fn hover_node(&mut self, node_id: Option<NodeId>) {
        self.hovered_node = node_id;
        self.clock
            .motion
            .set_hovered_sector(node_id.map(|id| id.index()));
    }

    /// Hover temporarily takes priority over the selection pinned by a click.
    pub fn inspected_node(&self) -> NodeId {
        self.hovered_node
            .or(self.selected_node)
            .filter(|&id| {
                self.tree
                    .as_ref()
                    .and_then(|t| t.node(id))
                    .is_some_and(|n| !n.flags.is_removed())
            })
            .unwrap_or(self.current_root)
    }

    /// Updates the currently selected node in the Sidebar.
    pub fn select_node(&mut self, node_id: Option<NodeId>) {
        self.selected_node = node_id;
    }

    /// Expands the `…smaller objects…` list for `current_root`.
    pub fn expand_smaller_objects(&mut self) {
        if self.tree.is_some() {
            self.smaller_objects_parent = Some(self.current_root);
        }
    }

    /// Collapses the expanded `…smaller objects…` list.
    pub fn close_smaller_objects(&mut self) {
        self.smaller_objects_parent = None;
    }

    /// Attempts to stage `node_id` into the Collector, launching Gravitational Arc on
    /// acceptance or setting an error toast on rejection.
    pub fn stage_node_to_collector(
        &mut self,
        node_id: NodeId,
        policy: &dyn SystemPathsPolicy,
        arc_points: Option<(Point2, Point2, Point2)>,
    ) -> Result<(), CollectorRejectReason> {
        let Some(tree) = &self.tree else {
            return Err(CollectorRejectReason::NotFound);
        };
        match self.collector.stage(tree, node_id, policy) {
            Ok(_) => {
                if let Some((start, control, end)) = arc_points {
                    self.clock.motion.spawn_ghost_petal(
                        start,
                        control,
                        end,
                        Rgba8::rgb(255, 148, 51),
                    );
                }
                self.clock.motion.trigger_pill_bounce();
                self.clock
                    .motion
                    .set_rolling_bytes(self.collector.summary().total_allocated_bytes as f64);
                Ok(())
            }
            Err(reason) => {
                self.set_toast(ToastMessage::error(reason.description()));
                Err(reason)
            }
        }
    }

    /// Executes deletion of all currently staged Collector items via `deletion_service`.
    ///
    /// Re-verifies path policy inside `DeletionService`, subtracts removed subtrees from
    /// the in-memory `ScanTree`, triggers Post-Delete Collapse animations, bumps
    /// `tree_revision`, and reports partial failures cleanly.
    pub fn execute_staged_deletion(
        &mut self,
        mode: DeleteMode,
        policy: &dyn SystemPathsPolicy,
        trash: &dyn TrashProvider,
        deletion_service: &DeletionService,
    ) -> DeleteBatchReport {
        self.deleting_in_progress = true;
        let items = self.collector.staged_paths_with_sizes();
        let report = deletion_service.delete_paths(&items, mode, policy, trash);
        self.apply_delete_report(&report);
        report
    }

    /// Applies a completed [`DeleteBatchReport`] (from synchronous or asynchronous deletion)
    /// to the in-memory `ScanTree`, Collector, owner totals, collapse animations, and toast.
    pub fn apply_delete_report(&mut self, report: &DeleteBatchReport) {
        let mut entry_ids: Vec<(PathBuf, Option<NodeId>)> = self
            .collector
            .entries()
            .iter()
            .map(|e| (e.path.clone(), e.node_id))
            .collect();
        entry_ids.extend(self.collector.in_flight_entries());

        let mut tree_mutated = false;
        if let Some(tree) = &mut self.tree {
            for (idx, succeeded_path) in report.succeeded.iter().enumerate() {
                if let Some((_, Some(node_id))) =
                    entry_ids.iter().find(|(p, _)| p == succeeded_path)
                {
                    if *node_id != NodeId::ROOT {
                        let _ = tree.subtract_removed_subtree(*node_id);
                        self.clock
                            .motion
                            .spawn_collapse(*node_id, idx as f32 * 0.25, 0.45, 0);
                        tree_mutated = true;
                    }
                }
            }
            if tree_mutated && tree.volume_total_bytes > 0 && report.total_freed_bytes > 0 {
                tree.volume_used_bytes = tree
                    .volume_used_bytes
                    .saturating_sub(report.total_freed_bytes);
            }
        }

        if tree_mutated {
            if let Some(tree) = &self.tree {
                self.owner_totals = tree.owner_byte_totals();
                let valid_owners: BTreeSet<u16> =
                    self.owner_totals.iter().map(|(idx, _, _)| *idx).collect();
                self.selected_owners.retain(|idx| valid_owners.contains(idx));
            }
            self.recompute_owner_filter();
            if let Some(tree) = &self.tree {
                let present = |id: &NodeId| tree.node(*id).is_some_and(|n| !n.flags.is_removed());
                self.history_back.retain(present);
                self.history_forward.retain(present);
                self.selected_node = self.selected_node.filter(present);
                while !present(&self.current_root) {
                    self.current_root = tree
                        .node(self.current_root)
                        .and_then(|n| n.parent)
                        .unwrap_or(NodeId::ROOT);
                }
            }
            self.hover_node(None);
        }

        // Remove succeeded paths from Collector; retain failed paths for inspection/retry.
        for ok_path in &report.succeeded {
            self.collector.unstage_path(ok_path);
        }

        self.deleting_in_progress = false;
        self.post_delete_refresh_remaining_sec = if report.succeeded.is_empty() {
            0.0
        } else {
            0.35
        };

        if report.failed.is_empty() && !report.succeeded.is_empty() {
            let freed = format_size(report.total_freed_bytes, self.size_unit);
            self.set_toast(ToastMessage::info(format!("Freed {freed}")));
        } else if !report.failed.is_empty() {
            let freed = format_size(report.total_freed_bytes, self.size_unit);
            let msg = format!("Freed {freed} ({} item(s) failed)", report.failed.len());
            self.set_toast(ToastMessage::error(msg));
        }
    }

    /// Opens quick preview for `node_id` using `provider`.
    pub fn open_quick_preview(
        &mut self,
        node_id: NodeId,
        provider: &dyn PreviewProvider,
    ) -> Result<(), String> {
        let Some(tree) = &self.tree else {
            return Err("No active scan tree".to_string());
        };
        let path = tree.full_path(node_id);
        match provider.load_preview(&path) {
            Ok(content) => {
                self.preview = Some(content);
                self.selected_node = Some(node_id);
                Ok(())
            }
            Err(err) => {
                self.set_toast(ToastMessage::error(err.clone()));
                Err(err)
            }
        }
    }

    /// Closes the quick preview popover.
    pub fn close_quick_preview(&mut self) {
        self.preview = None;
    }

    /// Clears the active error banner.
    pub fn clear_error(&mut self) {
        self.last_error = None;
    }

    /// Displays a transient toast notification and notifies the animation clock.
    pub fn set_toast(&mut self, toast: ToastMessage) {
        self.clock.sync_toast(Some(toast.remaining_sec));
        self.toast = Some(toast);
    }

    /// Applies a semantic [`ShortcutAction`] to the state machine.
    pub fn apply_shortcut(&mut self, action: ShortcutAction) -> ShortcutEffect {
        match action {
            ShortcutAction::DrillDown => {
                if let Some(id) = self.selected_node {
                    if self.drill_down(id, None) {
                        return ShortcutEffect::Handled;
                    }
                }
                ShortcutEffect::None
            }
            ShortcutAction::StepUp => {
                if self.step_up() {
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::HistoryBack => {
                if self.go_back() {
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::HistoryForward => {
                if self.go_forward() {
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::SidebarPrev => self.move_selection(-1),
            ShortcutAction::SidebarNext => self.move_selection(1),
            ShortcutAction::SidebarPageUp => self.move_selection(-10),
            ShortcutAction::SidebarPageDown => self.move_selection(10),
            ShortcutAction::SidebarHome => self.select_edge(true),
            ShortcutAction::SidebarEnd => self.select_edge(false),
            ShortcutAction::ToggleQuickPreview => {
                if self.preview.is_some() {
                    self.close_quick_preview();
                    ShortcutEffect::Handled
                } else if self.selected_node.is_some() {
                    ShortcutEffect::NeedsQuickPreview
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::RevealInFileManager => ShortcutEffect::NeedsReveal,
            ShortcutAction::ToggleCollector => {
                self.collector.toggle_expanded();
                ShortcutEffect::Handled
            }
            ShortcutAction::StageSelected => {
                if self.selected_node.is_some() {
                    ShortcutEffect::NeedsStageSelected
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::TriggerDelete => {
                if self.collector.start_delete_countdown() {
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::CancelAction => {
                if self.collector.cancel_delete() {
                    self.set_toast(ToastMessage::info("Deletion cancelled"));
                    ShortcutEffect::Handled
                } else if self.preview.is_some() {
                    self.close_quick_preview();
                    ShortcutEffect::Handled
                } else if self.smaller_objects_parent.is_some() {
                    self.close_smaller_objects();
                    ShortcutEffect::Handled
                } else if self.collector.last_rejected_reason().is_some() {
                    self.collector.clear_rejected_reason();
                    ShortcutEffect::Handled
                } else {
                    ShortcutEffect::None
                }
            }
            ShortcutAction::RescanCurrent => ShortcutEffect::NeedsRescanCurrent,
            ShortcutAction::RescanAll => ShortcutEffect::NeedsRescanAll,
            ShortcutAction::ReturnToOverview => {
                self.return_to_overview();
                ShortcutEffect::Handled
            }
            ShortcutAction::ToggleAltPurgeable => {
                self.alt_purgeable_held = !self.alt_purgeable_held;
                ShortcutEffect::Handled
            }
        }
    }

    /// Advances the animation clock, countdown timer, toast timer, and post-delete state.
    ///
    /// Returns `(repaint_schedule, should_execute_delete)`. When `should_execute_delete`
    /// is `true`, the host must invoke [`AppState::execute_staged_deletion`].
    pub fn tick(&mut self, dt_sec: f32) -> RepaintSchedule {
        let _countdown_fired = self.collector.tick_countdown(dt_sec);

        if self.post_delete_refresh_remaining_sec > 0.0 && dt_sec.is_finite() && dt_sec > 0.0 {
            self.post_delete_refresh_remaining_sec =
                (self.post_delete_refresh_remaining_sec - dt_sec).max(0.0);
        }

        if let Some(toast) = &mut self.toast {
            if toast.tick(dt_sec) {
                self.toast = None;
                self.clock.sync_toast(None);
            } else {
                self.clock.sync_toast(Some(toast.remaining_sec));
            }
        } else {
            self.clock.sync_toast(None);
        }

        let has_scan = !self.active_scans.is_empty();
        let has_countdown = self.collector.is_countdown_active();
        let schedule = self.clock.tick(dt_sec, has_scan, has_countdown);

        if self.blossom_active_flag && !self.clock.motion.is_animating() {
            self.blossom_active_flag = false;
        }

        if self.post_delete_refresh_remaining_sec > 0.0 {
            schedule.merge(RepaintSchedule::AfterMs(33))
        } else {
            schedule
        }
    }

    /// Returns clickable pill-breadcrumb segments from tree root to `current_root`.
    #[must_use]
    pub fn breadcrumbs(&self) -> Vec<BreadcrumbSegment> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let mut chain = Vec::new();
        let mut cursor = Some(self.current_root);
        while let Some(id) = cursor {
            let Some(node) = tree.node(id) else {
                break;
            };
            chain.push(BreadcrumbSegment {
                node_id: id,
                label: tree.name(id).to_string(),
                bytes: self.effective_node_bytes(id),
            });
            cursor = node.parent;
        }
        chain.reverse();
        chain
    }

    /// Returns the sorted Sidebar rows for `current_root`, consolidating tiny trailing
    /// entries into `…smaller objects…` unless expanded.
    #[must_use]
    pub fn sidebar_items(&self) -> Vec<SidebarItem> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let filtering = self.filtered_bytes.is_some();
        let root_bytes = self.effective_node_bytes(self.current_root);
        let mut children: Vec<NodeId> = tree.children(self.current_root).collect();
        if filtering {
            children.retain(|&id| self.effective_node_bytes(id) > 0);
        }
        children.sort_by(|&a, &b| {
            self.effective_node_bytes(b)
                .cmp(&self.effective_node_bytes(a))
                .then_with(|| tree.name(a).cmp(tree.name(b)))
        });
        let expanded_small = self.smaller_objects_parent == Some(self.current_root);

        let mut items = Vec::with_capacity(children.len());
        let mut small_alloc = 0u64;
        let mut small_logical = 0u64;
        let mut small_count = 0usize;
        let mut deferred_small = Vec::new();

        for id in children {
            let Some(node) = tree.node(id) else {
                continue;
            };
            let alloc_bytes = self.effective_node_bytes(id);
            let fraction = if root_bytes > 0 {
                (alloc_bytes as f64 / root_bytes as f64) as f32
            } else {
                0.0
            };
            let row = SidebarItem {
                node_id: Some(id),
                name: tree.name(id).to_string(),
                allocated_bytes: alloc_bytes,
                logical_bytes: if filtering {
                    alloc_bytes
                } else {
                    node.logical_bytes
                },
                fraction_of_root: fraction,
                flags: node.flags,
                marker: SidebarMarker::from_flags(node.flags),
                is_smaller_group: false,
                smaller_count: 0,
                is_staged: self.collector.contains_node(id),
                is_hovered: self.hovered_node == Some(id),
                is_selected: self.selected_node == Some(id),
            };

            let is_tiny = !expanded_small
                && !node.flags.is_hidden_space()
                && !node.flags.is_restricted()
                && root_bytes > 0
                && f64::from(fraction) < SIDEBAR_SMALLER_RATIO;
            if is_tiny {
                small_alloc = small_alloc.saturating_add(alloc_bytes);
                small_logical = small_logical.saturating_add(row.logical_bytes);
                small_count += 1;
                deferred_small.push(row);
            } else {
                items.push(row);
            }
        }

        if small_count >= SIDEBAR_SMALLER_MIN_COUNT {
            let frac = if root_bytes > 0 {
                (small_alloc as f64 / root_bytes as f64) as f32
            } else {
                0.0
            };
            items.push(SidebarItem {
                node_id: None,
                name: "…smaller objects…".to_string(),
                allocated_bytes: small_alloc,
                logical_bytes: small_logical,
                fraction_of_root: frac,
                flags: NodeFlags::NONE,
                marker: SidebarMarker::SmallerObjectsGroup,
                is_smaller_group: true,
                smaller_count: small_count,
                is_staged: false,
                is_hovered: false,
                is_selected: false,
            });
        } else {
            items.extend(deferred_small);
        }

        items
    }

    fn trigger_blossom_transition(&mut self) {
        self.clock.motion.trigger_blossom();
        self.blossom_active_flag = self.clock.preset() != MotionPreset::Reduced;
    }

    fn move_selection(&mut self, delta: isize) -> ShortcutEffect {
        let Some(tree) = &self.tree else {
            return ShortcutEffect::None;
        };
        let children = tree.sorted_children(self.current_root);
        if children.is_empty() {
            return ShortcutEffect::None;
        }
        let next_idx = match self
            .selected_node
            .and_then(|sel| children.iter().position(|&id| id == sel))
        {
            Some(idx) => {
                let target = (idx as isize + delta).clamp(0, (children.len() - 1) as isize);
                target as usize
            }
            None => 0,
        };
        self.selected_node = Some(children[next_idx]);
        ShortcutEffect::Handled
    }

    fn select_edge(&mut self, first: bool) -> ShortcutEffect {
        let Some(tree) = &self.tree else {
            return ShortcutEffect::None;
        };
        let children = tree.sorted_children(self.current_root);
        let picked = if first {
            children.first().copied()
        } else {
            children.last().copied()
        };
        if let Some(id) = picked {
            self.selected_node = Some(id);
            ShortcutEffect::Handled
        } else {
            ShortcutEffect::None
        }
    }
}


