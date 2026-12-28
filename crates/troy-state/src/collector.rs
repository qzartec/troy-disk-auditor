use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use troy_model::path_norm::strip_windows_verbatim_prefix;
use troy_model::{
    CollectorEntry, CollectorRejectReason, CollectorSummary, NodeId, RichError, ScanTree,
};
use troy_platform::SystemPathsPolicy;

pub const DELETE_COUNTDOWN_SECS: f32 = 10.0;
pub const DELETE_CANCELLED_FLASH_SECS: f32 = 2.0;
const COUNTDOWN_DT_CLAMP_SECS: f32 = 0.1;
const COUNTDOWN_SLEEP_SPIKE_SECS: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CollectorSortColumn {
    FullPath,
    Created,
    Modified,
    #[default]
    Size,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedEntryReason {
    pub message: String,
    pub rich_error: Option<RichError>,
}

impl FailedEntryReason {
    #[must_use]
    pub fn new(message: impl Into<String>, rich_error: Option<RichError>) -> Self {
        Self {
            message: message.into(),
            rich_error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlightBatch {
    pub task_id: u64,
    pub tree_generation_id: Option<u64>,
    pub entries: Vec<CollectorEntry>,
    pub canonical_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct CollectorState {
    entries: Vec<CollectorEntry>,
    staged_ids: HashSet<NodeId>,
    in_flight: Vec<InFlightBatch>,
    in_flight_ids: HashSet<NodeId>,
    in_flight_ancestor_ids: HashSet<NodeId>,
    failed_reasons: HashMap<PathBuf, FailedEntryReason>,
    revision: u64,
    expanded: bool,
    countdown_remaining_sec: Option<f32>,
    last_rejected_reason: Option<CollectorRejectReason>,
    delete_cancelled_remaining_sec: f32,
    pub search_query: String,
    pub sort_column: CollectorSortColumn,
    pub sort_ascending: bool,
}

impl CollectorState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn toggle_sort(&mut self, column: CollectorSortColumn) {
        if self.sort_column == column {
            self.sort_ascending = !self.sort_ascending;
        } else {
            self.sort_column = column;
            self.sort_ascending = matches!(column, CollectorSortColumn::FullPath);
        }
    }

    #[must_use]
    pub fn filtered_sorted_entries(&self) -> Vec<&CollectorEntry> {
        let query = self.search_query.trim().to_lowercase();
        let mut list: Vec<&CollectorEntry> = self
            .entries
            .iter()
            .filter(|e| {
                if query.is_empty() {
                    return true;
                }
                e.path.to_string_lossy().to_lowercase().contains(&query)
                    || e.name.to_lowercase().contains(&query)
            })
            .collect();

        list.sort_by(|a, b| {
            let ord = match self.sort_column {
                CollectorSortColumn::FullPath => a
                    .path
                    .to_string_lossy()
                    .to_lowercase()
                    .cmp(&b.path.to_string_lossy().to_lowercase()),
                CollectorSortColumn::Created => a.created_unix_secs.cmp(&b.created_unix_secs),
                CollectorSortColumn::Modified => a.modified_unix_secs.cmp(&b.modified_unix_secs),
                CollectorSortColumn::Size => a.allocated_bytes.cmp(&b.allocated_bytes),
            };
            let ord = if self.sort_ascending {
                ord
            } else {
                ord.reverse()
            };
            ord.then_with(|| a.path.cmp(&b.path))
        });

        list
    }

    #[must_use]
    pub fn entries(&self) -> &[CollectorEntry] {
        &self.entries
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub const fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn toggle_expanded(&mut self) {
        self.expanded = !self.expanded;
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
    }

    #[must_use]
    pub const fn countdown_remaining_sec(&self) -> Option<f32> {
        self.countdown_remaining_sec
    }

    #[must_use]
    pub const fn is_countdown_active(&self) -> bool {
        self.countdown_remaining_sec.is_some()
    }

    #[must_use]
    pub fn countdown_progress(&self) -> f32 {
        match self.countdown_remaining_sec {
            Some(rem) => (1.0 - rem / DELETE_COUNTDOWN_SECS).clamp(0.0, 1.0),
            None => 0.0,
        }
    }

    #[must_use]
    pub const fn last_rejected_reason(&self) -> Option<CollectorRejectReason> {
        self.last_rejected_reason
    }

    pub fn clear_rejected_reason(&mut self) {
        self.last_rejected_reason = None;
    }

    #[must_use]
    pub fn delete_cancelled_flash(&self) -> bool {
        self.delete_cancelled_remaining_sec > 0.0
    }

    #[must_use]
    pub const fn delete_cancelled_remaining_sec(&self) -> f32 {
        self.delete_cancelled_remaining_sec
    }

    pub fn clear_delete_cancelled_flash(&mut self) {
        self.delete_cancelled_remaining_sec = 0.0;
    }

    pub fn tick_delete_cancelled_flash(&mut self, dt_sec: f32) -> bool {
        if self.delete_cancelled_remaining_sec <= 0.0 || !dt_sec.is_finite() || dt_sec <= 0.0 {
            return false;
        }
        let clamped = dt_sec.min(COUNTDOWN_DT_CLAMP_SECS);
        self.delete_cancelled_remaining_sec =
            (self.delete_cancelled_remaining_sec - clamped).max(0.0);
        self.delete_cancelled_remaining_sec <= 0.0
    }

    #[must_use]
    pub fn summary(&self) -> CollectorSummary {
        CollectorSummary::from_entries(&self.entries)
    }

    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn contains_node(&self, node_id: NodeId) -> bool {
        self.staged_ids.contains(&node_id)
    }

    #[must_use]
    pub fn covering_node(&self, tree: &ScanTree, mut id: NodeId) -> Option<NodeId> {
        if self.staged_ids.is_empty() {
            return None;
        }
        loop {
            if self.staged_ids.contains(&id) {
                return Some(id);
            }
            id = tree.node(id)?.parent?;
        }
    }

    #[must_use]
    pub fn entry_failure_reason(&self, path: &Path) -> Option<&FailedEntryReason> {
        self.failed_reasons.get(path)
    }

    #[must_use]
    pub fn failed_entry_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| self.failed_reasons.contains_key(&e.path))
            .count()
    }

    pub fn record_entry_failure(
        &mut self,
        path: PathBuf,
        message: impl Into<String>,
        rich_error: Option<RichError>,
    ) {
        self.failed_reasons
            .insert(path, FailedEntryReason::new(message, rich_error));
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn clear_failure_reasons(&mut self) {
        if !self.failed_reasons.is_empty() {
            self.failed_reasons.clear();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn retain_only_failed_entries(&mut self) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|e| self.failed_reasons.contains_key(&e.path));
        if self.entries.len() != before {
            self.rebuild_staged_ids();
        }
        if self.entries.is_empty() {
            self.expanded = false;
            self.countdown_remaining_sec = None;
        }
        self.entries.len()
    }

    pub fn update_entry_timestamps(
        &mut self,
        path: &Path,
        created_unix_secs: Option<i64>,
        modified_unix_secs: Option<i64>,
    ) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.path == path) {
            entry.created_unix_secs = created_unix_secs;
            entry.modified_unix_secs = modified_unix_secs;
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    fn rebuild_staged_ids(&mut self) {
        self.staged_ids.clear();
        for e in &self.entries {
            if let Some(id) = e.node_id {
                self.staged_ids.insert(id);
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    fn rebuild_in_flight_ids(&mut self, tree: Option<&ScanTree>) {
        self.in_flight_ids.clear();
        self.in_flight_ancestor_ids.clear();
        for batch in &self.in_flight {
            for entry in &batch.entries {
                if let Some(id) = entry.node_id {
                    self.in_flight_ids.insert(id);
                    if let Some(tree) = tree {
                        let mut cur = tree.node(id).and_then(|n| n.parent);
                        let mut steps = 0usize;
                        while let Some(anc) = cur {
                            if steps >= tree.len() {
                                break;
                            }
                            steps += 1;
                            self.in_flight_ancestor_ids.insert(anc);
                            cur = tree.node(anc).and_then(|n| n.parent);
                        }
                    }
                }
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn sync_in_flight_ancestors(&mut self, tree: &ScanTree) {
        self.rebuild_in_flight_ids(Some(tree));
    }

    pub fn lock_entries_for_task(&mut self, task_id: u64) {
        self.lock_entries_internal(task_id, None);
    }

    pub fn lock_entries_for_task_in_tree(&mut self, task_id: u64, tree: &ScanTree) {
        self.lock_entries_internal(task_id, Some(tree));
    }

    fn lock_entries_internal(&mut self, task_id: u64, tree: Option<&ScanTree>) {
        if self.entries.is_empty() {
            return;
        }
        let entries: Vec<CollectorEntry> = std::mem::take(&mut self.entries);
        let canonical_paths: Vec<PathBuf> = entries
            .iter()
            .map(|e| canonical_lock_path(&e.path, tree.is_some_and(ScanTree::uses_posix_separators)))
            .collect();
        self.staged_ids.clear();
        self.in_flight.push(InFlightBatch {
            task_id,
            tree_generation_id: tree.map(ScanTree::generation_id),
            entries,
            canonical_paths,
        });
        self.rebuild_in_flight_ids(tree);
        self.expanded = false;
        self.countdown_remaining_sec = None;
        self.last_rejected_reason = None;
        self.delete_cancelled_remaining_sec = 0.0;
    }

    pub fn lock_specific_paths_for_task(
        &mut self,
        task_id: u64,
        tree: Option<&ScanTree>,
        mut entries: Vec<CollectorEntry>,
    ) {
        if entries.is_empty() {
            return;
        }
        let posix = tree.is_some_and(ScanTree::uses_posix_separators);
        if let Some(tree) = tree {
            for entry in &mut entries {
                if entry.node_id.is_none() {
                    entry.node_id = resolve_node_in_tree(tree, &entry.path);
                }
            }
        }
        let canonical_paths: Vec<PathBuf> = entries
            .iter()
            .map(|e| canonical_lock_path(&e.path, posix))
            .collect();
        let before = self.entries.len();
        self.entries.retain(|staged| {
            !entries
                .iter()
                .any(|locked| paths_equal_with_style(&staged.path, &locked.path, posix))
        });
        if self.entries.len() != before {
            self.rebuild_staged_ids();
        }
        self.in_flight.push(InFlightBatch {
            task_id,
            tree_generation_id: tree.map(ScanTree::generation_id),
            entries,
            canonical_paths,
        });
        self.rebuild_in_flight_ids(tree);
    }

    pub fn release_in_flight_task(
        &mut self,
        task_id: u64,
        succeeded_paths: &[PathBuf],
        failed_items: &[(PathBuf, String, Option<RichError>)],
        tree: Option<&ScanTree>,
    ) -> usize {
        let Some(pos) = self.in_flight.iter().position(|b| b.task_id == task_id) else {
            return 0;
        };
        let batch = self.in_flight.remove(pos);
        let posix = tree.is_some_and(ScanTree::uses_posix_separators);
        let mut returned = 0usize;

        for mut entry in batch.entries {
            let is_succeeded = succeeded_paths
                .iter()
                .any(|p| paths_equal_with_style(&entry.path, p, posix));
            if is_succeeded {
                self.failed_reasons.remove(&entry.path);
                continue;
            }
            if let Some((_, msg, rich)) = failed_items
                .iter()
                .find(|(p, _, _)| paths_equal_with_style(&entry.path, p, posix))
            {
                self.failed_reasons.insert(
                    entry.path.clone(),
                    FailedEntryReason::new(msg.clone(), rich.clone()),
                );
            }
            if let Some(tree) = tree {
                entry.node_id = resolve_node_in_tree(tree, &entry.path);
                if let Some(id) = entry.node_id {
                    if let Some(node) = tree.node(id) {
                        entry.flags = node.flags;
                        entry.allocated_bytes = node.allocated_bytes;
                        entry.logical_bytes = node.logical_bytes;
                    }
                }
            }
            let already_staged = self
                .entries
                .iter()
                .any(|e| paths_equal_with_style(&e.path, &entry.path, posix));
            if !already_staged {
                self.entries.push(entry);
                returned += 1;
            }
        }

        self.rebuild_staged_ids();
        self.rebuild_in_flight_ids(tree);
        returned
    }

    pub fn cancel_in_flight_task(&mut self, task_id: u64, tree: Option<&ScanTree>) -> usize {
        self.release_in_flight_task(task_id, &[], &[], tree)
    }

    pub fn retain_in_flight_tasks(&mut self, active_task_ids: &[u64]) {
        let before = self.in_flight.len();
        self.in_flight
            .retain(|batch| active_task_ids.contains(&batch.task_id));
        if self.in_flight.len() != before {
            self.rebuild_in_flight_ids(None);
        }
    }

    pub fn retain_in_flight_tasks_returning_cancelled(
        &mut self,
        active_task_ids: &[u64],
        tree: Option<&ScanTree>,
    ) -> usize {
        let finished_ids: Vec<u64> = self
            .in_flight
            .iter()
            .filter(|b| !active_task_ids.contains(&b.task_id))
            .map(|b| b.task_id)
            .collect();
        let mut returned = 0usize;
        for id in finished_ids {
            returned += self.cancel_in_flight_task(id, tree);
        }
        returned
    }

    #[must_use]
    pub fn in_flight_batches(&self) -> &[InFlightBatch] {
        &self.in_flight
    }

    #[must_use]
    pub fn in_flight_task_generation(&self, task_id: u64) -> Option<u64> {
        self.in_flight
            .iter()
            .find(|b| b.task_id == task_id)
            .and_then(|b| b.tree_generation_id)
    }

    #[must_use]
    pub fn is_node_in_flight(&self, node_id: NodeId) -> bool {
        self.in_flight_ids.contains(&node_id)
    }

    #[must_use]
    pub fn has_in_flight_descendant(&self, node_id: NodeId) -> bool {
        self.in_flight_ancestor_ids.contains(&node_id)
    }

    #[must_use]
    pub fn covering_in_flight_node(&self, tree: &ScanTree, mut id: NodeId) -> Option<NodeId> {
        if self.in_flight_ids.is_empty() {
            return None;
        }
        loop {
            if self.in_flight_ids.contains(&id) {
                return Some(id);
            }
            id = tree.node(id)?.parent?;
        }
    }

    #[must_use]
    pub fn is_blocked_by_in_flight(&self, tree: &ScanTree, node_id: NodeId) -> bool {
        if self.in_flight.is_empty() {
            return false;
        }
        if self.has_in_flight_descendant(node_id)
            || self.covering_in_flight_node(tree, node_id).is_some()
        {
            return true;
        }
        let candidate = tree.full_path(node_id);
        let posix = tree.uses_posix_separators();
        for batch in &self.in_flight {
            for locked_path in &batch.canonical_paths {
                if paths_overlap_with_style(&candidate, locked_path, posix) {
                    return true;
                }
            }
        }
        false
    }

    #[must_use]
    pub fn in_flight_node_ids(&self) -> Vec<NodeId> {
        self.in_flight
            .iter()
            .flat_map(|batch| batch.entries.iter().filter_map(|e| e.node_id))
            .collect()
    }

    #[must_use]
    pub fn in_flight_entries(&self) -> Vec<(PathBuf, Option<NodeId>)> {
        self.in_flight
            .iter()
            .flat_map(|batch| batch.entries.iter().map(|e| (e.path.clone(), e.node_id)))
            .collect()
    }

    pub(crate) fn detach_tree_ids(&mut self) {
        let mut changed = false;
        for batch in &mut self.in_flight {
            if batch.tree_generation_id.take().is_some() {
                changed = true;
            }
            for entry in &mut batch.entries {
                if entry.node_id.take().is_some() {
                    changed = true;
                }
            }
        }
        if changed || !self.in_flight_ids.is_empty() || !self.in_flight_ancestor_ids.is_empty() {
            self.in_flight_ids.clear();
            self.in_flight_ancestor_ids.clear();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(crate) fn rebind(&mut self, tree: &ScanTree) {
        self.cancel_delete();
        self.last_rejected_reason = None;
        self.entries.retain_mut(|entry| rebind_single_entry(entry, tree));
        if self.is_empty() {
            self.expanded = false;
        }

        let gen_id = tree.generation_id();
        for batch in &mut self.in_flight {
            let mut any_bound = false;
            for entry in &mut batch.entries {
                if let Some(id) = resolve_node_in_tree(tree, &entry.path) {
                    if let Some(node) = tree.node(id) {
                        if !node.flags.is_removed() && node.flags.is_dir() == entry.is_dir {
                            entry.node_id = Some(id);
                            entry.flags = node.flags;
                            entry.allocated_bytes = node.allocated_bytes;
                            entry.logical_bytes = node.logical_bytes;
                            any_bound = true;
                            continue;
                        }
                    }
                }
                entry.node_id = None;
            }
            batch.tree_generation_id = if any_bound { Some(gen_id) } else { None };
        }

        self.rebuild_staged_ids();
        self.rebuild_in_flight_ids(Some(tree));
    }

    pub fn rebind_subtree(&mut self, tree: &ScanTree, subtree_root: NodeId) {
        let subtree_path = tree.full_path(subtree_root);
        let posix = tree.uses_posix_separators();

        self.entries.retain_mut(|entry| {
            if !is_same_or_descendant_with_style(&entry.path, &subtree_path, posix) {
                return true;
            }
            rebind_single_entry(entry, tree)
        });
        if self.is_empty() {
            self.expanded = false;
            self.countdown_remaining_sec = None;
        }

        let gen_id = tree.generation_id();
        for batch in &mut self.in_flight {
            let mut any_bound = false;
            for entry in &mut batch.entries {
                if is_same_or_descendant_with_style(&entry.path, &subtree_path, posix) {
                    if let Some(id) = resolve_node_in_tree(tree, &entry.path) {
                        if let Some(node) = tree.node(id) {
                            if !node.flags.is_removed() && node.flags.is_dir() == entry.is_dir {
                                entry.node_id = Some(id);
                                entry.flags = node.flags;
                                entry.allocated_bytes = node.allocated_bytes;
                                entry.logical_bytes = node.logical_bytes;
                            } else {
                                entry.node_id = None;
                            }
                        } else {
                            entry.node_id = None;
                        }
                    } else {
                        entry.node_id = None;
                    }
                }
                if entry.node_id.is_some() {
                    any_bound = true;
                }
            }
            if any_bound {
                batch.tree_generation_id = Some(gen_id);
            }
        }

        self.rebuild_staged_ids();
        self.rebuild_in_flight_ids(Some(tree));
    }

    #[must_use]
    pub fn contains_path(&self, path: &Path) -> bool {
        self.entries.iter().any(|e| e.path == path)
    }

    pub fn stage(
        &mut self,
        tree: &ScanTree,
        node_id: NodeId,
        policy: &dyn SystemPathsPolicy,
    ) -> Result<&CollectorEntry, CollectorRejectReason> {
        if node_id == NodeId::ROOT {
            self.last_rejected_reason = Some(CollectorRejectReason::ProtectedSystemPath);
            return Err(CollectorRejectReason::ProtectedSystemPath);
        }
        if self.is_blocked_by_in_flight(tree, node_id) {
            self.last_rejected_reason = Some(CollectorRejectReason::AlreadyCoveredByAncestor);
            return Err(CollectorRejectReason::AlreadyCoveredByAncestor);
        }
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

        if self.covering_node(tree, node_id).is_some() {
            self.last_rejected_reason = Some(CollectorRejectReason::AlreadyCoveredByAncestor);
            return Err(CollectorRejectReason::AlreadyCoveredByAncestor);
        }

        let posix = tree.uses_posix_separators();
        let mut absorbed = false;
        if node.flags.is_dir() && !self.entries.is_empty() {
            let before = self.entries.len();
            self.entries
                .retain(|existing| !is_strict_descendant_with_style(&existing.path, &path, posix));
            absorbed = self.entries.len() != before;
        }

        let (created_unix_secs, modified_unix_secs) = read_entry_timestamps(&path);
        let entry = CollectorEntry {
            node_id: Some(node_id),
            path,
            name: tree.name(node_id).to_string(),
            allocated_bytes: node.allocated_bytes,
            logical_bytes: node.logical_bytes,
            is_dir: node.flags.is_dir(),
            flags: node.flags,
            created_unix_secs,
            modified_unix_secs,
        };

        self.last_rejected_reason = None;
        self.delete_cancelled_remaining_sec = 0.0;
        self.entries.push(entry);
        if absorbed {
            self.rebuild_staged_ids();
        } else {
            self.staged_ids.insert(node_id);
            self.revision = self.revision.wrapping_add(1);
        }
        self.entries.last().ok_or(CollectorRejectReason::NotFound)
    }

    pub fn reject_smaller_objects_group(&mut self) -> CollectorRejectReason {
        self.last_rejected_reason = Some(CollectorRejectReason::SmallerObjectsGroup);
        CollectorRejectReason::SmallerObjectsGroup
    }

    pub fn unstage(&mut self, node_id: NodeId) -> bool {
        if !self.staged_ids.remove(&node_id) {
            return false;
        }
        self.entries.retain(|e| {
            if e.node_id == Some(node_id) {
                self.failed_reasons.remove(&e.path);
                false
            } else {
                true
            }
        });
        self.revision = self.revision.wrapping_add(1);
        self.last_rejected_reason = None;
        if self.entries.is_empty() {
            self.countdown_remaining_sec = None;
            self.expanded = false;
        }
        true
    }

    pub fn unstage_path(&mut self, path: &Path) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.path != path);
        self.failed_reasons.remove(path);
        let changed = self.entries.len() != before;
        if changed {
            self.rebuild_staged_ids();
        }
        if self.entries.is_empty() {
            self.countdown_remaining_sec = None;
            self.expanded = false;
        }
        changed
    }

    pub fn clear(&mut self) {
        if !self.entries.is_empty() || !self.failed_reasons.is_empty() {
            self.entries.clear();
            self.staged_ids.clear();
            self.failed_reasons.clear();
            self.revision = self.revision.wrapping_add(1);
        }
        self.expanded = false;
        self.countdown_remaining_sec = None;
        self.last_rejected_reason = None;
        self.delete_cancelled_remaining_sec = 0.0;
    }

    pub fn start_delete_countdown(&mut self) -> bool {
        if self.entries.is_empty() || self.countdown_remaining_sec.is_some() {
            return false;
        }
        self.delete_cancelled_remaining_sec = 0.0;
        self.last_rejected_reason = None;
        self.countdown_remaining_sec = Some(DELETE_COUNTDOWN_SECS);
        true
    }

    pub fn cancel_delete(&mut self) -> bool {
        if self.countdown_remaining_sec.take().is_some() {
            self.delete_cancelled_remaining_sec = DELETE_CANCELLED_FLASH_SECS;
            true
        } else {
            false
        }
    }

    pub fn tick_countdown(&mut self, dt_sec: f32) -> bool {
        if self.countdown_remaining_sec.is_none() {
            return false;
        }
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return false;
        }
        if dt_sec > COUNTDOWN_SLEEP_SPIKE_SECS {
            self.cancel_delete();
            return false;
        }
        let clamped = dt_sec.min(COUNTDOWN_DT_CLAMP_SECS);
        if let Some(rem) = self.countdown_remaining_sec.as_mut() {
            *rem = (*rem - clamped).max(0.0);
            if *rem <= 0.0 {
                self.countdown_remaining_sec = None;
                return true;
            }
        }
        false
    }

    #[must_use]
    pub fn staged_paths_with_sizes(&self) -> Vec<(PathBuf, u64)> {
        self.entries
            .iter()
            .map(|e| (e.path.clone(), e.allocated_bytes))
            .collect()
    }
}

fn rebind_single_entry(entry: &mut CollectorEntry, tree: &ScanTree) -> bool {
    let Some(id) = resolve_node_in_tree(tree, &entry.path) else {
        return false;
    };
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
}

pub(crate) fn canonical_lock_path(path: &Path, posix: bool) -> PathBuf {
    let raw = path.to_string_lossy();
    if posix {
        let trimmed = raw.trim_end_matches('/');
        if trimmed.is_empty() && raw.starts_with('/') {
            PathBuf::from("/")
        } else {
            PathBuf::from(trimmed)
        }
    } else {
        match strip_windows_verbatim_prefix(&raw) {
            Ok(stripped) => PathBuf::from(stripped),
            Err(_) => path.to_path_buf(),
        }
    }
}

fn split_path_segments(path: &Path, posix: bool) -> (bool, Vec<String>) {
    let raw = path.to_string_lossy();
    if posix {
        let is_abs = raw.starts_with('/');
        let segs = raw
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .map(ToString::to_string)
            .collect();
        (is_abs, segs)
    } else {
        let stripped = match strip_windows_verbatim_prefix(&raw) {
            Ok(s) => s,
            Err(_) => raw.into_owned(),
        };
        let bytes = stripped.as_bytes();
        let is_unc = stripped.starts_with("\\\\")
            || (bytes.first() == Some(&b'/') && bytes.get(1) == Some(&b'/'));
        let trimmed = stripped.trim_start_matches(['\\', '/']);
        let segs = trimmed
            .split(['\\', '/'])
            .filter(|s| !s.is_empty() && *s != ".")
            .map(|s| s.to_ascii_lowercase())
            .collect();
        (is_unc, segs)
    }
}

pub(crate) fn paths_equal_with_style(a: &Path, b: &Path, posix: bool) -> bool {
    split_path_segments(a, posix) == split_path_segments(b, posix)
}

pub(crate) fn is_strict_descendant_with_style(
    candidate: &Path,
    ancestor: &Path,
    posix: bool,
) -> bool {
    let (anc_prefix, anc_segs) = split_path_segments(ancestor, posix);
    let (cand_prefix, cand_segs) = split_path_segments(candidate, posix);
    if anc_prefix != cand_prefix || cand_segs.len() <= anc_segs.len() {
        return false;
    }
    cand_segs[..anc_segs.len()] == anc_segs[..]
}

pub(crate) fn is_same_or_descendant_with_style(
    candidate: &Path,
    ancestor: &Path,
    posix: bool,
) -> bool {
    let (anc_prefix, anc_segs) = split_path_segments(ancestor, posix);
    let (cand_prefix, cand_segs) = split_path_segments(candidate, posix);
    if anc_prefix != cand_prefix || cand_segs.len() < anc_segs.len() {
        return false;
    }
    cand_segs[..anc_segs.len()] == anc_segs[..]
}

pub(crate) fn paths_overlap_with_style(a: &Path, b: &Path, posix: bool) -> bool {
    is_same_or_descendant_with_style(a, b, posix) || is_same_or_descendant_with_style(b, a, posix)
}

pub(crate) fn resolve_node_in_tree(tree: &ScanTree, path: &Path) -> Option<NodeId> {
    let posix = tree.uses_posix_separators();
    let (root_prefix, root_segs) = split_path_segments(&tree.root_path, posix);
    let (cand_prefix, cand_segs) = split_path_segments(path, posix);
    if root_prefix != cand_prefix || cand_segs.len() < root_segs.len() {
        return None;
    }
    if cand_segs[..root_segs.len()] != root_segs[..] {
        return None;
    }
    let mut id = NodeId::ROOT;
    for seg in &cand_segs[root_segs.len()..] {
        let child = tree.children(id).find(|&cid| {
            let name = tree.name(cid);
            if posix {
                name == seg
            } else {
                name.eq_ignore_ascii_case(seg)
            }
        })?;
        id = child;
    }
    Some(id)
}

fn system_time_to_unix_secs(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).ok(),
        Err(err) => i64::try_from(err.duration().as_secs()).ok().map(|s| -s),
    }
}

fn read_entry_timestamps(path: &Path) -> (Option<i64>, Option<i64>) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (None, None);
    };
    (
        meta.created().ok().and_then(system_time_to_unix_secs),
        meta.modified().ok().and_then(system_time_to_unix_secs),
    )
}


