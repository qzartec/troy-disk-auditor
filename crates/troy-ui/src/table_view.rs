use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui,
};
use troy_model::{
    format_size, format_unix_timestamp, FileCategory, NodeFlags, NodeId, ScanTree, ThemePalette,
};
use troy_state::AppState;

use crate::host::mask_path_for_streamer;
use crate::map_key::{CategoryTotals, LegendGroup};
use crate::selection;
use crate::strings::TroyStrings;
use crate::sunburst_view::SunburstAction;
use crate::theme::{scale_alpha, staged_color, to_color32};

pub const MAX_TABLE_DEPTH: usize = 5;
const ROW_HEIGHT: f32 = 26.0;
const INDENT_STEP: f32 = 18.0;
const DRAG_THRESHOLD_PX: f32 = 4.0;
const MAX_METADATA_CACHE_ENTRIES: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MapViewMode {
    #[default]
    Diagram,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TableSortColumn {
    Name,
    Type,
    #[default]
    Size,
    Created,
    Modified,
    Owner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableRow {
    Node {
        node_id: NodeId,
        depth: usize,
        has_children: bool,
        is_dir: bool,
        is_expanded: bool,
    },
    Ellipsis {
        parent_id: NodeId,
        depth: usize,
        hidden_count: usize,
    },
}

#[derive(Debug, Clone, Copy, Default)]
struct CachedTimestamps {
    created_unix_secs: Option<i64>,
    modified_unix_secs: Option<i64>,
}

#[derive(Debug, Clone)]
struct TableContextMenu {
    primary_node: NodeId,
    pos: Pos2,
    tree_generation_id: u64,
    tree_revision: u64,
    root_id: NodeId,
}

#[derive(Debug, Clone)]
struct MarqueeDrag {
    origin: Pos2,
    current: Pos2,
    ctrl_held: bool,
    base_selection: BTreeSet<NodeId>,
    active: bool,
}

pub struct TableViewState {
    pub search_query: String,
    pub sort_column: TableSortColumn,
    pub sort_ascending: bool,
    pub expanded_dirs: HashSet<NodeId>,
    pub selected_nodes: BTreeSet<NodeId>,
    pub selection_anchor: Option<NodeId>,
    last_scope: (u64, u64, NodeId),
    timestamps_cache: HashMap<NodeId, CachedTimestamps>,
    timestamps_scope: (u64, u64),
    context_menu: Option<TableContextMenu>,
    marquee: Option<MarqueeDrag>,
    col_widths: [Option<f32>; 6],
    col_widths_dirty: bool,
}

impl Default for TableViewState {
    fn default() -> Self {
        Self::new()
    }
}

impl TableViewState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            search_query: String::new(),
            sort_column: TableSortColumn::Size,
            sort_ascending: false,
            expanded_dirs: HashSet::new(),
            selected_nodes: BTreeSet::new(),
            selection_anchor: None,
            last_scope: (u64::MAX, u64::MAX, NodeId::ROOT),
            timestamps_cache: HashMap::new(),
            timestamps_scope: (u64::MAX, u64::MAX),
            context_menu: None,
            marquee: None,
            col_widths: [None; 6],
            col_widths_dirty: false,
        }
    }

    #[must_use]
    pub const fn col_widths(&self) -> [Option<f32>; 6] {
        self.col_widths
    }

    pub fn set_col_widths(&mut self, widths: [Option<f32>; 6]) {
        for (i, slot) in self.col_widths.iter_mut().enumerate() {
            *slot = widths[i]
                .filter(|w| w.is_finite())
                .map(|w| w.clamp(ColumnWidths::min_width(i), 900.0));
        }
        self.col_widths_dirty = false;
    }

    pub fn take_col_widths_dirty(&mut self) -> bool {
        std::mem::take(&mut self.col_widths_dirty)
    }

    pub fn clear_selection(&mut self) {
        self.selected_nodes.clear();
        self.selection_anchor = None;
    }

    pub fn toggle_expand(&mut self, node_id: NodeId) {
        if !self.expanded_dirs.remove(&node_id) {
            self.expanded_dirs.insert(node_id);
        }
    }

    pub fn toggle_sort(&mut self, col: TableSortColumn) {
        if self.sort_column == col {
            self.sort_ascending = !self.sort_ascending;
        } else {
            self.sort_column = col;
            self.sort_ascending = !matches!(
                col,
                TableSortColumn::Size | TableSortColumn::Created | TableSortColumn::Modified
            );
        }
    }

    fn sync_scope(&mut self, tree: &ScanTree, state: &AppState) {
        let tree_scope = (tree.generation_id, state.tree_revision);
        if self.timestamps_scope != tree_scope {
            self.timestamps_cache.clear();
            self.timestamps_scope = tree_scope;
        }
        let scope = (tree.generation_id, state.tree_revision, state.current_root);
        if self.last_scope != scope {
            if self.last_scope.0 != tree.generation_id {
                self.expanded_dirs.clear();
                self.search_query.clear();
            }
            self.selected_nodes.clear();
            self.selection_anchor = None;
            self.context_menu = None;
            self.marquee = None;
            self.last_scope = scope;
        }
    }

    fn timestamps_for(&mut self, tree: &ScanTree, node_id: NodeId) -> CachedTimestamps {
        if let Some(&cached) = self.timestamps_cache.get(&node_id) {
            return cached;
        }
        if self.timestamps_cache.len() >= MAX_METADATA_CACHE_ENTRIES {
            self.timestamps_cache.clear();
        }
        let meta = read_node_timestamps(tree, node_id);
        self.timestamps_cache.insert(node_id, meta);
        meta
    }

    #[must_use]
    pub fn build_rows(
        &mut self,
        state: &AppState,
        tree: &ScanTree,
        strings: &dyn TroyStrings,
    ) -> Vec<TableRow> {
        let empty = HashMap::new();
        self.build_rows_filtered(state, tree, strings, None, &empty)
    }

    #[must_use]
    pub(crate) fn build_rows_filtered(
        &mut self,
        state: &AppState,
        tree: &ScanTree,
        strings: &dyn TroyStrings,
        legend_filter: Option<LegendGroup>,
        folder_totals: &HashMap<NodeId, CategoryTotals>,
    ) -> Vec<TableRow> {
        let query = self.search_query.trim().to_lowercase();
        let mut rows = Vec::new();
        if query.is_empty() {
            self.collect_tree_rows(
                state,
                tree,
                state.current_root,
                0,
                strings,
                legend_filter,
                folder_totals,
                &mut rows,
            );
        } else {
            self.collect_search_rows(
                state,
                tree,
                state.current_root,
                &query,
                strings,
                legend_filter,
                folder_totals,
                &mut rows,
            );
        }
        rows
    }

    fn visible_children(
        state: &AppState,
        tree: &ScanTree,
        parent_id: NodeId,
        legend_filter: Option<LegendGroup>,
        folder_totals: &HashMap<NodeId, CategoryTotals>,
    ) -> Vec<NodeId> {
        let owner_active = state.is_owner_filter_active();
        tree.children(parent_id)
            .filter(|&id| {
                let Some(node) = tree.node(id) else {
                    return false;
                };
                if node.flags.is_removed() {
                    return false;
                }
                if owner_active
                    && state.effective_node_bytes(id) == 0
                    && !state.has_visible_children(id)
                {
                    return false;
                }
                if let Some(group) = legend_filter {
                    node_matches_legend_filter(state, tree, id, group, folder_totals)
                } else {
                    true
                }
            })
            .collect()
    }

    fn sort_node_ids(
        &mut self,
        ids: &mut [NodeId],
        state: &AppState,
        tree: &ScanTree,
        strings: &dyn TroyStrings,
    ) {
        let col = self.sort_column;
        let asc = self.sort_ascending;
        if matches!(col, TableSortColumn::Created | TableSortColumn::Modified) {
            for &id in ids.iter() {
                let _ = self.timestamps_for(tree, id);
            }
        }
        let cache = &self.timestamps_cache;
        ids.sort_by(|&a, &b| {
            let a_dir = is_folder_node(tree, a);
            let b_dir = is_folder_node(tree, b);
            match b_dir.cmp(&a_dir) {
                Ordering::Equal => {}
                non_eq => return non_eq,
            }
            let primary = match col {
                TableSortColumn::Name => tree
                    .name(a)
                    .to_lowercase()
                    .cmp(&tree.name(b).to_lowercase()),
                TableSortColumn::Type => {
                    let ta = node_type_label(tree, a, strings).to_lowercase();
                    let tb = node_type_label(tree, b, strings).to_lowercase();
                    ta.cmp(&tb)
                }
                TableSortColumn::Size => state
                    .effective_node_bytes(a)
                    .cmp(&state.effective_node_bytes(b)),
                TableSortColumn::Created => {
                    let ca = cache.get(&a).and_then(|t| t.created_unix_secs);
                    let cb = cache.get(&b).and_then(|t| t.created_unix_secs);
                    ca.cmp(&cb)
                }
                TableSortColumn::Modified => {
                    let ma = cache.get(&a).and_then(|t| t.modified_unix_secs);
                    let mb = cache.get(&b).and_then(|t| t.modified_unix_secs);
                    ma.cmp(&mb)
                }
                TableSortColumn::Owner => {
                    let oa = tree.node_owner(a).unwrap_or("").to_lowercase();
                    let ob = tree.node_owner(b).unwrap_or("").to_lowercase();
                    oa.cmp(&ob)
                }
            };
            let directed = if asc { primary } else { primary.reverse() };
            directed.then_with(|| {
                tree.name(a)
                    .to_lowercase()
                    .cmp(&tree.name(b).to_lowercase())
            })
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_tree_rows(
        &mut self,
        state: &AppState,
        tree: &ScanTree,
        parent_id: NodeId,
        depth: usize,
        strings: &dyn TroyStrings,
        legend_filter: Option<LegendGroup>,
        folder_totals: &HashMap<NodeId, CategoryTotals>,
        out: &mut Vec<TableRow>,
    ) {
        let mut children =
            Self::visible_children(state, tree, parent_id, legend_filter, folder_totals);
        self.sort_node_ids(&mut children, state, tree, strings);

        for id in children {
            let is_dir = is_folder_node(tree, id);
            let child_count = if is_dir {
                Self::visible_children(state, tree, id, legend_filter, folder_totals).len()
            } else {
                0
            };
            let has_children = child_count > 0;
            let is_expanded = has_children && self.expanded_dirs.contains(&id);

            out.push(TableRow::Node {
                node_id: id,
                depth,
                has_children,
                is_dir,
                is_expanded,
            });

            if is_expanded {
                if depth + 1 >= MAX_TABLE_DEPTH {
                    out.push(TableRow::Ellipsis {
                        parent_id: id,
                        depth: depth + 1,
                        hidden_count: child_count,
                    });
                } else {
                    self.collect_tree_rows(
                        state,
                        tree,
                        id,
                        depth + 1,
                        strings,
                        legend_filter,
                        folder_totals,
                        out,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_search_rows(
        &mut self,
        state: &AppState,
        tree: &ScanTree,
        root_id: NodeId,
        query_lower: &str,
        strings: &dyn TroyStrings,
        legend_filter: Option<LegendGroup>,
        folder_totals: &HashMap<NodeId, CategoryTotals>,
        out: &mut Vec<TableRow>,
    ) {
        let owner_active = state.is_owner_filter_active();
        let mut matches = Vec::new();
        let mut stack: Vec<NodeId> = tree.children(root_id).collect();
        while let Some(id) = stack.pop() {
            let Some(node) = tree.node(id) else {
                continue;
            };
            if node.flags.is_removed() {
                continue;
            }
            if owner_active && state.effective_node_bytes(id) == 0 && !state.has_visible_children(id)
            {
                continue;
            }
            let legend_ok = legend_filter.is_none_or(|group| match group {
                LegendGroup::Folders => is_folder_node(tree, id),
                LegendGroup::Files => !is_folder_node(tree, id),
                LegendGroup::Type(cat) => {
                    !is_folder_node(tree, id) && FileCategory::from_name(tree.name(id)) == cat
                }
            });
            if legend_ok && tree.name(id).to_lowercase().contains(query_lower) {
                matches.push(id);
            }
            if node.flags.is_dir() {
                let descend = legend_filter.is_none_or(|group| {
                    matches!(group, LegendGroup::Folders)
                        || node_matches_legend_filter(state, tree, id, group, folder_totals)
                });
                if descend {
                    for child in tree.children(id) {
                        stack.push(child);
                    }
                }
            }
        }
        self.sort_node_ids(&mut matches, state, tree, strings);
        for id in matches {
            let is_dir = is_folder_node(tree, id);
            out.push(TableRow::Node {
                node_id: id,
                depth: 0,
                has_children: false,
                is_dir,
                is_expanded: false,
            });
        }
    }

    pub fn apply_click_selection(
        &mut self,
        visible_node_ids: &[NodeId],
        clicked_id: NodeId,
        ctrl: bool,
        shift: bool,
    ) {
        if shift {
            let anchor = self.selection_anchor.unwrap_or(clicked_id);
            if !ctrl {
                self.selected_nodes.clear();
            }
            if let (Some(a_idx), Some(b_idx)) = (
                visible_node_ids.iter().position(|&id| id == anchor),
                visible_node_ids.iter().position(|&id| id == clicked_id),
            ) {
                let (lo, hi) = if a_idx <= b_idx {
                    (a_idx, b_idx)
                } else {
                    (b_idx, a_idx)
                };
                for &id in &visible_node_ids[lo..=hi] {
                    self.selected_nodes.insert(id);
                }
            } else {
                self.selected_nodes.insert(clicked_id);
            }
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(clicked_id);
            }
        } else if ctrl {
            if !self.selected_nodes.remove(&clicked_id) {
                self.selected_nodes.insert(clicked_id);
                self.selection_anchor = Some(clicked_id);
            }
        } else {
            self.selected_nodes.clear();
            self.selected_nodes.insert(clicked_id);
            self.selection_anchor = Some(clicked_id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        state: &AppState,
        tree: &ScanTree,
        palette: &ThemePalette,
        policy: Option<&dyn troy_platform::SystemPathsPolicy>,
        strings: &dyn TroyStrings,
        streamer_mode: bool,
        top_right_reserved_w: f32,
        top_right_reserved_h: f32,
        legend_filter: Option<LegendGroup>,
        folder_totals: &HashMap<NodeId, CategoryTotals>,
    ) -> Vec<SunburstAction> {
        let mut actions = Vec::new();
        self.sync_scope(tree, state);

        let primary = to_color32(palette.text_primary);
        let muted = to_color32(palette.text_secondary);
        let accent = to_color32(palette.accent_primary);
        let surface = to_color32(palette.surface);
        let surface_alt = to_color32(palette.canvas);
        let border = to_color32(palette.specular_rim);
        let orange = staged_color(palette);

        let rows = self.build_rows_filtered(state, tree, strings, legend_filter, folder_totals);
        let visible_node_ids: Vec<NodeId> = rows
            .iter()
            .filter_map(|r| match r {
                TableRow::Node { node_id, .. } => Some(*node_id),
                TableRow::Ellipsis { .. } => None,
            })
            .collect();
        let visible_set: HashSet<NodeId> = visible_node_ids.iter().copied().collect();
        self.selected_nodes.retain(|id| visible_set.contains(id));

        let top_bar_h = top_right_reserved_h.max(40.0);
        let search_area = Rect::from_min_max(
            pos2(area.left() + 8.0, area.top() + 8.0),
            pos2(
                (area.right() - top_right_reserved_w - 16.0).max(area.left() + 180.0),
                area.top() + top_bar_h,
            ),
        );

        let mut search_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("troy_table_search_bar")
                .max_rect(search_area),
        );
        search_ui.vertical(|ui| {
            ui.horizontal(|ui| {
                let search_w = (ui.available_width() - 120.0).clamp(160.0, 420.0);
                let resp = ui.add_sized(
                    vec2(search_w, 28.0),
                    TextEdit::singleline(&mut self.search_query)
                        .hint_text(strings.table_search_hint().as_ref()),
                );
                if resp.changed() {
                    self.context_menu = None;
                }
                if !self.search_query.is_empty() && ui.button("×").clicked() {
                    self.search_query.clear();
                    self.context_menu = None;
                }
                if !self.search_query.trim().is_empty() {
                    ui.label(
                        RichText::new(format!("{}", rows.len()))
                            .small()
                            .strong()
                            .color(accent),
                    );
                }
                if !self.selected_nodes.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(strings.table_selected_count(self.selected_nodes.len()))
                            .small()
                            .strong()
                            .color(accent),
                    );
                }
            });
        });

        let table_rect = Rect::from_min_max(
            pos2(area.left() + 8.0, area.top() + top_bar_h + 8.0),
            pos2(area.right() - 8.0, area.bottom() - 8.0),
        );
        if table_rect.height() < 48.0 || table_rect.width() < 200.0 {
            return actions;
        }

        let mut opened_menu_this_frame = false;
        let mut table_child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("troy_table_container")
                .max_rect(table_rect),
        );

        egui::Frame::NONE
            .fill(scale_alpha(surface, 0.94))
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::same(6))
            .show(&mut table_child, |ui| {
                ui.set_min_size(vec2(
                    (table_rect.width() - 12.0).max(0.0),
                    (table_rect.height() - 12.0).max(0.0),
                ));

                let cols = ColumnWidths::compute(ui.available_width(), &self.col_widths);
                ScrollArea::horizontal()
                    .id_salt("troy_table_horiz_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(cols.total);
                        self.paint_header_row(ui, &cols, palette, strings);
                        ui.separator();

                        if rows.is_empty() {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(strings.table_no_matches().as_ref())
                                        .size(13.0)
                                        .color(muted),
                                );
                            });
                            return;
                        }

                        let body_avail = ui.available_rect_before_wrap();
                        let mut row_rects: Vec<(Rect, usize)> = Vec::new();
                        let mut clicked_any_row = false;
                        let mut right_clicked_row: Option<(NodeId, Pos2)> = None;
                        let mut pending_toggle_expand: Option<NodeId> = None;
                        let mut pending_click: Option<(NodeId, bool, bool)> = None;
                        let mut pending_double_click: Option<TableRow> = None;
                        let mut pending_ellipsis_click: Option<NodeId> = None;
                        let mut hovered_row_node: Option<NodeId> = None;

                        let is_searching = !self.search_query.trim().is_empty();

                        ScrollArea::vertical()
                            .id_salt("troy_table_rows_scroll")
                            .auto_shrink([false, false])
                            .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, row_range| {
                                let width = ui.available_width().max(cols.total);
                                for idx in row_range {
                                    let row = rows[idx];
                                    let (rect, response) =
                                        ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::click());
                                    row_rects.push((rect, idx));

                            let is_even = idx % 2 == 1;
                            match row {
                                TableRow::Node {
                                    node_id,
                                    depth,
                                    has_children,
                                    is_dir,
                                    is_expanded,
                                } => {
                                    let is_selected = is_effectively_selected(
                                        tree,
                                        &self.selected_nodes,
                                        node_id,
                                        state.current_root,
                                    );
                                    let is_in_flight = state
                                        .collector
                                        .covering_in_flight_node(tree, node_id)
                                        .is_some();
                                    let is_staged = !is_in_flight
                                        && (state.collector.contains_node(node_id)
                                            || state
                                                .collector
                                                .covering_node(tree, node_id)
                                                .is_some());
                                    let hovered = response.hovered();
                                    if hovered {
                                        hovered_row_node = Some(node_id);
                                    }

                                    let bg = if is_selected {
                                        scale_alpha(orange, if palette.is_dark { 0.34 } else { 0.28 })
                                    } else if is_staged {
                                        scale_alpha(orange, if hovered { 0.26 } else { 0.18 })
                                    } else if hovered {
                                        scale_alpha(surface_alt, 0.85)
                                    } else if is_even {
                                        scale_alpha(surface_alt, 0.32)
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    if bg != Color32::TRANSPARENT {
                                        ui.painter().rect_filled(
                                            rect,
                                            CornerRadius::same(4),
                                            bg,
                                        );
                                    }
                                    if is_selected {
                                        ui.painter().rect_stroke(
                                            rect,
                                            CornerRadius::same(4),
                                            Stroke::new(1.2, scale_alpha(orange, 0.90)),
                                            StrokeKind::Inside,
                                        );
                                    } else if is_staged {
                                        ui.painter().rect_stroke(
                                            rect,
                                            CornerRadius::same(4),
                                            Stroke::new(1.0, scale_alpha(orange, 0.65)),
                                            StrokeKind::Inside,
                                        );
                                    }

                                    let indent_x = rect.left() + 6.0 + depth as f32 * INDENT_STEP;
                                    let chevron_rect = Rect::from_min_size(
                                        pos2(indent_x, rect.top() + 3.0),
                                        vec2(18.0, ROW_HEIGHT - 6.0),
                                    );

                                    let mut chevron_clicked = false;
                                    if has_children && !is_searching {
                                        let ch_color = if response.hover_pos().is_some_and(|p| chevron_rect.contains(p)) {
                                            primary
                                        } else {
                                            muted
                                        };
                                        crate::widgets::icon(
                                            ui.painter(),
                                            chevron_rect.center(),
                                            if is_expanded {
                                                crate::widgets::Icon::Down
                                            } else {
                                                crate::widgets::Icon::Right
                                            },
                                            ch_color,
                                        );
                                        if response.clicked()
                                            && response
                                                .interact_pointer_pos()
                                                .is_some_and(|p| chevron_rect.contains(p))
                                        {
                                            pending_toggle_expand = Some(node_id);
                                            chevron_clicked = true;
                                            clicked_any_row = true;
                                        }
                                    }

                                    let badge_x = indent_x + 20.0;
                                    let badge_color = node_badge_color(tree, node_id, depth, palette);
                                    let badge_center = pos2(badge_x + 7.0, rect.center().y);
                                    if is_dir {
                                        paint_folder_icon(
                                            ui.painter(),
                                            badge_center,
                                            badge_color,
                                            palette.is_dark,
                                        );
                                    } else {
                                        ui.painter().circle_filled(badge_center, 4.0, badge_color);
                                    }

                                    let name_left = badge_x + 19.0;
                                    let name_right = (rect.left() + cols.name).max(name_left + 12.0);
                                    let name_rect = Rect::from_min_max(
                                        pos2(name_left, rect.top()),
                                        pos2(name_right - 6.0, rect.bottom()),
                                    );

                                    let raw_name = tree.name(node_id);
                                    let shown_name = if streamer_mode {
                                        mask_path_for_streamer(
                                            &tree.full_path(node_id).to_string_lossy(),
                                            strings.streamer_hidden_label().as_ref(),
                                        )
                                    } else {
                                        raw_name.to_owned()
                                    };
                                    paint_clipped_text(
                                        ui,
                                        name_rect,
                                        &shown_name,
                                        Align2::LEFT_CENTER,
                                        FontId::proportional(12.5),
                                        primary,
                                    );

                                    let mut x = rect.left() + cols.name;

                                    let type_rect = Rect::from_min_size(
                                        pos2(x + 4.0, rect.top()),
                                        vec2((cols.kind - 8.0).max(0.0), ROW_HEIGHT),
                                    );
                                    let type_label = node_type_label(tree, node_id, strings);
                                    paint_clipped_text(
                                        ui,
                                        type_rect,
                                        &type_label,
                                        Align2::LEFT_CENTER,
                                        FontId::proportional(11.5),
                                        muted,
                                    );
                                    x += cols.kind;

                                    let size_rect = Rect::from_min_size(
                                        pos2(x + 4.0, rect.top()),
                                        vec2((cols.size - 10.0).max(0.0), ROW_HEIGHT),
                                    );
                                    let size_str = format_size(
                                        state.effective_node_bytes(node_id),
                                        state.size_unit,
                                    );
                                    paint_clipped_text(
                                        ui,
                                        size_rect,
                                        &size_str,
                                        Align2::RIGHT_CENTER,
                                        FontId::proportional(11.5),
                                        primary,
                                    );
                                    x += cols.size;

                                    let ts = self.timestamps_for(tree, node_id);
                                    let created_rect = Rect::from_min_size(
                                        pos2(x + 4.0, rect.top()),
                                        vec2((cols.created - 8.0).max(0.0), ROW_HEIGHT),
                                    );
                                    let created_str = format_unix_timestamp(ts.created_unix_secs);
                                    paint_clipped_text(
                                        ui,
                                        created_rect,
                                        &created_str,
                                        Align2::LEFT_CENTER,
                                        FontId::proportional(11.0),
                                        muted,
                                    );
                                    x += cols.created;

                                    let modified_rect = Rect::from_min_size(
                                        pos2(x + 4.0, rect.top()),
                                        vec2((cols.modified - 8.0).max(0.0), ROW_HEIGHT),
                                    );
                                    let modified_str = format_unix_timestamp(ts.modified_unix_secs);
                                    paint_clipped_text(
                                        ui,
                                        modified_rect,
                                        &modified_str,
                                        Align2::LEFT_CENTER,
                                        FontId::proportional(11.0),
                                        muted,
                                    );
                                    x += cols.modified;

                                    let owner_rect = Rect::from_min_size(
                                        pos2(x + 4.0, rect.top()),
                                        vec2((cols.owner - 8.0).max(0.0), ROW_HEIGHT),
                                    );
                                    let owner_str = if streamer_mode {
                                        strings.streamer_hidden_label().into_owned()
                                    } else if let Some(owner) = tree.node_owner(node_id) {
                                        owner.to_owned()
                                    } else if state.owner_indexing {
                                        "…".to_owned()
                                    } else {
                                        "—".to_owned()
                                    };
                                    paint_clipped_text(
                                        ui,
                                        owner_rect,
                                        &owner_str,
                                        Align2::LEFT_CENTER,
                                        FontId::proportional(11.0),
                                        muted,
                                    );

                                    if !chevron_clicked && response.double_clicked() {
                                        pending_double_click = Some(row);
                                        clicked_any_row = true;
                                    } else if !chevron_clicked && response.clicked() {
                                        let (ctrl, shift) = ui.input(|i| {
                                            (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift)
                                        });
                                        pending_click = Some((node_id, ctrl, shift));
                                        clicked_any_row = true;
                                    }

                                    if response.secondary_clicked() {
                                        let pos = response
                                            .interact_pointer_pos()
                                            .unwrap_or(rect.center());
                                        right_clicked_row = Some((node_id, pos));
                                        clicked_any_row = true;
                                    }
                                }
                                TableRow::Ellipsis {
                                    parent_id,
                                    depth,
                                    hidden_count,
                                } => {
                                    if response.hovered() {
                                        ui.painter().rect_filled(
                                            rect,
                                            CornerRadius::same(4),
                                            scale_alpha(surface_alt, 0.75),
                                        );
                                    }
                                    let indent_x = rect.left() + 6.0 + depth as f32 * INDENT_STEP;
                                    let label_rect = Rect::from_min_max(
                                        pos2(indent_x + 12.0, rect.top()),
                                        pos2(rect.right() - 8.0, rect.bottom()),
                                    );
                                    let hint = strings.table_deeper_levels_hint(hidden_count);
                                    paint_clipped_text(
                                        ui,
                                        label_rect,
                                        &hint,
                                        Align2::LEFT_CENTER,
                                        FontId::proportional(11.5),
                                        accent,
                                    );
                                    if response.clicked() || response.double_clicked() {
                                        pending_ellipsis_click = Some(parent_id);
                                        clicked_any_row = true;
                                    }
                                }
                            }
                        }
                    });

                let menu_open = self.context_menu.is_some();
                let marquee_active_or_finished = if menu_open {
                    self.marquee = None;
                    false
                } else {
                    self.handle_marquee_selection(
                        ui,
                        body_avail,
                        &rows,
                        &row_rects,
                        palette,
                    )
                };

                if !menu_open {
                    if let Some(node_id) = pending_toggle_expand {
                        self.toggle_expand(node_id);
                        self.context_menu = None;
                    }

                    if let Some(parent_id) = pending_ellipsis_click {
                        actions.push(SunburstAction::DrillDown {
                            node_id: parent_id,
                            from_arc: (0.0, 0.0, 0.0, 0.0),
                        });
                        self.context_menu = None;
                    }

                    if let Some((node_id, ctrl, shift)) = pending_click {
                        if !marquee_active_or_finished {
                            self.apply_click_selection(&visible_node_ids, node_id, ctrl, shift);
                            actions.push(SunburstAction::Select(node_id));
                            self.context_menu = None;
                        }
                    }

                    if let Some(TableRow::Node {
                        node_id, is_dir, ..
                    }) = pending_double_click
                    {
                        if is_dir {
                            actions.push(SunburstAction::DrillDown {
                                node_id,
                                from_arc: (0.0, 0.0, 0.0, 0.0),
                            });
                        } else if !tree
                            .node(node_id)
                            .is_some_and(|n| n.flags.is_hidden_space())
                        {
                            actions.push(SunburstAction::QuickPreview(node_id));
                        }
                        self.context_menu = None;
                    }
                }

                if let Some((node_id, pos)) = right_clicked_row {
                    let covered = is_effectively_selected(
                        tree,
                        &self.selected_nodes,
                        node_id,
                        state.current_root,
                    );
                    if !covered && self.selected_nodes.len() <= 1 {
                        self.selected_nodes.clear();
                        self.selected_nodes.insert(node_id);
                        self.selection_anchor = Some(node_id);
                    }
                    actions.push(SunburstAction::Select(node_id));
                    self.context_menu = Some(TableContextMenu {
                        primary_node: node_id,
                        pos,
                        tree_generation_id: tree.generation_id,
                        tree_revision: state.tree_revision,
                        root_id: state.current_root,
                    });
                    opened_menu_this_frame = true;
                } else if !menu_open && !clicked_any_row {
                    let empty_clicked = ui.input(|i| {
                        i.pointer.primary_clicked()
                            && i.pointer
                                .interact_pos()
                                .is_some_and(|p| body_avail.contains(p))
                    });
                    if empty_clicked && !marquee_active_or_finished {
                        self.clear_selection();
                        self.context_menu = None;
                    }
                }

                if let Some(h) = hovered_row_node {
                    if state.hovered_node != Some(h) {
                        actions.push(SunburstAction::Hover(Some(h)));
                    }
                }
                    });
            });

        if let Some(menu) = self.context_menu.clone() {
            let valid = menu.tree_generation_id == tree.generation_id
                && menu.tree_revision == state.tree_revision
                && menu.root_id == state.current_root;
            if !valid
                || !show_table_context_menu(
                    ui.ctx(),
                    &menu,
                    &self.selected_nodes,
                    state,
                    tree,
                    palette,
                    policy,
                    strings,
                    opened_menu_this_frame,
                    &mut actions,
                    streamer_mode,
                )
            {
                self.context_menu = None;
            }
        }

        actions
    }

    fn paint_header_row(
        &mut self,
        ui: &mut Ui,
        cols: &ColumnWidths,
        palette: &ThemePalette,
        strings: &dyn TroyStrings,
    ) {
        let primary = to_color32(palette.text_primary);
        let accent = to_color32(palette.accent_primary);
        let divider = scale_alpha(primary, 0.24);
        let header_bg = scale_alpha(accent, if palette.is_dark { 0.16 } else { 0.11 });
        let header_border = scale_alpha(accent, if palette.is_dark { 0.45 } else { 0.35 });

        egui::Frame::NONE
            .fill(header_bg)
            .stroke(Stroke::new(1.0, header_border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(0, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let specs = [
                        (0usize, TableSortColumn::Name, strings.table_col_name(), cols.name, Align::LEFT),
                        (1usize, TableSortColumn::Type, strings.table_col_type(), cols.kind, Align::LEFT),
                        (2usize, TableSortColumn::Size, strings.table_col_size(), cols.size, Align::RIGHT),
                        (
                            3usize,
                            TableSortColumn::Created,
                            strings.table_col_created(),
                            cols.created,
                            Align::LEFT,
                        ),
                        (
                            4usize,
                            TableSortColumn::Modified,
                            strings.table_col_modified(),
                            cols.modified,
                            Align::LEFT,
                        ),
                        (5usize, TableSortColumn::Owner, strings.table_col_owner(), cols.owner, Align::LEFT),
                    ];
                    for (idx, col, label, width, align) in specs {
                        let active = self.sort_column == col;
                        let (rect, resp) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
                        let handle_rect = Rect::from_min_max(
                            pos2(rect.right() - 4.0, rect.top()),
                            pos2(rect.right() + 4.0, rect.bottom()),
                        );
                        let handle_resp = ui.interact(
                            handle_rect,
                            ui.make_persistent_id(("troy_table_col_resize", idx)),
                            Sense::click_and_drag(),
                        );
                        let resizing = handle_resp.hovered() || handle_resp.dragged();
                        if resizing {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                        }
                        if handle_resp.dragged() {
                            let cur = self.col_widths[idx].unwrap_or(width);
                            let min_w = ColumnWidths::min_width(idx);
                            let next = (cur + handle_resp.drag_delta().x).clamp(min_w, 900.0);
                            if self.col_widths[idx].is_none_or(|prev| (prev - next).abs() > 0.01) {
                                self.col_widths[idx] = Some(next);
                                self.col_widths_dirty = true;
                            }
                        }
                        if handle_resp.double_clicked() && self.col_widths[idx].is_some() {
                            self.col_widths[idx] = None;
                            self.col_widths_dirty = true;
                        }

                        if resp.hovered() && !resizing {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(4),
                                scale_alpha(accent, if palette.is_dark { 0.14 } else { 0.10 }),
                            );
                        }
                        let text_rect = Rect::from_min_max(
                            pos2(rect.left() + 6.0, rect.top()),
                            pos2(
                                rect.right() - if active { 20.0 } else { 8.0 },
                                rect.bottom(),
                            ),
                        );
                        let align2 = if align == Align::RIGHT {
                            Align2::RIGHT_CENTER
                        } else {
                            Align2::LEFT_CENTER
                        };
                        let color = if active { accent } else { primary };
                        paint_clipped_text(
                            ui,
                            text_rect,
                            label.as_ref(),
                            align2,
                            FontId::proportional(13.5),
                            color,
                        );
                        if active {
                            crate::widgets::icon(
                                ui.painter(),
                                pos2(rect.right() - 12.0, rect.center().y),
                                if self.sort_ascending {
                                    crate::widgets::Icon::Up
                                } else {
                                    crate::widgets::Icon::Down
                                },
                                color,
                            );
                        }
                        let sep_color = if resizing { accent } else { divider };
                        ui.painter().line_segment(
                            [
                                pos2(rect.right() - 0.5, rect.top() + 4.0),
                                pos2(rect.right() - 0.5, rect.bottom() - 4.0),
                            ],
                            Stroke::new(if resizing { 2.0 } else { 1.0 }, sep_color),
                        );
                        if resp.clicked() && !resizing {
                            self.toggle_sort(col);
                        }
                    }
                });
            });
    }

    fn handle_marquee_selection(
        &mut self,
        ui: &mut Ui,
        body_rect: Rect,
        rows: &[TableRow],
        row_rects: &[(Rect, usize)],
        palette: &ThemePalette,
    ) -> bool {
        let (pressed, down, pos, ctrl) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
                i.modifiers.ctrl || i.modifiers.command,
            )
        });

        if pressed {
            if let Some(p) = pos {
                if body_rect.contains(p) {
                    self.marquee = Some(MarqueeDrag {
                        origin: p,
                        current: p,
                        ctrl_held: ctrl,
                        base_selection: self.selected_nodes.clone(),
                        active: false,
                    });
                }
            }
        }

        let mut was_active = false;
        if down {
            if let (Some(drag), Some(p)) = (self.marquee.as_mut(), pos) {
                drag.current = pos2(
                    p.x.clamp(body_rect.left(), body_rect.right()),
                    p.y.clamp(body_rect.top(), body_rect.bottom()),
                );
                if !drag.active && drag.origin.distance(drag.current) >= DRAG_THRESHOLD_PX {
                    drag.active = true;
                }
                if drag.active {
                    was_active = true;
                    let sel_rect = Rect::from_two_pos(drag.origin, drag.current);
                    let orange = staged_color(palette);
                    ui.painter().rect_filled(
                        sel_rect,
                        CornerRadius::same(3),
                        scale_alpha(orange, 0.20),
                    );
                    ui.painter().rect_stroke(
                        sel_rect,
                        CornerRadius::same(3),
                        Stroke::new(1.0, scale_alpha(orange, 0.85)),
                        StrokeKind::Inside,
                    );

                    if drag.ctrl_held {
                        self.selected_nodes = drag.base_selection.clone();
                    } else {
                        self.selected_nodes.clear();
                    }

                    let mut last_hit = None;
                    for &(r_rect, row_idx) in row_rects {
                        if r_rect.max.y >= sel_rect.min.y && r_rect.min.y <= sel_rect.max.y {
                            if let Some(TableRow::Node { node_id, .. }) = rows.get(row_idx) {
                                if drag.ctrl_held {
                                    if !self.selected_nodes.remove(node_id) {
                                        self.selected_nodes.insert(*node_id);
                                    }
                                } else {
                                    self.selected_nodes.insert(*node_id);
                                }
                                last_hit = Some(*node_id);
                            }
                        }
                    }
                    if let Some(hit) = last_hit {
                        self.selection_anchor = Some(hit);
                    }
                }
            }
        } else if let Some(prev) = self.marquee.take() {
            was_active = prev.active;
        }
        was_active
    }
}

struct ColumnWidths {
    name: f32,
    kind: f32,
    size: f32,
    created: f32,
    modified: f32,
    owner: f32,
    total: f32,
}

impl ColumnWidths {
    fn min_width(index: usize) -> f32 {
        match index {
            0 => 120.0,
            3 | 4 => 90.0,
            _ => 64.0,
        }
    }

    fn compute(avail: f32, overrides: &[Option<f32>; 6]) -> Self {
        let kind = overrides[1].unwrap_or(112.0);
        let size = overrides[2].unwrap_or(92.0);
        let created = overrides[3].unwrap_or(136.0);
        let modified = overrides[4].unwrap_or(136.0);
        let owner = overrides[5].unwrap_or(116.0);
        let fixed = kind + size + created + modified + owner;
        let name = overrides[0].unwrap_or_else(|| (avail - fixed).max(180.0));
        Self {
            name,
            kind,
            size,
            created,
            modified,
            owner,
            total: name + fixed,
        }
    }
}

#[must_use]
fn is_folder_node(tree: &ScanTree, id: NodeId) -> bool {
    tree.node(id).is_some_and(|n| {
        n.flags.is_dir() || n.flags.is_hidden_space() || n.flags.is_restricted()
    })
}

#[must_use]
pub fn is_effectively_selected(
    tree: &ScanTree,
    selected: &BTreeSet<NodeId>,
    node_id: NodeId,
    root_id: NodeId,
) -> bool {
    if selected.is_empty() {
        return false;
    }
    if selected.contains(&node_id) {
        return true;
    }
    let mut cur = tree.node(node_id).and_then(|n| n.parent);
    while let Some(parent_id) = cur {
        if selected.contains(&parent_id) {
            return true;
        }
        if parent_id == root_id {
            break;
        }
        cur = tree.node(parent_id).and_then(|n| n.parent);
    }
    false
}

fn folder_contains_matching_file(
    state: &AppState,
    tree: &ScanTree,
    folder_id: NodeId,
    target_category: Option<FileCategory>,
    folder_totals: &HashMap<NodeId, CategoryTotals>,
) -> bool {
    if let Some(totals) = folder_totals.get(&folder_id) {
        let group = match target_category {
            Some(cat) => LegendGroup::Type(cat),
            None => LegendGroup::Files,
        };
        let (bytes, count) = totals.summary(group);
        return bytes > 0 || count > 0;
    }
    let owner_active = state.is_owner_filter_active();
    let mut stack: Vec<NodeId> = tree.children(folder_id).collect();
    while let Some(id) = stack.pop() {
        let Some(node) = tree.node(id) else {
            continue;
        };
        if node.flags.is_removed() {
            continue;
        }
        if owner_active && state.effective_node_bytes(id) == 0 && !state.has_visible_children(id) {
            continue;
        }
        if node.flags.is_dir() {
            for child in tree.children(id) {
                stack.push(child);
            }
        } else if !node.flags.is_hidden_space() {
            match target_category {
                None => return true,
                Some(cat) if FileCategory::from_name(tree.name(id)) == cat => return true,
                Some(_) => {}
            }
        }
    }
    false
}

fn node_matches_legend_filter(
    state: &AppState,
    tree: &ScanTree,
    id: NodeId,
    group: LegendGroup,
    folder_totals: &HashMap<NodeId, CategoryTotals>,
) -> bool {
    let is_dir = is_folder_node(tree, id);
    match group {
        LegendGroup::Folders => is_dir,
        LegendGroup::Files => {
            if !is_dir {
                true
            } else {
                folder_contains_matching_file(state, tree, id, None, folder_totals)
            }
        }
        LegendGroup::Type(cat) => {
            if !is_dir {
                FileCategory::from_name(tree.name(id)) == cat
            } else {
                folder_contains_matching_file(state, tree, id, Some(cat), folder_totals)
            }
        }
    }
}

fn darken_color(c: Color32, factor: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (f32::from(c.r()) * factor).clamp(0.0, 255.0) as u8,
        (f32::from(c.g()) * factor).clamp(0.0, 255.0) as u8,
        (f32::from(c.b()) * factor).clamp(0.0, 255.0) as u8,
        c.a(),
    )
}

fn lighten_color(c: Color32, amount: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (f32::from(c.r()) + (255.0 - f32::from(c.r())) * amount).clamp(0.0, 255.0) as u8,
        (f32::from(c.g()) + (255.0 - f32::from(c.g())) * amount).clamp(0.0, 255.0) as u8,
        (f32::from(c.b()) + (255.0 - f32::from(c.b())) * amount).clamp(0.0, 255.0) as u8,
        c.a(),
    )
}

fn paint_folder_icon(painter: &egui::Painter, c: Pos2, color: Color32, is_dark: bool) {
    let back_fill = darken_color(color, 0.78);
    let outline = if is_dark {
        darken_color(color, 0.55)
    } else {
        darken_color(color, 0.65)
    };
    let tab_points = vec![
        c + vec2(-6.5, -2.5),
        c + vec2(-6.5, -5.0),
        c + vec2(-1.8, -5.0),
        c + vec2(-0.2, -3.2),
        c + vec2(6.5, -3.2),
        c + vec2(6.5, -2.5),
    ];
    painter.add(egui::Shape::convex_polygon(
        tab_points,
        back_fill,
        Stroke::NONE,
    ));

    let body = Rect::from_min_max(c + vec2(-6.5, -3.0), c + vec2(6.5, 5.2));
    painter.rect_filled(body, CornerRadius::same(2), color);

    let highlight = Rect::from_min_max(c + vec2(-5.5, -2.2), c + vec2(5.5, -1.0));
    painter.rect_filled(
        highlight,
        CornerRadius::same(1),
        scale_alpha(lighten_color(color, 0.35), 0.7),
    );

    let contour = vec![
        c + vec2(-6.5, 4.4),
        c + vec2(-6.5, -5.0),
        c + vec2(-1.8, -5.0),
        c + vec2(-0.2, -3.2),
        c + vec2(6.5, -3.2),
        c + vec2(6.5, 4.4),
        c + vec2(5.7, 5.2),
        c + vec2(-5.7, 5.2),
        c + vec2(-6.5, 4.4),
    ];
    painter.add(egui::Shape::line(contour, Stroke::new(1.0, outline)));
}

fn node_badge_color(
    tree: &ScanTree,
    id: NodeId,
    depth: usize,
    palette: &ThemePalette,
) -> Color32 {
    let Some(node) = tree.node(id) else {
        return to_color32(palette.text_secondary);
    };
    if node.flags.is_dir() {
        if palette.is_dark {
            Color32::from_rgb(0xF0, 0xC0, 0x40)
        } else {
            Color32::from_rgb(0xE6, 0xAE, 0x24)
        }
    } else {
        let cat = FileCategory::from_name(tree.name(id));
        to_color32(palette.map_file_color(cat, depth, 0).to_srgba8())
    }
}

#[must_use]
pub fn node_type_label(tree: &ScanTree, id: NodeId, strings: &dyn TroyStrings) -> String {
    let Some(node) = tree.node(id) else {
        return "—".to_owned();
    };
    if node.flags.is_hidden_space() {
        return strings.readout_badge_hidden_space().into_owned();
    }
    if node.flags.is_dir() {
        return strings.table_type_folder().into_owned();
    }
    let name = tree.name(id);
    let cat = FileCategory::from_name(name);
    let cat_label = strings.legend_category_label(cat);
    if let Some((stem, ext)) = name.rsplit_once('.') {
        if !stem.is_empty() && !ext.is_empty() && ext.len() <= 8 {
            return format!("{} · {}", ext.to_ascii_uppercase(), cat_label);
        }
    }
    cat_label.into_owned()
}

fn system_time_to_unix_secs(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).ok(),
        Err(err) => i64::try_from(err.duration().as_secs()).ok().map(|s| -s),
    }
}

fn read_node_timestamps(tree: &ScanTree, node_id: NodeId) -> CachedTimestamps {
    let Some(node) = tree.node(node_id) else {
        return CachedTimestamps::default();
    };
    if node.flags.is_hidden_space() || node.flags.is_aggregated_tail() {
        return CachedTimestamps::default();
    }
    let path = tree.full_path(node_id);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return CachedTimestamps::default();
    };
    CachedTimestamps {
        created_unix_secs: meta.created().ok().and_then(system_time_to_unix_secs),
        modified_unix_secs: meta.modified().ok().and_then(system_time_to_unix_secs),
    }
}

fn paint_clipped_text(
    ui: &Ui,
    rect: Rect,
    text: &str,
    align: Align2,
    font: FontId,
    color: Color32,
) {
    if rect.width() <= 2.0 {
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    let anchor = match align {
        Align2::RIGHT_CENTER => pos2(rect.right(), rect.center().y),
        Align2::CENTER_CENTER => rect.center(),
        _ => pos2(rect.left(), rect.center().y),
    };
    painter.text(anchor, align, text, font, color);
}

pub(crate) fn paint_view_mode_switcher(
    ui: &mut Ui,
    mode: &mut MapViewMode,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> Rect {
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);

    let frame_resp = egui::Frame::NONE
        .fill(scale_alpha(to_color32(palette.surface), 0.92))
        .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(3))
        .show(ui, |ui| {
            let total_w = ui.available_width().max(120.0);
            let btn_w = ((total_w - 4.0) * 0.5).max(56.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (target, label) in [
                    (MapViewMode::Diagram, strings.view_mode_diagram()),
                    (MapViewMode::Table, strings.view_mode_table()),
                ] {
                    let active = *mode == target;
                    let fill = if active {
                        scale_alpha(accent, if palette.is_dark { 0.34 } else { 0.22 })
                    } else {
                        Color32::TRANSPARENT
                    };
                    let stroke = if active {
                        Stroke::new(1.0, scale_alpha(accent, 0.85))
                    } else {
                        Stroke::NONE
                    };
                    let text_color = if active { primary } else { muted };
                    let btn = egui::Button::new(
                        RichText::new(label.as_ref())
                            .size(11.0)
                            .strong()
                            .color(text_color),
                    )
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(vec2(btn_w, 24.0));
                    if ui.add(btn).clicked() {
                        *mode = target;
                    }
                }
            });
        });
    frame_resp.response.rect
}

#[allow(clippy::too_many_arguments)]
fn show_table_context_menu(
    ctx: &egui::Context,
    menu: &TableContextMenu,
    selected_nodes: &BTreeSet<NodeId>,
    state: &AppState,
    tree: &ScanTree,
    palette: &ThemePalette,
    policy: Option<&dyn troy_platform::SystemPathsPolicy>,
    strings: &dyn TroyStrings,
    opened_this_frame: bool,
    actions: &mut Vec<SunburstAction>,
    streamer_mode: bool,
) -> bool {
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let orange = staged_color(palette);

    let Some(primary_node_data) = tree.node(menu.primary_node) else {
        return false;
    };
    if primary_node_data.flags.is_removed() {
        return false;
    }
    let flags: NodeFlags = primary_node_data.flags;

    let targets: Vec<NodeId> = if selected_nodes.len() > 1 {
        selected_nodes.iter().copied().collect()
    } else {
        vec![menu.primary_node]
    };
    let multi = targets.len() > 1;

    let mut close_menu = false;
    let area_resp = egui::Area::new(Id::NULL.with("troy_table_context_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(menu.pos)
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::same(6))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 6],
                    blur: 18,
                    spread: 0,
                    color: Color32::from_black_alpha(if palette.is_dark { 140 } else { 45 }),
                })
                .show(ui, |ui| {
                    ui.set_min_width(210.0);
                    ui.set_max_width(280.0);
                    ui.spacing_mut().item_spacing.y = 3.0;

                    let header_title = if multi {
                        strings.table_selected_count(targets.len())
                    } else if streamer_mode {
                        mask_path_for_streamer(
                            &tree.full_path(menu.primary_node).to_string_lossy(),
                            strings.streamer_hidden_label().as_ref(),
                        )
                    } else {
                        tree.name(menu.primary_node).to_owned()
                    };
                    let total_bytes: u64 = targets
                        .iter()
                        .map(|&id| state.effective_node_bytes(id))
                        .sum();
                    let header_size = format_size(total_bytes, state.size_unit);

                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&header_title).small().strong().color(primary),
                            )
                            .truncate(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(&header_size).small().color(muted));
                        });
                    });
                    ui.separator();

                    let btn_w = ui.available_width();
                    let countdown = state.collector.is_countdown_active();

                    if multi {
                        let eligible: Vec<NodeId> = targets
                            .iter()
                            .copied()
                            .filter(|&id| selection::available(state, id, policy))
                            .collect();
                        let all_staged = !eligible.is_empty()
                            && eligible.iter().all(|&id| state.collector.contains_node(id));
                        let may_toggle = !eligible.is_empty() && !countdown;
                        let toggle_label = if countdown {
                            strings.sb_busy_countdown().into_owned()
                        } else if all_staged {
                            format!("×  {}", strings.tooltip_remove_from_collector())
                        } else if may_toggle {
                            format!("+  {}", strings.ctx_add_to_collector())
                        } else {
                            strings.tooltip_cannot_add_collector().into_owned()
                        };
                        let toggle_text = if all_staged && may_toggle {
                            RichText::new(&toggle_label).strong().color(orange)
                        } else if may_toggle {
                            RichText::new(&toggle_label).strong().color(primary)
                        } else {
                            RichText::new(&toggle_label).color(muted)
                        };
                        if ui
                            .add_enabled(
                                may_toggle,
                                egui::Button::new(toggle_text).min_size(vec2(btn_w, 26.0)),
                            )
                            .clicked()
                        {
                            actions.push(SunburstAction::SetMarks(eligible, !all_staged));
                            close_menu = true;
                        }
                    } else {
                        let node_id = menu.primary_node;
                        let is_staged = state.collector.contains_node(node_id);
                        let covered_by_parent = state
                            .collector
                            .covering_node(tree, node_id)
                            .is_some_and(|owner| owner != node_id);
                        let in_flight = state
                            .collector
                            .covering_in_flight_node(tree, node_id)
                            .is_some();
                        let blocked = state.collector.is_blocked_by_in_flight(tree, node_id);
                        let locked = blocked || countdown;
                        let protected =
                            policy.is_some_and(|p| p.check(&tree.full_path(node_id)).is_err());
                        let may_toggle = !in_flight
                            && !covered_by_parent
                            && !locked
                            && (is_staged
                                || !(protected
                                    || flags.is_hidden_space()
                                    || flags.is_protected()
                                    || flags.is_hardlink_secondary()));

                        let toggle_label = if in_flight || blocked {
                            strings.tooltip_busy_in_task().into_owned()
                        } else if countdown {
                            strings.sb_busy_countdown().into_owned()
                        } else if covered_by_parent {
                            strings.tooltip_included_with_parent().into_owned()
                        } else if is_staged {
                            format!("×  {}", strings.tooltip_remove_from_collector())
                        } else if protected {
                            strings.tooltip_protected_path().into_owned()
                        } else if !may_toggle {
                            strings.tooltip_cannot_add_collector().into_owned()
                        } else {
                            format!("+  {}", strings.ctx_add_to_collector())
                        };

                        let toggle_text = if is_staged && may_toggle {
                            RichText::new(&toggle_label).strong().color(orange)
                        } else if may_toggle {
                            RichText::new(&toggle_label).strong().color(primary)
                        } else {
                            RichText::new(&toggle_label).color(muted)
                        };
                        if ui
                            .add_enabled(
                                may_toggle,
                                egui::Button::new(toggle_text).min_size(vec2(btn_w, 26.0)),
                            )
                            .clicked()
                        {
                            actions.push(SunburstAction::Select(node_id));
                            actions.push(SunburstAction::SetMarks(vec![node_id], !is_staged));
                            close_menu = true;
                        }
                    }

                    let node_id = menu.primary_node;
                    let in_flight = state
                        .collector
                        .covering_in_flight_node(tree, node_id)
                        .is_some();
                    let blocked = state.collector.is_blocked_by_in_flight(tree, node_id);
                    let locked = blocked || countdown;
                    let directory =
                        flags.is_dir() || flags.is_hidden_space() || flags.is_restricted();
                    let can_open = directory
                        && !in_flight
                        && (!state.is_owner_filter_active() || state.has_visible_children(node_id));

                    if can_open
                        && ui
                            .add(
                                egui::Button::new(strings.open_folder().as_ref())
                                    .min_size(vec2(btn_w, 24.0)),
                            )
                            .clicked()
                    {
                        actions.push(SunburstAction::DrillDown {
                            node_id,
                            from_arc: (0.0, 0.0, 0.0, 0.0),
                        });
                        close_menu = true;
                    }

                    if !flags.is_hidden_space()
                        && ui
                            .add(
                                egui::Button::new(strings.quick_preview_action().as_ref())
                                    .min_size(vec2(btn_w, 24.0)),
                            )
                            .clicked()
                    {
                        actions.push(SunburstAction::QuickPreview(node_id));
                        close_menu = true;
                    }

                    if !flags.is_hidden_space()
                        && ui
                            .add(
                                egui::Button::new(strings.reveal_in_file_manager().as_ref())
                                    .min_size(vec2(btn_w, 24.0)),
                            )
                            .clicked()
                    {
                        actions.push(SunburstAction::RevealInFileManager(node_id));
                        close_menu = true;
                    }

                    if flags.is_dir()
                        && ui
                            .add_enabled(
                                !locked,
                                egui::Button::new(strings.rescan_folder_action().as_ref())
                                    .min_size(vec2(btn_w, 24.0)),
                            )
                            .clicked()
                    {
                        actions.push(SunburstAction::RescanFolder(node_id));
                        close_menu = true;
                    }
                });
        });

    if close_menu {
        return false;
    }

    if !opened_this_frame {
        let clicked_outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_none_or(|p| !area_resp.response.rect.contains(p))
        });
        if clicked_outside {
            return false;
        }
    }

    true
}


