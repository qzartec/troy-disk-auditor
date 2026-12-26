use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

use crate::diagnostics::RichErrorCode;
use crate::disk::{HiddenSpaceBreakdown, SourceKind};
use crate::path_norm::{has_windows_drive_prefix, sanitize_path_segment};

static NEXT_TREE_GENERATION_ID: AtomicU64 = AtomicU64::new(1);

fn next_generation_id() -> u64 {
    NEXT_TREE_GENERATION_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeId(pub u32);

impl NodeId {
    pub const ROOT: Self = Self(0);

    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct NameSpan {
    pub offset: u32,
    pub len: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RawOsName {
    UnixBytes(Vec<u8>),
    WindowsWide(Vec<u16>),
}

impl RawOsName {
    #[must_use]
    pub fn byte_capacity(&self) -> usize {
        match self {
            Self::UnixBytes(v) => v.capacity(),
            Self::WindowsWide(v) => v.capacity() * std::mem::size_of::<u16>(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StringArena {
    bytes: Vec<u8>,
}

impl StringArena {
    #[must_use]
    pub fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }

    pub fn try_intern(&mut self, name: &str) -> Result<NameSpan, TreeError> {
        let mut end = name.len().min(u16::MAX as usize);
        while end > 0 && !name.is_char_boundary(end) {
            end -= 1;
        }
        let slice = &name.as_bytes()[..end];
        let offset = u32::try_from(self.bytes.len()).map_err(|_| TreeError::ArenaCapacityExceeded)?;
        let new_len = self
            .bytes
            .len()
            .checked_add(slice.len())
            .ok_or(TreeError::ArenaCapacityExceeded)?;
        if u32::try_from(new_len).is_err() {
            return Err(TreeError::ArenaCapacityExceeded);
        }
        let len = slice.len() as u16;
        self.bytes.extend_from_slice(slice);
        Ok(NameSpan { offset, len })
    }

    pub fn intern(&mut self, name: &str) -> NameSpan {
        self.try_intern(name).unwrap_or_default()
    }

    #[must_use]
    pub fn get(&self, span: NameSpan) -> &str {
        let start = span.offset as usize;
        let Some(end) = start.checked_add(span.len as usize) else {
            return "";
        };
        let slice = self.bytes.get(start..end).unwrap_or(&[]);
        std::str::from_utf8(slice).unwrap_or("")
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    #[must_use]
    pub fn byte_capacity(&self) -> usize {
        self.bytes.capacity()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct NodeFlags(pub u16);

impl NodeFlags {
    pub const NONE: Self = Self(0);
    pub const DIR: Self = Self(1 << 0);
    pub const FILE: Self = Self(1 << 1);
    pub const HARDLINK_PRIMARY: Self = Self(1 << 2);
    pub const HARDLINK_SECONDARY: Self = Self(1 << 3);
    pub const SYMLINK: Self = Self(1 << 4);
    pub const REPARSE: Self = Self(1 << 5);
    pub const CLOUD_ONLY: Self = Self(1 << 6);
    pub const HIDDEN_SPACE: Self = Self(1 << 7);
    pub const RESTRICTED: Self = Self(1 << 8);
    pub const PROTECTED: Self = Self(1 << 9);
    pub const PURGEABLE: Self = Self(1 << 10);
    pub const REMOVED: Self = Self(1 << 11);
    pub const AGGREGATED_TAIL: Self = Self(1 << 12);
    pub const IO_ERROR: Self = Self(1 << 13);
    pub const NON_UTF8_NAME: Self = Self(1 << 14);

    #[must_use]
    pub const fn empty() -> Self {
        Self::NONE
    }

    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    #[must_use]
    pub const fn from_bits_truncate(bits: u16) -> Self {
        Self(bits)
    }

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    #[must_use]
    pub const fn is_dir(self) -> bool {
        self.contains(Self::DIR)
    }

    #[must_use]
    pub const fn is_file(self) -> bool {
        self.contains(Self::FILE)
    }

    #[must_use]
    pub const fn is_hardlink_primary(self) -> bool {
        self.contains(Self::HARDLINK_PRIMARY)
    }

    #[must_use]
    pub const fn is_hardlink_secondary(self) -> bool {
        self.contains(Self::HARDLINK_SECONDARY)
    }

    #[must_use]
    pub const fn is_symlink(self) -> bool {
        self.contains(Self::SYMLINK)
    }

    #[must_use]
    pub const fn is_reparse(self) -> bool {
        self.contains(Self::REPARSE)
    }

    #[must_use]
    pub const fn is_cloud_only(self) -> bool {
        self.contains(Self::CLOUD_ONLY)
    }

    #[must_use]
    pub const fn is_hidden_space(self) -> bool {
        self.contains(Self::HIDDEN_SPACE)
    }

    #[must_use]
    pub const fn is_restricted(self) -> bool {
        self.contains(Self::RESTRICTED)
    }

    #[must_use]
    pub const fn is_protected(self) -> bool {
        self.contains(Self::PROTECTED)
    }

    #[must_use]
    pub const fn is_purgeable(self) -> bool {
        self.contains(Self::PURGEABLE)
    }

    #[must_use]
    pub const fn is_removed(self) -> bool {
        self.contains(Self::REMOVED)
    }

    #[must_use]
    pub const fn is_aggregated_tail(self) -> bool {
        self.contains(Self::AGGREGATED_TAIL)
    }

    #[must_use]
    pub const fn is_io_error(self) -> bool {
        self.contains(Self::IO_ERROR)
    }

    #[must_use]
    pub const fn is_non_utf8_name(self) -> bool {
        self.contains(Self::NON_UTF8_NAME)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub parent: Option<NodeId>,
    pub first_child: Option<NodeId>,
    pub next_sibling: Option<NodeId>,
    pub file_count: u32,
    pub dir_count: u32,
    pub hue_deg: f32,
    pub name: NameSpan,
    pub flags: NodeFlags,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNodeSpec {
    pub name: String,
    pub flags: NodeFlags,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TreeError {
    #[error("parent node {0:?} does not exist")]
    InvalidParent(NodeId),
    #[error("node {0:?} does not exist")]
    InvalidNode(NodeId),
    #[error("cannot remove root node")]
    CannotRemoveRoot,
    #[error("scan tree arena capacity exceeded")]
    ArenaCapacityExceeded,
    #[error("scan tree cannot be empty")]
    EmptyTree,
    #[error("node {node:?} references invalid target {target:?}")]
    InvalidGraphReference { node: NodeId, target: NodeId },
    #[error("cycle detected at node {0:?}")]
    CycleDetected(NodeId),
    #[error("topological order violated: parent {parent:?} >= child {child:?}")]
    InvalidTopologicalOrder { parent: NodeId, child: NodeId },
    #[error("owner table length {0} exceeds u16 limit")]
    OwnerTableOverflow(usize),
    #[error("node {node:?} has out-of-bounds name span ({offset}..+{len})")]
    InvalidNameSpan { node: NodeId, offset: u32, len: u16 },
}

pub struct ChildIter<'a> {
    nodes: &'a [Node],
    current: Option<NodeId>,
    remaining: usize,
}

impl<'a> Iterator for ChildIter<'a> {
    type Item = NodeId;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(id) = self.current {
            if self.remaining == 0 {
                self.current = None;
                return None;
            }
            self.remaining -= 1;
            let node = self.nodes.get(id.index())?;
            self.current = node.next_sibling;
            if !node.flags.is_removed() {
                return Some(id);
            }
        }
        None
    }
}

#[derive(Debug, Clone, Default)]
struct ScanTreeSideTables {
    remote_ids: BTreeMap<NodeId, String>,
    raw_os_names: BTreeMap<NodeId, RawOsName>,
    hardlink_groups: BTreeMap<u64, Vec<NodeId>>,
    folded_owner_bytes: BTreeMap<u16, u64>,
}

#[derive(Debug, Clone)]
pub struct ScanTree {
    pub root_path: PathBuf,
    pub source_kind: SourceKind,
    pub is_admin: bool,
    pub hidden_space: HiddenSpaceBreakdown,
    pub scanned_unique_bytes: u64,
    pub volume_used_bytes: u64,
    pub volume_total_bytes: u64,
    nodes: Vec<Node>,
    names: StringArena,
    owners: Vec<String>,
    node_owners: Vec<u16>,
    pub is_partial: bool,
    pub protocol_badge: Option<String>,
    pub node_cap_reached: bool,
    pub aggregated_tail_files: u64,
    pub aggregated_tail_bytes: u64,
    pub generation_id: u64,
    pub degraded_reason: Option<RichErrorCode>,
    side: Box<ScanTreeSideTables>,
}

#[derive(Serialize)]
struct RawScanTreeRef<'a> {
    root_path: &'a PathBuf,
    source_kind: SourceKind,
    is_admin: bool,
    hidden_space: HiddenSpaceBreakdown,
    scanned_unique_bytes: u64,
    volume_used_bytes: u64,
    volume_total_bytes: u64,
    nodes: &'a [Node],
    names: &'a StringArena,
    owners: &'a [String],
    node_owners: &'a [u16],
    is_partial: bool,
    protocol_badge: &'a Option<String>,
    node_cap_reached: bool,
    aggregated_tail_files: u64,
    aggregated_tail_bytes: u64,
    generation_id: u64,
    degraded_reason: Option<RichErrorCode>,
    remote_ids: &'a BTreeMap<NodeId, String>,
    raw_os_names: &'a BTreeMap<NodeId, RawOsName>,
    hardlink_groups: &'a BTreeMap<u64, Vec<NodeId>>,
    folded_owner_bytes: &'a BTreeMap<u16, u64>,
}

impl Serialize for ScanTree {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let raw = RawScanTreeRef {
            root_path: &self.root_path,
            source_kind: self.source_kind,
            is_admin: self.is_admin,
            hidden_space: self.hidden_space,
            scanned_unique_bytes: self.scanned_unique_bytes,
            volume_used_bytes: self.volume_used_bytes,
            volume_total_bytes: self.volume_total_bytes,
            nodes: &self.nodes,
            names: &self.names,
            owners: &self.owners,
            node_owners: &self.node_owners,
            is_partial: self.is_partial,
            protocol_badge: &self.protocol_badge,
            node_cap_reached: self.node_cap_reached,
            aggregated_tail_files: self.aggregated_tail_files,
            aggregated_tail_bytes: self.aggregated_tail_bytes,
            generation_id: self.generation_id,
            degraded_reason: self.degraded_reason,
            remote_ids: &self.side.remote_ids,
            raw_os_names: &self.side.raw_os_names,
            hardlink_groups: &self.side.hardlink_groups,
            folded_owner_bytes: &self.side.folded_owner_bytes,
        };
        raw.serialize(serializer)
    }
}

#[derive(Deserialize)]
struct RawScanTree {
    root_path: PathBuf,
    source_kind: SourceKind,
    is_admin: bool,
    hidden_space: HiddenSpaceBreakdown,
    scanned_unique_bytes: u64,
    volume_used_bytes: u64,
    volume_total_bytes: u64,
    nodes: Vec<Node>,
    names: StringArena,
    #[serde(default)]
    owners: Vec<String>,
    #[serde(default)]
    node_owners: Vec<u16>,
    #[serde(default)]
    is_partial: bool,
    #[serde(default)]
    protocol_badge: Option<String>,
    #[serde(default)]
    node_cap_reached: bool,
    #[serde(default)]
    aggregated_tail_files: u64,
    #[serde(default)]
    aggregated_tail_bytes: u64,
    #[serde(default)]
    generation_id: u64,
    #[serde(default)]
    degraded_reason: Option<RichErrorCode>,
    #[serde(default)]
    remote_ids: BTreeMap<NodeId, String>,
    #[serde(default)]
    raw_os_names: BTreeMap<NodeId, RawOsName>,
    #[serde(default)]
    hardlink_groups: BTreeMap<u64, Vec<NodeId>>,
    #[serde(default)]
    folded_owner_bytes: BTreeMap<u16, u64>,
}

impl<'de> Deserialize<'de> for ScanTree {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawScanTree::deserialize(deserializer)?;
        let generation_id = if raw.generation_id == 0 {
            next_generation_id()
        } else {
            raw.generation_id
        };
        let tree = Self {
            root_path: raw.root_path,
            source_kind: raw.source_kind,
            is_admin: raw.is_admin,
            hidden_space: raw.hidden_space,
            scanned_unique_bytes: raw.scanned_unique_bytes,
            volume_used_bytes: raw.volume_used_bytes,
            volume_total_bytes: raw.volume_total_bytes,
            nodes: raw.nodes,
            names: raw.names,
            owners: raw.owners,
            node_owners: raw.node_owners,
            is_partial: raw.is_partial,
            protocol_badge: raw.protocol_badge,
            node_cap_reached: raw.node_cap_reached,
            aggregated_tail_files: raw.aggregated_tail_files,
            aggregated_tail_bytes: raw.aggregated_tail_bytes,
            generation_id,
            degraded_reason: raw.degraded_reason,
            side: Box::new(ScanTreeSideTables {
                remote_ids: raw.remote_ids,
                raw_os_names: raw.raw_os_names,
                hardlink_groups: raw.hardlink_groups,
                folded_owner_bytes: raw.folded_owner_bytes,
            }),
        };
        tree.validate_invariants()
            .map_err(serde::de::Error::custom)?;
        Ok(tree)
    }
}

pub const OWNER_UNKNOWN: u16 = u16::MAX;

#[must_use]
pub fn is_posix_path_str(raw: &str, source_kind: SourceKind) -> bool {
    let bytes = raw.as_bytes();
    let is_windows_drive =
        bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let is_windows_unc = raw.starts_with("\\\\");
    if is_windows_drive || is_windows_unc {
        return false;
    }
    if raw.contains("://")
        || raw.starts_with('/')
        || raw == "~"
        || raw.starts_with("~/")
        || source_kind == SourceKind::CloudRemote
    {
        return true;
    }
    raw.contains('/') && !raw.contains('\\')
}

#[must_use]
pub fn join_path_segments_preserving_style<'a>(
    base: &Path,
    segments: impl IntoIterator<Item = &'a str>,
    source_kind: SourceKind,
) -> PathBuf {
    if let Some(raw) = base.to_str() {
        if is_posix_path_str(raw, source_kind) {
            let mut out = if source_kind == SourceKind::CloudRemote && raw.contains("://") {
                raw.replace('\\', "/")
            } else {
                raw.to_string()
            };
            for seg in segments {
                let Some(clean) = sanitize_path_segment(seg, true) else {
                    continue;
                };
                if !out.is_empty() && !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(&clean);
            }
            return PathBuf::from(out);
        }
    }
    let mut path = base.to_path_buf();
    for seg in segments {
        if seg.is_empty() || seg == "." || seg == ".." {
            continue;
        }
        if seg.starts_with('/') || seg.starts_with('\\') || has_windows_drive_prefix(seg) {
            continue;
        }
        let Some(clean) = sanitize_path_segment(seg, false) else {
            continue;
        };
        path.push(clean);
    }
    path
}

#[must_use]
pub fn join_path_preserving_style(
    base: &Path,
    segment: &str,
    source_kind: SourceKind,
) -> PathBuf {
    join_path_segments_preserving_style(base, std::iter::once(segment), source_kind)
}

impl ScanTree {
    #[must_use]
    pub fn new(root_path: impl Into<PathBuf>, source_kind: SourceKind) -> Self {
        let raw_root = root_path.into();
        let root_path = match raw_root.to_str() {
            Some(s)
                if source_kind == SourceKind::CloudRemote
                    && s.contains("://")
                    && s.contains('\\') =>
            {
                PathBuf::from(s.replace('\\', "/"))
            }
            _ => raw_root,
        };
        let mut names = StringArena::new();
        let root_label = root_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| root_path.to_str().unwrap_or("/"));
        let name = names.intern(root_label);
        let root = Node {
            allocated_bytes: 0,
            logical_bytes: 0,
            parent: None,
            first_child: None,
            next_sibling: None,
            file_count: 0,
            dir_count: 0,
            hue_deg: 205.0,
            name,
            flags: NodeFlags::DIR,
        };
        Self {
            root_path,
            source_kind,
            is_admin: false,
            hidden_space: HiddenSpaceBreakdown::default(),
            scanned_unique_bytes: 0,
            volume_used_bytes: 0,
            volume_total_bytes: 0,
            nodes: vec![root],
            names,
            owners: Vec::new(),
            node_owners: Vec::new(),
            is_partial: false,
            protocol_badge: None,
            node_cap_reached: false,
            aggregated_tail_files: 0,
            aggregated_tail_bytes: 0,
            generation_id: next_generation_id(),
            degraded_reason: None,
            side: Box::new(ScanTreeSideTables::default()),
        }
    }

    #[must_use]
    pub const fn generation_id(&self) -> u64 {
        self.generation_id
    }

    pub fn bump_generation(&mut self) -> u64 {
        self.generation_id = next_generation_id();
        self.generation_id
    }

    pub fn validate_invariants(&self) -> Result<(), TreeError> {
        let len = self.nodes.len();
        if len == 0 {
            return Err(TreeError::EmptyTree);
        }
        if self.owners.len() > usize::from(OWNER_UNKNOWN) {
            return Err(TreeError::OwnerTableOverflow(self.owners.len()));
        }
        if let Some(root_parent) = self.nodes[0].parent {
            return Err(TreeError::InvalidGraphReference {
                node: NodeId::ROOT,
                target: root_parent,
            });
        }

        let arena_len = self.names.len();
        for (i, node) in self.nodes.iter().enumerate() {
            let cur_id = NodeId(i as u32);
            let span_end = (node.name.offset as usize).checked_add(node.name.len as usize);
            if span_end.is_none_or(|end| end > arena_len) {
                return Err(TreeError::InvalidNameSpan {
                    node: cur_id,
                    offset: node.name.offset,
                    len: node.name.len,
                });
            }
            if i > 0 {
                if let Some(parent) = node.parent {
                    if parent.index() >= len {
                        return Err(TreeError::InvalidGraphReference {
                            node: cur_id,
                            target: parent,
                        });
                    }
                    if parent.index() >= i {
                        return Err(TreeError::InvalidTopologicalOrder {
                            parent,
                            child: cur_id,
                        });
                    }
                }
            }
            if let Some(child) = node.first_child {
                if child.index() >= len {
                    return Err(TreeError::InvalidGraphReference {
                        node: cur_id,
                        target: child,
                    });
                }
                if child.index() <= i {
                    return Err(TreeError::InvalidTopologicalOrder {
                        parent: cur_id,
                        child,
                    });
                }
            }
            if let Some(sib) = node.next_sibling {
                if sib.index() >= len {
                    return Err(TreeError::InvalidGraphReference {
                        node: cur_id,
                        target: sib,
                    });
                }
                if sib.index() == i {
                    return Err(TreeError::CycleDetected(cur_id));
                }
            }
        }

        let mut visited_in_sibling_chain = vec![false; len];
        for node in &self.nodes {
            let mut cur = node.first_child;
            let mut steps = 0usize;
            while let Some(cid) = cur {
                if steps >= len || visited_in_sibling_chain[cid.index()] {
                    return Err(TreeError::CycleDetected(cid));
                }
                visited_in_sibling_chain[cid.index()] = true;
                steps += 1;
                cur = self.nodes[cid.index()].next_sibling;
            }
        }

        Ok(())
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())
    }

    #[must_use]
    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(id.index())
    }

    #[must_use]
    pub fn name(&self, id: NodeId) -> &str {
        self.nodes
            .get(id.index())
            .map_or("", |n| self.names.get(n.name))
    }

    pub fn set_remote_id(&mut self, id: NodeId, remote_id: impl Into<String>) {
        if id.index() < self.nodes.len() {
            self.side.remote_ids.insert(id, remote_id.into());
        }
    }

    #[must_use]
    pub fn remote_id(&self, id: NodeId) -> Option<&str> {
        self.side.remote_ids.get(&id).map(String::as_str)
    }

    #[must_use]
    pub fn remote_ids(&self) -> &BTreeMap<NodeId, String> {
        &self.side.remote_ids
    }

    pub fn set_raw_os_name(&mut self, id: NodeId, raw: RawOsName) {
        if id.index() < self.nodes.len() {
            self.side.raw_os_names.insert(id, raw);
        }
    }

    #[must_use]
    pub fn raw_os_name(&self, id: NodeId) -> Option<&RawOsName> {
        self.side.raw_os_names.get(&id)
    }

    #[must_use]
    pub fn raw_os_names(&self) -> &BTreeMap<NodeId, RawOsName> {
        &self.side.raw_os_names
    }

    pub fn register_hardlink(&mut self, group_id: u64, node_id: NodeId) {
        if node_id.index() >= self.nodes.len() {
            return;
        }
        let members = self.side.hardlink_groups.entry(group_id).or_default();
        if !members.contains(&node_id) {
            members.push(node_id);
        }
    }

    #[must_use]
    pub fn hardlink_groups(&self) -> &BTreeMap<u64, Vec<NodeId>> {
        &self.side.hardlink_groups
    }

    #[must_use]
    pub fn hardlink_group_for_node(&self, node_id: NodeId) -> Option<(u64, &[NodeId])> {
        self.side
            .hardlink_groups
            .iter()
            .find(|(_, members)| members.contains(&node_id))
            .map(|(&gid, members)| (gid, members.as_slice()))
    }

    pub fn add_child(
        &mut self,
        parent: NodeId,
        name: &str,
        flags: NodeFlags,
        allocated_bytes: u64,
        logical_bytes: u64,
    ) -> Result<NodeId, TreeError> {
        if parent.index() >= self.nodes.len() {
            return Err(TreeError::InvalidParent(parent));
        }
        let id = NodeId(
            u32::try_from(self.nodes.len()).map_err(|_| TreeError::ArenaCapacityExceeded)?,
        );
        let name_span = self.names.try_intern(name)?;
        let old_first = self.nodes[parent.index()].first_child;
        let file_count = if flags.is_file() { 1 } else { 0 };
        let dir_count = if flags.is_dir() { 1 } else { 0 };

        let node = Node {
            allocated_bytes,
            logical_bytes,
            parent: Some(parent),
            first_child: None,
            next_sibling: old_first,
            file_count,
            dir_count,
            hue_deg: 0.0,
            name: name_span,
            flags,
        };
        self.nodes.push(node);
        if !self.node_owners.is_empty() {
            self.node_owners.push(OWNER_UNKNOWN);
        }
        self.nodes[parent.index()].first_child = Some(id);
        Ok(id)
    }

    pub fn fold_into_tail_node(
        &mut self,
        tail_id: NodeId,
        allocated_bytes: u64,
        logical_bytes: u64,
        file_count_delta: u32,
    ) -> Result<(), TreeError> {
        self.fold_into_tail_node_with_owner(
            tail_id,
            allocated_bytes,
            logical_bytes,
            file_count_delta,
            None,
        )
    }

    pub fn fold_into_tail_node_with_owner(
        &mut self,
        tail_id: NodeId,
        allocated_bytes: u64,
        logical_bytes: u64,
        file_count_delta: u32,
        owner: Option<&str>,
    ) -> Result<(), TreeError> {
        let node = self
            .nodes
            .get_mut(tail_id.index())
            .ok_or(TreeError::InvalidNode(tail_id))?;
        node.flags.insert(NodeFlags::FILE);
        node.flags.insert(NodeFlags::AGGREGATED_TAIL);
        node.allocated_bytes = node.allocated_bytes.saturating_add(allocated_bytes);
        node.logical_bytes = node.logical_bytes.saturating_add(logical_bytes);
        node.file_count = node.file_count.saturating_add(file_count_delta);
        self.aggregated_tail_files = self
            .aggregated_tail_files
            .saturating_add(u64::from(file_count_delta));
        self.aggregated_tail_bytes = self.aggregated_tail_bytes.saturating_add(allocated_bytes);
        if let Some(owner_name) = owner {
            if let Some(owner_idx) = self.intern_owner(owner_name) {
                let slot = self.side.folded_owner_bytes.entry(owner_idx).or_insert(0);
                *slot = slot.saturating_add(allocated_bytes);
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn uses_posix_separators(&self) -> bool {
        self.root_path
            .to_str()
            .is_some_and(|s| is_posix_path_str(s, self.source_kind))
    }

    #[must_use]
    pub fn full_path(&self, id: NodeId) -> PathBuf {
        if id == NodeId::ROOT || id.index() >= self.nodes.len() {
            return join_path_segments_preserving_style(
                &self.root_path,
                std::iter::empty::<&str>(),
                self.source_kind,
            );
        }
        let mut segments = Vec::new();
        let mut cursor = Some(id);
        let mut steps = 0usize;
        while let Some(cur) = cursor {
            if cur == NodeId::ROOT || steps >= self.nodes.len() {
                break;
            }
            let Some(node) = self.nodes.get(cur.index()) else {
                break;
            };
            segments.push(self.names.get(node.name));
            cursor = node.parent;
            steps += 1;
        }
        join_path_segments_preserving_style(
            &self.root_path,
            segments.into_iter().rev(),
            self.source_kind,
        )
    }

    #[must_use]
    pub fn children(&self, parent: NodeId) -> ChildIter<'_> {
        let first = self.nodes.get(parent.index()).and_then(|n| n.first_child);
        ChildIter {
            nodes: &self.nodes,
            current: first,
            remaining: self.nodes.len(),
        }
    }

    #[must_use]
    pub fn sorted_children(&self, parent: NodeId) -> Vec<NodeId> {
        let mut out: Vec<NodeId> = self.children(parent).collect();
        out.sort_by(|&a, &b| {
            let Some(na) = self.nodes.get(a.index()) else {
                return std::cmp::Ordering::Equal;
            };
            let Some(nb) = self.nodes.get(b.index()) else {
                return std::cmp::Ordering::Equal;
            };
            nb.allocated_bytes
                .cmp(&na.allocated_bytes)
                .then_with(|| self.names.get(na.name).cmp(self.names.get(nb.name)))
        });
        out
    }

    pub fn recompute_aggregates(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        let len = self.nodes.len();
        let mut hidden_root_children: Vec<NodeId> = Vec::new();

        for idx in (0..len).rev() {
            let flags = self.nodes[idx].flags;
            if flags.is_removed() || flags.is_hidden_space() {
                continue;
            }
            if !flags.is_dir() {
                if flags.is_aggregated_tail() {
                    self.nodes[idx].file_count = self.nodes[idx].file_count.max(1);
                } else {
                    self.nodes[idx].file_count = u32::from(flags.is_file());
                }
                self.nodes[idx].dir_count = 0;
                continue;
            }

            let mut alloc = 0u64;
            let mut logical = 0u64;
            let mut files = 0u32;
            let mut dirs = 0u32;
            let mut child = self.nodes[idx].first_child;
            let mut steps = 0usize;
            while let Some(cid) = child {
                if steps >= len {
                    break;
                }
                steps += 1;
                let Some(cn) = self.nodes.get(cid.index()) else {
                    break;
                };
                if !cn.flags.is_removed() {
                    if cn.flags.is_hidden_space() {
                        if idx == NodeId::ROOT.index() {
                            hidden_root_children.push(cid);
                        }
                    } else {
                        alloc = alloc.saturating_add(cn.allocated_bytes);
                        logical = logical.saturating_add(cn.logical_bytes);
                        files = files.saturating_add(cn.file_count);
                        dirs = dirs
                            .saturating_add(cn.dir_count)
                            .saturating_add(u32::from(cn.flags.is_dir()));
                    }
                }
                child = cn.next_sibling;
            }
            let node = &mut self.nodes[idx];
            node.allocated_bytes = alloc;
            node.logical_bytes = logical;
            node.file_count = files;
            node.dir_count = dirs;
        }

        let real_scanned = self.nodes[NodeId::ROOT.index()].allocated_bytes;
        self.scanned_unique_bytes = real_scanned;

        if !hidden_root_children.is_empty() {
            let mut hidden_alloc_sum = 0u64;
            let mut hidden_logical_sum = 0u64;
            if self.volume_used_bytes > 0 {
                let updated = HiddenSpaceBreakdown::compute(
                    self.volume_used_bytes,
                    real_scanned,
                    self.hidden_space.purgeable_bytes,
                    self.hidden_space.other_volumes_bytes,
                );
                self.hidden_space = updated;
                let total_hidden = updated.total();
                for (i, &hid) in hidden_root_children.iter().enumerate() {
                    if let Some(hnode) = self.nodes.get_mut(hid.index()) {
                        if i == 0 && total_hidden > 0 {
                            hnode.allocated_bytes = total_hidden;
                            hnode.logical_bytes = total_hidden;
                            hidden_alloc_sum = total_hidden;
                            hidden_logical_sum = total_hidden;
                        } else {
                            hnode.allocated_bytes = 0;
                            hnode.logical_bytes = 0;
                            hnode.flags.insert(NodeFlags::REMOVED);
                        }
                    }
                }
            } else {
                for &hid in &hidden_root_children {
                    if let Some(hnode) = self.nodes.get(hid.index()) {
                        hidden_alloc_sum = hidden_alloc_sum.saturating_add(hnode.allocated_bytes);
                        hidden_logical_sum =
                            hidden_logical_sum.saturating_add(hnode.logical_bytes);
                    }
                }
            }
            let root = &mut self.nodes[NodeId::ROOT.index()];
            root.allocated_bytes = root.allocated_bytes.saturating_add(hidden_alloc_sum);
            root.logical_bytes = root.logical_bytes.saturating_add(hidden_logical_sum);
        }
    }

    pub fn mark_removed(&mut self, id: NodeId) -> Result<(), TreeError> {
        if id == NodeId::ROOT {
            return Err(TreeError::CannotRemoveRoot);
        }
        let node = self
            .nodes
            .get_mut(id.index())
            .ok_or(TreeError::InvalidNode(id))?;
        node.flags.insert(NodeFlags::REMOVED);
        Ok(())
    }

    pub fn subtract_removed_subtree(&mut self, id: NodeId) -> Result<u64, TreeError> {
        if id == NodeId::ROOT {
            return Err(TreeError::CannotRemoveRoot);
        }
        let target = *self
            .nodes
            .get(id.index())
            .ok_or(TreeError::InvalidNode(id))?;
        if target.flags.is_removed() {
            return Ok(0);
        }

        let len = self.nodes.len();
        let removed_alloc = target.allocated_bytes;
        let removed_logical = target.logical_bytes;
        let removed_files = target.file_count;
        let removed_dirs = target
            .dir_count
            .saturating_add(u32::from(target.flags.is_dir()));

        let mut removed_primaries: Vec<(NodeId, u64, u64)> = Vec::new();
        let mut stack = vec![id];
        let mut visited = 0usize;
        while let Some(cur) = stack.pop() {
            if visited >= len {
                break;
            }
            visited += 1;
            let Some(n) = self.nodes.get_mut(cur.index()) else {
                continue;
            };
            if n.flags.is_removed() {
                continue;
            }
            if n.flags.is_hardlink_primary() {
                removed_primaries.push((cur, n.allocated_bytes, n.logical_bytes));
            }
            n.flags.insert(NodeFlags::REMOVED);
            let mut child = n.first_child;
            let mut steps = 0usize;
            while let Some(cid) = child {
                if steps >= len {
                    break;
                }
                steps += 1;
                let Some(cn) = self.nodes.get(cid.index()) else {
                    break;
                };
                if !cn.flags.is_removed() {
                    stack.push(cid);
                }
                child = cn.next_sibling;
            }
        }

        if let Some(parent_id) = target.parent {
            if let Some(pnode) = self.nodes.get_mut(parent_id.index()) {
                if pnode.first_child == Some(id) {
                    pnode.first_child = target.next_sibling;
                } else {
                    let mut cursor = pnode.first_child;
                    let mut steps = 0usize;
                    while let Some(cid) = cursor {
                        if steps >= len {
                            break;
                        }
                        steps += 1;
                        let next = self.nodes.get(cid.index()).and_then(|n| n.next_sibling);
                        if next == Some(id) {
                            if let Some(cnode) = self.nodes.get_mut(cid.index()) {
                                cnode.next_sibling = target.next_sibling;
                            }
                            break;
                        }
                        cursor = next;
                    }
                }
            }
        }

        let mut cursor = target.parent;
        let mut steps = 0usize;
        while let Some(pid) = cursor {
            if steps >= len {
                break;
            }
            steps += 1;
            let Some(p) = self.nodes.get_mut(pid.index()) else {
                break;
            };
            p.allocated_bytes = p.allocated_bytes.saturating_sub(removed_alloc);
            p.logical_bytes = p.logical_bytes.saturating_sub(removed_logical);
            p.file_count = p.file_count.saturating_sub(removed_files);
            p.dir_count = p.dir_count.saturating_sub(removed_dirs);
            cursor = p.parent;
        }

        if !target.flags.is_hidden_space() {
            self.scanned_unique_bytes = self.scanned_unique_bytes.saturating_sub(removed_alloc);
        }

        let mut transferred_alloc_total = 0u64;
        if !removed_primaries.is_empty() && !self.side.hardlink_groups.is_empty() {
            let mut promotions: Vec<(NodeId, u64, u64)> = Vec::new();
            let nodes_ref = &self.nodes;
            self.side.hardlink_groups.retain(|_, members| {
                let removed_prim = removed_primaries
                    .iter()
                    .find(|(pid, _, _)| members.contains(pid))
                    .copied();
                members.retain(|mid| {
                    nodes_ref
                        .get(mid.index())
                        .is_some_and(|n| !n.flags.is_removed())
                });
                if let Some((_, prim_alloc, prim_logical)) = removed_prim {
                    if let Some(&survivor) = members.first() {
                        promotions.push((survivor, prim_alloc, prim_logical));
                    }
                }
                !members.is_empty()
            });

            for (survivor, prim_alloc, prim_logical) in promotions {
                if let Some(snode) = self.nodes.get_mut(survivor.index()) {
                    snode.flags.remove(NodeFlags::HARDLINK_SECONDARY);
                    snode.flags.insert(NodeFlags::HARDLINK_PRIMARY);
                    snode.allocated_bytes = snode.allocated_bytes.saturating_add(prim_alloc);
                    snode.logical_bytes = snode.logical_bytes.saturating_add(prim_logical);
                    let mut anc = snode.parent;
                    let mut anc_steps = 0usize;
                    while let Some(pid) = anc {
                        if anc_steps >= len {
                            break;
                        }
                        anc_steps += 1;
                        let Some(p) = self.nodes.get_mut(pid.index()) else {
                            break;
                        };
                        p.allocated_bytes = p.allocated_bytes.saturating_add(prim_alloc);
                        p.logical_bytes = p.logical_bytes.saturating_add(prim_logical);
                        anc = p.parent;
                    }
                    transferred_alloc_total = transferred_alloc_total.saturating_add(prim_alloc);
                    self.scanned_unique_bytes =
                        self.scanned_unique_bytes.saturating_add(prim_alloc);
                }
            }
        }

        Ok(removed_alloc.saturating_sub(transferred_alloc_total))
    }

    pub fn compact(&mut self) -> BTreeMap<NodeId, NodeId> {
        let mut id_map = BTreeMap::new();
        if self.nodes.is_empty() {
            return id_map;
        }
        let len = self.nodes.len();
        let mut new_nodes: Vec<Node> = Vec::new();
        let mut new_names = StringArena::new();
        let has_owners = !self.node_owners.is_empty();
        let mut new_node_owners: Vec<u16> = Vec::new();

        let mut queue = std::collections::VecDeque::new();
        let root_old = self.nodes[0];
        let root_span = new_names.intern(self.names.get(root_old.name));
        new_nodes.push(Node {
            parent: None,
            first_child: None,
            next_sibling: None,
            name: root_span,
            ..root_old
        });
        if has_owners {
            new_node_owners.push(
                self.node_owners
                    .first()
                    .copied()
                    .unwrap_or(OWNER_UNKNOWN),
            );
        }
        id_map.insert(NodeId::ROOT, NodeId::ROOT);
        queue.push_back(NodeId::ROOT);

        let mut processed = 0usize;
        while let Some(old_parent) = queue.pop_front() {
            if processed >= len {
                break;
            }
            processed += 1;
            let Some(&new_parent) = id_map.get(&old_parent) else {
                continue;
            };
            let mut direct_children = Vec::new();
            let mut cur = self.nodes.get(old_parent.index()).and_then(|n| n.first_child);
            let mut steps = 0usize;
            while let Some(cid) = cur {
                if steps >= len {
                    break;
                }
                steps += 1;
                let Some(cn) = self.nodes.get(cid.index()) else {
                    break;
                };
                if !cn.flags.is_removed() {
                    direct_children.push(cid);
                }
                cur = cn.next_sibling;
            }
            direct_children.reverse();
            for old_child in direct_children {
                if id_map.contains_key(&old_child) {
                    continue;
                }
                let old_node = self.nodes[old_child.index()];
                let new_id = NodeId(new_nodes.len() as u32);
                let span = new_names.intern(self.names.get(old_node.name));
                let prev_first = new_nodes[new_parent.index()].first_child;
                new_nodes.push(Node {
                    parent: Some(new_parent),
                    first_child: None,
                    next_sibling: prev_first,
                    name: span,
                    ..old_node
                });
                new_nodes[new_parent.index()].first_child = Some(new_id);
                if has_owners {
                    new_node_owners.push(
                        self.node_owners
                            .get(old_child.index())
                            .copied()
                            .unwrap_or(OWNER_UNKNOWN),
                    );
                }
                id_map.insert(old_child, new_id);
                queue.push_back(old_child);
            }
        }

        let mut new_remote_ids = BTreeMap::new();
        for (old_id, rid) in std::mem::take(&mut self.side.remote_ids) {
            if let Some(&new_id) = id_map.get(&old_id) {
                new_remote_ids.insert(new_id, rid);
            }
        }

        let mut new_raw_os_names = BTreeMap::new();
        for (old_id, raw) in std::mem::take(&mut self.side.raw_os_names) {
            if let Some(&new_id) = id_map.get(&old_id) {
                new_raw_os_names.insert(new_id, raw);
            }
        }

        let mut new_hardlink_groups = BTreeMap::new();
        for (gid, members) in std::mem::take(&mut self.side.hardlink_groups) {
            let remapped: Vec<NodeId> = members
                .into_iter()
                .filter_map(|mid| id_map.get(&mid).copied())
                .collect();
            if !remapped.is_empty() {
                new_hardlink_groups.insert(gid, remapped);
            }
        }

        new_nodes.shrink_to_fit();
        new_node_owners.shrink_to_fit();
        self.nodes = new_nodes;
        self.names = new_names;
        self.node_owners = new_node_owners;
        self.side.remote_ids = new_remote_ids;
        self.side.raw_os_names = new_raw_os_names;
        self.side.hardlink_groups = new_hardlink_groups;
        self.bump_generation();
        id_map
    }

    pub fn replace_children(
        &mut self,
        parent: NodeId,
        new_children: Vec<NewNodeSpec>,
    ) -> Result<Vec<NodeId>, TreeError> {
        if parent.index() >= self.nodes.len() {
            return Err(TreeError::InvalidParent(parent));
        }

        let len = self.nodes.len();
        let old_first = self.nodes[parent.index()].first_child.take();
        let mut stack = Vec::new();
        let mut cur = old_first;
        let mut steps = 0usize;
        while let Some(cid) = cur {
            if steps >= len {
                break;
            }
            steps += 1;
            stack.push(cid);
            cur = self.nodes.get(cid.index()).and_then(|n| n.next_sibling);
        }
        let mut visited = 0usize;
        while let Some(id) = stack.pop() {
            if visited >= len {
                break;
            }
            visited += 1;
            let Some(n) = self.nodes.get_mut(id.index()) else {
                continue;
            };
            n.flags.insert(NodeFlags::REMOVED);
            let mut child = n.first_child;
            let mut csteps = 0usize;
            while let Some(cid) = child {
                if csteps >= len {
                    break;
                }
                csteps += 1;
                let Some(cn) = self.nodes.get(cid.index()) else {
                    break;
                };
                if !cn.flags.is_removed() {
                    stack.push(cid);
                }
                child = cn.next_sibling;
            }
        }

        let mut inserted = Vec::with_capacity(new_children.len());
        for spec in new_children {
            let id = self.add_child(
                parent,
                &spec.name,
                spec.flags,
                spec.allocated_bytes,
                spec.logical_bytes,
            )?;
            inserted.push(id);
        }
        Ok(inserted)
    }

    #[must_use]
    pub fn owners(&self) -> &[String] {
        &self.owners
    }

    #[must_use]
    pub fn node_owner_index(&self, id: NodeId) -> Option<u16> {
        let &idx = self.node_owners.get(id.index())?;
        if idx == OWNER_UNKNOWN || usize::from(idx) >= self.owners.len() {
            None
        } else {
            Some(idx)
        }
    }

    #[must_use]
    pub fn node_owner(&self, id: NodeId) -> Option<&str> {
        let idx = self.node_owner_index(id)?;
        self.owners.get(usize::from(idx)).map(String::as_str)
    }

    fn intern_owner(&mut self, owner: &str) -> Option<u16> {
        if let Some(pos) = self.owners.iter().position(|o| o == owner) {
            u16::try_from(pos).ok().filter(|&p| p != OWNER_UNKNOWN)
        } else if self.owners.len() < usize::from(OWNER_UNKNOWN) {
            let pos = self.owners.len() as u16;
            self.owners.push(owner.to_string());
            Some(pos)
        } else {
            None
        }
    }

    pub fn set_node_owner(&mut self, id: NodeId, owner: &str) {
        if id.index() >= self.nodes.len() {
            return;
        }
        if self.node_owners.len() < self.nodes.len() {
            self.node_owners.resize(self.nodes.len(), OWNER_UNKNOWN);
        }
        let Some(owner_idx) = self.intern_owner(owner) else {
            return;
        };
        self.node_owners[id.index()] = owner_idx;
    }

    pub fn set_owner_table(&mut self, mut owners: Vec<String>, mut node_owners: Vec<u16>) {
        if owners.len() > usize::from(OWNER_UNKNOWN) {
            owners.truncate(usize::from(OWNER_UNKNOWN));
        }
        node_owners.resize(self.nodes.len(), OWNER_UNKNOWN);
        self.owners = owners;
        self.node_owners = node_owners;
    }

    #[must_use]
    pub fn compute_filtered_bytes(&self, selected_owners: &BTreeSet<u16>) -> Vec<u64> {
        let len = self.nodes.len();
        let mut filtered = vec![0u64; len];
        if len == 0 || selected_owners.is_empty() {
            return filtered;
        }
        let mut order = Vec::with_capacity(len);
        let mut stack = vec![NodeId::ROOT];
        let mut visited = 0usize;
        while let Some(id) = stack.pop() {
            if visited >= len {
                break;
            }
            visited += 1;
            let Some(node) = self.nodes.get(id.index()) else {
                continue;
            };
            if node.flags.is_removed() {
                continue;
            }
            order.push(id);
            let mut child = node.first_child;
            let mut steps = 0usize;
            while let Some(cid) = child {
                if steps >= len {
                    break;
                }
                steps += 1;
                let Some(cn) = self.nodes.get(cid.index()) else {
                    break;
                };
                if !cn.flags.is_removed() {
                    stack.push(cid);
                }
                child = cn.next_sibling;
            }
        }

        for id in order.into_iter().rev() {
            let Some(node) = self.nodes.get(id.index()) else {
                continue;
            };
            if !node.flags.is_dir() {
                let owner_ok = self
                    .node_owner_index(id)
                    .is_some_and(|idx| selected_owners.contains(&idx));
                if owner_ok {
                    filtered[id.index()] = node.allocated_bytes;
                }
            } else {
                let mut sum = 0u64;
                let mut has_children = false;
                let mut child = node.first_child;
                let mut steps = 0usize;
                while let Some(cid) = child {
                    if steps >= len {
                        break;
                    }
                    steps += 1;
                    let Some(cn) = self.nodes.get(cid.index()) else {
                        break;
                    };
                    if !cn.flags.is_removed() {
                        has_children = true;
                        sum = sum.saturating_add(filtered[cid.index()]);
                    }
                    child = cn.next_sibling;
                }
                if !has_children && node.allocated_bytes > 0 {
                    let owner_ok = self
                        .node_owner_index(id)
                        .is_some_and(|idx| selected_owners.contains(&idx));
                    if owner_ok {
                        sum = node.allocated_bytes;
                    }
                }
                filtered[id.index()] = sum;
            }
        }
        filtered
    }

    #[must_use]
    pub fn owner_byte_totals(&self) -> Vec<(u16, String, u64)> {
        let len = self.nodes.len();
        if self.owners.is_empty() || len == 0 {
            return Vec::new();
        }
        let mut totals = vec![0u64; self.owners.len()];
        let mut owned_counts = vec![0u64; self.owners.len()];
        let mut stack = vec![NodeId::ROOT];
        let mut visited = 0usize;
        while let Some(id) = stack.pop() {
            if visited >= len {
                break;
            }
            visited += 1;
            let Some(node) = self.nodes.get(id.index()) else {
                continue;
            };
            if node.flags.is_removed() || node.flags.is_hidden_space() {
                continue;
            }
            if !node.flags.is_dir() {
                if let Some(owner_idx) = self.node_owner_index(id) {
                    let i = usize::from(owner_idx);
                    if let Some(slot) = totals.get_mut(i) {
                        *slot = slot.saturating_add(node.allocated_bytes);
                        owned_counts[i] = owned_counts[i].saturating_add(1);
                    }
                }
            } else {
                let mut has_children = false;
                let mut child = node.first_child;
                let mut steps = 0usize;
                while let Some(cid) = child {
                    if steps >= len {
                        break;
                    }
                    steps += 1;
                    let Some(cn) = self.nodes.get(cid.index()) else {
                        break;
                    };
                    if !cn.flags.is_removed() {
                        has_children = true;
                        stack.push(cid);
                    }
                    child = cn.next_sibling;
                }
                if !has_children && node.allocated_bytes > 0 {
                    if let Some(owner_idx) = self.node_owner_index(id) {
                        let i = usize::from(owner_idx);
                        if let Some(slot) = totals.get_mut(i) {
                            *slot = slot.saturating_add(node.allocated_bytes);
                            owned_counts[i] = owned_counts[i].saturating_add(1);
                        }
                    }
                }
            }
        }

        for (&owner_idx, &bytes) in &self.side.folded_owner_bytes {
            let i = usize::from(owner_idx);
            if let Some(slot) = totals.get_mut(i) {
                *slot = slot.saturating_add(bytes);
                owned_counts[i] = owned_counts[i].saturating_add(1);
            }
        }

        let any_nonzero = totals.iter().any(|&b| b > 0);
        let mut out: Vec<(u16, String, u64)> = self
            .owners
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                *i < usize::from(OWNER_UNKNOWN)
                    && owned_counts[*i] > 0
                    && (!any_nonzero || totals[*i] > 0)
            })
            .map(|(i, name)| (i as u16, name.clone(), totals[i]))
            .collect();
        out.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
        out
    }

    #[must_use]
    pub fn memory_usage_bytes(&self) -> usize {
        let owners_bytes = self.owners.capacity() * std::mem::size_of::<String>()
            + self.owners.iter().map(String::capacity).sum::<usize>();
        let remote_ids_bytes = self
            .side
            .remote_ids
            .values()
            .map(|s| s.capacity() + std::mem::size_of::<(NodeId, String)>())
            .sum::<usize>();
        let raw_names_bytes = self
            .side
            .raw_os_names
            .values()
            .map(|r| r.byte_capacity() + std::mem::size_of::<(NodeId, RawOsName)>())
            .sum::<usize>();
        let hardlinks_bytes = self
            .side
            .hardlink_groups
            .values()
            .map(|v| v.capacity() * std::mem::size_of::<NodeId>() + std::mem::size_of::<(u64, Vec<NodeId>)>())
            .sum::<usize>();
        let folded_bytes =
            self.side.folded_owner_bytes.len() * std::mem::size_of::<(u16, u64)>();

        self.nodes.capacity() * std::mem::size_of::<Node>()
            + self.names.byte_capacity()
            + self.node_owners.capacity() * std::mem::size_of::<u16>()
            + owners_bytes
            + remote_ids_bytes
            + raw_names_bytes
            + hardlinks_bytes
            + folded_bytes
            + std::mem::size_of::<ScanTreeSideTables>()
            + std::mem::size_of::<Self>()
    }
}


