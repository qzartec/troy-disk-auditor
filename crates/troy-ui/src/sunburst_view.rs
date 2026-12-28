mod callout;

use crate::host::mask_path_for_streamer;
use crate::map_key::{CategoryTotals, LegendGroup, LegendLayout};
use crate::selection;
use crate::strings::{DefaultEnglishStrings, TroyStrings};
use crate::widgets::{icon, line, title, Icon};
use egui::{pos2, vec2, FontId, Rect, StrokeKind};
use std::f32::consts::{FRAC_PI_2, TAU};

use egui::epaint::{Mesh, Vertex};
use egui::{Align2, Color32, Painter, Pos2, Sense, Shape, Stroke, Ui};
use troy_model::{format_percent, format_size, MotionPreset, NodeId, ScanTree, ThemePalette};
use troy_state::AppState;
use troy_sunburst::{
    GeometryCacheKey, HitResult, LayoutCache, Point2, SectorKind, SunburstConfig, SunburstLayout,
    SunburstSector,
};

use crate::theme::{gauge_color, paint_ambient_glow, scale_alpha, theme_hash, to_color32};

#[derive(Debug, Clone, PartialEq)]
pub enum SunburstAction {
    Hover(Option<NodeId>),
    Select(NodeId),
    SetMarks(Vec<NodeId>, bool),
    DrillDown {
        node_id: NodeId,
        from_arc: (f32, f32, f32, f32),
    },
    StepUp,
    ExpandSmallerObjects,
    StageToCollector {
        node_id: NodeId,
        arc_points: (Point2, Point2, Point2),
    },
    ContextMenu {
        node_id: NodeId,
        pos: Pos2,
    },
    QuickPreview(NodeId),
    RevealInFileManager(NodeId),
    RescanFolder(NodeId),
}

const SECONDARY_PLAQUE_MIN_HEIGHT: f32 = 110.0;
const MIN_ZOOM_SCALE: f32 = 0.5;
const MAX_ZOOM_SCALE: f32 = 8.0;
const KB_ZOOM_STEP: f32 = 1.25;

#[derive(Debug, Clone, Copy)]
enum ContextMenuTarget {
    Sector {
        node_id: NodeId,
        from_arc: (f32, f32, f32, f32),
    },
    Canvas,
}

#[derive(Debug, Clone, Copy)]
struct SectorContextMenu {
    target: ContextMenuTarget,
    pos: Pos2,
    tree_generation_id: u64,
    tree_revision: u64,
    root_id: NodeId,
}

#[derive(Clone, Copy, Default)]
struct SectorFade {
    start: f64,
    from: f32,
    target: f32,
}

impl SectorFade {
    fn value(&self, time: f64) -> f32 {
        let t = ((time - self.start) / 0.12).clamp(0., 1.) as f32;
        self.from + (self.target - self.from) * (t * t * (3. - 2. * t))
    }

    fn update(&mut self, time: f64, target: f32, animate: bool) -> f32 {
        if !animate {
            self.from = target;
            self.target = target;
        } else if self.target != target {
            self.from = self.value(time);
            self.start = time;
            self.target = target;
        }
        self.value(time)
    }
}

pub struct SunburstRenderer {
    pub layout_cache: LayoutCache,
    pub config: SunburstConfig,
    pub streamer_mode: bool,
    sunburst_owns_hover: bool,
    sunburst_hovered_node: Option<NodeId>,
    fades: Vec<SectorFade>,
    map_key: crate::map_key::MapKey,
    callout: callout::Callout,
    base_mesh: Mesh,
    overlay_mesh: Mesh,
    base_mesh_key: Option<GeometryCacheKey>,
    base_mesh_builds: u64,
    overlay_draws: u64,
    sweep: Option<Sweep>,
    totals_scope: (u64, u64, NodeId),
    folder_totals: std::collections::HashMap<NodeId, CategoryTotals>,
    zoom_scale: f32,
    pan_offset: egui::Vec2,
    panning: bool,
    last_zoom_scope: (u64, NodeId),
    collector_rev: u64,
    context_menu: Option<SectorContextMenu>,
    view_mode: crate::table_view::MapViewMode,
    table_view: crate::table_view::TableViewState,
}

impl Default for SunburstRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl SunburstRenderer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            layout_cache: LayoutCache::new(),
            config: SunburstConfig {
                inner_radius_ratio: 0.30,
                sector_gap_px: 1.6,
                ..Default::default()
            },
            streamer_mode: false,
            sunburst_owns_hover: false,
            sunburst_hovered_node: None,
            fades: Vec::new(),
            map_key: Default::default(),
            callout: Default::default(),
            base_mesh: Mesh::default(),
            overlay_mesh: Mesh::default(),
            base_mesh_key: None,
            base_mesh_builds: 0,
            overlay_draws: 0,
            sweep: None,
            totals_scope: (u64::MAX, u64::MAX, NodeId::ROOT),
            folder_totals: std::collections::HashMap::new(),
            zoom_scale: 1.0,
            pan_offset: egui::Vec2::ZERO,
            panning: false,
            last_zoom_scope: (u64::MAX, NodeId::ROOT),
            collector_rev: u64::MAX,
            context_menu: None,
            view_mode: crate::table_view::MapViewMode::Diagram,
            table_view: crate::table_view::TableViewState::new(),
        }
    }

    #[must_use]
    pub const fn view_mode(&self) -> crate::table_view::MapViewMode {
        self.view_mode
    }

    pub fn set_view_mode(&mut self, mode: crate::table_view::MapViewMode) {
        self.view_mode = mode;
    }

    #[must_use]
    pub const fn table_col_widths(&self) -> [Option<f32>; 6] {
        self.table_view.col_widths()
    }

    pub fn set_table_col_widths(&mut self, widths: [Option<f32>; 6]) {
        self.table_view.set_col_widths(widths);
    }

    pub fn take_table_col_widths_dirty(&mut self) -> bool {
        self.table_view.take_col_widths_dirty()
    }

    #[must_use]
    pub const fn base_mesh_builds(&self) -> u64 {
        self.base_mesh_builds
    }

    #[must_use]
    pub const fn overlay_draws(&self) -> u64 {
        self.overlay_draws
    }

    #[must_use]
    pub const fn zoom_scale(&self) -> f32 {
        self.zoom_scale
    }

    #[must_use]
    pub const fn pan_offset(&self) -> egui::Vec2 {
        self.pan_offset
    }

    #[must_use]
    pub fn is_zoomed_or_panned(&self) -> bool {
        (self.zoom_scale - 1.0).abs() > 1e-3 || self.pan_offset.length() > 0.5
    }

    #[must_use]
    pub fn is_legend_highlighting(&self) -> bool {
        self.map_key.is_highlighting()
    }

    fn invalidate_layout(&mut self) {
        self.layout_cache.invalidate();
        self.callout.invalidate_placement();
        self.fades.clear();
        self.base_mesh_key = None;
    }

    pub fn reset_zoom(&mut self) {
        if self.is_zoomed_or_panned() || self.panning {
            self.zoom_scale = 1.0;
            self.pan_offset = egui::Vec2::ZERO;
            self.panning = false;
            self.invalidate_layout();
        }
    }

    fn apply_zoom_factor(
        &mut self,
        factor: f32,
        anchor: Pos2,
        base_center: Pos2,
        base_max_radius: f32,
        area_size: egui::Vec2,
    ) {
        if !factor.is_finite() || factor <= 0.0 || (factor - 1.0).abs() < 1e-4 {
            return;
        }
        let old_scale = self.zoom_scale;
        let mut new_scale = (old_scale * factor).clamp(MIN_ZOOM_SCALE, MAX_ZOOM_SCALE);
        if (old_scale - 1.0).signum() != (new_scale - 1.0).signum()
            && (new_scale - 1.0).abs() < 0.04
        {
            new_scale = 1.0;
        }
        let ratio = new_scale / old_scale.max(1e-4);
        if (ratio - 1.0).abs() > 1e-5 {
            let old_center = base_center + self.pan_offset;
            let new_center = anchor - (anchor - old_center) * ratio;
            self.pan_offset = clamp_pan_offset(
                new_center - base_center,
                base_max_radius * new_scale,
                area_size,
            );
            self.zoom_scale = new_scale;
            if (self.zoom_scale - 1.0).abs() < 1e-4 && self.pan_offset.length() < 4.0 {
                self.pan_offset = egui::Vec2::ZERO;
            }
            self.invalidate_layout();
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        state: &AppState,
        palette: &ThemePalette,
    ) -> Vec<SunburstAction> {
        self.show_with_policy_and_strings(ui, state, palette, None, None, &DefaultEnglishStrings)
    }

    pub(crate) fn show_with_policy_and_strings(
        &mut self,
        ui: &mut Ui,
        state: &AppState,
        palette: &ThemePalette,
        policy: Option<&dyn troy_platform::SystemPathsPolicy>,
        owner_actions: Option<&mut Vec<crate::backup_ui::OwnerFilterAction>>,
        strings: &dyn TroyStrings,
    ) -> Vec<SunburstAction> {
        let mut actions = Vec::new();
        let avail = ui.available_size();
        let avail_w = avail.x.max(1.0);
        let hover_bar_h = 42.;
        let diagram_h = (avail.y - hover_bar_h - 8.).max(1.);
        let (area, response) =
            ui.allocate_exact_size(vec2(avail_w, diagram_h), Sense::click_and_drag());
        let hover_rect = Rect::from_min_size(
            area.left_bottom() + vec2(0., 8.),
            vec2(avail_w, hover_bar_h),
        );
        let compact = area.width() < 320. || area.height() < 200.;
        let mut rect = area;
        let mut legend_col_w = 0.0_f32;
        if compact {
            rect.min.y = (rect.min.y + (rect.height() * 0.25).min(28.)).min(rect.max.y);
        } else {
            let desired_legend_w = crate::map_key::vertical_legend_width(ui, strings);
            legend_col_w = desired_legend_w.min((area.width() * 0.34).max(120.0));
            let naive_radius = (area.width().min(area.height()) * 0.5 - 18.).max(16.);
            let naive_donut_left = area.center().x - naive_radius;
            if naive_donut_left < area.left() + legend_col_w + 12.0 {
                rect.min.x = (area.left() + legend_col_w)
                    .min(area.right() - 64.0)
                    .max(area.left());
            }
        }
        let painter = ui.painter_at(area);

        let Some(tree) = &state.tree else {
            self.reset_zoom();
            self.last_zoom_scope = (u64::MAX, NodeId::ROOT);
            self.callout = Default::default();
            self.sunburst_owns_hover = false;
            self.sunburst_hovered_node = None;
            self.map_key.release_pointer();
            return actions;
        };

        let tree_gen = tree.generation_id();
        let zoom_scope = (tree_gen, state.current_root);
        if self.last_zoom_scope != zoom_scope {
            if self.last_zoom_scope.0 != zoom_scope.0 {
                self.sunburst_owns_hover = false;
                self.sunburst_hovered_node = None;
                self.context_menu = None;
                self.invalidate_layout();
            }
            self.map_key.release_pointer();
            self.last_zoom_scope = zoom_scope;
            self.reset_zoom();
        }

        if state.hovered_node.is_none() && self.sunburst_owns_hover {
            self.sunburst_owns_hover = false;
            self.sunburst_hovered_node = None;
        }

        if self.view_mode == crate::table_view::MapViewMode::Table {
            let full_area = area.union(hover_rect);
            let table_painter = ui.painter_at(full_area);
            let show_secondary = full_area.height() >= SECONDARY_PLAQUE_MIN_HEIGHT;

            let scope = (tree_gen, state.tree_revision, state.current_root);
            if self.totals_scope != scope {
                if self.totals_scope.0 != tree_gen || self.totals_scope.1 != state.tree_revision {
                    self.map_key.clear_pinned();
                }
                self.folder_totals = compute_folder_totals(
                    state,
                    tree,
                    state.current_root,
                    self.config.max_rings.saturating_add(2),
                );
                self.totals_scope = scope;
            }
            let root_totals = self
                .folder_totals
                .get(&state.current_root)
                .copied()
                .unwrap_or_default();

            let mut legend_area = full_area;
            let left_col_w = if !compact && full_area.width() >= 520.0 {
                legend_col_w.max(208.0).min(full_area.width() * 0.30)
            } else {
                0.0
            };
            if left_col_w > 0.0 {
                legend_area.max.x = (full_area.left() + left_col_w).min(full_area.right());
                if let Some(out_owners) = owner_actions.filter(|_| show_secondary) {
                    if state.owner_indexing || !state.owner_totals.is_empty() {
                        let panel_w = (left_col_w - 8.0).clamp(140.0, 210.0);
                        let max_panel_h = (full_area.height() - 310.0).clamp(84.0, 210.0);
                        let owner_rect = clamp_overlay_rect(
                            Rect::from_min_size(
                                full_area.min + vec2(4.0, 4.0),
                                vec2(panel_w, max_panel_h),
                            ),
                            full_area,
                        );
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt("troy_owner_filter_panel")
                                .max_rect(owner_rect),
                        );
                        out_owners.extend(crate::backup_ui::show_owner_filter_bar_with_strings(
                            &mut child, state, palette, strings,
                        ));
                        let used = child.min_rect();
                        legend_area.min.y = (used.max.y + 6.0).min(full_area.max.y);
                    }
                }
                let legend = LegendLayout::new(legend_area, false);
                self.map_key.interact(ui, &legend, &root_totals, strings);
                let legend_name = if self.streamer_mode {
                    display_path(
                        &tree.full_path(state.current_root).to_string_lossy(),
                        true,
                        strings,
                    )
                } else {
                    tree.name(state.current_root).to_owned()
                };
                self.map_key.paint_legend(
                    ui,
                    &table_painter,
                    &legend,
                    palette,
                    &root_totals,
                    &legend_name,
                    state.size_unit,
                    strings,
                );
            }

            let table_area = Rect::from_min_max(
                pos2(full_area.left() + left_col_w, full_area.top()),
                full_area.max,
            );
            let card_w = 184.0_f32.min((table_area.width() * 0.28).max(136.0));
            let mut top_right_bottom = table_area.top() + 4.0;
            let mut top_right_w = 0.0_f32;
            if show_secondary {
                if let Some((vol_total, vol_free)) = resolve_volume_capacity(state, tree) {
                    let vol_rect = clamp_overlay_rect(
                        Rect::from_min_size(
                            pos2(table_area.right() - card_w - 4.0, table_area.top() + 4.0),
                            vec2(card_w, 72.0),
                        ),
                        table_area,
                    );
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("troy_volume_space_panel")
                            .max_rect(vol_rect),
                    );
                    paint_volume_space_badge(
                        &mut child,
                        vol_total,
                        vol_free,
                        state.size_unit,
                        palette,
                        strings,
                    );
                    let used = child.min_rect();
                    top_right_bottom = used.max.y + 6.0;
                    top_right_w = card_w + 8.0;
                }
                let sw_rect = clamp_overlay_rect(
                    Rect::from_min_size(
                        pos2(table_area.right() - card_w - 4.0, top_right_bottom),
                        vec2(card_w, 32.0),
                    ),
                    table_area,
                );
                let mut sw_child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("troy_view_mode_switcher")
                        .max_rect(sw_rect),
                );
                let used_sw = crate::table_view::paint_view_mode_switcher(
                    &mut sw_child,
                    &mut self.view_mode,
                    palette,
                    strings,
                );
                top_right_bottom = used_sw.max.y;
                top_right_w = top_right_w.max(card_w + 8.0);
            }
            let top_right_h = (top_right_bottom - table_area.top()).max(40.0);
            let legend_filter = self.map_key.pinned_group();
            return self.table_view.show(
                ui,
                table_area,
                state,
                tree,
                palette,
                policy,
                strings,
                self.streamer_mode,
                top_right_w,
                top_right_h,
                legend_filter,
                &self.folder_totals,
            );
        }

        let base_center = rect.center();
        let margin = (rect.height() * 0.13).clamp(18., 86.);
        let base_max_radius = (rect.width() * 0.5 - 18.)
            .min(rect.height() * 0.5 - margin)
            .max(16.);
        let is_admin = tree.is_admin || palette.is_admin;
        let motion = &state.clock.motion;
        let zoom = motion.zoom_morph();
        let zooming = zoom.active && zoom.progress.value < 0.999;
        let blossoming = (0..self.config.max_rings)
            .any(|r| (motion.blossom_ring_progress(r as usize) - 1.).abs() > 0.001);
        let moving = blossoming || zooming;

        if !zooming {
            if !ui.ctx().egui_wants_keyboard_input() {
                let (kb_in, kb_out, kb_reset) = ui.input_mut(|i| {
                    let zin = i.consume_shortcut(&egui::gui_zoom::kb_shortcuts::ZOOM_IN)
                        || i.consume_shortcut(&egui::gui_zoom::kb_shortcuts::ZOOM_IN_SECONDARY)
                        || i.consume_shortcut(&egui::KeyboardShortcut::new(
                            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                            egui::Key::Equals,
                        ))
                        || i.consume_shortcut(&egui::KeyboardShortcut::new(
                            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                            egui::Key::Plus,
                        ));
                    let zout = i.consume_shortcut(&egui::gui_zoom::kb_shortcuts::ZOOM_OUT);
                    let zreset = i.consume_shortcut(&egui::gui_zoom::kb_shortcuts::ZOOM_RESET);
                    (zin, zout, zreset)
                });
                let kb_anchor = response
                    .hover_pos()
                    .filter(|p| area.contains(*p) && !self.map_key.pointer_over_legend())
                    .unwrap_or(base_center + self.pan_offset);
                if kb_reset {
                    self.reset_zoom();
                } else if kb_in {
                    self.apply_zoom_factor(
                        KB_ZOOM_STEP,
                        kb_anchor,
                        base_center,
                        base_max_radius,
                        area.size(),
                    );
                } else if kb_out {
                    self.apply_zoom_factor(
                        1.0 / KB_ZOOM_STEP,
                        kb_anchor,
                        base_center,
                        base_max_radius,
                        area.size(),
                    );
                }
            }

            if let Some(hover_p) = response
                .hover_pos()
                .filter(|p| area.contains(*p) && !self.map_key.pointer_over_legend())
            {
                let wheel_zoom = ui.input(|i| i.zoom_delta());
                if (wheel_zoom - 1.0).abs() > 1e-4 {
                    self.apply_zoom_factor(
                        wheel_zoom,
                        hover_p,
                        base_center,
                        base_max_radius,
                        area.size(),
                    );
                }
            }

            if self.panning {
                let (still_down, cancel_pan) = ui.input(|i| {
                    (
                        i.pointer.primary_down() || i.pointer.middle_down(),
                        i.key_pressed(egui::Key::Escape) || !i.focused,
                    )
                });
                if !still_down || cancel_pan || state.collector.is_countdown_active() {
                    self.panning = false;
                } else {
                    let delta = response.drag_delta();
                    if delta != egui::Vec2::ZERO {
                        self.pan_offset = clamp_pan_offset(
                            self.pan_offset + delta,
                            base_max_radius * self.zoom_scale,
                            area.size(),
                        );
                        self.invalidate_layout();
                    }
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
            }
        } else {
            self.panning = false;
        }

        let max_radius = (base_max_radius * self.zoom_scale).max(16.);
        let center_pos = base_center + self.pan_offset;

        let key = GeometryCacheKey::new(
            state.tree_revision,
            state.current_root,
            rect.width().round().max(1.0) as u32,
            rect.height().round().max(1.0) as u32,
            theme_hash(palette),
            is_admin,
            0,
        );

        let center_pt = Point2::new(center_pos.x, center_pos.y);
        if self.layout_cache.cached_layout().is_some_and(|l| {
            (l.center.x - center_pt.x).abs() > 0.5
                || (l.center.y - center_pt.y).abs() > 0.5
                || (l.outer_radius - max_radius).abs() > 0.5
        }) {
            self.invalidate_layout();
        }
        if self.base_mesh_key != Some(key) || self.layout_cache.cached_layout().is_none() {
            self.fades.clear();
            self.base_mesh_key = None;
        }
        let cfg = self.config;
        let layout = self.layout_cache.get_or_compute(key, || {
            let mut layout = SunburstLayout::compute_filtered(
                tree,
                state.current_root,
                center_pt,
                max_radius,
                palette,
                is_admin,
                cfg,
                state.filtered_bytes.as_deref(),
            );
            let colors = crate::map_key::canonical_legend_palette(palette);
            for sector in &mut layout.sectors {
                apply_map_colors(sector, &colors);
            }
            let hub = layout.inner_radius;
            let extent = layout
                .sectors
                .iter()
                .map(|s| s.outer_radius)
                .fold(hub, f32::max);
            if extent > hub {
                let scale = ((max_radius - hub) / (extent - hub)).min(2.5);
                for sec in &mut layout.sectors {
                    sec.inner_radius = hub + (sec.inner_radius - hub) * scale;
                    sec.outer_radius = hub + (sec.outer_radius - hub) * scale;
                }
            }
            layout
        });

        let scope = (tree_gen, state.tree_revision, state.current_root);
        if self.totals_scope != scope {
            self.callout = Default::default();
            if self.totals_scope.0 != tree_gen || self.totals_scope.1 != state.tree_revision {
                self.map_key.clear_pinned();
            }
            self.folder_totals = compute_folder_totals(
                state,
                tree,
                state.current_root,
                self.config.max_rings.saturating_add(2),
            );
            self.totals_scope = scope;
        }
        let root_totals = self
            .folder_totals
            .get(&state.current_root)
            .copied()
            .unwrap_or_default();
        let rev = state.collector.revision();
        if self.collector_rev != rev {
            self.collector_rev = rev;
            self.base_mesh_key = None;
        }
        self.map_key.release_pointer();
        if self.base_mesh_key != Some(key) || moving {
            self.base_mesh.clear();
            self.map_key.clear();
            for sector in &layout.sectors {
                let mut sec = marked_sector(*sector, state, tree);
                self.map_key.record(&sec);
                let growth = motion
                    .blossom_ring_progress(sec.ring as usize)
                    .clamp(0., 1.04);
                if growth < 0.002 {
                    continue;
                }
                if zooming {
                    let (start, end, inner, outer) =
                        zoom.interpolated_arc(layout.inner_radius, layout.outer_radius);
                    let angle = |a: f32| start + (a + FRAC_PI_2) / TAU * (end - start);
                    let radius_span = (layout.outer_radius - layout.inner_radius).max(1e-4);
                    let radius = |r: f32| {
                        inner + (r - layout.inner_radius) / radius_span * (outer - inner)
                    };
                    sec.start_angle = angle(sec.start_angle);
                    sec.end_angle = angle(sec.end_angle);
                    sec.inner_radius = radius(sec.inner_radius);
                    sec.outer_radius = radius(sec.outer_radius);
                }
                tessellate_sector(
                    &mut self.base_mesh,
                    center_pos,
                    &sec,
                    0.,
                    growth,
                    growth.min(1.),
                    cfg.sector_gap_px,
                    SectorFill::Surface,
                );
            }
            self.base_mesh_key = (!moving).then_some(key);
            self.base_mesh_builds += 1;
        }

        if state.clock.preset() != MotionPreset::Eco {
            let glow_tint = if is_admin {
                Color32::from_rgba_unmultiplied(124, 58, 237, 42)
            } else if let Some(h_node) = state
                .hovered_node
                .filter(|&id| tree.node(id).is_some_and(|n| !n.flags.is_removed()))
            {
                let c = layout
                    .sectors
                    .iter()
                    .find(|s| s.node_id == Some(h_node))
                    .map_or(palette.accent_primary, |s| s.rim_color);
                Color32::from_rgba_unmultiplied(
                    c.r,
                    c.g,
                    c.b,
                    if palette.is_dark { 30 } else { 18 },
                )
            } else {
                let c = palette.accent_primary;
                Color32::from_rgba_unmultiplied(
                    c.r,
                    c.g,
                    c.b,
                    if palette.is_dark { 22 } else { 14 },
                )
            };
            paint_ambient_glow(&painter, center_pos, max_radius * 1.18, glow_tint);
        }

        if !self.base_mesh.is_empty() {
            painter.add(Shape::mesh(self.base_mesh.clone()));
        }

        let mut legend_area = area;
        if !compact {
            legend_area.max.x = (area.left() + legend_col_w).min(area.right());
        }
        let show_secondary = area.height() >= SECONDARY_PLAQUE_MIN_HEIGHT;
        let mut owner_panel_rect: Option<Rect> = None;
        if let Some(out_owners) = owner_actions.filter(|_| show_secondary) {
            if state.owner_indexing || !state.owner_totals.is_empty() {
                let panel_w = 196.0_f32.min((area.width() * 0.32).max(140.0));
                let max_panel_h = if compact {
                    (area.height() * 0.42).clamp(76.0, 150.0)
                } else {
                    (area.height() - 310.0).clamp(84.0, 210.0)
                };
                let owner_rect = clamp_overlay_rect(
                    Rect::from_min_size(area.min + vec2(4.0, 4.0), vec2(panel_w, max_panel_h)),
                    area,
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("troy_owner_filter_panel")
                        .max_rect(owner_rect),
                );
                out_owners.extend(crate::backup_ui::show_owner_filter_bar_with_strings(
                    &mut child, state, palette, strings,
                ));
                let used = child.min_rect();
                owner_panel_rect = Some(used);
                legend_area.min.y = (used.max.y + 6.0).min(area.max.y);
            }
        }

        let mut volume_panel_rect: Option<Rect> = None;
        if let Some((vol_total, vol_free)) = resolve_volume_capacity(state, tree).filter(|_| show_secondary) {
            let card_w = 184.0_f32.min((area.width() * 0.28).max(136.0));
            let left_bound = owner_panel_rect
                .map_or(area.left() + 4.0, |r| r.right() + 8.0);
            if area.right() - card_w - 4.0 >= left_bound {
                let vol_rect = clamp_overlay_rect(
                    Rect::from_min_size(
                        pos2(area.right() - card_w - 4.0, area.top() + 4.0),
                        vec2(card_w, 72.0),
                    ),
                    area,
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("troy_volume_space_panel")
                        .max_rect(vol_rect),
                );
                paint_volume_space_badge(
                    &mut child,
                    vol_total,
                    vol_free,
                    state.size_unit,
                    palette,
                    strings,
                );
                volume_panel_rect = Some(child.min_rect());
            }
        }

        let mut view_switcher_rect: Option<Rect> = None;
        if show_secondary {
            let card_w = 184.0_f32.min((area.width() * 0.28).max(136.0));
            let left_bound = owner_panel_rect
                .map_or(area.left() + 4.0, |r| r.right() + 8.0);
            if area.right() - card_w - 4.0 >= left_bound {
                let sw_top = volume_panel_rect
                    .map_or(area.top() + 4.0, |r| r.max.y + 6.0);
                let sw_rect = clamp_overlay_rect(
                    Rect::from_min_size(
                        pos2(area.right() - card_w - 4.0, sw_top),
                        vec2(card_w, 32.0),
                    ),
                    area,
                );
                let mut sw_child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("troy_view_mode_switcher")
                        .max_rect(sw_rect),
                );
                let used_sw = crate::table_view::paint_view_mode_switcher(
                    &mut sw_child,
                    &mut self.view_mode,
                    palette,
                    strings,
                );
                view_switcher_rect = Some(used_sw);
            }
        }

        if layout.sectors.is_empty() {
            self.map_key.clear_pinned();
        }
        let legend = LegendLayout::new(legend_area, compact);
        if !layout.sectors.is_empty() {
            self.map_key.interact(ui, &legend, &root_totals, strings);
        }

        if self.streamer_mode || layout.sectors.is_empty() {
            self.callout = Default::default();
        }
        self.overlay_mesh.clear();
        let mut active = None;
        if !moving {
            let pointed = response
                .hover_pos()
                .filter(|pos| {
                    !self.map_key.pointer_over_legend()
                        && !owner_panel_rect.is_some_and(|r| r.contains(*pos))
                        && !volume_panel_rect.is_some_and(|r| r.contains(*pos))
                        && !view_switcher_rect.is_some_and(|r| r.contains(*pos))
                })
                .map(|pos| layout.hit_test(Point2::new(pos.x, pos.y)));
            let fallback = state
                .hovered_node
                .filter(|_| !self.sunburst_owns_hover)
                .or(self.callout.pinned())
                .or(state.selected_node);
            active = match pointed {
                Some(HitResult::Sector(index)) => layout.sectors.get(index),
                Some(HitResult::CenterHub) => None,
                _ if self.map_key.is_highlighting() => None,
                _ => fallback.and_then(|id| layout.sectors.iter().find(|s| s.node_id == Some(id))),
            };
            let group = self.map_key.active_group();
            self.map_key.paint_symbols(&painter, center_pos);
            if !self.streamer_mode {
                paint_sector_names(&painter, center_pos, layout, tree, state);
            }
            if active.is_some() || group.is_some() || !self.fades.is_empty() {
                let time = ui.input(|i| i.time);
                let animate =
                    state.clock.preset() != MotionPreset::Reduced && ui.style().animation_time > 0.;
                self.fades
                    .resize(layout.sectors.len(), SectorFade::default());
                let mut transitioning = false;
                let mut dimmed = false;
                for (sector, fade) in layout.sectors.iter().zip(&mut self.fades) {
                    let matched = group.is_none_or(|g| {
                        sector_matches_legend_group(
                            g,
                            sector,
                            state,
                            tree,
                            layout,
                            &self.folder_totals,
                        )
                    });
                    let target = sector_dim(active, sector, matched);
                    let dim = fade.update(time, target, animate);
                    transitioning |= (dim - target).abs() > 0.001;
                    if dim > 0.001 {
                        dimmed = true;
                        tessellate_sector(
                            &mut self.overlay_mesh,
                            center_pos,
                            sector,
                            0.,
                            1.,
                            1.,
                            cfg.sector_gap_px,
                            SectorFill::Overlay(scale_alpha(to_color32(palette.canvas), dim)),
                        );
                    }
                }
                if transitioning {
                    ui.ctx().request_repaint();
                } else if !dimmed {
                    self.fades.clear();
                }
                self.overlay_draws += 1;
            }
        }

        for collapse in state.clock.motion.collapses().iter().flatten() {
            let span = collapse.current_span();
            if span > 0.005 {
                let r_in = layout.inner_radius + (collapse.ring as f32) * 18.0;
                let r_out = r_in + 16.0;
                let color = scale_alpha(
                    to_color32(palette.critical),
                    collapse.factor.value_f32() * 0.65,
                );
                tessellate_arc_strip(
                    &mut self.overlay_mesh,
                    center_pos,
                    collapse.start_angle,
                    collapse.start_angle + span,
                    r_in,
                    r_out,
                    color,
                    color,
                );
            }
        }

        for petal in state.clock.motion.ghost_petals().iter().flatten() {
            let pos = petal.current_pos();
            let radius = 10.0 * petal.current_scale();
            let color = scale_alpha(to_color32(petal.color), petal.current_opacity());
            painter.circle_filled(Pos2::new(pos.x, pos.y), radius, color);
        }

        if !self.overlay_mesh.is_empty() {
            painter.add(Shape::mesh(self.overlay_mesh.clone()));
        }
        if let Some(sector) = active {
            paint_active_outline(
                &painter,
                center_pos,
                sector,
                cfg.sector_gap_px,
                to_color32(palette.text_primary),
            );
        }

        let zoomed_or_panned =
            (self.zoom_scale - 1.0).abs() > 1e-3 || self.pan_offset.length() > 0.5;
        let mut pending_reset_zoom = false;
        let mut zoom_badge_rect: Option<Rect> = None;
        if zoomed_or_panned {
            let pct = (self.zoom_scale * 100.0).round() as u32;
            let badge_text = format!("{pct}%  ×");
            let pill_w = 78.0_f32;
            let pill_h = 26.0_f32;
            let pill_rect = clamp_overlay_rect(
                Rect::from_min_size(
                    pos2(area.right() - pill_w - 6.0, area.bottom() - pill_h - 6.0),
                    vec2(pill_w, pill_h),
                ),
                area,
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("troy_sunburst_zoom_badge")
                    .max_rect(pill_rect),
            );
            let btn = child
                .add(
                    egui::Button::new(
                        egui::RichText::new(badge_text)
                            .small()
                            .strong()
                            .color(to_color32(palette.text_primary)),
                    )
                    .fill(scale_alpha(to_color32(palette.surface), 0.92))
                    .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
                    .corner_radius(egui::CornerRadius::same(8))
                    .min_size(vec2(pill_w, pill_h)),
                )
                .on_hover_text(strings.reset_zoom_action().as_ref());
            zoom_badge_rect = Some(btn.rect);
            if btn.clicked() {
                pending_reset_zoom = true;
            }
        }

        if let Some(menu) = self.context_menu {
            let target_valid = match menu.target {
                ContextMenuTarget::Sector { node_id, .. } => tree
                    .node(node_id)
                    .is_some_and(|n| !n.flags.is_removed()),
                ContextMenuTarget::Canvas => true,
            };
            let valid = menu.tree_generation_id == tree_gen
                && menu.tree_revision == state.tree_revision
                && menu.root_id == state.current_root
                && target_valid;
            if !valid || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.context_menu = None;
            }
        }

        let pointer_pos = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
            .filter(|pos| {
                !self.map_key.pointer_over_legend()
                    && !owner_panel_rect.is_some_and(|r| r.contains(*pos))
                    && !volume_panel_rect.is_some_and(|r| r.contains(*pos))
                    && !view_switcher_rect.is_some_and(|r| r.contains(*pos))
                    && !zoom_badge_rect.is_some_and(|r| r.contains(*pos))
            });
        let live_hit = pointer_pos.map(|pos| layout.hit_test(Point2::new(pos.x, pos.y)));

        if response.clicked()
            && matches!(live_hit, Some(HitResult::Outside))
            && !self.map_key.pointer_over_legend()
            && !zoom_badge_rect.is_some_and(|r| {
                response
                    .interact_pointer_pos()
                    .is_some_and(|p| r.contains(p))
            })
        {
            self.map_key.clear_pinned();
        }

        let active_legend_summary = self
            .map_key
            .active_group()
            .filter(|_| !matches!(live_hit, Some(HitResult::Sector(_))))
            .map(|group| {
                let (bytes, count) = root_totals.summary(group);
                (group, bytes, count)
            });

        let readout = if let Some((group, group_bytes, count)) = active_legend_summary {
            readout_for_legend_group(group, group_bytes, count, state, palette, strings)
        } else {
            resolve_hover_readout(
                live_hit,
                layout,
                state,
                tree,
                palette,
                policy,
                strings,
                self.streamer_mode,
            )
        };
        paint_hover_readout(ui, hover_rect, &readout, palette);

        paint_center_hub(
            ui,
            &painter,
            center_pos,
            layout.inner_radius,
            state,
            tree,
            palette,
            self.streamer_mode,
        );
        if !layout.sectors.is_empty() {
            let id = match live_hit {
                Some(HitResult::Sector(i)) => layout.sectors.get(i).and_then(|s| s.node_id),
                Some(HitResult::CenterHub) => Some(state.current_root),
                _ if self.map_key.is_highlighting() => Some(state.current_root),
                _ => state
                    .hovered_node
                    .filter(|_| !self.sunburst_owns_hover)
                    .or(self.callout.pinned())
                    .or(state.selected_node),
            }
            .unwrap_or(state.current_root);
            let (id, totals) = legend_scope_totals(id, state, tree, &self.folder_totals);
            let hidden = strings.streamer_hidden_label();
            let name = if self.streamer_mode {
                hidden.as_ref()
            } else {
                tree.name(id)
            };
            self.map_key.paint_legend(
                ui,
                &painter,
                &legend,
                palette,
                &totals,
                name,
                state.size_unit,
                strings,
            );
        }

        let callout_click = if !ui.is_enabled()
            || self.streamer_mode
            || moving
            || self.panning
            || self.sweep.is_some()
            || self.context_menu.is_some()
            || response.dragged()
            || response.secondary_clicked()
            || self.map_key.pointer_over_legend()
            || state.collector.is_countdown_active()
            || (self.map_key.is_highlighting() && !matches!(live_hit, Some(HitResult::Sector(_))))
        {
            self.callout.pause(ui);
            false
        } else {
            let hovered = match live_hit {
                Some(HitResult::Sector(index)) => layout.sectors.get(index).and_then(|s| s.node_id),
                _ => state.hovered_node.filter(|_| !self.sunburst_owns_hover),
            };
            self.callout.show(
                ui,
                &painter,
                &response,
                layout,
                tree,
                state,
                palette,
                strings,
                hovered,
                [
                    Some(legend.bounds()),
                    owner_panel_rect,
                    match (volume_panel_rect, view_switcher_rect) {
                        (Some(a), Some(b)) => Some(a.union(b)),
                        (a, b) => a.or(b),
                    },
                    zoom_badge_rect,
                ],
            )
        };

        let primary = egui::PointerButton::Primary;
        let middle = egui::PointerButton::Middle;
        let (origin, now, down, cancel) = ui.input(|i| {
            (
                i.pointer.press_origin(),
                i.pointer.interact_pos(),
                i.pointer.primary_down(),
                i.key_pressed(egui::Key::Escape) || !i.focused,
            )
        });
        let released = response.drag_stopped_by(primary);

        let origin_over_overlay = origin.is_some_and(|p| {
            self.map_key.pointer_over_legend()
                || owner_panel_rect.is_some_and(|r| r.contains(p))
                || volume_panel_rect.is_some_and(|r| r.contains(p))
                || view_switcher_rect.is_some_and(|r| r.contains(p))
                || zoom_badge_rect.is_some_and(|r| r.contains(p))
        });
        if !zooming && !cancel && !state.collector.is_countdown_active() && !origin_over_overlay {
            let start_middle_pan = response.drag_started_by(middle);
            let start_primary_pan = response.drag_started_by(primary)
                && (zoomed_or_panned
                    || origin.is_some_and(|o| {
                        !matches!(layout.hit_test(Point2::new(o.x, o.y)), HitResult::Sector(_))
                    }));
            if start_middle_pan || start_primary_pan {
                self.panning = true;
                self.sweep = None;
                let delta = response.drag_delta();
                if delta != egui::Vec2::ZERO {
                    self.pan_offset =
                        clamp_pan_offset(self.pan_offset + delta, max_radius, area.size());
                    self.base_mesh_key = None;
                }
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                ui.ctx().request_repaint();
            }
        }
        if self.panning {
            if pending_reset_zoom {
                self.reset_zoom();
                ui.ctx().request_repaint();
            }
            return actions;
        }

        if zooming || cancel || state.collector.is_countdown_active() || (!down && !released) {
            self.sweep = None;
        } else if response.drag_started_by(primary) && !origin_over_overlay {
            self.sweep = origin.and_then(|origin| {
                let HitResult::Sector(index) = layout.hit_test(Point2::new(origin.x, origin.y))
                else {
                    return None;
                };
                let sector = layout.sectors.get(index)?;
                let id = sector
                    .node_id
                    .filter(|&id| selection::available(state, id, policy))
                    .filter(|&id| !node_locked(state, tree, id))?;
                Some(Sweep {
                    key,
                    origin: id,
                    ring: sector.ring,
                    start: (origin - center_pos).angle(),
                    span: 0.,
                    mark: !state.collector.contains_node(id),
                })
            });
        }
        if let Some((sweep, pos)) = self.sweep.as_mut().filter(|s| s.key == key).zip(now) {
            let delta = pos - center_pos;
            if delta.length() >= layout.inner_radius && delta.length() <= max_radius + 15. {
                sweep.update(delta.angle());
                let color = if sweep.mark {
                    crate::theme::staged_color(palette)
                } else {
                    to_color32(palette.accent_primary)
                };
                let mut ids = Vec::new();
                let mut bytes = 0u64;
                let mut swept_sectors: Vec<&SunburstSector> = Vec::new();
                let mut preview = Mesh::default();
                for sec in layout.sectors.iter().filter(|s| sweep.includes(s)) {
                    let Some(id) = sec
                        .node_id
                        .filter(|&id| selection::available(state, id, policy))
                        .filter(|&id| !node_locked(state, tree, id))
                    else {
                        continue;
                    };
                    ids.push(id);
                    bytes = bytes.saturating_add(sec.bytes);
                    swept_sectors.push(sec);
                    tessellate_sector(
                        &mut preview,
                        center_pos,
                        sec,
                        0.,
                        1.,
                        1.,
                        cfg.sector_gap_px,
                        SectorFill::Overlay(scale_alpha(color, 0.55)),
                    );
                    paint_sector_rim(&painter, center_pos, sec, 0., color);
                }
                if !swept_sectors.is_empty() {
                    for sec in &layout.sectors {
                        if swept_sectors
                            .iter()
                            .any(|parent| is_descendant_sector(parent, sec))
                        {
                            tessellate_sector(
                                &mut preview,
                                center_pos,
                                sec,
                                0.,
                                1.,
                                1.,
                                cfg.sector_gap_px,
                                SectorFill::Overlay(scale_alpha(color, 0.55)),
                            );
                            paint_sector_rim(&painter, center_pos, sec, 0., color);
                        }
                    }
                }
                if !ids.is_empty() {
                    painter.add(Shape::mesh(preview));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                    let label = strings.sb_sweep_badge(
                        sweep.mark,
                        ids.len(),
                        &format_size(bytes, state.size_unit),
                    );
                    let font = title(ui, 13.);
                    let size = painter
                        .layout_no_wrap(label.clone(), font.clone(), color)
                        .size()
                        + vec2(22., 14.);
                    let badge = Rect::from_center_size(pos + vec2(0., -34.), size);
                    let badge = badge.translate(rect.clamp(badge.min) - badge.min);
                    let badge = badge.translate(rect.clamp(badge.max) - badge.max);
                    painter.rect_filled(badge, 10, to_color32(palette.surface));
                    painter.rect_stroke(
                        badge,
                        10,
                        Stroke::new(1., color),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(badge.center(), Align2::CENTER_CENTER, label, font, color);
                    if released {
                        actions.push(SunburstAction::Select(sweep.origin));
                        actions.push(SunburstAction::SetMarks(ids, sweep.mark));
                    }
                }
            } else if released && pos.y > hover_rect.bottom() + 10. && sweep.mark {
                let start = Point2::new(center_pos.x, center_pos.y);
                let end = Point2::new(pos.x, pos.y);
                let ctrl = Point2::new(0.5 * (start.x + end.x), start.y - 40.);
                actions.push(SunburstAction::StageToCollector {
                    node_id: sweep.origin,
                    arc_points: (start, ctrl, end),
                });
            }
        }
        let dragging = self.sweep.is_some();
        if released {
            self.sweep = None;
        }
        if zooming || dragging {
            return actions;
        }

        let mut opened_ctx_menu_this_frame = false;
        let menu_open_before_input = self.context_menu.is_some();
        if !menu_open_before_input {
            if let (Some(pos), Some(hit)) = (pointer_pos, live_hit) {
                match hit {
                    HitResult::Sector(idx) => {
                        let Some(sec) = layout.sectors.get(idx) else {
                            return actions;
                        };
                        if sec.kind != SectorKind::File {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let sector_locked = sec
                            .node_id
                            .is_some_and(|id| node_locked(state, tree, id));
                        if sector_locked && response.hovered() {
                            response
                                .clone()
                                .on_hover_text(busy_tooltip(state, strings).as_ref());
                        }
                        let hover_target = sec.node_id;
                        if response.hovered() {
                            if state.hovered_node != hover_target {
                                actions.push(SunburstAction::Hover(hover_target));
                                self.sunburst_owns_hover = hover_target.is_some();
                                self.sunburst_hovered_node = hover_target;
                            } else if hover_target.is_some() {
                                self.sunburst_owns_hover = true;
                                self.sunburst_hovered_node = hover_target;
                            }
                        } else if self.sunburst_owns_hover {
                            if state.hovered_node.is_some()
                                && state.hovered_node == self.sunburst_hovered_node
                            {
                                actions.push(SunburstAction::Hover(None));
                            }
                            self.sunburst_owns_hover = false;
                            self.sunburst_hovered_node = None;
                        }

                        if response.clicked() && selection::modified(ui) {
                            if let Some(target) = sec
                                .node_id
                                .filter(|&id| selection::available(state, id, policy))
                                .filter(|&id| !node_locked(state, tree, id))
                            {
                                if ui.input(|i| i.modifiers.shift) {
                                    let mut ring: Vec<_> = layout
                                        .sectors
                                        .iter()
                                        .filter(|s| s.ring == sec.ring)
                                        .collect();
                                    ring.sort_unstable_by(|a, b| {
                                        a.start_angle.total_cmp(&b.start_angle)
                                    });
                                    let order: Vec<_> =
                                        ring.iter().filter_map(|s| s.node_id).collect();
                                    let (anchor, raw_ids) =
                                        selection::range(&order, state, target, policy);
                                    let ids: Vec<NodeId> = raw_ids
                                        .into_iter()
                                        .filter(|&id| !node_locked(state, tree, id))
                                        .collect();
                                    if !ids.is_empty() {
                                        let select_id = if node_locked(state, tree, anchor) {
                                            target
                                        } else {
                                            anchor
                                        };
                                        actions.push(SunburstAction::Select(select_id));
                                        actions.push(SunburstAction::SetMarks(ids, true));
                                    }
                                } else {
                                    actions.push(SunburstAction::Select(target));
                                    actions.push(SunburstAction::SetMarks(
                                        vec![target],
                                        !state.collector.contains_node(target),
                                    ));
                                }
                            }
                        } else if response.clicked() && !callout_click {
                            let sector_in_flight = sec.node_id.is_some_and(|id| {
                                state.collector.covering_in_flight_node(tree, id).is_some()
                            });
                            if !sector_in_flight {
                                match sec.kind {
                                    SectorKind::SmallerObjects { parent_id, .. } => {
                                        if sec.ring >= 1 && parent_id != state.current_root {
                                            let from_arc = layout
                                                .sectors
                                                .iter()
                                                .find(|s| s.node_id == Some(parent_id))
                                                .map_or(
                                                    (
                                                        sec.start_angle,
                                                        sec.end_angle,
                                                        sec.inner_radius,
                                                        sec.outer_radius,
                                                    ),
                                                    |p| {
                                                        (
                                                            p.start_angle,
                                                            p.end_angle,
                                                            p.inner_radius,
                                                            p.outer_radius,
                                                        )
                                                    },
                                                );
                                            actions.push(SunburstAction::DrillDown {
                                                node_id: parent_id,
                                                from_arc,
                                            });
                                        }
                                        actions.push(SunburstAction::ExpandSmallerObjects);
                                    }
                                    SectorKind::Folder | SectorKind::HiddenSpace => {
                                        if let Some(id) = sec.node_id {
                                            if !state.is_owner_filter_active()
                                                || state.has_visible_children(id)
                                            {
                                                actions.push(SunburstAction::DrillDown {
                                                    node_id: id,
                                                    from_arc: (
                                                        sec.start_angle,
                                                        sec.end_angle,
                                                        sec.inner_radius,
                                                        sec.outer_radius,
                                                    ),
                                                });
                                            } else if !sector_locked {
                                                actions.push(SunburstAction::Select(id));
                                            }
                                        }
                                    }
                                    SectorKind::File => {
                                        if let Some(id) = sec.node_id.filter(|_| !sector_locked) {
                                            actions.push(SunburstAction::Select(id));
                                        }
                                    }
                                }
                            }
                        }

                        if response.secondary_clicked() {
                            if let Some(id) = sec.node_id {
                                self.context_menu = Some(SectorContextMenu {
                                    target: ContextMenuTarget::Sector {
                                        node_id: id,
                                        from_arc: (
                                            sec.start_angle,
                                            sec.end_angle,
                                            sec.inner_radius,
                                            sec.outer_radius,
                                        ),
                                    },
                                    pos,
                                    tree_generation_id: tree_gen,
                                    tree_revision: state.tree_revision,
                                    root_id: state.current_root,
                                });
                                opened_ctx_menu_this_frame = true;
                                actions.push(SunburstAction::ContextMenu { node_id: id, pos });
                            } else {
                                self.context_menu = Some(SectorContextMenu {
                                    target: ContextMenuTarget::Canvas,
                                    pos,
                                    tree_generation_id: tree_gen,
                                    tree_revision: state.tree_revision,
                                    root_id: state.current_root,
                                });
                                opened_ctx_menu_this_frame = true;
                            }
                        }
                    }
                    HitResult::CenterHub => {
                        if state.current_root != NodeId::ROOT {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            response
                                .clone()
                                .on_hover_text(strings.sb_go_up_one_level().as_ref());
                        }
                        if state.hovered_node.is_some() && response.hovered() {
                            actions.push(SunburstAction::Hover(None));
                            self.sunburst_owns_hover = false;
                            self.sunburst_hovered_node = None;
                        } else if !response.hovered() && self.sunburst_owns_hover {
                            if state.hovered_node.is_some()
                                && state.hovered_node == self.sunburst_hovered_node
                            {
                                actions.push(SunburstAction::Hover(None));
                            }
                            self.sunburst_owns_hover = false;
                            self.sunburst_hovered_node = None;
                        }
                        if response.clicked() {
                            actions.push(SunburstAction::StepUp);
                        }
                        if response.secondary_clicked() {
                            self.context_menu = Some(SectorContextMenu {
                                target: ContextMenuTarget::Canvas,
                                pos,
                                tree_generation_id: tree_gen,
                                tree_revision: state.tree_revision,
                                root_id: state.current_root,
                            });
                            opened_ctx_menu_this_frame = true;
                        }
                    }
                    HitResult::Outside => {
                        if zoomed_or_panned && response.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                        }
                        if state.hovered_node.is_some() && response.hovered() {
                            actions.push(SunburstAction::Hover(None));
                            self.sunburst_owns_hover = false;
                            self.sunburst_hovered_node = None;
                        } else if !response.hovered() && self.sunburst_owns_hover {
                            if state.hovered_node.is_some()
                                && state.hovered_node == self.sunburst_hovered_node
                            {
                                actions.push(SunburstAction::Hover(None));
                            }
                            self.sunburst_owns_hover = false;
                            self.sunburst_hovered_node = None;
                        }
                        if response.double_clicked_by(primary) {
                            pending_reset_zoom = true;
                        }
                        if response.secondary_clicked() {
                            self.context_menu = Some(SectorContextMenu {
                                target: ContextMenuTarget::Canvas,
                                pos,
                                tree_generation_id: tree_gen,
                                tree_revision: state.tree_revision,
                                root_id: state.current_root,
                            });
                            opened_ctx_menu_this_frame = true;
                        }
                    }
                }
            } else if self.sunburst_owns_hover {
                if state.hovered_node.is_some()
                    && state.hovered_node == self.sunburst_hovered_node
                {
                    actions.push(SunburstAction::Hover(None));
                }
                self.sunburst_owns_hover = false;
                self.sunburst_hovered_node = None;
            }
        } else if response.secondary_clicked() {
            if let (Some(pos), Some(hit)) = (pointer_pos, live_hit) {
                match hit {
                    HitResult::Sector(idx) => {
                        let Some(sec) = layout.sectors.get(idx) else {
                            return actions;
                        };
                        if let Some(id) = sec.node_id {
                            self.context_menu = Some(SectorContextMenu {
                                target: ContextMenuTarget::Sector {
                                    node_id: id,
                                    from_arc: (
                                        sec.start_angle,
                                        sec.end_angle,
                                        sec.inner_radius,
                                        sec.outer_radius,
                                    ),
                                },
                                pos,
                                tree_generation_id: tree_gen,
                                tree_revision: state.tree_revision,
                                root_id: state.current_root,
                            });
                            opened_ctx_menu_this_frame = true;
                            actions.push(SunburstAction::ContextMenu { node_id: id, pos });
                        } else {
                            self.context_menu = Some(SectorContextMenu {
                                target: ContextMenuTarget::Canvas,
                                pos,
                                tree_generation_id: tree_gen,
                                tree_revision: state.tree_revision,
                                root_id: state.current_root,
                            });
                            opened_ctx_menu_this_frame = true;
                        }
                    }
                    HitResult::CenterHub | HitResult::Outside => {
                        self.context_menu = Some(SectorContextMenu {
                            target: ContextMenuTarget::Canvas,
                            pos,
                            tree_generation_id: tree_gen,
                            tree_revision: state.tree_revision,
                            root_id: state.current_root,
                        });
                        opened_ctx_menu_this_frame = true;
                    }
                }
            } else {
                self.context_menu = None;
            }
        }

        if let Some(menu) = self.context_menu {
            let mut reset_zoom_requested = false;
            let keep_open = show_sector_context_menu(
                ui.ctx(),
                menu,
                state,
                tree,
                palette,
                policy,
                strings,
                opened_ctx_menu_this_frame,
                zoomed_or_panned,
                self.zoom_scale,
                &mut reset_zoom_requested,
                &mut actions,
                self.streamer_mode,
            );
            if reset_zoom_requested {
                pending_reset_zoom = true;
            }
            if !keep_open {
                self.context_menu = None;
            }
        }

        if pending_reset_zoom {
            self.reset_zoom();
            ui.ctx().request_repaint();
        }

        actions
    }
}

struct Sweep {
    key: GeometryCacheKey,
    origin: NodeId,
    ring: u8,
    start: f32,
    span: f32,
    mark: bool,
}

impl Sweep {
    fn update(&mut self, angle: f32) {
        let half = TAU * 0.5;
        let step = (angle - self.start - self.span + half).rem_euclid(TAU) - half;
        self.span = (self.span + step).clamp(-TAU, TAU);
    }

    fn includes(&self, s: &SunburstSector) -> bool {
        if s.ring != self.ring {
            return false;
        }
        let distance = if self.span >= 0. {
            (s.start_angle - self.start).rem_euclid(TAU)
        } else {
            (self.start - s.end_angle).rem_euclid(TAU)
        };
        s.node_id == Some(self.origin) || distance <= self.span.abs()
    }
}

fn marked_sector(mut sector: SunburstSector, state: &AppState, tree: &ScanTree) -> SunburstSector {
    let id = sector.node_id.unwrap_or(sector.parent_id);
    if state.collector.covering_node(tree, id).is_some() {
        let depth = sector.ring.min(6);
        let flat = troy_model::Rgba8::rgb(248 - depth * 4, 134 - depth * 4, 38);
        sector.inner_color = flat;
        sector.outer_color = flat;
        sector.rim_color = troy_model::Rgba8::rgb(255, 218, 140);
    } else if state.collector.covering_in_flight_node(tree, id).is_some() {
        let depth = sector.ring.min(6);
        let pale = troy_model::Rgba8::rgb(176 - depth * 3, 128 - depth * 3, 92);
        sector.inner_color = pale;
        sector.outer_color = pale;
        sector.rim_color = troy_model::Rgba8::rgb(196, 154, 122);
    }
    sector
}

fn apply_map_colors(sector: &mut SunburstSector, palette: &ThemePalette) {
    let color = match sector.kind {
        SectorKind::Folder => crate::map_key::folder_tint(palette.is_dark, sector.ring),
        SectorKind::File => {
            let Some(cat) = sector.file_category else {
                return;
            };
            crate::map_key::file_tint(palette, cat)
        }
        SectorKind::SmallerObjects { .. } => {
            if palette.is_dark {
                troy_model::Rgba8::rgb(87, 99, 111)
            } else {
                troy_model::Rgba8::rgb(188, 197, 207)
            }
        }
        SectorKind::HiddenSpace => return,
    };
    sector.inner_color = color;
    sector.outer_color = color;
    sector.rim_color = if palette.is_dark {
        troy_model::Rgba8::rgb(
            color.r.saturating_add(65),
            color.g.saturating_add(65),
            color.b.saturating_add(65),
        )
    } else {
        troy_model::Rgba8::rgb(
            color.r.saturating_sub(55),
            color.g.saturating_sub(55),
            color.b.saturating_sub(55),
        )
    };
}

enum SectorFill {
    Surface,
    Overlay(Color32),
}

#[allow(clippy::too_many_arguments)]
fn tessellate_sector(
    mesh: &mut Mesh,
    center: Pos2,
    sector: &SunburstSector,
    lift_px: f32,
    radial_scale: f32,
    alpha_mul: f32,
    gap_px: f32,
    fill: SectorFill,
) {
    let span = sector.angular_span();
    if span <= 1e-4 {
        return;
    }

    let r_inner = (sector.inner_radius + lift_px + gap_px * 0.5).max(1.0);
    let r_outer = (r_inner
        + (sector.outer_radius - sector.inner_radius - gap_px).max(1.0) * radial_scale)
        .max(r_inner + 0.5);
    let angle_gap = (gap_px * 0.5 / ((r_inner + r_outer) * 0.5)).min(span * 0.25);
    let a0 = sector.start_angle + angle_gap;
    let a1 = sector.end_angle - angle_gap;
    if a1 <= a0 {
        return;
    }

    let (inside, outside) = match fill {
        SectorFill::Overlay(color) => (color, color),
        SectorFill::Surface => (
            scale_alpha(to_color32(sector.inner_color), alpha_mul),
            scale_alpha(to_color32(sector.outer_color), alpha_mul),
        ),
    };
    tessellate_arc_strip(mesh, center, a0, a1, r_inner, r_outer, inside, outside);
}

#[allow(clippy::too_many_arguments)]
fn tessellate_arc_strip(
    mesh: &mut Mesh,
    center: Pos2,
    start_angle: f32,
    end_angle: f32,
    inner_r: f32,
    outer_r: f32,
    inner_color: Color32,
    outer_color: Color32,
) {
    let span = (end_angle - start_angle).max(0.0);
    if span <= 1e-5 || outer_r <= inner_r {
        return;
    }

    let segs = ((span / TAU) * 180.0).ceil().clamp(2.0, 180.0) as usize;
    let base_idx = mesh.vertices.len() as u32;
    let aa_r = 0.55_f32.min((outer_r - inner_r) * 0.45);
    let da = (0.55_f32 / ((inner_r + outer_r) * 0.5)).min(span * 0.24);
    mesh.vertices.reserve((segs + 3) * 4);
    for i in 0..=segs + 2 {
        let edge = i == 0 || i == segs + 2;
        let angle = if i == 0 {
            start_angle - da
        } else if i == segs + 2 {
            end_angle + da
        } else {
            start_angle + da + (i - 1) as f32 / segs as f32 * (span - 2. * da)
        };
        let dir = egui::Vec2::angled(angle);
        let rows = [
            (inner_r - aa_r, Color32::TRANSPARENT),
            (inner_r + aa_r, inner_color),
            (outer_r - aa_r, outer_color),
            (outer_r + aa_r, Color32::TRANSPARENT),
        ];
        for (radius, color) in rows {
            mesh.vertices.push(Vertex {
                pos: center + dir * radius,
                uv: egui::epaint::WHITE_UV,
                color: if edge { Color32::TRANSPARENT } else { color },
            });
        }
        if i > 0 {
            for k in 0..3 {
                let a = base_idx + ((i - 1) * 4) as u32 + k;
                mesh.indices
                    .extend_from_slice(&[a, a + 1, a + 4, a + 4, a + 1, a + 5]);
            }
        }
    }
}

fn paint_sector_rim(
    painter: &Painter,
    center: Pos2,
    sector: &SunburstSector,
    lift_px: f32,
    rim_color: Color32,
) {
    let r = sector.outer_radius + lift_px + 0.75;
    let span = sector.angular_span();
    let segs = ((span / TAU) * 180.0).ceil().clamp(2.0, 180.0) as usize;
    let mut pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let a = sector.start_angle + (i as f32 / segs as f32) * span;
        let (s, c) = a.sin_cos();
        pts.push(Pos2::new(center.x + r * c, center.y + r * s));
    }
    painter.add(Shape::line(pts, Stroke::new(1.8, rim_color)));
}

#[allow(clippy::too_many_arguments)]
fn paint_center_hub(
    ui: &Ui,
    p: &Painter,
    center: Pos2,
    inner_radius: f32,
    state: &AppState,
    tree: &ScanTree,
    pal: &ThemePalette,
    streamer_mode: bool,
) {
    let r = (inner_radius - 5.).max(16.);
    let accent = to_color32(pal.accent_primary);
    p.circle(
        center,
        r,
        to_color32(pal.surface),
        Stroke::new(
            1.,
            if pal.is_admin {
                accent
            } else {
                to_color32(pal.specular_rim)
            },
        ),
    );
    let root = state.current_root;
    let bytes = state.effective_node_bytes(root);
    let fg = to_color32(pal.text_primary);
    let show_name = r >= 60. && !streamer_mode;
    let dy = (r * 0.39).min(34.);
    if show_name {
        let font = FontId::proportional((r * 0.17).clamp(11., 15.));
        let ink = to_color32(pal.text_secondary);
        let name = fit_middle_path(p, tree.name(root), &font, ink, r * 1.48);
        p.text(
            center - vec2(0., dy),
            Align2::CENTER_CENTER,
            name,
            font,
            ink,
        );
    }
    let size = format_size(bytes, state.size_unit);
    let mut font = title(ui, (r * 0.32).clamp(11., 27.));
    let measured = p
        .layout_no_wrap(size.clone(), font.clone(), fg)
        .size()
        .x
        .max(1.);
    font.size *= (r * 1.64 / measured).min(1.);
    p.text(
        center - vec2(0., if r >= 38. && !show_name { 8. } else { 0. }),
        Align2::CENTER_CENTER,
        size,
        font,
        fg,
    );
    if r >= 38. {
        p.text(
            center + vec2(0., dy),
            Align2::CENTER_CENTER,
            format_percent(bytes, state.effective_node_bytes(NodeId::ROOT)),
            title(ui, (r * 0.2).clamp(10., 14.)),
            accent,
        );
    }
}

fn is_descendant_sector(ancestor: &SunburstSector, candidate: &SunburstSector) -> bool {
    if candidate.ring <= ancestor.ring {
        return false;
    }
    let mid = candidate.mid_angle();
    mid > ancestor.start_angle && mid < ancestor.end_angle
}

fn sector_dim(
    active: Option<&SunburstSector>,
    sector: &SunburstSector,
    matches_group: bool,
) -> f32 {
    if !matches_group {
        return 0.85;
    }
    if let Some(focus) = active {
        if focus != sector
            && !is_descendant_sector(focus, sector)
            && !is_descendant_sector(sector, focus)
        {
            return 0.70;
        }
    }
    0.
}

fn paint_active_outline(
    p: &Painter,
    center: Pos2,
    sector: &SunburstSector,
    gap: f32,
    color: Color32,
) {
    let inner = sector.inner_radius + gap * 0.5;
    let outer = sector.outer_radius - gap * 0.5;
    let pad = (gap * 0.5 / sector.mid_radius().max(1.)).min(sector.angular_span() * 0.25);
    let span = sector.angular_span() - pad * 2.;
    if outer <= inner || span <= 0. {
        return;
    }
    let steps = (span * outer / 5.).ceil().clamp(2., 512.) as usize;
    let point = |i: usize, r: f32| {
        center + egui::Vec2::angled(sector.start_angle + pad + span * i as f32 / steps as f32) * r
    };
    let points = (0..=steps)
        .map(|i| point(i, outer))
        .chain((0..=steps).rev().map(|i| point(i, inner)))
        .collect();
    p.add(Shape::closed_line(points, Stroke::new(2., color)));
}

fn paint_sector_names(
    p: &Painter,
    center: Pos2,
    layout: &SunburstLayout,
    tree: &ScanTree,
    state: &AppState,
) {
    for sector in &layout.sectors {
        if let Some(shape) = sector_label(p, center, sector, tree, state) {
            p.add(Shape::Text(shape));
        }
    }
}

fn sector_label(
    p: &Painter,
    center: Pos2,
    sector: &SunburstSector,
    tree: &ScanTree,
    state: &AppState,
) -> Option<egui::epaint::TextShape> {
    let id = sector.node_id?;
    if !matches!(sector.kind, SectorKind::Folder | SectorKind::File)
        || sector.flags.is_restricted()
        || sector.outer_radius - sector.inner_radius < 26.
        || sector.mid_radius() * sector.angular_span() < 46.
    {
        return None;
    }
    let name = tree.name(id);
    if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return None;
    }
    let dir = egui::Vec2::angled(sector.mid_angle());
    let at = center + dir * sector.mid_radius();
    if !p.clip_rect().contains(at) {
        return None;
    }
    let marked = marked_sector(*sector, state, tree);
    let ink = if marked.outer_color.relative_luminance() > 0.18 {
        Color32::from_rgb(8, 16, 27)
    } else {
        Color32::WHITE
    };
    let font = FontId::proportional(if sector.ring == 0 { 14. } else { 12. });
    let text = p.layout_no_wrap(name.to_owned(), font, ink);
    let half = text.size() * 0.5 + vec2(5., 3.);
    let near = sector.mid_radius() - half.y;
    if near < sector.inner_radius
        || half.x.atan2(near) * 2. > sector.angular_span()
        || (sector.mid_radius() + half.y).hypot(half.x) > sector.outer_radius
    {
        return None;
    }
    let angle = if dir.y > 0. {
        sector.mid_angle() - FRAC_PI_2
    } else {
        sector.mid_angle() + FRAC_PI_2
    };
    let pos = at - text.size() * 0.5;
    let shape = egui::epaint::TextShape::new(pos, text, ink)
        .with_angle_and_anchor(angle, Align2::CENTER_CENTER);
    let bounds = shape.visual_bounding_rect();
    p.clip_rect().contains_rect(bounds).then_some(shape)
}

#[derive(Clone)]
struct HoverReadout {
    badge: String,
    full_path: String,
    meta: String,
    icon: Icon,
    accent: Color32,
    active_hover: bool,
    is_folder: bool,
}

fn display_path(raw: &str, streamer_mode: bool, strings: &dyn TroyStrings) -> String {
    if streamer_mode {
        mask_path_for_streamer(raw, strings.streamer_hidden_label().as_ref())
    } else {
        raw.to_owned()
    }
}

fn node_locked(state: &AppState, tree: &ScanTree, id: NodeId) -> bool {
    state.collector.is_countdown_active() || state.collector.is_blocked_by_in_flight(tree, id)
}

fn busy_tooltip(state: &AppState, strings: &dyn TroyStrings) -> std::borrow::Cow<'static, str> {
    if state.collector.is_countdown_active() {
        strings.sb_busy_countdown()
    } else {
        strings.tooltip_busy_in_task()
    }
}

fn clamp_overlay_rect(rect: Rect, bounds: Rect) -> Rect {
    let margin = 4.0_f32;
    let width = rect.width().min((bounds.width() - 2.0 * margin).max(1.0));
    let height = rect.height().min((bounds.height() - 2.0 * margin).max(1.0));
    let max_x = (bounds.max.x - margin - width).max(bounds.min.x + margin);
    let max_y = (bounds.max.y - margin - height).max(bounds.min.y + margin);
    let x = rect.min.x.clamp(bounds.min.x + margin, max_x);
    let y = rect.min.y.clamp(bounds.min.y + margin, max_y);
    Rect::from_min_size(pos2(x, y), vec2(width, height))
}

#[allow(clippy::too_many_arguments)]
fn readout_for_node(
    id: NodeId,
    tree: &ScanTree,
    state: &AppState,
    pal: &ThemePalette,
    policy: Option<&dyn troy_platform::SystemPathsPolicy>,
    strings: &dyn TroyStrings,
    sector_accent: Option<Color32>,
    active_hover: bool,
    is_center_hub: bool,
    streamer_mode: bool,
) -> HoverReadout {
    let staged = state.collector.covering_node(tree, id);
    let root_bytes = state.effective_node_bytes(state.current_root);
    let Some(node) = tree.node(id) else {
        return HoverReadout {
            badge: strings.readout_badge_folder().into_owned(),
            full_path: display_path(
                &tree.full_path(state.current_root).to_string_lossy(),
                streamer_mode,
                strings,
            ),
            meta: String::new(),
            icon: Icon::Folder,
            accent: to_color32(pal.accent_primary),
            active_hover: false,
            is_folder: true,
        };
    };

    let path_buf = tree.full_path(id);
    let is_folder = node.flags.is_dir() && !node.flags.is_hidden_space();
    let is_protected = node.flags.is_protected()
        || (!node.flags.is_hidden_space()
            && policy.is_some_and(|p| p.check(&path_buf).is_err()));

    let base_badge = if node.flags.is_hidden_space() {
        strings.readout_badge_hidden_space()
    } else if staged.is_some() {
        if is_folder {
            strings.readout_badge_folder_marked()
        } else {
            strings.readout_badge_file_marked()
        }
    } else if is_protected {
        if is_folder {
            strings.readout_badge_folder_protected()
        } else {
            strings.readout_badge_file_protected()
        }
    } else if node.flags.is_restricted() {
        if is_folder {
            strings.readout_badge_folder_restricted()
        } else {
            strings.readout_badge_file_restricted()
        }
    } else if is_folder {
        strings.readout_badge_folder()
    } else {
        strings.readout_badge_file()
    };
    let badge = if is_center_hub {
        strings.readout_badge_center_prefix(base_badge.as_ref())
    } else {
        base_badge.into_owned()
    };

    let glyph = if node.flags.is_hidden_space() || node.flags.is_restricted() || is_protected {
        Icon::Lock
    } else if is_folder {
        Icon::Folder
    } else {
        Icon::File
    };

    let default_accent = if staged.is_some() {
        crate::theme::staged_color(pal)
    } else if is_folder {
        to_color32(pal.accent_primary)
    } else {
        let cat = troy_model::FileCategory::from_name(tree.name(id));
        to_color32(crate::map_key::file_tint(
            &crate::map_key::canonical_legend_palette(pal),
            cat,
        ))
    };
    let accent = if staged.is_some() {
        crate::theme::staged_color(pal)
    } else {
        sector_accent.unwrap_or(default_accent)
    };

    let full_path = if node.flags.is_hidden_space() {
        strings.readout_hidden_space_desc(tree.name(id))
    } else {
        display_path(&path_buf.to_string_lossy(), streamer_mode, strings)
    };

    let shown_bytes = state.effective_node_bytes(id);
    let size = format_size(shown_bytes, state.size_unit);
    let pct = format_percent(shown_bytes, root_bytes);
    let meta = if node.flags.is_hidden_space() {
        format!("{size}  ·  {pct}")
    } else if is_folder {
        if state.is_owner_filter_active() {
            strings.readout_filtered_by_owner(&size, &pct)
        } else {
            strings.readout_folder_counts(
                &size,
                &pct,
                u64::from(node.file_count),
                u64::from(node.dir_count),
            )
        }
    } else {
        let cat = strings.file_category_label(troy_model::FileCategory::from_name(tree.name(id)));
        format!("{cat}  ·  {size}  ·  {pct}")
    };

    HoverReadout {
        badge,
        full_path,
        meta,
        icon: glyph,
        accent,
        active_hover,
        is_folder,
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_hover_readout(
    live_hit: Option<HitResult>,
    layout: &SunburstLayout,
    state: &AppState,
    tree: &ScanTree,
    pal: &ThemePalette,
    policy: Option<&dyn troy_platform::SystemPathsPolicy>,
    strings: &dyn TroyStrings,
    streamer_mode: bool,
) -> HoverReadout {
    let root_bytes = state.effective_node_bytes(state.current_root);

    if let Some(hit) = live_hit {
        match hit {
            HitResult::Sector(idx) => {
                if let Some(sec) = layout.sectors.get(idx) {
                    let sec_accent = to_color32(sec.inner_color);
                    match sec.kind {
                        SectorKind::SmallerObjects { count, parent_id } => {
                            let parent_path = tree.full_path(parent_id);
                            let size = format_size(sec.bytes, state.size_unit);
                            let pct = format_percent(sec.bytes, root_bytes);
                            return HoverReadout {
                                badge: strings.readout_badge_group().into_owned(),
                                full_path: strings.readout_group_path(
                                    &display_path(
                                        &parent_path.to_string_lossy(),
                                        streamer_mode,
                                        strings,
                                    ),
                                    count as usize,
                                ),
                                meta: strings.readout_click_to_expand(&size, &pct),
                                icon: Icon::More,
                                accent: to_color32(pal.text_secondary),
                                active_hover: true,
                                is_folder: false,
                            };
                        }
                        SectorKind::HiddenSpace => {
                            if let Some(id) = sec.node_id {
                                return readout_for_node(
                                    id,
                                    tree,
                                    state,
                                    pal,
                                    policy,
                                    strings,
                                    Some(sec_accent),
                                    true,
                                    false,
                                    streamer_mode,
                                );
                            }
                            let size = format_size(sec.bytes, state.size_unit);
                            let pct = format_percent(sec.bytes, root_bytes);
                            return HoverReadout {
                                badge: strings.readout_badge_hidden_space().into_owned(),
                                full_path: strings.readout_unaccounted_space().into_owned(),
                                meta: format!("{size}  ·  {pct}"),
                                icon: Icon::Lock,
                                accent: sec_accent,
                                active_hover: true,
                                is_folder: false,
                            };
                        }
                        SectorKind::Folder | SectorKind::File => {
                            if let Some(id) = sec.node_id {
                                return readout_for_node(
                                    id,
                                    tree,
                                    state,
                                    pal,
                                    policy,
                                    strings,
                                    Some(sec_accent),
                                    true,
                                    false,
                                    streamer_mode,
                                );
                            }
                        }
                    }
                }
            }
            HitResult::CenterHub => {
                let mut r = readout_for_node(
                    state.current_root,
                    tree,
                    state,
                    pal,
                    policy,
                    strings,
                    Some(to_color32(pal.accent_primary)),
                    true,
                    true,
                    streamer_mode,
                );
                if state.current_root != NodeId::ROOT {
                    r.meta = strings
                        .readout_click_to_go_up(&format_size(root_bytes, state.size_unit));
                }
                return r;
            }
            HitResult::Outside => {}
        }
    }

    if let Some(hovered_id) = state
        .hovered_node
        .filter(|&id| tree.node(id).is_some_and(|n| !n.flags.is_removed()))
    {
        let sec_accent = layout
            .sectors
            .iter()
            .find(|s| s.node_id == Some(hovered_id))
            .map(|s| to_color32(s.inner_color));
        return readout_for_node(
            hovered_id,
            tree,
            state,
            pal,
            policy,
            strings,
            sec_accent,
            true,
            false,
            streamer_mode,
        );
    }

    if let Some(sel_id) = state
        .selected_node
        .filter(|&id| tree.node(id).is_some_and(|n| !n.flags.is_removed()))
    {
        return readout_for_node(
            sel_id, tree, state, pal, policy, strings, None, false, false,
            streamer_mode,
        );
    }

    let mut root_readout = readout_for_node(
        state.current_root,
        tree,
        state,
        pal,
        policy,
        strings,
        Some(to_color32(pal.accent_primary)),
        false,
        false,
        streamer_mode,
    );
    root_readout.meta =
        strings.readout_hover_to_inspect(&format_size(root_bytes, state.size_unit));
    root_readout
}

fn fit_middle_path(p: &Painter, path: &str, font: &FontId, color: Color32, max_width: f32) -> String {
    if p.layout_no_wrap(path.to_owned(), font.clone(), color).size().x <= max_width {
        return path.to_owned();
    }
    let sep = if path.contains('\\') { '\\' } else { '/' };
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= 5 {
        return path.to_owned();
    }
    let prefix_len = path
        .find(sep)
        .map_or(0, |idx| path.get(..=idx).map_or(0, |head| head.chars().count().min(12)));
    let prefix: String = chars.iter().take(prefix_len).collect();

    let mut lo = 0usize;
    let mut hi = chars.len().saturating_sub(prefix_len);
    let mut best: Option<String> = None;
    while lo <= hi {
        let take_tail = (lo + hi) / 2;
        if take_tail == 0 {
            lo = 1;
            continue;
        }
        let tail_start = chars.len().saturating_sub(take_tail);
        let tail: String = chars.iter().skip(tail_start).collect();
        let candidate = if prefix.is_empty() {
            format!("…{tail}")
        } else {
            format!("{prefix}…{sep}{}", tail.trim_start_matches(sep))
        };
        if p.layout_no_wrap(candidate.clone(), font.clone(), color).size().x <= max_width {
            best = Some(candidate);
            lo = take_tail + 1;
        } else {
            if take_tail == 1 {
                break;
            }
            hi = take_tail - 1;
        }
    }
    best.unwrap_or_else(|| {
        let leaf = path
            .trim_end_matches(sep)
            .rsplit(sep)
            .next()
            .filter(|leaf| !leaf.is_empty())
            .unwrap_or(path);
        leaf.to_owned()
    })
}

fn paint_hover_readout(ui: &Ui, rect: Rect, readout: &HoverReadout, pal: &ThemePalette) {
    let p = ui.painter_at(rect);
    let surface = to_color32(pal.surface);
    let fg = to_color32(pal.text_primary);
    let muted = to_color32(pal.text_secondary);

    let bg = if readout.active_hover {
        surface.lerp_to_gamma(readout.accent, if pal.is_dark { 0.14 } else { 0.09 })
    } else {
        surface
    };
    let border = if readout.active_hover {
        scale_alpha(readout.accent, 0.72)
    } else {
        to_color32(pal.specular_rim)
    };
    p.rect(
        rect,
        10,
        bg,
        Stroke::new(if readout.active_hover { 1.4 } else { 1.0 }, border),
        StrokeKind::Inside,
    );

    let cy = rect.center().y;
    let badge_font = title(ui, 11.5);
    let badge_text_w = p
        .layout_no_wrap(readout.badge.clone(), badge_font.clone(), fg)
        .size()
        .x;
    let badge_h = 26.0;
    let badge_w = (badge_text_w + 34.0)
        .min((rect.width() * 0.36).max(88.0))
        .min((rect.width() - 16.0).max(1.0));
    let badge_rect = Rect::from_min_size(
        pos2(rect.left() + 8.0, cy - badge_h * 0.5),
        vec2(badge_w, badge_h),
    );
    let pill_fill = scale_alpha(
        readout.accent,
        if readout.active_hover {
            if pal.is_dark { 0.30 } else { 0.22 }
        } else if pal.is_dark {
            0.18
        } else {
            0.14
        },
    );
    let pill_stroke = scale_alpha(readout.accent, if readout.active_hover { 0.85 } else { 0.45 });
    p.rect(
        badge_rect,
        7,
        pill_fill,
        Stroke::new(1.0, pill_stroke),
        StrokeKind::Inside,
    );

    let badge_ink = if readout.is_folder && pal.is_dark {
        readout.accent.lerp_to_gamma(Color32::WHITE, 0.45)
    } else if pal.is_dark {
        readout.accent.lerp_to_gamma(Color32::WHITE, 0.35)
    } else {
        readout.accent.lerp_to_gamma(Color32::from_rgb(12, 24, 42), 0.38)
    };
    icon(&p, pos2(badge_rect.left() + 13.0, cy), readout.icon, badge_ink);
    line(
        &p,
        pos2(badge_rect.left() + 25.0, cy),
        (badge_rect.right() - (badge_rect.left() + 25.0) - 6.0).max(1.0),
        &readout.badge,
        badge_font,
        badge_ink,
    );

    let right_pad = rect.right() - 12.0;
    let path_left = badge_rect.right() + 12.0;
    let meta_font = FontId::proportional(12.5);
    let meta_w = if !readout.meta.is_empty() && rect.width() >= 460.0 {
        let measured = p
            .layout_no_wrap(readout.meta.clone(), meta_font.clone(), muted)
            .size()
            .x;
        let max_meta_w = (rect.width() * 0.44).max(120.0);
        if measured <= max_meta_w {
            p.text(
                pos2(right_pad, cy),
                Align2::RIGHT_CENTER,
                &readout.meta,
                meta_font,
                if readout.active_hover { fg } else { muted },
            );
            measured + 14.0
        } else {
            0.0
        }
    } else {
        0.0
    };

    let path_avail = (right_pad - meta_w - path_left).max(0.0);
    if path_avail >= 4.0 {
        let path_font = title(ui, 14.0);
        let fitted = fit_middle_path(&p, &readout.full_path, &path_font, fg, path_avail);
        line(&p, pos2(path_left, cy), path_avail, &fitted, path_font, fg);
    }

    ui.interact(
        rect,
        ui.make_persistent_id("sunburst_hover_readout"),
        Sense::hover(),
    )
    .on_hover_text(&readout.full_path);
}

fn normalize_volume_prefix(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let lower = if cfg!(windows) {
        raw.to_lowercase()
    } else {
        raw.to_ascii_lowercase()
    };
    let trimmed = lower.trim_end_matches('\\');
    if trimmed.is_empty() {
        "\\".to_string()
    } else {
        trimmed.to_string()
    }
}

fn path_matches_volume_mount(target_norm: &str, mount_norm: &str) -> bool {
    if mount_norm == "\\" {
        return target_norm.starts_with('\\');
    }
    if target_norm == mount_norm {
        return true;
    }
    target_norm
        .strip_prefix(mount_norm)
        .is_some_and(|rest| rest.starts_with('\\'))
}

fn clamp_pan_offset(offset: egui::Vec2, radius: f32, area_size: egui::Vec2) -> egui::Vec2 {
    let max_x = (radius + area_size.x * 0.35).max(80.0);
    let max_y = (radius + area_size.y * 0.35).max(80.0);
    vec2(offset.x.clamp(-max_x, max_x), offset.y.clamp(-max_y, max_y))
}

fn sector_matches_legend_group(
    group: LegendGroup,
    sector: &SunburstSector,
    state: &AppState,
    tree: &ScanTree,
    layout: &SunburstLayout,
    folder_totals: &std::collections::HashMap<NodeId, CategoryTotals>,
) -> bool {
    match group {
        LegendGroup::Folders => match sector.kind {
            SectorKind::Folder => true,
            SectorKind::SmallerObjects { parent_id, .. } => smaller_group_has_match(
                state,
                tree,
                layout,
                sector.ring,
                parent_id,
                folder_totals,
                LegendGroup::Folders,
            ),
            _ => false,
        },
        LegendGroup::Files => match sector.kind {
            SectorKind::File => true,
            SectorKind::SmallerObjects { parent_id, .. } => smaller_group_has_match(
                state,
                tree,
                layout,
                sector.ring,
                parent_id,
                folder_totals,
                LegendGroup::Files,
            ),
            _ => false,
        },
        LegendGroup::Type(category) => {
            let cat_idx = crate::map_key::file_category_index(category);
            match sector.kind {
                SectorKind::File => sector.file_category == Some(category),
                SectorKind::Folder => sector
                    .node_id
                    .and_then(|id| folder_totals.get(&id))
                    .is_some_and(|totals| totals.counts[cat_idx] != 0),
                SectorKind::SmallerObjects { parent_id, .. } => smaller_group_has_match(
                    state,
                    tree,
                    layout,
                    sector.ring,
                    parent_id,
                    folder_totals,
                    LegendGroup::Type(category),
                ),
                SectorKind::HiddenSpace => false,
            }
        }
    }
}

fn smaller_group_has_match(
    state: &AppState,
    tree: &ScanTree,
    layout: &SunburstLayout,
    ring: u8,
    parent_id: NodeId,
    folder_totals: &std::collections::HashMap<NodeId, CategoryTotals>,
    group: LegendGroup,
) -> bool {
    let filtering = state.is_owner_filter_active();
    tree.children(parent_id).any(|cid| {
        let Some(node) = tree.node(cid) else {
            return false;
        };
        if node.flags.is_removed() || node.flags.is_hidden_space() {
            return false;
        }
        let eff = state.effective_node_bytes(cid);
        if eff == 0 && filtering {
            return false;
        }
        let is_standalone = layout
            .sectors
            .iter()
            .any(|s| s.ring == ring && s.node_id == Some(cid));
        if is_standalone {
            return false;
        }
        match group {
            LegendGroup::Folders => node.flags.is_dir(),
            LegendGroup::Files => node.flags.is_file() && !node.flags.is_hardlink_secondary(),
            LegendGroup::Type(cat) => {
                let cat_idx = crate::map_key::file_category_index(cat);
                if node.flags.is_dir() {
                    folder_totals
                        .get(&cid)
                        .is_some_and(|totals| totals.counts[cat_idx] != 0)
                } else {
                    node.flags.is_file()
                        && !node.flags.is_hardlink_secondary()
                        && troy_model::FileCategory::from_name(tree.name(cid)) == cat
                }
            }
        }
    })
}

fn compute_folder_totals(
    state: &AppState,
    tree: &ScanTree,
    root_id: NodeId,
    max_cache_depth: u8,
) -> std::collections::HashMap<NodeId, CategoryTotals> {
    let filtering = state.is_owner_filter_active();
    let mut out = std::collections::HashMap::new();
    let mut stack = vec![(root_id, tree.children(root_id), CategoryTotals::default())];
    while let Some((_, children, totals)) = stack.last_mut() {
        if let Some(id) = children.next() {
            let Some(node) = tree.node(id) else { continue };
            let bytes = state.effective_node_bytes(id);
            if node.flags.is_removed() || node.flags.is_hidden_space() || (filtering && bytes == 0)
            {
                continue;
            }
            if node.flags.is_dir() {
                totals.folder_bytes = totals.folder_bytes.saturating_add(bytes);
                stack.push((id, tree.children(id), CategoryTotals::default()));
            } else if node.flags.is_file() && !node.flags.is_hardlink_secondary() {
                let count = if node.flags.is_aggregated_tail() {
                    u64::from(node.file_count.max(1))
                } else {
                    1
                };
                totals.add_file(
                    troy_model::FileCategory::from_name(tree.name(id)),
                    bytes,
                    count,
                );
            }
        } else if let Some((id, _, done)) = stack.pop() {
            if stack.len() <= usize::from(max_cache_depth) {
                out.insert(id, done);
            }
            if let Some((_, _, parent)) = stack.last_mut() {
                parent.folders = parent
                    .folders
                    .saturating_add(done.folders)
                    .saturating_add(1);
                for i in 0..8 {
                    parent.bytes[i] = parent.bytes[i].saturating_add(done.bytes[i]);
                    parent.counts[i] = parent.counts[i].saturating_add(done.counts[i]);
                }
            }
        }
    }
    out
}

fn legend_scope_totals(
    id: NodeId,
    state: &AppState,
    tree: &ScanTree,
    folders: &std::collections::HashMap<NodeId, CategoryTotals>,
) -> (NodeId, CategoryTotals) {
    if let Some(&totals) = folders.get(&id) {
        return (id, totals);
    }
    if let Some(node) = tree.node(id) {
        let bytes = state.effective_node_bytes(id);
        if node.flags.is_file()
            && !node.flags.is_removed()
            && !node.flags.is_hidden_space()
            && !node.flags.is_hardlink_secondary()
            && (!state.is_owner_filter_active() || bytes > 0)
            && node
                .parent
                .is_some_and(|parent| folders.contains_key(&parent))
        {
            let count = if node.flags.is_aggregated_tail() {
                u64::from(node.file_count.max(1))
            } else {
                1
            };
            let mut totals = CategoryTotals::default();
            totals.add_file(
                troy_model::FileCategory::from_name(tree.name(id)),
                bytes,
                count,
            );
            return (id, totals);
        }
    }
    (
        state.current_root,
        folders
            .get(&state.current_root)
            .copied()
            .unwrap_or_default(),
    )
}





fn legend_group_color(group: LegendGroup, pal: &ThemePalette) -> Color32 {
    let legend_pal = crate::map_key::canonical_legend_palette(pal);
    match group {
        LegendGroup::Folders | LegendGroup::Files => to_color32(legend_pal.accent_primary),
        LegendGroup::Type(cat) => to_color32(crate::map_key::file_tint(&legend_pal, cat)),
    }
}

fn legend_group_label(group: LegendGroup, strings: &dyn TroyStrings) -> String {
    match group {
        LegendGroup::Folders => strings.legend_folders().into_owned(),
        LegendGroup::Files => strings.legend_files().into_owned(),
        LegendGroup::Type(cat) => strings.legend_category_label(cat).into_owned(),
    }
}

fn readout_for_legend_group(
    group: LegendGroup,
    group_bytes: u64,
    count: u64,
    state: &AppState,
    pal: &ThemePalette,
    strings: &dyn TroyStrings,
) -> HoverReadout {
    let root_bytes = state.effective_node_bytes(state.current_root);
    let label = legend_group_label(group, strings);
    let accent = legend_group_color(group, pal);
    let size = format_size(group_bytes, state.size_unit);
    let pct = format_percent(group_bytes, root_bytes);
    let is_folder = matches!(group, LegendGroup::Folders);
    let unit_word_count = strings.sb_legend_group_count(is_folder, count);
    HoverReadout {
        badge: if is_folder {
            strings.readout_badge_folder().into_owned()
        } else {
            strings.readout_badge_file().into_owned()
        },
        full_path: label,
        meta: format!("{size}  ·  {pct}  ·  {unit_word_count}"),
        icon: if is_folder { Icon::Folder } else { Icon::File },
        accent,
        active_hover: true,
        is_folder,
    }
}

pub(crate) fn resolve_volume_capacity(state: &AppState, tree: &ScanTree) -> Option<(u64, u64)> {
    if tree.volume_total_bytes > 0 {
        let free = tree
            .volume_total_bytes
            .saturating_sub(tree.volume_used_bytes);
        return Some((tree.volume_total_bytes, free));
    }
    let root_norm = normalize_volume_prefix(&tree.root_path);
    let best = state
        .volumes
        .iter()
        .filter(|v| v.total_bytes > 0)
        .filter_map(|v| {
            let m_norm = normalize_volume_prefix(&v.mount_path);
            path_matches_volume_mount(&root_norm, &m_norm).then_some((m_norm.len(), v))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, v)| v)?;
    let free = best.available_bytes.min(best.total_bytes);
    Some((best.total_bytes, free))
}

fn gauge_level_for_free_ratio(free_ratio: f64) -> troy_model::GaugeLevel {
    let free_pct = free_ratio * 100.0;
    if free_pct >= 50.0 {
        troy_model::GaugeLevel::Green
    } else if free_pct >= 30.0 {
        troy_model::GaugeLevel::Yellow
    } else if free_pct >= 15.0 {
        troy_model::GaugeLevel::Orange
    } else {
        troy_model::GaugeLevel::Red
    }
}

fn paint_volume_space_badge(
    ui: &mut Ui,
    total_bytes: u64,
    free_bytes: u64,
    size_unit: troy_model::SizeUnit,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) {
    let used_bytes = total_bytes.saturating_sub(free_bytes);
    let free_ratio = if total_bytes > 0 {
        (free_bytes as f64 / total_bytes as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let used_ratio = (1.0 - free_ratio).clamp(0.0, 1.0) as f32;
    let level = gauge_level_for_free_ratio(free_ratio);
    let bar_col = gauge_color(level, palette);
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);

    let total_str = format_size(total_bytes, size_unit);
    let free_str = format_size(free_bytes, size_unit);
    let used_str = format_size(used_bytes, size_unit);

    let resp = egui::Frame::NONE
        .fill(scale_alpha(to_color32(palette.surface), 0.92))
        .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;

            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(strings.volume_total_label().as_ref())
                        .small()
                        .color(muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(&total_str)
                            .small()
                            .strong()
                            .color(primary),
                    );
                });
            });

            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(strings.volume_free_label().as_ref())
                        .small()
                        .color(muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(&free_str)
                            .small()
                            .strong()
                            .color(bar_col),
                    );
                });
            });

            let bar_w = ui.available_width().max(40.0);
            let (bar_rect, _) = ui.allocate_exact_size(vec2(bar_w, 4.5), Sense::hover());
            let p = ui.painter();
            p.rect_filled(bar_rect, 2.5, scale_alpha(muted, 0.22));
            if used_ratio > 0.001 {
                let fill_w = (bar_rect.width() * used_ratio).max(3.0);
                p.rect_filled(
                    Rect::from_min_size(bar_rect.min, vec2(fill_w, bar_rect.height())),
                    2.5,
                    bar_col,
                );
            }
        })
        .response;

    let tooltip = format!(
        "{}: {total_str}  ·  {}: {used_str} ({})  ·  {}: {free_str} ({})",
        strings.volume_total_label(),
        strings.volume_used_label(),
        format_percent(used_bytes, total_bytes),
        strings.volume_free_label(),
        format_percent(free_bytes, total_bytes),
    );
    resp.on_hover_text(tooltip);
}

#[allow(clippy::too_many_arguments)]
fn show_sector_context_menu(
    ctx: &egui::Context,
    menu: SectorContextMenu,
    state: &AppState,
    tree: &ScanTree,
    palette: &ThemePalette,
    policy: Option<&dyn troy_platform::SystemPathsPolicy>,
    strings: &dyn TroyStrings,
    opened_this_frame: bool,
    can_reset_zoom: bool,
    zoom_scale: f32,
    reset_zoom_requested: &mut bool,
    actions: &mut Vec<SunburstAction>,
    streamer_mode: bool,
) -> bool {
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let orange = crate::theme::staged_color(palette);
    let reset_label = if (zoom_scale - 1.0).abs() > 0.01 {
        format!(
            "{} ({}%)",
            strings.reset_zoom_action(),
            (zoom_scale * 100.0).round() as u32
        )
    } else {
        strings.reset_zoom_action().into_owned()
    };

    let sector_ctx = match menu.target {
        ContextMenuTarget::Sector { node_id, from_arc } => {
            let Some(node) = tree.node(node_id) else {
                return false;
            };
            if node.flags.is_removed() {
                return false;
            }
            Some((node_id, from_arc, node.flags))
        }
        ContextMenuTarget::Canvas => None,
    };

    let mut close_menu = false;
    let area_resp = egui::Area::new(egui::Id::NULL.with("troy_sunburst_sector_context_menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(menu.pos)
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
                .corner_radius(egui::CornerRadius::same(10))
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

                    if let Some((node_id, from_arc, flags)) = sector_ctx {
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
                        let countdown = state.collector.is_countdown_active();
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

                        let directory =
                            flags.is_dir() || flags.is_hidden_space() || flags.is_restricted();
                        let can_open = directory
                            && !in_flight
                            && (!state.is_owner_filter_active()
                                || state.has_visible_children(node_id));

                        let item_name = if streamer_mode {
                            display_path(
                                &tree.full_path(node_id).to_string_lossy(),
                                true,
                                strings,
                            )
                        } else {
                            tree.name(node_id).to_owned()
                        };
                        let item_size = format_size(
                            state.effective_node_bytes(node_id),
                            state.size_unit,
                        );

                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(item_name)
                                        .small()
                                        .strong()
                                        .color(primary),
                                )
                                .truncate(),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new(&item_size).small().color(muted),
                                    );
                                },
                            );
                        });
                        ui.separator();

                        let btn_w = ui.available_width();
                        let toggle_text = if is_staged && may_toggle {
                            egui::RichText::new(&toggle_label).strong().color(orange)
                        } else if may_toggle {
                            egui::RichText::new(&toggle_label).strong().color(primary)
                        } else {
                            egui::RichText::new(&toggle_label).color(muted)
                        };
                        let toggle_btn = ui.add_enabled(
                            may_toggle,
                            egui::Button::new(toggle_text).min_size(vec2(btn_w, 26.0)),
                        );
                        let toggle_btn = if locked {
                            toggle_btn.on_disabled_hover_text(busy_tooltip(state, strings).as_ref())
                        } else {
                            toggle_btn
                        };
                        if toggle_btn.clicked() {
                            actions.push(SunburstAction::Select(node_id));
                            actions.push(SunburstAction::SetMarks(vec![node_id], !is_staged));
                            close_menu = true;
                        }

                        if can_open
                            && ui
                                .add(
                                    egui::Button::new(strings.open_folder().as_ref())
                                        .min_size(vec2(btn_w, 24.0)),
                                )
                                .clicked()
                        {
                            actions.push(SunburstAction::DrillDown { node_id, from_arc });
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

                        if flags.is_dir() {
                            let rescan = ui.add_enabled(
                                !locked,
                                egui::Button::new(strings.rescan_folder_action().as_ref())
                                    .min_size(vec2(btn_w, 24.0)),
                            );
                            let rescan = if locked {
                                rescan.on_disabled_hover_text(busy_tooltip(state, strings).as_ref())
                            } else {
                                rescan
                            };
                            if rescan.clicked() {
                                actions.push(SunburstAction::RescanFolder(node_id));
                                close_menu = true;
                            }
                        }

                        ui.separator();
                    }

                    let btn_w = ui.available_width();
                    if ui
                        .add_enabled(
                            can_reset_zoom,
                            egui::Button::new(&reset_label).min_size(vec2(btn_w, 24.0)),
                        )
                        .clicked()
                    {
                        *reset_zoom_requested = true;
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


