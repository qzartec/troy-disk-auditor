use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use troy_model::{CollectorEntry, CollectorRejectReason, CollectorSummary, NodeId, ScanTree};
use troy_platform::SystemPathsPolicy;

pub const DELETE_COUNTDOWN_SECS: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CollectorSortColumn {
    FullPath,
    Created,
    Modified,
    #[default]
    Size,
}

type InFlightTaskItems = (u64, Vec<(Option<NodeId>, PathBuf)>);

#[derive(Debug, Clone, Default)]
pub struct CollectorState {
    entries: Vec<CollectorEntry>,
    staged_ids: HashSet<NodeId>,
    in_flight: Vec<InFlightTaskItems>,
    in_flight_ids: HashSet<NodeId>,
    revision: u64,
    expanded: bool,
    countdown_remaining_sec: Option<f32>,
    last_rejected_reason: Option<CollectorRejectReason>,
    delete_cancelled_flash: bool,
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
    pub const fn delete_cancelled_flash(&self) -> bool {
        self.delete_cancelled_flash
    }

    pub fn clear_delete_cancelled_flash(&mut self) {
        self.delete_cancelled_flash = false;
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

    fn rebuild_staged_ids(&mut self) {
        self.staged_ids.clear();
        for e in &self.entries {
            if let Some(id) = e.node_id {
                self.staged_ids.insert(id);
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    fn rebuild_in_flight_ids(&mut self) {
        self.in_flight_ids.clear();
        for (_, items) in &self.in_flight {
            for (id, _) in items {
                if let Some(id) = id {
                    self.in_flight_ids.insert(*id);
                }
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn lock_entries_for_task(&mut self, task_id: u64) {
        if self.entries.is_empty() {
            return;
        }
        let locked: Vec<(Option<NodeId>, PathBuf)> = self
            .entries
            .drain(..)
            .map(|e| (e.node_id, e.path))
            .collect();
        self.staged_ids.clear();
        for (id, _) in &locked {
            if let Some(id) = id {
                self.in_flight_ids.insert(*id);
            }
        }
        self.in_flight.push((task_id, locked));
        self.revision = self.revision.wrapping_add(1);
        self.expanded = false;
        self.countdown_remaining_sec = None;
        self.last_rejected_reason = None;
        self.delete_cancelled_flash = false;
    }

    pub fn retain_in_flight_tasks(&mut self, active_task_ids: &[u64]) {
        let before = self.in_flight.len();
        self.in_flight
            .retain(|(id, _)| active_task_ids.contains(id));
        if self.in_flight.len() != before {
            self.rebuild_in_flight_ids();
        }
    }

    #[must_use]
    pub fn is_node_in_flight(&self, node_id: NodeId) -> bool {
        self.in_flight_ids.contains(&node_id)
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
    pub fn in_flight_node_ids(&self) -> Vec<NodeId> {
        self.in_flight
            .iter()
            .flat_map(|(_, items)| items.iter().filter_map(|(id, _)| *id))
            .collect()
    }

    #[must_use]
    pub fn in_flight_entries(&self) -> Vec<(PathBuf, Option<NodeId>)> {
        self.in_flight
            .iter()
            .flat_map(|(_, items)| items.iter().map(|(id, p)| (p.clone(), *id)))
            .collect()
    }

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
        self.rebuild_staged_ids();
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
        if self.covering_in_flight_node(tree, node_id).is_some() {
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

        let mut absorbed = false;
        if node.flags.is_dir() && !self.entries.is_empty() {
            let before = self.entries.len();
            self.entries
                .retain(|existing| !is_strict_descendant(&existing.path, &path));
            absorbed = self.entries.len() != before;
        }

        let (created_unix_secs, modified_unix_secs) = query_timestamps(&path);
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
        self.delete_cancelled_flash = false;
        self.entries.push(entry);
        if absorbed {
            self.rebuild_staged_ids();
        } else {
            self.staged_ids.insert(node_id);
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(self.entries.last().expect("just pushed"))
    }

    pub fn reject_smaller_objects_group(&mut self) -> CollectorRejectReason {
        self.last_rejected_reason = Some(CollectorRejectReason::SmallerObjectsGroup);
        CollectorRejectReason::SmallerObjectsGroup
    }

    pub fn unstage(&mut self, node_id: NodeId) -> bool {
        if !self.staged_ids.remove(&node_id) {
            return false;
        }
        self.entries.retain(|e| e.node_id != Some(node_id));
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
        if !self.entries.is_empty() {
            self.entries.clear();
            self.staged_ids.clear();
            self.revision = self.revision.wrapping_add(1);
        }
        self.expanded = false;
        self.countdown_remaining_sec = None;
        self.last_rejected_reason = None;
        self.delete_cancelled_flash = false;
    }

    pub fn start_delete_countdown(&mut self) -> bool {
        if self.entries.is_empty() || self.countdown_remaining_sec.is_some() {
            return false;
        }
        self.delete_cancelled_flash = false;
        self.last_rejected_reason = None;
        self.countdown_remaining_sec = Some(DELETE_COUNTDOWN_SECS);
        true
    }

    pub fn cancel_delete(&mut self) -> bool {
        if self.countdown_remaining_sec.take().is_some() {
            self.delete_cancelled_flash = true;
            true
        } else {
            false
        }
    }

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

    #[must_use]
    pub fn staged_paths_with_sizes(&self) -> Vec<(PathBuf, u64)> {
        self.entries
            .iter()
            .map(|e| (e.path.clone(), e.allocated_bytes))
            .collect()
    }
}

fn query_timestamps(path: &Path) -> (Option<i64>, Option<i64>) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (None, None);
    };
    let to_secs = |res: std::io::Result<std::time::SystemTime>| -> Option<i64> {
        let t = res.ok()?;
        match t.duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_secs()).ok(),
            Err(e) => i64::try_from(e.duration().as_secs()).ok().map(|s| -s),
        }
    };
    (to_secs(meta.created()), to_secs(meta.modified()))
}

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


