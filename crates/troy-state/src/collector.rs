//! Collector staging state, ancestor/descendant deduplication, path safety checks,
//! and the 5-second Orbital Fuse deletion countdown timer.

use std::path::{Component, Path, PathBuf};

use troy_model::{CollectorEntry, CollectorRejectReason, CollectorSummary, NodeId, ScanTree};
use troy_platform::SystemPathsPolicy;

/// Duration of the cancellable Orbital Fuse countdown before deletion executes.
pub const DELETE_COUNTDOWN_SECS: f32 = 5.0;

/// State of the Collector staging dock and its deletion countdown.
#[derive(Debug, Clone, Default)]
pub struct CollectorState {
    entries: Vec<CollectorEntry>,
    expanded: bool,
    countdown_remaining_sec: Option<f32>,
    last_rejected_reason: Option<CollectorRejectReason>,
    delete_cancelled_flash: bool,
}

impl CollectorState {
    /// Creates an empty, collapsed Collector.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the currently staged entries.
    #[must_use]
    pub fn entries(&self) -> &[CollectorEntry] {
        &self.entries
    }

    /// Returns `true` if no entries are staged.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` if the Collector drawer is expanded.
    #[must_use]
    pub const fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// Toggles the expanded/collapsed state of the Collector drawer.
    pub fn toggle_expanded(&mut self) {
        self.expanded = !self.expanded;
    }

    /// Explicitly sets the expanded state of the Collector drawer.
    pub fn set_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
    }

    /// Returns the remaining countdown seconds when Orbital Fuse is active.
    #[must_use]
    pub const fn countdown_remaining_sec(&self) -> Option<f32> {
        self.countdown_remaining_sec
    }

    /// Returns `true` while the 5-second deletion countdown is running.
    #[must_use]
    pub const fn is_countdown_active(&self) -> bool {
        self.countdown_remaining_sec.is_some()
    }

    /// Returns the countdown progress in `[0.0, 1.0]` (`0.0` at start, `1.0` when expired).
    #[must_use]
    pub fn countdown_progress(&self) -> f32 {
        match self.countdown_remaining_sec {
            Some(rem) => (1.0 - rem / DELETE_COUNTDOWN_SECS).clamp(0.0, 1.0),
            None => 0.0,
        }
    }

    /// Returns the most recent rejection reason, if any.
    #[must_use]
    pub const fn last_rejected_reason(&self) -> Option<CollectorRejectReason> {
        self.last_rejected_reason
    }

    /// Clears the last rejection indicator.
    pub fn clear_rejected_reason(&mut self) {
        self.last_rejected_reason = None;
    }

    /// Returns `true` immediately after a countdown was cancelled by the user.
    #[must_use]
    pub const fn delete_cancelled_flash(&self) -> bool {
        self.delete_cancelled_flash
    }

    /// Clears the `DeleteCancelled` UI flash flag.
    pub fn clear_delete_cancelled_flash(&mut self) {
        self.delete_cancelled_flash = false;
    }

    /// Computes aggregate item count, directory/file counts, and byte totals.
    #[must_use]
    pub fn summary(&self) -> CollectorSummary {
        CollectorSummary::from_entries(&self.entries)
    }

    /// Checks whether a node ID is currently staged.
    #[must_use]
    pub fn contains_node(&self, node_id: NodeId) -> bool {
        self.entries.iter().any(|e| e.node_id == Some(node_id))
    }

    /// Return the staged item responsible for this node, including a queued parent.
    #[must_use]
    pub fn covering_node(&self, tree: &ScanTree, mut id: NodeId) -> Option<NodeId> {
        if self.is_empty() {
            return None;
        }
        loop {
            if self.contains_node(id) {
                return Some(id);
            }
            id = tree.node(id)?.parent?;
        }
    }

    /// IDs are local to a scan. Retain only matching paths and refresh their sizes.
    pub(crate) fn rebind(&mut self, tree: &ScanTree) {
        self.cancel_delete();
        self.last_rejected_reason = None;
        self.entries.retain_mut(|entry| {
            let Ok(relative) = entry.path.strip_prefix(&tree.root_path) else {
                return false;
            };
            let mut id = NodeId::ROOT;
            for part in relative {
                let Some(child) = tree.children(id).find(|&child| part == tree.name(child)) else {
                    return false;
                };
                id = child;
            }
            let Some(node) = tree.node(id) else {
                return false;
            };
            if id == NodeId::ROOT
                || node.flags.is_dir() != entry.is_dir
                || node.flags.is_hidden_space()
                || node.flags.is_hardlink_secondary()
                || node.flags.is_protected()
                || node.flags.is_removed()
            {
                return false;
            }
            entry.node_id = Some(id);
            entry.flags = node.flags;
            entry.allocated_bytes = node.allocated_bytes;
            entry.logical_bytes = node.logical_bytes;
            true
        });
        if self.is_empty() {
            self.expanded = false;
        }
    }

    /// Checks whether a filesystem path is currently staged.
    #[must_use]
    pub fn contains_path(&self, path: &Path) -> bool {
        self.entries.iter().any(|e| e.path == path)
    }

    /// Stages a node from `tree` into the Collector after validating safety rules.
    ///
    /// - Rejects missing/removed nodes (`NotFound`).
    /// - Rejects `HIDDEN_SPACE` virtual nodes (`HiddenSpaceVirtual`).
    /// - Rejects `HARDLINK_SECONDARY` nodes (`SecondaryHardLink`).
    /// - Rejects protected paths reported by `policy` or `NodeFlags::PROTECTED` (`ProtectedSystemPath`).
    /// - Rejects duplicates and descendants of an already staged ancestor (`AlreadyCoveredByAncestor`).
    /// - Automatically absorbs (deduplicates) already staged descendants when staging their ancestor.
    pub fn stage(
        &mut self,
        tree: &ScanTree,
        node_id: NodeId,
        policy: &dyn SystemPathsPolicy,
    ) -> Result<&CollectorEntry, CollectorRejectReason> {
        let Some(node) = tree.node(node_id) else {
            self.last_rejected_reason = Some(CollectorRejectReason::NotFound);
            return Err(CollectorRejectReason::NotFound);
        };
        if node.flags.is_removed() {
            self.last_rejected_reason = Some(CollectorRejectReason::NotFound);
            return Err(CollectorRejectReason::NotFound);
        }
        if node.flags.is_hidden_space() {
            self.last_rejected_reason = Some(CollectorRejectReason::HiddenSpaceVirtual);
            return Err(CollectorRejectReason::HiddenSpaceVirtual);
        }
        if node.flags.is_hardlink_secondary() {
            self.last_rejected_reason = Some(CollectorRejectReason::SecondaryHardLink);
            return Err(CollectorRejectReason::SecondaryHardLink);
        }
        if node.flags.is_protected() {
            self.last_rejected_reason = Some(CollectorRejectReason::ProtectedSystemPath);
            return Err(CollectorRejectReason::ProtectedSystemPath);
        }

        let path = tree.full_path(node_id);
        if let Err(reason) = policy.check(&path) {
            self.last_rejected_reason = Some(reason);
            return Err(reason);
        }

        // Reject duplicate or descendant of any already staged entry.
        if self.entries.iter().any(|existing| {
            existing.node_id == Some(node_id) || is_same_or_descendant(&path, &existing.path)
        }) {
            self.last_rejected_reason = Some(CollectorRejectReason::AlreadyCoveredByAncestor);
            return Err(CollectorRejectReason::AlreadyCoveredByAncestor);
        }

        // Absorb already staged descendants when adding an ancestor folder.
        if node.flags.is_dir() {
            self.entries
                .retain(|existing| !is_strict_descendant(&existing.path, &path));
        }

        let entry = CollectorEntry {
            node_id: Some(node_id),
            path,
            name: tree.name(node_id).to_string(),
            allocated_bytes: node.allocated_bytes,
            logical_bytes: node.logical_bytes,
            is_dir: node.flags.is_dir(),
            flags: node.flags,
        };

        self.last_rejected_reason = None;
        self.delete_cancelled_flash = false;
        self.entries.push(entry);
        Ok(self.entries.last().expect("just pushed"))
    }

    /// Explicitly records rejection when the user attempts to drag the whole
    /// `…smaller objects…` virtual group into the Collector.
    pub fn reject_smaller_objects_group(&mut self) -> CollectorRejectReason {
        self.last_rejected_reason = Some(CollectorRejectReason::SmallerObjectsGroup);
        CollectorRejectReason::SmallerObjectsGroup
    }

    /// Removes the entry matching `node_id`. Returns `true` if an item was removed.
    pub fn unstage(&mut self, node_id: NodeId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.node_id != Some(node_id));
        let changed = self.entries.len() != before;
        if changed {
            self.last_rejected_reason = None;
        }
        if self.entries.is_empty() {
            self.countdown_remaining_sec = None;
            self.expanded = false;
        }
        changed
    }

    /// Removes the entry matching `path`. Returns `true` if an item was removed.
    pub fn unstage_path(&mut self, path: &Path) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.path != path);
        let changed = self.entries.len() != before;
        if self.entries.is_empty() {
            self.countdown_remaining_sec = None;
            self.expanded = false;
        }
        changed
    }

    /// Clears all staged items and cancels any active countdown.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.expanded = false;
        self.countdown_remaining_sec = None;
        self.last_rejected_reason = None;
        self.delete_cancelled_flash = false;
    }

    /// Starts the 5-second Orbital Fuse countdown.
    ///
    /// Guards against double-triggering: returns `false` if the Collector is empty
    /// or if a countdown is already running.
    pub fn start_delete_countdown(&mut self) -> bool {
        if self.entries.is_empty() || self.countdown_remaining_sec.is_some() {
            return false;
        }
        self.delete_cancelled_flash = false;
        self.last_rejected_reason = None;
        self.countdown_remaining_sec = Some(DELETE_COUNTDOWN_SECS);
        true
    }

    /// Cancels an active Orbital Fuse countdown without touching staged entries.
    ///
    /// Returns `true` if a countdown was active and cancelled.
    pub fn cancel_delete(&mut self) -> bool {
        if self.countdown_remaining_sec.take().is_some() {
            self.delete_cancelled_flash = true;
            true
        } else {
            false
        }
    }

    /// Advances the countdown timer by `dt_sec`.
    ///
    /// Returns `true` exactly once when the timer reaches `0.0` and real deletion
    /// should begin.
    pub fn tick_countdown(&mut self, dt_sec: f32) -> bool {
        let Some(rem) = self.countdown_remaining_sec.as_mut() else {
            return false;
        };
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return false;
        }
        *rem = (*rem - dt_sec).max(0.0);
        if *rem <= 0.0 {
            self.countdown_remaining_sec = None;
            return true;
        }
        false
    }

    /// Extracts all `(path, allocated_bytes)` pairs staged for deletion.
    #[must_use]
    pub fn staged_paths_with_sizes(&self) -> Vec<(PathBuf, u64)> {
        self.entries
            .iter()
            .map(|e| (e.path.clone(), e.allocated_bytes))
            .collect()
    }
}

/// Returns `true` if `candidate` equals `ancestor` or lies beneath it by path components.
fn is_same_or_descendant(candidate: &Path, ancestor: &Path) -> bool {
    let mut anc_comps = ancestor.components();
    let mut cand_comps = candidate.components();
    loop {
        match (anc_comps.next(), cand_comps.next()) {
            (None, _) => return true,
            (Some(a), Some(c)) if components_eq(a, c) => continue,
            _ => return false,
        }
    }
}

/// Returns `true` if `candidate` is strictly beneath `ancestor`.
fn is_strict_descendant(candidate: &Path, ancestor: &Path) -> bool {
    let mut anc_comps = ancestor.components();
    let mut cand_comps = candidate.components();
    loop {
        match (anc_comps.next(), cand_comps.next()) {
            (None, Some(_)) => return true,
            (None, None) => return false,
            (Some(a), Some(c)) if components_eq(a, c) => continue,
            _ => return false,
        }
    }
}

fn components_eq(a: Component<'_>, b: Component<'_>) -> bool {
    #[cfg(windows)]
    {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}


