//! 1-pass vertex-colored sunburst renderer with cached base mesh,
//! hover lift/spotlight overlay, and all "Zero-Waste Motion" animations.

use crate::map_key::{HoveredLegendState, LegendGroup};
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

/// User interaction emitted by [`SunburstRenderer::show`].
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
    tree_revision: u64,
    root_id: NodeId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LensAnchor {
    tree_revision: u64,
    root_id: NodeId,
    node_id: NodeId,
}

/// Stateful sunburst renderer caching static wedge geometry and reusing mesh buffers.
///
/// Hover states are drawn strictly as a lightweight overlay (`+4..6 px` radial lift,
/// luminescent `rim_color`, and Lineage Spotlight dimming) without rebuilding the base mesh.
pub struct SunburstRenderer {
    pub layout_cache: LayoutCache,
    pub config: SunburstConfig,
    folder_texture: Option<egui::TextureHandle>,
    map_key: crate::map_key::MapKey,
    base_mesh: Mesh,
    overlay_mesh: Mesh,
    base_mesh_key: Option<GeometryCacheKey>,
    base_mesh_builds: u64,
    overlay_draws: u64,
    sweep: Option<Sweep>,
    last_focus: Option<NodeId>,
    lens_anchor: Option<LensAnchor>,
    last_lifted_key: Option<GeometryCacheKey>,
    last_lifted_hits: Vec<(usize, SunburstSector, f32)>,
    folder_shares_scope: (u64, NodeId),
    folder_shares_cache: std::collections::HashMap<NodeId, [f32; 8]>,
    present_categories: [bool; 8],
    zoom_scale: f32,
    pan_offset: egui::Vec2,
    panning: bool,
    last_zoom_root: NodeId,
    collector_rev: u64,
    last_legend_scope: (u64, NodeId),
    context_menu: Option<SectorContextMenu>,
}

impl Default for SunburstRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl SunburstRenderer {
    /// Creates a new renderer with empty reusable mesh buffers.
    #[must_use]
    pub fn new() -> Self {
        Self {
            layout_cache: LayoutCache::new(),
            config: SunburstConfig {
                inner_radius_ratio: 0.30,
                sector_gap_px: 1.6,
                ..Default::default()
            },
            folder_texture: None,
            map_key: Default::default(),
            base_mesh: Mesh::default(),
            overlay_mesh: Mesh::default(),
            base_mesh_key: None,
            base_mesh_builds: 0,
            overlay_draws: 0,
            sweep: None,
            last_focus: None,
            lens_anchor: None,
            last_lifted_key: None,
            last_lifted_hits: Vec::new(),
            folder_shares_scope: (u64::MAX, NodeId::ROOT),
            folder_shares_cache: std::collections::HashMap::new(),
            present_categories: [false; 8],
            zoom_scale: 1.0,
            pan_offset: egui::Vec2::ZERO,
            panning: false,
            last_zoom_root: NodeId::ROOT,
            collector_rev: u64::MAX,
            last_legend_scope: (u64::MAX, NodeId::ROOT),
            context_menu: None,
        }
    }

    /// Number of times the static base mesh has been tessellated.
    #[must_use]
    pub const fn base_mesh_builds(&self) -> u64 {
        self.base_mesh_builds
    }

    /// Number of times the lightweight hover/animation overlay has been drawn.
    #[must_use]
    pub const fn overlay_draws(&self) -> u64 {
        self.overlay_draws
    }

    /// Current interactive zoom scale (`1.0` = default fit).
    #[must_use]
    pub const fn zoom_scale(&self) -> f32 {
        self.zoom_scale
    }

    /// Current interactive pan offset in logical pixels (`Vec2::ZERO` = centered).
    #[must_use]
    pub const fn pan_offset(&self) -> egui::Vec2 {
        self.pan_offset
    }

    /// Returns `true` when the diagram is currently zoomed or panned away from its default fit.
    #[must_use]
    pub fn is_zoomed_or_panned(&self) -> bool {
        (self.zoom_scale - 1.0).abs() > 1e-3 || self.pan_offset.length() > 0.5
    }

    /// Resets interactive zoom and pan back to the default centered `1.0x` fit.
    pub fn reset_zoom(&mut self) {
        if self.is_zoomed_or_panned() || self.panning {
            self.zoom_scale = 1.0;
            self.pan_offset = egui::Vec2::ZERO;
            self.panning = false;
            self.lens_anchor = None;
            self.layout_cache.invalidate();
            self.base_mesh_key = None;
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
            self.lens_anchor = None;
            self.layout_cache.invalidate();
            self.base_mesh_key = None;
        }
    }

    /// Renders the sunburst diagram inside the current `ui` region and returns actions.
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
        let hover_bar_h = 42.;
        let diagram_h = (avail.y - hover_bar_h - 8.).max(1.);
        let (area, response) =
            ui.allocate_exact_size(vec2(avail.x, diagram_h), Sense::click_and_drag());
        let hover_rect = Rect::from_min_size(
            area.left_bottom() + vec2(0., 8.),
            vec2(avail.x, hover_bar_h),
        );
        let compact = area.width() < 320. || area.height() < 200.;
        let mut rect = area;
        let mut legend_col_w = 0.0_f32;
        if compact {
            rect.min.y += (rect.height() * 0.25).min(28.);
        } else {
            let desired_legend_w = crate::map_key::vertical_legend_width(ui, strings);
            legend_col_w = desired_legend_w.min((area.width() * 0.34).max(120.0));
            let naive_radius = (area.width().min(area.height()) * 0.5 - 18.).max(16.);
            let naive_donut_left = area.center().x - naive_radius;
            if naive_donut_left < area.left() + legend_col_w + 12.0 {
                rect.min.x = (area.left() + legend_col_w).min(area.right() - 64.0);
            }
        }
        let painter = ui.painter_at(area);

        let Some(tree) = &state.tree else {
            self.reset_zoom();
            return actions;
        };

        if self.last_zoom_root != state.current_root {
            self.last_zoom_root = state.current_root;
            self.reset_zoom();
        }

        let base_center = rect.center();
        let base_max_radius = (rect.width().min(rect.height()) * 0.5 - 18.).max(16.);
        let is_admin = tree.is_admin || palette.is_admin;
        let motion = &state.clock.motion;
        let zoom = motion.zoom_morph();
        let zooming = zoom.active && zoom.progress.value < 0.999;
        let blossoming = (0..self.config.max_rings)
            .any(|r| (motion.blossom_ring_progress(r as usize) - 1.).abs() > 0.001);
        let moving = blossoming || zooming;

        // Interactive sunburst zoom (Ctrl+Plus / Ctrl+Minus / Ctrl+0 / Ctrl+MouseWheel)
        // and zero-lag active pan continuation before computing this frame's layout.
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
                        self.lens_anchor = None;
                        self.layout_cache.invalidate();
                        self.base_mesh_key = None;
                    }
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                }
            }
        } else {
            self.panning = false;
        }

        let max_radius = (base_max_radius * self.zoom_scale).max(16.);
        let center_pos = base_center + self.pan_offset;

        // Layout is independent of transition progress. Reuse sector angles,
        // colors and hit-test geometry for the whole animation.
        let key = GeometryCacheKey {
            tree_revision: state.tree_revision,
            root_id: state.current_root,
            viewport_w_px: rect.width().round().max(1.0) as u32,
            viewport_h_px: rect.height().round().max(1.0) as u32,
            theme_hash: theme_hash(palette),
            is_admin,
            anim_bucket: 0,
        };

        let center_pt = Point2::new(center_pos.x, center_pos.y);
        if self.layout_cache.cached_layout().is_some_and(|l| {
            (l.center.x - center_pt.x).abs() > 0.5
                || (l.center.y - center_pt.y).abs() > 0.5
                || (l.outer_radius - max_radius).abs() > 0.5
        }) {
            self.layout_cache.invalidate();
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
            // Use the available space even when there are fewer than six levels.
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

        let folder_texture = self
            .folder_texture
            .get_or_insert_with(|| crate::map_key::folder_texture(ui));
        self.base_mesh.texture_id = folder_texture.id();
        self.overlay_mesh.texture_id = folder_texture.id();
        if self.folder_shares_scope != (state.tree_revision, state.current_root) {
            let (shares, present) = compute_folder_category_shares_and_presence(
                state,
                tree,
                state.current_root,
                self.config.max_rings + 2,
            );
            self.folder_shares_cache = shares;
            self.present_categories = present;
            self.folder_shares_scope = (state.tree_revision, state.current_root);
            self.base_mesh_key = None;
        }
        let rev = state.collector.revision();
        if self.collector_rev != rev {
            self.collector_rev = rev;
            self.base_mesh_key = None;
        }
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
                let bands_info = sector_radial_bands_and_rim(
                    sector,
                    state,
                    tree,
                    palette,
                    &self.folder_shares_cache,
                );
                let fill = match &bands_info {
                    Some((bands, _)) => SectorFill::RadialBands {
                        bands: bands.as_slice(),
                        crosshatch: true,
                    },
                    None => SectorFill::from_sector(sector),
                };
                tessellate_sector(
                    &mut self.base_mesh,
                    center_pos,
                    &sec,
                    0.,
                    growth,
                    growth.min(1.),
                    cfg.sector_gap_px,
                    fill,
                );
            }
            // Rebuild once at the exact final geometry, then keep the mesh until navigation or resize.
            self.base_mesh_key = (!moving).then_some(key);
            self.base_mesh_builds += 1;
        }

        // 2. Adaptive 1-pass ambient glow beneath the diagram (disabled in Eco mode).
        if state.clock.preset() != MotionPreset::Eco {
            let glow_tint = if is_admin {
                Color32::from_rgba_unmultiplied(124, 58, 237, 42)
            } else if let Some(h_node) = state.hovered_node {
                let c = layout
                    .sectors
                    .iter()
                    .find(|s| s.node_id == Some(h_node))
                    .map_or(palette.accent_primary, |s| {
                        sector_radial_bands_and_rim(
                            s,
                            state,
                            tree,
                            palette,
                            &self.folder_shares_cache,
                        )
                        .map_or(s.rim_color, |(_, rim)| rim)
                    });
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

        // 3. Draw cached base mesh in 1 pass.
        if !self.base_mesh.is_empty() {
            painter.add(Shape::mesh(self.base_mesh.clone()));
        }

        // Top-left Owner multi-filter panel positioned directly above the map legend.
        let mut legend_area = area;
        if !compact {
            let max_right = (center_pos.x - max_radius - 6.0).max(area.left() + legend_col_w);
            legend_area.max.x = max_right.min(area.right());
        }
        let mut owner_panel_rect: Option<Rect> = None;
        if let Some(out_owners) = owner_actions {
            if state.owner_indexing || !state.owner_totals.is_empty() {
                let panel_w = 196.0_f32.min((area.width() * 0.32).max(140.0));
                let max_panel_h = if compact {
                    (area.height() * 0.42).clamp(76.0, 150.0)
                } else {
                    (area.height() - 310.0).clamp(84.0, 210.0)
                };
                let owner_rect =
                    Rect::from_min_size(area.min + vec2(4.0, 4.0), vec2(panel_w, max_panel_h));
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

        // Top-right Volume capacity badge (total space + remaining free space) above the donut.
        let mut volume_panel_rect: Option<Rect> = None;
        if let Some((vol_total, vol_free)) = resolve_volume_capacity(state, tree) {
            let card_w = 184.0_f32.min((area.width() * 0.28).max(136.0));
            let left_bound = owner_panel_rect
                .map_or(area.left() + 4.0, |r| r.right() + 8.0);
            if area.right() - card_w - 4.0 >= left_bound {
                let vol_rect = Rect::from_min_size(
                    pos2(area.right() - card_w - 4.0, area.top() + 4.0),
                    vec2(card_w, 72.0),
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

        if !layout.sectors.is_empty() {
            if self.last_legend_scope != (state.tree_revision, state.current_root)
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                self.map_key.clear_pinned();
                self.last_legend_scope = (state.tree_revision, state.current_root);
            }
            let prev_lifted = if self.last_lifted_key == Some(key) {
                self.last_lifted_hits.as_slice()
            } else {
                &[]
            };
            let folder_shares = &self.folder_shares_cache;
            let hovered_legend = response
                .hover_pos()
                .filter(|pos| {
                    !owner_panel_rect.is_some_and(|r| r.contains(*pos))
                        && !volume_panel_rect.is_some_and(|r| r.contains(*pos))
                })
                .and_then(|pos| match hit_test_with_lifted(pos, center_pos, layout, prev_lifted) {
                    HitResult::Sector(idx) => layout.sectors.get(idx).map(|s| match s.kind {
                        SectorKind::Folder => HoveredLegendState::for_folder(
                            s.node_id
                                .and_then(|id| folder_shares.get(&id).copied())
                                .unwrap_or([0.0; 8]),
                        ),
                        SectorKind::File => HoveredLegendState::for_file(s.file_category),
                        _ => HoveredLegendState {
                            kind: Some(s.kind),
                            category_shares: [0.0; 8],
                        },
                    }),
                    _ => None,
                })
                .or_else(|| {
                    state.hovered_node.and_then(|id| {
                        let node = tree.node(id)?;
                        if node.flags.is_hidden_space() {
                            Some(HoveredLegendState {
                                kind: Some(SectorKind::HiddenSpace),
                                category_shares: [0.0; 8],
                            })
                        } else if node.flags.is_dir() {
                            let shares = folder_shares.get(&id).copied().unwrap_or_else(|| {
                                compute_folder_category_shares(state, tree, id, 0)
                                    .remove(&id)
                                    .unwrap_or([0.0; 8])
                            });
                            Some(HoveredLegendState::for_folder(shares))
                        } else {
                            Some(HoveredLegendState::for_file(Some(
                                troy_model::FileCategory::from_name(tree.name(id)),
                            )))
                        }
                    })
                })
                .unwrap_or_default();
            self.map_key.paint_legend(
                ui,
                &painter,
                legend_area,
                palette,
                folder_texture,
                compact,
                hovered_legend,
                self.present_categories,
                strings,
            );
        }

        // 4. Lightweight overlay mesh: Lineage Spotlight dimming, hover lift, rim, collapse, ghosts.
        self.overlay_mesh.clear();
        if state.hovered_node.is_some() || motion.hub_crossfade() <= 0.001 || moving {
            self.last_focus = state.hovered_node;
        }
        if moving {
            self.lens_anchor = None;
        }
        let focus = self.last_focus.filter(|&id| tree.node(id).is_some());
        let selected_sector_idx = state
            .selected_node
            .and_then(|id| layout.sectors.iter().position(|s| s.node_id == Some(id)));
        // Drawn magnified/lifted sectors in back-to-front draw order for accurate pointer hit-testing.
        let mut lifted_hits: Vec<(usize, SunburstSector, f32)> = Vec::new();
        let mut rims: Vec<(SunburstSector, f32, Color32)> = Vec::new();

        if !moving
            && (focus.is_some()
                || selected_sector_idx.is_some()
                || motion.sector_lifts().next().is_some()
                || self.map_key.is_highlighting())
        {
            // Outgoing sectors lose height at the same time the incoming one grows.
            // Narrow sectors magnify ~2x angularly + radially with a smooth lens wave,
            // while immediate neighbors on the same ring gently ripple and slide aside.
            let mut sources: Vec<(usize, &SunburstSector, f32, bool)> = motion
                .sector_lifts()
                .filter_map(|(index, height)| {
                    let id = NodeId(index as u32);
                    let sec_idx = layout.sectors.iter().position(|s| s.node_id == Some(id))?;
                    let strength = (height / troy_sunburst::HOVER_LIFT_PX).clamp(0.0, 1.0);
                    Some((sec_idx, &layout.sectors[sec_idx], strength, true))
                })
                .collect();

            if let Some(sel_idx) = selected_sector_idx {
                if !sources.iter().any(|(idx, _, _, _)| *idx == sel_idx) {
                    let hov_in_sel = state.hovered_node.is_some_and(|hid| {
                        layout.sectors.iter().any(|s| {
                            s.node_id == Some(hid)
                                && is_descendant_sector(&layout.sectors[sel_idx], s)
                        })
                    });
                    let strength = if state.hovered_node.is_some() && !hov_in_sel {
                        0.65
                    } else {
                        1.0
                    };
                    sources.push((sel_idx, &layout.sectors[sel_idx], strength, false));
                }
            }

            // Maintain a stable magnification lens anchor so moving the pointer from a
            // magnified parent onto any of its magnified subsectors keeps the entire cone
            // locked in magnified coordinates instead of snapping back to the base donut.
            let prev_anchor_id = self
                .lens_anchor
                .filter(|a| {
                    a.tree_revision == state.tree_revision && a.root_id == state.current_root
                })
                .map(|a| a.node_id);
            let active_node = state.hovered_node.or(state.selected_node);
            let active_idx = active_node
                .and_then(|id| layout.sectors.iter().position(|s| s.node_id == Some(id)));
            let has_settling_subtree_lift = prev_anchor_id.is_some_and(|aid| {
                layout
                    .sectors
                    .iter()
                    .position(|s| s.node_id == Some(aid))
                    .is_some_and(|a_idx| {
                        let a_sec = &layout.sectors[a_idx];
                        sources.iter().any(|&(s_idx, s_sec, strength, _)| {
                            strength > 0.002
                                && (s_idx == a_idx || is_descendant_sector(a_sec, s_sec))
                        })
                    })
            });
            let lens_idx = resolve_lens_anchor(
                prev_anchor_id,
                active_node,
                layout,
                has_settling_subtree_lift,
            );
            let lens_strength = lens_idx.map_or(0.0, |p_idx| {
                let p_sec = &layout.sectors[p_idx];
                sources
                    .iter()
                    .filter(|&&(s_idx, s_sec, _, _)| {
                        s_idx == p_idx || is_descendant_sector(p_sec, s_sec)
                    })
                    .map(|&(_, _, s, _)| s)
                    .sum::<f32>()
                    .clamp(0.0, 1.0)
            });
            self.lens_anchor = lens_idx
                .filter(|_| lens_strength > 0.002 || active_idx.is_some())
                .and_then(|p_idx| layout.sectors[p_idx].node_id)
                .map(|node_id| LensAnchor {
                    tree_revision: state.tree_revision,
                    root_id: state.current_root,
                    node_id,
                });
            let active_lens_idx = lens_idx.filter(|_| lens_strength > 0.002);
            // If the lens just advanced from a wide settling ancestor into a subsector,
            // carry the ancestor's remaining lift so the subsector and its children glide
            // seamlessly without dipping back toward the base donut.
            let lens_outgoing_anc: Option<(&SunburstSector, f32)> =
                active_lens_idx.and_then(|p_idx| {
                    let p_sec = &layout.sectors[p_idx];
                    let mut best: Option<(&SunburstSector, f32)> = None;
                    let mut sum = 0.0f32;
                    for &(s_idx, s_sec, strength, _) in &sources {
                        if s_idx != p_idx && strength > 0.002 && is_descendant_sector(s_sec, p_sec)
                        {
                            sum += strength;
                            let replace = match best {
                                None => true,
                                Some((prev_src, prev_s)) => {
                                    strength > prev_s + 1e-4
                                        || ((strength - prev_s).abs() <= 1e-4
                                            && s_sec.ring > prev_src.ring)
                                }
                            };
                            if replace {
                                best = Some((s_sec, strength));
                            }
                        }
                    }
                    best.map(|(s, _)| (s, sum.clamp(0.0, 1.0)))
                });
            let effective_lens_strength = lens_outgoing_anc
                .map_or(lens_strength, |(_, anc_s)| {
                    (lens_strength + anc_s).clamp(0.0, 1.0)
                });
            let lens_anc_blend = lens_outgoing_anc.map_or(0.0, |(_, anc_s)| {
                anc_s / (lens_strength + anc_s).max(1e-5)
            });

            let dock_neighbors = state.clock.preset() == MotionPreset::FullMotion;
            // (sec_idx, transformed_sector, lift_px, alpha_strength, tier, shadow_mul, rim_alpha, dim_on_lifted)
            // tier: 0 = neighbor, 1 = descendant / lens cone, 2 = active primary
            type LiftedSectorEntry = (usize, SunburstSector, f32, f32, u8, f32, f32, f32);
            let mut lifted: Vec<LiftedSectorEntry> = Vec::new();

            for (sec_idx, sector) in layout.sectors.iter().enumerate() {
                let mut amount = 0.0f32;
                let mut lineage = 0.0f32;
                let mut is_primary = false;
                let mut best_descendant: Option<(&SunburstSector, f32)> = None;
                let mut desc_strength_sum = 0.0f32;
                let mut max_pos_push = 0.0f32;
                let mut max_neg_push = 0.0f32;
                let mut neighbor_scale_boost = 0.0f32;

                for &(src_idx, source, strength, drives_spotlight) in &sources {
                    if src_idx == sec_idx {
                        amount = amount.max(strength);
                        is_primary = true;
                        if drives_spotlight {
                            lineage += strength;
                        }
                    } else {
                        let is_desc = is_descendant_sector(source, sector);
                        let is_anc = is_descendant_sector(sector, source);
                        if drives_spotlight && (is_desc || is_anc) {
                            lineage += strength;
                        }
                        if is_desc {
                            desc_strength_sum += strength;
                            let replace = match best_descendant {
                                None => true,
                                Some((prev_src, prev_strength)) => {
                                    strength > prev_strength + 1e-4
                                        || ((strength - prev_strength).abs() <= 1e-4
                                            && source.ring > prev_src.ring)
                                }
                            };
                            if replace {
                                best_descendant = Some((source, strength));
                            }
                        }
                        // When a lens anchor holds a magnified cone open while a subsector is
                        // hovered, keep the anchor's ring neighbors smoothly pushed aside rather
                        // than pushing neighbors from the base-donut position of the subsector.
                        let skip_neighbor_from_subsector = active_lens_idx.is_some_and(|p_idx| {
                            src_idx != p_idx && is_descendant_sector(&layout.sectors[p_idx], source)
                        });
                        if !skip_neighbor_from_subsector
                            && sector.ring == source.ring
                            && dock_neighbors
                        {
                            let delta = signed_angle_delta(source.mid_angle(), sector.mid_angle());
                            let distance = delta.abs() * sector.mid_radius();
                            let bell = dock_bell_influence(distance);
                            if bell > 0.001 {
                                amount = amount.max(strength * 0.42 * bell);
                                let src_extra_half =
                                    0.5 * dock_extra_angular_span(source, strength);
                                if src_extra_half > 0.0 && delta.abs() > 1e-5 {
                                    let push = src_extra_half * 0.65 * bell;
                                    if delta > 0.0 {
                                        max_pos_push = max_pos_push.max(push);
                                    } else {
                                        max_neg_push = max_neg_push.max(push);
                                    }
                                }
                                neighbor_scale_boost =
                                    neighbor_scale_boost.max(strength * 0.35 * bell);
                            }
                        }
                    }
                }
                if let Some(p_idx) = active_lens_idx {
                    let lens_sec = &layout.sectors[p_idx];
                    if sec_idx != p_idx && sector.ring == lens_sec.ring && dock_neighbors {
                        let delta = signed_angle_delta(lens_sec.mid_angle(), sector.mid_angle());
                        let distance = delta.abs() * sector.mid_radius();
                        let bell = dock_bell_influence(distance);
                        if bell > 0.001 {
                            amount = amount.max(lens_strength * 0.42 * bell);
                            let src_extra_half =
                                0.5 * dock_extra_angular_span(lens_sec, lens_strength);
                            if src_extra_half > 0.0 && delta.abs() > 1e-5 {
                                let push = src_extra_half * 0.65 * bell;
                                if delta > 0.0 {
                                    max_pos_push = max_pos_push.max(push);
                                } else {
                                    max_neg_push = max_neg_push.max(push);
                                }
                            }
                            neighbor_scale_boost =
                                neighbor_scale_boost.max(lens_strength * 0.35 * bell);
                        }
                    }
                }
                let neighbor_push_rad = max_pos_push - max_neg_push;

                let matches_legend = |group: LegendGroup, sec: &SunburstSector| {
                    sector_matches_legend_group(
                        group,
                        sec,
                        state,
                        tree,
                        layout,
                        &self.folder_shares_cache,
                    )
                };
                let legend_dim = self.map_key.dim_with(sector, matches_legend);
                let dim = if focus.is_some() || motion.sector_lifts().next().is_some() {
                    ((1. - motion.spotlight_dim()) * (1. - lineage.clamp(0., 1.))).max(legend_dim)
                } else {
                    legend_dim
                };
                if dim > 0.005 {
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
                } else if self.map_key.is_highlighting() {
                    if let Some((hl_group, hl_col, hl_k)) =
                        self.map_key
                            .active_highlight_match(sector, palette, matches_legend)
                    {
                        if matches!(hl_group, LegendGroup::Type(_))
                            && !matches!(sector.kind, SectorKind::File)
                        {
                            tessellate_sector(
                                &mut self.overlay_mesh,
                                center_pos,
                                sector,
                                0.,
                                1.,
                                1.,
                                cfg.sector_gap_px,
                                SectorFill::Overlay(scale_alpha(hl_col, 0.22 * hl_k)),
                            );
                        }
                        rims.push((*sector, 0., scale_alpha(hl_col, 0.92 * hl_k)));
                    }
                }

                let is_lens_root = active_lens_idx == Some(sec_idx);
                let in_lens_subtree = active_lens_idx
                    .is_some_and(|p_idx| is_descendant_sector(&layout.sectors[p_idx], sector));

                if is_lens_root {
                    let (mut mag_sec, mut lift) = dock_magnify_sector(
                        *sector,
                        layout.inner_radius,
                        effective_lens_strength,
                    );
                    if let Some((anc_source, _)) = lens_outgoing_anc {
                        let (desc_sec, desc_lift) = dock_magnify_descendant(
                            *sector,
                            anc_source,
                            layout.inner_radius,
                            effective_lens_strength,
                        );
                        lerp_lifted_sector(
                            &mut mag_sec,
                            &mut lift,
                            &desc_sec,
                            desc_lift,
                            lens_anc_blend,
                        );
                    }
                    mag_sec = marked_sector(mag_sec, state, tree);
                    let is_active = active_idx == Some(sec_idx) || active_idx.is_none();
                    let tier = if is_active { 2 } else { 1 };
                    let shadow_mul = if is_active { 1.0 } else { 0.72 };
                    let rim_alpha = if is_active {
                        effective_lens_strength
                    } else {
                        0.45 * effective_lens_strength
                    };
                    lifted.push((
                        sec_idx,
                        mag_sec,
                        lift,
                        effective_lens_strength,
                        tier,
                        shadow_mul,
                        rim_alpha,
                        if is_active { 0.0 } else { dim },
                    ));
                } else if in_lens_subtree {
                    let lens_sec = &layout.sectors[active_lens_idx.expect("checked above")];
                    let (mut mag_sec, mut lift) = dock_magnify_descendant(
                        *sector,
                        lens_sec,
                        layout.inner_radius,
                        effective_lens_strength,
                    );
                    if let Some((anc_source, _)) = lens_outgoing_anc {
                        let (anc_desc_sec, anc_desc_lift) = dock_magnify_descendant(
                            *sector,
                            anc_source,
                            layout.inner_radius,
                            effective_lens_strength,
                        );
                        lerp_lifted_sector(
                            &mut mag_sec,
                            &mut lift,
                            &anc_desc_sec,
                            anc_desc_lift,
                            lens_anc_blend,
                        );
                    }
                    mag_sec = marked_sector(mag_sec, state, tree);
                    let is_active = active_idx == Some(sec_idx);
                    let is_active_desc = active_idx.is_none_or(|a_idx| {
                        is_descendant_sector(&layout.sectors[a_idx], sector)
                    });
                    let (tier, shadow_mul, rim_alpha, dim_on_lifted) = if is_active {
                        (2, 1.0, effective_lens_strength, 0.0)
                    } else if is_active_desc {
                        (1, 0.72, effective_lens_strength, 0.0)
                    } else {
                        (1, 0.45, 0.0, dim)
                    };
                    lifted.push((
                        sec_idx,
                        mag_sec,
                        lift,
                        effective_lens_strength,
                        tier,
                        shadow_mul,
                        rim_alpha,
                        dim_on_lifted,
                    ));
                } else if is_primary && amount > 0.002 {
                    let (mut mag_sec, mut lift) =
                        dock_magnify_sector(*sector, layout.inner_radius, amount);
                    if let Some((anc_source, desc_strength)) =
                        best_descendant.filter(|&(_, s)| s > 0.002)
                    {
                        let (desc_sec, desc_lift) = dock_magnify_descendant(
                            *sector,
                            anc_source,
                            layout.inner_radius,
                            desc_strength,
                        );
                        let w = desc_strength / (amount + desc_strength);
                        lerp_lifted_sector(&mut mag_sec, &mut lift, &desc_sec, desc_lift, w);
                    }
                    let effective_amount =
                        best_descendant.map_or(amount, |(_, s)| amount.max(s));
                    mag_sec = marked_sector(mag_sec, state, tree);
                    let tier = if active_idx == Some(sec_idx) { 2 } else { 1 };
                    lifted.push((
                        sec_idx,
                        mag_sec,
                        lift,
                        effective_amount,
                        tier,
                        if tier == 2 { 1.0 } else { 0.72 },
                        effective_amount,
                        0.0,
                    ));
                } else if let Some((anc_source, _)) =
                    best_descendant.filter(|_| desc_strength_sum > 0.002)
                {
                    let desc_strength = desc_strength_sum.clamp(0.0, 1.0);
                    let (mut mag_sec, lift) = dock_magnify_descendant(
                        *sector,
                        anc_source,
                        layout.inner_radius,
                        desc_strength,
                    );
                    mag_sec = marked_sector(mag_sec, state, tree);
                    lifted.push((
                        sec_idx,
                        mag_sec,
                        lift,
                        desc_strength,
                        1,
                        0.72,
                        desc_strength,
                        0.0,
                    ));
                } else if amount > 0.002 {
                    let (mut mag_sec, lift) = dock_magnify_neighbor(
                        *sector,
                        layout.inner_radius,
                        amount,
                        neighbor_push_rad,
                        neighbor_scale_boost,
                    );
                    mag_sec = marked_sector(mag_sec, state, tree);
                    lifted.push((sec_idx, mag_sec, lift, amount, 0, 0.0, amount, 0.0));
                }
            }

            // Draw neighbors first, then lens cone / descendants, and the active magnified
            // sector last on top so expanded wedges cleanly overlap neighbors.
            lifted.sort_by(|a, b| a.4.cmp(&b.4).then_with(|| a.3.total_cmp(&b.3)));

            let shadow_alpha_base = if palette.is_dark { 0.30 } else { 0.16 };
            lifted_hits.reserve(lifted.len());
            for (sec_idx, sec, lift, amount, tier, shadow_mul, rim_alpha, dim_on_lifted) in lifted {
                lifted_hits.push((sec_idx, sec, lift));
                let resting = &layout.sectors[sec_idx];
                let is_primary = tier == 2;
                if shadow_mul > 0.001 {
                    let mut shadow = sec;
                    let pad_angle = 1.6 / sec.mid_radius().max(1.0);
                    shadow.start_angle -= pad_angle;
                    shadow.end_angle += pad_angle;
                    shadow.inner_radius = (shadow.inner_radius - 1.2).max(layout.inner_radius);
                    shadow.outer_radius += 2.2;
                    tessellate_sector(
                        &mut self.overlay_mesh,
                        center_pos,
                        &shadow,
                        lift,
                        1.,
                        1.,
                        0.,
                        SectorFill::Overlay(scale_alpha(
                            Color32::BLACK,
                            shadow_alpha_base * shadow_mul * amount,
                        )),
                    );
                }
                let gap_px = if is_primary || active_lens_idx == Some(sec_idx) {
                    cfg.sector_gap_px * (1.0 - 0.55 * narrow_sector_factor(resting) * amount)
                } else {
                    cfg.sector_gap_px
                };
                let bands_info = sector_radial_bands_and_rim(
                    resting,
                    state,
                    tree,
                    palette,
                    &self.folder_shares_cache,
                );
                let (fill, rim_rgb) = match &bands_info {
                    Some((bands, rim)) => (
                        SectorFill::RadialBands {
                            bands: bands.as_slice(),
                            crosshatch: true,
                        },
                        *rim,
                    ),
                    None => (SectorFill::from_sector(resting), sec.rim_color),
                };
                tessellate_sector(
                    &mut self.overlay_mesh,
                    center_pos,
                    &sec,
                    lift,
                    1.,
                    amount.sqrt(),
                    gap_px,
                    fill,
                );
                if dim_on_lifted > 0.005 {
                    tessellate_sector(
                        &mut self.overlay_mesh,
                        center_pos,
                        &sec,
                        lift,
                        1.,
                        1.,
                        gap_px,
                        SectorFill::Overlay(scale_alpha(to_color32(palette.canvas), dim_on_lifted)),
                    );
                }
                if rim_alpha > 0.005 {
                    rims.push((sec, lift, scale_alpha(to_color32(rim_rgb), rim_alpha)));
                }
            }
            self.overlay_draws += 1;
        } else {
            self.lens_anchor = None;
        }
        self.last_lifted_key = Some(key);
        self.last_lifted_hits.clone_from(&lifted_hits);

        // Post-Delete Collapse ghost arcs shrinking Δθ → 0°
        for collapse in state.clock.motion.collapses().iter().flatten() {
            let span = collapse.current_span();
            if span > 0.005 {
                let r_in = layout.inner_radius + (collapse.ring as f32) * 18.0;
                let r_out = r_in + 16.0;
                let color = scale_alpha(to_color32(palette.critical), collapse.factor.value * 0.65);
                tessellate_arc_strip(
                    &mut self.overlay_mesh,
                    center_pos,
                    collapse.start_angle,
                    collapse.start_angle + span,
                    r_in,
                    r_out,
                    color,
                    color,
                    None,
                );
            }
        }

        // Gravitational Arc ghost petals (pool ≤ 4)
        for petal in state.clock.motion.ghost_petals().iter().flatten() {
            let pos = petal.current_pos();
            let radius = 10.0 * petal.current_scale();
            let color = scale_alpha(to_color32(petal.color), petal.current_opacity());
            painter.circle_filled(Pos2::new(pos.x, pos.y), radius, color);
        }

        // The legend dims symbols along with their wedges. During normal hover,
        // draw symbols on top so they follow their sector's spring.
        let highlight = self.map_key.is_highlighting();
        if !moving && highlight {
            self.map_key.paint_symbols(&painter, center_pos, state);
        }
        if !self.overlay_mesh.is_empty() {
            painter.add(Shape::mesh(self.overlay_mesh.clone()));
        }
        for (sec, lift, color) in rims {
            paint_sector_rim(&painter, center_pos, &sec, lift, color);
        }
        if !moving && !highlight {
            self.map_key.paint_symbols(&painter, center_pos, state);
        }

        // Bottom-right compact Zoom badge when zoomed or panned (click to reset to 100%).
        let zoomed_or_panned =
            (self.zoom_scale - 1.0).abs() > 1e-3 || self.pan_offset.length() > 0.5;
        let mut pending_reset_zoom = false;
        let mut zoom_badge_rect: Option<Rect> = None;
        if zoomed_or_panned {
            let pct = (self.zoom_scale * 100.0).round() as u32;
            let badge_text = format!("{pct}%  ×");
            let pill_w = 78.0_f32;
            let pill_h = 26.0_f32;
            let pill_rect = Rect::from_min_size(
                pos2(area.right() - pill_w - 6.0, area.bottom() - pill_h - 6.0),
                vec2(pill_w, pill_h),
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

        // Drop stale context menu when navigating, rescanning, or pressing Escape.
        if let Some(menu) = self.context_menu {
            let target_valid = match menu.target {
                ContextMenuTarget::Sector { node_id, .. } => tree
                    .node(node_id)
                    .is_some_and(|n| !n.flags.is_removed()),
                ContextMenuTarget::Canvas => true,
            };
            let valid = menu.tree_revision == state.tree_revision
                && menu.root_id == state.current_root
                && target_valid;
            if !valid || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.context_menu = None;
            }
        }

        // Compute live pointer hit before painting the under-donut readout bar
        // so the explicit folder/file & name label updates on the exact same frame.
        let pointer_pos = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
            .filter(|pos| {
                !self.map_key.pointer_over_legend()
                    && !owner_panel_rect.is_some_and(|r| r.contains(*pos))
                    && !volume_panel_rect.is_some_and(|r| r.contains(*pos))
                    && !zoom_badge_rect.is_some_and(|r| r.contains(*pos))
            });
        let live_hit =
            pointer_pos.map(|pos| hit_test_with_lifted(pos, center_pos, layout, &lifted_hits));

        // Clicking anywhere on the sunburst canvas outside the legend unpins an active legend selection.
        if response.clicked()
            && !self.map_key.pointer_over_legend()
            && !zoom_badge_rect.is_some_and(|r| {
                response
                    .interact_pointer_pos()
                    .is_some_and(|p| r.contains(p))
            })
        {
            self.map_key.clear_pinned();
        }

        // When a legend category is hovered or pinned (and pointer is not over a concrete sector),
        // compute exact matching bytes & count under `current_root` so empty categories show `0 B`.
        let active_legend_summary = self
            .map_key
            .active_group()
            .filter(|_| !matches!(live_hit, Some(HitResult::Sector(_))))
            .map(|group| {
                let (bytes, count) = legend_group_summary(state, tree, group);
                (group, bytes, count)
            });

        let readout = if let Some((group, group_bytes, count)) = active_legend_summary {
            readout_for_legend_group(group, group_bytes, count, state, palette, strings)
        } else {
            resolve_hover_readout(live_hit, layout, state, tree, palette, policy, strings)
        };
        paint_hover_readout(ui, hover_rect, &readout, palette);

        // The hub shows size and share. Keep the full path directly beneath the rings.
        paint_center_hub(
            ui,
            &painter,
            center_pos,
            layout.inner_radius,
            state,
            tree,
            palette,
            focus,
            active_legend_summary,
            strings,
        );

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

        // Start mouse panning when dragging with middle button, or primary button while
        // zoomed/panned, or primary button starting on empty space / center hub.
        let origin_over_overlay = origin.is_some_and(|p| {
            self.map_key.pointer_over_legend()
                || owner_panel_rect.is_some_and(|r| r.contains(p))
                || volume_panel_rect.is_some_and(|r| r.contains(p))
                || zoom_badge_rect.is_some_and(|r| r.contains(p))
        });
        if !zooming && !cancel && !state.collector.is_countdown_active() && !origin_over_overlay {
            let start_middle_pan = response.drag_started_by(middle);
            let start_primary_pan = response.drag_started_by(primary)
                && (zoomed_or_panned
                    || origin.is_some_and(|o| {
                        !matches!(
                            hit_test_with_lifted(o, center_pos, layout, &lifted_hits),
                            HitResult::Sector(_)
                        )
                    }));
            if start_middle_pan || start_primary_pan {
                self.panning = true;
                self.sweep = None;
                self.lens_anchor = None;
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
                let HitResult::Sector(index) =
                    hit_test_with_lifted(origin, center_pos, layout, &lifted_hits)
                else {
                    return None;
                };
                let sector = &layout.sectors[index];
                let id = sector
                    .node_id
                    .filter(|&id| selection::available(state, id, policy))?;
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
                    let verb = if sweep.mark { "Mark" } else { "Unmark" };
                    let label = format!(
                        "{verb} {}  ·  {}",
                        ids.len(),
                        format_size(bytes, state.size_unit)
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

        // 6. Interactive hit-testing (hover, click, right-click, drag).
        let mut opened_ctx_menu_this_frame = false;
        let menu_open_before_input = self.context_menu.is_some();
        if !menu_open_before_input {
            if let (Some(pos), Some(hit)) = (pointer_pos, live_hit) {
                match hit {
                    HitResult::Sector(idx) => {
                        let sec = &layout.sectors[idx];
                        if sec.kind != SectorKind::File {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let hover_target = sec.node_id.or_else(|| {
                            self.lens_anchor
                                .filter(|a| {
                                    a.tree_revision == state.tree_revision
                                        && a.root_id == state.current_root
                                })
                                .and_then(|a| {
                                    layout
                                        .sectors
                                        .iter()
                                        .find(|s| s.node_id == Some(a.node_id))
                                        .filter(|anc| is_descendant_sector(anc, sec))
                                        .map(|_| a.node_id)
                                })
                        });
                        if state.hovered_node != hover_target && response.hovered() {
                            actions.push(SunburstAction::Hover(hover_target));
                        }

                        if response.clicked() && selection::modified(ui) {
                            if let Some(target) = sec
                                .node_id
                                .filter(|&id| selection::available(state, id, policy))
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
                                    let (anchor, ids) =
                                        selection::range(&order, state, target, policy);
                                    actions.push(SunburstAction::Select(anchor));
                                    actions.push(SunburstAction::SetMarks(ids, true));
                                } else {
                                    actions.push(SunburstAction::Select(target));
                                    actions.push(SunburstAction::SetMarks(
                                        vec![target],
                                        !state.collector.contains_node(target),
                                    ));
                                }
                            }
                        } else if response.clicked() {
                            let sector_in_flight = sec.node_id.is_some_and(|id| {
                                state.collector.covering_in_flight_node(tree, id).is_some()
                            });
                            if !sector_in_flight {
                                match sec.kind {
                                    SectorKind::SmallerObjects { .. } => {
                                        actions.push(SunburstAction::ExpandSmallerObjects);
                                    }
                                    SectorKind::Folder | SectorKind::HiddenSpace => {
                                        if let Some(id) = sec.node_id {
                                            // Under an active owner filter, never drill into a leaf
                                            // folder/restricted node that has zero visible children
                                            // (select it instead so its filtered bytes stay visible).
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
                                            } else {
                                                actions.push(SunburstAction::Select(id));
                                            }
                                        }
                                    }
                                    SectorKind::File => {
                                        if let Some(id) = sec.node_id {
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
                                    tree_revision: state.tree_revision,
                                    root_id: state.current_root,
                                });
                                opened_ctx_menu_this_frame = true;
                                actions.push(SunburstAction::ContextMenu { node_id: id, pos });
                            } else {
                                self.context_menu = Some(SectorContextMenu {
                                    target: ContextMenuTarget::Canvas,
                                    pos,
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
                            response.clone().on_hover_text("Go up one level");
                        }
                        if state.hovered_node.is_some() && response.hovered() {
                            actions.push(SunburstAction::Hover(None));
                        }
                        if response.clicked() {
                            actions.push(SunburstAction::StepUp);
                        }
                        if response.secondary_clicked() {
                            self.context_menu = Some(SectorContextMenu {
                                target: ContextMenuTarget::Canvas,
                                pos,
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
                        }
                        if response.double_clicked_by(primary) {
                            pending_reset_zoom = true;
                        }
                        if response.secondary_clicked() {
                            self.context_menu = Some(SectorContextMenu {
                                target: ContextMenuTarget::Canvas,
                                pos,
                                tree_revision: state.tree_revision,
                                root_id: state.current_root,
                            });
                            opened_ctx_menu_this_frame = true;
                        }
                    }
                }
            } else if !response.hovered() && state.hovered_node.is_some() {
                // Keep hover when driven from Sidebar; do not clear here.
            }
        } else if response.secondary_clicked() {
            // Re-target or close an already-open context menu on another right-click.
            if let (Some(pos), Some(hit)) = (pointer_pos, live_hit) {
                match hit {
                    HitResult::Sector(idx) => {
                        let sec = &layout.sectors[idx];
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
                                tree_revision: state.tree_revision,
                                root_id: state.current_root,
                            });
                            opened_ctx_menu_this_frame = true;
                            actions.push(SunburstAction::ContextMenu { node_id: id, pos });
                        } else {
                            self.context_menu = Some(SectorContextMenu {
                                target: ContextMenuTarget::Canvas,
                                pos,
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

        // 7. Right-click context menu (Add/Remove Collector + navigation/file actions + Reset Zoom).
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

/// Track an unwrapped angle so a sweep can cross twelve o'clock in either direction.
/// The original ring stays locked even if the pointer drifts radially.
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

enum SectorFill<'a> {
    Surface {
        crosshatch: bool,
    },
    /// Radial proportional category bands (inner → outer in legend order) with 45° folder cross-hatching.
    RadialBands {
        bands: &'a [(f32, Color32)],
        crosshatch: bool,
    },
    Overlay(Color32),
}

impl SectorFill<'_> {
    /// Folders use fine 45° cross-hatching over flat color; files stay a clean flat fill.
    fn from_sector(sector: &SunburstSector) -> Self {
        Self::Surface {
            crosshatch: sector.kind == SectorKind::Folder,
        }
    }
}

/// Computes normalized radial `(share, color)` bands in exact legend order (inner → outer)
/// plus a matching luminescent `rim_color` for a folder sector based on its file composition.
fn folder_radial_bands(
    shares: &[f32; 8],
    ring: u8,
    palette: &ThemePalette,
) -> Option<(Vec<(f32, Color32)>, troy_model::Rgba8)> {
    let mut raw: Vec<(troy_model::FileCategory, f32)> = Vec::new();
    let mut sum = 0.0f32;
    for (idx, &cat) in crate::map_key::ALL_FILE_CATEGORIES.iter().enumerate() {
        let s = shares[idx];
        if s > 1e-4 {
            raw.push((cat, s));
            sum += s;
        }
    }
    if sum <= 1e-4 || raw.is_empty() {
        return None;
    }
    let mut bands = Vec::with_capacity(raw.len());
    let mut last_oklch = None;
    for (cat, s) in raw {
        let oklch = palette.map_file_color(cat, ring as usize, 0);
        last_oklch = Some(oklch);
        bands.push((s / sum, to_color32(oklch.to_srgba8())));
    }
    let outer = last_oklch.expect("non-empty bands");
    let rim = troy_model::OklchColor::new(
        (outer.l + 0.13).clamp(0.0, 0.98),
        (outer.c * 0.90).max(0.04),
        outer.h,
        1.0,
    )
    .to_srgba8();
    Some((bands, rim))
}

fn sector_radial_bands_and_rim(
    sector: &SunburstSector,
    state: &AppState,
    tree: &ScanTree,
    palette: &ThemePalette,
    folder_shares: &std::collections::HashMap<NodeId, [f32; 8]>,
) -> Option<(Vec<(f32, Color32)>, troy_model::Rgba8)> {
    if sector.kind != SectorKind::Folder
        || sector.flags.is_restricted()
        || sector.flags.is_hidden_space()
    {
        return None;
    }
    let id = sector.node_id?;
    if state.collector.covering_node(tree, id).is_some()
        || state.collector.covering_in_flight_node(tree, id).is_some()
    {
        return None;
    }
    let shares = folder_shares.get(&id)?;
    folder_radial_bands(shares, sector.ring, palette)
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
    fill: SectorFill<'_>,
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

    match fill {
        SectorFill::Overlay(color) => {
            tessellate_arc_strip(mesh, center, a0, a1, r_inner, r_outer, color, color, None);
        }
        SectorFill::Surface { crosshatch } => {
            let origin =
                crosshatch.then(|| center + egui::Vec2::angled(sector.mid_angle()) * lift_px);
            tessellate_arc_strip(
                mesh,
                center,
                a0,
                a1,
                r_inner,
                r_outer,
                scale_alpha(to_color32(sector.inner_color), alpha_mul),
                scale_alpha(to_color32(sector.outer_color), alpha_mul),
                origin,
            );
        }
        SectorFill::RadialBands { bands, crosshatch } => {
            let origin =
                crosshatch.then(|| center + egui::Vec2::angled(sector.mid_angle()) * lift_px);
            let total_dr = r_outer - r_inner;
            let mut r_cur = r_inner;
            for (idx, &(share, color)) in bands.iter().enumerate() {
                let is_first = idx == 0;
                let is_last = idx + 1 == bands.len();
                let r_next = if is_last {
                    r_outer
                } else {
                    (r_cur + total_dr * share).min(r_outer)
                };
                if r_next > r_cur + 1e-4 {
                    let c = scale_alpha(color, alpha_mul);
                    tessellate_arc_strip_aa(
                        mesh, center, a0, a1, r_cur, r_next, c, c, origin, is_first, is_last,
                    );
                }
                r_cur = r_next;
            }
        }
    }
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
    hatch_origin: Option<Pos2>,
) {
    tessellate_arc_strip_aa(
        mesh,
        center,
        start_angle,
        end_angle,
        inner_r,
        outer_r,
        inner_color,
        outer_color,
        hatch_origin,
        true,
        true,
    );
}

#[allow(clippy::too_many_arguments)]
fn tessellate_arc_strip_aa(
    mesh: &mut Mesh,
    center: Pos2,
    start_angle: f32,
    end_angle: f32,
    inner_r: f32,
    outer_r: f32,
    inner_color: Color32,
    outer_color: Color32,
    hatch_origin: Option<Pos2>,
    aa_inner: bool,
    aa_outer: bool,
) {
    let span = (end_angle - start_angle).max(0.0);
    if span <= 1e-5 || outer_r <= inner_r {
        return;
    }

    let segs = ((span / TAU) * 180.0).ceil().clamp(2.0, 180.0) as usize;
    let base_idx = mesh.vertices.len() as u32;
    // A transparent fringe blends exposed circular and radial edges into the canvas,
    // while internal seams between adjacent radial bands stay 100% solid.
    let aa_r = 0.55_f32.min((outer_r - inner_r) * 0.45);
    let aa_in = if aa_inner { aa_r } else { 0.0 };
    let aa_out = if aa_outer { aa_r } else { 0.0 };
    let da = (0.55_f32 / ((inner_r + outer_r) * 0.5)).min(span * 0.24);
    let tile = crate::map_key::FOLDER_HATCH_TILE_PX;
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
        // Folders map screen-space coordinates onto the seamless 45° cross-hatch tile;
        // files and overlays sample uv = (0, 0) (pure white diamond center).
        let rows = [
            if aa_inner {
                (inner_r - aa_in, Color32::TRANSPARENT)
            } else {
                (inner_r, inner_color)
            },
            (inner_r + aa_in, inner_color),
            (outer_r - aa_out, outer_color),
            if aa_outer {
                (outer_r + aa_out, Color32::TRANSPARENT)
            } else {
                (outer_r, outer_color)
            },
        ];
        for (radius, color) in rows {
            let pos = center + dir * radius;
            let uv = match hatch_origin {
                Some(origin) => Pos2::new((pos.x - origin.x) / tile, (pos.y - origin.y) / tile),
                None => Pos2::ZERO,
            };
            mesh.vertices.push(Vertex {
                pos,
                uv,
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
    focus: Option<NodeId>,
    legend_summary: Option<(LegendGroup, u64, u64)>,
    strings: &dyn TroyStrings,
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
    let bytes = |id| state.effective_node_bytes(id);
    if let Some((group, group_bytes, _count)) = legend_summary {
        let group_color = legend_group_color(group, pal);
        let fg = to_color32(pal.text_primary);
        let root_bytes = bytes(state.current_root);
        let size = format_size(group_bytes, state.size_unit);
        let width = r * 1.64;
        let mut font = title(ui, (r * 0.32).clamp(11., 27.));
        let measured = p.layout_no_wrap(size.clone(), font.clone(), fg).size().x;
        font.size *= (width / measured).min(1.);
        p.text(
            center - vec2(0., if r >= 38. { 2. } else { 0. }),
            Align2::CENTER_CENTER,
            size,
            font,
            fg,
        );
        if r >= 52. {
            let label = legend_group_label(group, strings);
            let mut lfont = FontId::proportional((r * 0.17).clamp(10., 12.5));
            let lm = p.layout_no_wrap(label.clone(), lfont.clone(), group_color).size().x;
            lfont.size *= ((r * 1.48) / lm.max(1.0)).min(1.);
            p.text(
                center - vec2(0., (r * 0.36).min(28.)),
                Align2::CENTER_CENTER,
                label,
                lfont,
                group_color,
            );
        }
        if r >= 38. {
            let dy = (r * 0.30).min(24.);
            p.text(
                center + vec2(0., dy),
                Align2::CENTER_CENTER,
                format_percent(group_bytes, root_bytes),
                title(ui, (r * 0.2).clamp(10., 14.)),
                group_color,
            );
        }
        return;
    }
    let k = if focus.is_some() {
        state.clock.motion.hub_crossfade().clamp(0., 1.)
    } else {
        0.
    };
    let filtering = state.is_owner_filter_active();
    let base_id = state
        .selected_node
        .filter(|&id| {
            tree.node(id).is_some_and(|n| !n.flags.is_removed())
                && (!filtering || bytes(id) > 0)
        })
        .unwrap_or(state.current_root);
    let focus_id = focus
        .filter(|&id| !filtering || bytes(id) > 0)
        .unwrap_or(state.current_root);
    for (id, alpha) in [(base_id, 1. - k), (focus_id, k)] {
        if alpha < 0.001 {
            continue;
        }
        let fg = scale_alpha(to_color32(pal.text_primary), alpha);

        let size = format_size(bytes(id), state.size_unit);
        let width = r * 1.64;
        let mut font = title(ui, (r * 0.32).clamp(11., 27.));
        let measured = p.layout_no_wrap(size.clone(), font.clone(), fg).size().x;
        font.size *= (width / measured).min(1.);
        p.text(
            center - vec2(0., if r >= 38. { 8. } else { 0. }),
            Align2::CENTER_CENTER,
            size,
            font,
            fg,
        );
        if r < 38. {
            continue;
        }
        let dy = (r * 0.27).min(22.);
        let parent = if id == state.current_root {
            NodeId::ROOT
        } else {
            state.current_root
        };
        p.text(
            center + vec2(0., dy),
            Align2::CENTER_CENTER,
            format_percent(bytes(id), bytes(parent)),
            title(ui, (r * 0.2).clamp(10., 14.)),
            scale_alpha(accent, alpha),
        );
    }
}

/// Minimum comfortable arc length (px) a razor-thin magnified sector reaches (capped at 3x).
const DOCK_MIN_ARC_PX: f32 = 14.0;
/// Sectors up to this resting arc length (px) get full ~2x angular magnification.
const DOCK_FULL_MAG_ARC_PX: f32 = 40.0;
/// Sectors at or above this resting arc length (px) keep their original angular span.
const DOCK_TAPER_END_ARC_PX: f32 = 96.0;
/// Target angular magnification factor for narrow sectors (~2x radial lens feel).
const DOCK_ANGULAR_SCALE: f32 = 2.0;
/// Additional outward radial growth (px) for narrow sectors (fits inside the 18 px viewport margin).
const DOCK_NARROW_RADIAL_BOOST_PX: f32 = 9.0;
/// Subtle inward radial expansion (px) so narrow wedges swell cleanly in both directions.
const DOCK_NARROW_INNER_PULL_PX: f32 = 2.5;
/// Arc distance (px along the ring) over which the radial lens neighbor wave decays.
const DOCK_NEIGHBOR_RADIUS_PX: f32 = 72.0;

/// Returns a smooth `[0.0, 1.0]` weight indicating how narrow `sector` is:
/// `1.0` for narrow sectors (`arc_px <= DOCK_FULL_MAG_ARC_PX`) tapering smoothly
/// down to `0.0` for wide sectors (`arc_px >= DOCK_TAPER_END_ARC_PX`).
fn narrow_sector_factor(sector: &SunburstSector) -> f32 {
    let arc_px = sector.angular_span() * sector.mid_radius().max(1.0);
    if arc_px <= DOCK_FULL_MAG_ARC_PX {
        1.0
    } else if arc_px >= DOCK_TAPER_END_ARC_PX {
        0.0
    } else {
        let t = (arc_px - DOCK_FULL_MAG_ARC_PX) / (DOCK_TAPER_END_ARC_PX - DOCK_FULL_MAG_ARC_PX);
        1.0 - t * t * (3.0 - 2.0 * t)
    }
}

/// Extra angular span (radians) added when `sector` is magnified at `strength ∈ [0, 1]`.
fn dock_extra_angular_span(sector: &SunburstSector, strength: f32) -> f32 {
    let span = sector.angular_span();
    if span <= 1e-5 || strength <= 0.0 {
        return 0.0;
    }
    let narrow = narrow_sector_factor(sector);
    if narrow <= 1e-4 {
        return 0.0;
    }
    let mid_r = sector.mid_radius().max(1.0);
    let arc_px = span * mid_r;
    let scale = 1.0 + (DOCK_ANGULAR_SCALE - 1.0) * narrow;
    let scaled_arc = arc_px * scale;
    let floor_arc = DOCK_MIN_ARC_PX.min(arc_px * 3.0);
    let target_arc = scaled_arc.max(floor_arc);
    let target_span = (target_arc / mid_r).min(TAU * 0.25);
    (target_span - span).max(0.0) * strength.clamp(0.0, 1.0)
}

/// Shortest signed angular offset from `from` to `to` in `[-π, π)`.
fn signed_angle_delta(from: f32, to: f32) -> f32 {
    (to - from + std::f32::consts::PI).rem_euclid(TAU) - std::f32::consts::PI
}

/// C¹ raised-cosine radial lens bell curve over `distance_px ∈ [0, DOCK_NEIGHBOR_RADIUS_PX]`.
fn dock_bell_influence(distance_px: f32) -> f32 {
    if distance_px >= DOCK_NEIGHBOR_RADIUS_PX {
        return 0.0;
    }
    let u = (1.0 - distance_px.max(0.0) / DOCK_NEIGHBOR_RADIUS_PX).clamp(0.0, 1.0);
    0.5 - 0.5 * (u * std::f32::consts::PI).cos()
}

/// Computes the radial-lens magnified geometry `(sector, lift_px)` for a focused sector.
fn dock_magnify_sector(
    mut sector: SunburstSector,
    hub_inner_radius: f32,
    strength: f32,
) -> (SunburstSector, f32) {
    let s = strength.clamp(0.0, 1.0);
    let narrow = narrow_sector_factor(&sector);
    let extra_half = 0.5 * dock_extra_angular_span(&sector, s);
    sector.start_angle -= extra_half;
    sector.end_angle += extra_half;

    let lift = s * troy_sunburst::HOVER_LIFT_PX;
    let inner_pull = DOCK_NARROW_INNER_PULL_PX * narrow * s;
    let min_inner = (hub_inner_radius - lift + 1.0).max(1.0);
    sector.inner_radius = (sector.inner_radius - inner_pull).max(min_inner);
    sector.outer_radius += (3.0 + DOCK_NARROW_RADIAL_BOOST_PX * narrow) * s;
    (sector, lift)
}

/// Returns `true` when `candidate` lies on a deeper ring strictly beneath `ancestor`'s angular span.
fn is_descendant_sector(ancestor: &SunburstSector, candidate: &SunburstSector) -> bool {
    if candidate.ring <= ancestor.ring {
        return false;
    }
    let mid = candidate.mid_angle();
    mid > ancestor.start_angle && mid < ancestor.end_angle
}

/// Resolves which sector anchors the radial-lens magnification cone.
///
/// Once a narrow sector magnifies and fans out its subsectors, moving the pointer onto any
/// of those subsectors keeps the anchor locked so every subsector retains its exact magnified
/// coordinates instead of snapping back to the base donut. When an anchor had no angular
/// magnification (a wide sector), the anchor advances into the hovered subsector so narrow
/// subsectors can magnify around the cursor.
fn resolve_lens_anchor(
    prev_anchor: Option<NodeId>,
    active_node: Option<NodeId>,
    layout: &SunburstLayout,
    has_settling_subtree_lift: bool,
) -> Option<usize> {
    let prev_idx = prev_anchor
        .and_then(|id| layout.sectors.iter().position(|s| s.node_id == Some(id)));
    let active_idx = active_node
        .and_then(|id| layout.sectors.iter().position(|s| s.node_id == Some(id)));

    match (prev_idx, active_idx) {
        (Some(p_idx), Some(a_idx)) => {
            if p_idx == a_idx {
                return Some(p_idx);
            }
            let prev_sec = &layout.sectors[p_idx];
            let active_sec = &layout.sectors[a_idx];
            if is_descendant_sector(prev_sec, active_sec)
                && dock_extra_angular_span(prev_sec, 1.0) > 1e-4
            {
                Some(p_idx)
            } else {
                Some(a_idx)
            }
        }
        (None, Some(a_idx)) => Some(a_idx),
        (Some(p_idx), None) => has_settling_subtree_lift.then_some(p_idx),
        (None, None) => None,
    }
}

/// Linearly blends a lifted sector's polar geometry and lift toward `target` by `t ∈ [0, 1]`.
fn lerp_lifted_sector(
    sec: &mut SunburstSector,
    lift: &mut f32,
    target: &SunburstSector,
    target_lift: f32,
    t: f32,
) {
    let t = t.clamp(0.0, 1.0);
    sec.start_angle += (target.start_angle - sec.start_angle) * t;
    sec.end_angle += (target.end_angle - sec.end_angle) * t;
    sec.inner_radius += (target.inner_radius - sec.inner_radius) * t;
    sec.outer_radius += (target.outer_radius - sec.outer_radius) * t;
    *lift += (target_lift - *lift) * t;
}

/// Transforms a descendant sector so it lifts, fans out angularly in lockstep with a
/// magnified ancestor, and stays seamlessly aligned outside the ancestor's outer edge.
fn dock_magnify_descendant(
    mut sector: SunburstSector,
    source: &SunburstSector,
    hub_inner_radius: f32,
    strength: f32,
) -> (SunburstSector, f32) {
    let s = strength.clamp(0.0, 1.0);
    let (mag_source, source_lift) = dock_magnify_sector(*source, hub_inner_radius, s);
    let src_span = source.angular_span();
    if src_span > 1e-5 {
        let mag_span = mag_source.angular_span();
        let u0 = ((sector.start_angle - source.start_angle) / src_span).clamp(0.0, 1.0);
        let u1 = ((sector.end_angle - source.start_angle) / src_span).clamp(0.0, 1.0);
        sector.start_angle = mag_source.start_angle + u0 * mag_span;
        sector.end_angle = mag_source.start_angle + u1 * mag_span;
    }
    let radial_push = (mag_source.outer_radius - source.outer_radius).max(0.0);
    let lift = source_lift + radial_push;
    (sector, lift)
}

/// Computes the gentle radial-lens neighbor wave geometry (sliding aside + subtle swell).
fn dock_magnify_neighbor(
    mut sector: SunburstSector,
    hub_inner_radius: f32,
    strength: f32,
    push_rad: f32,
    scale_boost: f32,
) -> (SunburstSector, f32) {
    let s = strength.clamp(0.0, 1.0);
    let narrow = narrow_sector_factor(&sector);
    let extra_half = 0.5 * sector.angular_span() * narrow * scale_boost.clamp(0.0, 0.5);
    sector.start_angle += push_rad - extra_half;
    sector.end_angle += push_rad + extra_half;

    let lift = s * troy_sunburst::HOVER_LIFT_PX;
    let min_inner = (hub_inner_radius - lift + 1.0).max(1.0);
    sector.inner_radius = sector.inner_radius.max(min_inner);
    sector.outer_radius += (3.0 + 4.0 * narrow) * s;
    (sector, lift)
}

/// Checks whether `pos` lies inside a lifted/magnified wedge (wrapping across `0 / 2π`).
fn point_in_lifted_sector(pos: Pos2, center: Pos2, sector: &SunburstSector, lift_px: f32) -> bool {
    let d = pos - center;
    let r = d.length();
    let r_in = sector.inner_radius + lift_px;
    let r_out = sector.outer_radius + lift_px + 0.25;
    if r < r_in || r > r_out {
        return false;
    }
    let span = sector.angular_span();
    if span <= 0.0 {
        return false;
    }
    if span >= TAU - 1e-4 {
        return true;
    }
    let theta = d.y.atan2(d.x);
    let delta = (theta - sector.start_angle).rem_euclid(TAU);
    delta <= span + 1e-4
}

/// Hit-tests `pos` against drawn magnified/lifted sectors first (topmost first: primary,
/// then descendants, then neighbors), falling back to the resting `layout`.
fn hit_test_with_lifted(
    pos: Pos2,
    center: Pos2,
    layout: &SunburstLayout,
    lifted_hits: &[(usize, SunburstSector, f32)],
) -> HitResult {
    for &(sec_idx, ref sec, lift) in lifted_hits.iter().rev() {
        if point_in_lifted_sector(pos, center, sec, lift) {
            return HitResult::Sector(sec_idx);
        }
    }
    layout.hit_test(Point2::new(pos.x, pos.y))
}

/// Explicit live readout displayed directly underneath the sunburst donut so the user
/// always sees whether the pointer targets a folder, file, or special sector, plus its full path.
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
) -> HoverReadout {
    let staged = state.collector.covering_node(tree, id);
    let root_bytes = state.effective_node_bytes(state.current_root);
    let Some(node) = tree.node(id) else {
        return HoverReadout {
            badge: strings.readout_badge_folder().into_owned(),
            full_path: tree.full_path(state.current_root).to_string_lossy().into_owned(),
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
        to_color32(pal.map_file_color(cat, 0, 0).to_srgba8())
    };
    let accent = if staged.is_some() {
        crate::theme::staged_color(pal)
    } else {
        sector_accent.unwrap_or(default_accent)
    };

    let full_path = if node.flags.is_hidden_space() {
        strings.readout_hidden_space_desc(tree.name(id))
    } else {
        path_buf.to_string_lossy().into_owned()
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

fn resolve_hover_readout(
    live_hit: Option<HitResult>,
    layout: &SunburstLayout,
    state: &AppState,
    tree: &ScanTree,
    pal: &ThemePalette,
    policy: Option<&dyn troy_platform::SystemPathsPolicy>,
    strings: &dyn TroyStrings,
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
                                    &parent_path.to_string_lossy(),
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

    if let Some(hovered_id) = state.hovered_node.filter(|&id| tree.node(id).is_some()) {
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
        );
    }

    if let Some(sel_id) = state
        .selected_node
        .filter(|&id| tree.node(id).is_some_and(|n| !n.flags.is_removed()))
    {
        return readout_for_node(
            sel_id, tree, state, pal, policy, strings, None, false, false,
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
    );
    root_readout.meta =
        strings.readout_hover_to_inspect(&format_size(root_bytes, state.size_unit));
    root_readout
}

/// Fits a full filesystem path into `max_width` using middle-ellipsis so both the
/// root/drive prefix and the final folder or file name remain legible.
fn fit_middle_path(p: &Painter, path: &str, font: &FontId, color: Color32, max_width: f32) -> String {
    if p.layout_no_wrap(path.to_owned(), font.clone(), color).size().x <= max_width {
        return path.to_owned();
    }
    let sep = if path.contains('\\') { '\\' } else { '/' };
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= 5 {
        return path.to_owned();
    }
    // Preserve a short root prefix (e.g. `C:\` or `/`) and keep as much of the
    // trailing path (including the complete leaf filename) as fits.
    let prefix_len = path
        .find(sep)
        .map_or(0, |idx| path[..=idx].chars().count().min(12));
    let prefix: String = chars[..prefix_len].iter().collect();

    let mut lo = 0usize;
    let mut hi = chars.len().saturating_sub(prefix_len);
    let mut best: Option<String> = None;
    while lo <= hi {
        let take_tail = (lo + hi) / 2;
        if take_tail == 0 {
            lo = 1;
            continue;
        }
        let tail_start = chars.len() - take_tail;
        let tail: String = chars[tail_start..].iter().collect();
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
        let leaf = path.rsplit(sep).next().unwrap_or(path);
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
    let badge_w = (badge_text_w + 34.0).min((rect.width() * 0.36).max(88.0));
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

    let path_avail = (right_pad - meta_w - path_left).max(24.0);
    let path_font = title(ui, 14.0);
    let fitted = fit_middle_path(&p, &readout.full_path, &path_font, fg, path_avail);
    line(&p, pos2(path_left, cy), path_avail, &fitted, path_font, fg);

    ui.interact(
        rect,
        ui.make_persistent_id("sunburst_hover_readout"),
        Sense::hover(),
    )
    .on_hover_text(&readout.full_path);
}

fn normalize_volume_prefix(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let lower = raw.to_ascii_lowercase();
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

/// Clamps the sunburst pan offset so the diagram can never be dragged completely off-screen.
fn clamp_pan_offset(offset: egui::Vec2, radius: f32, area_size: egui::Vec2) -> egui::Vec2 {
    let max_x = (radius + area_size.x * 0.35).max(80.0);
    let max_y = (radius + area_size.y * 0.35).max(80.0);
    vec2(offset.x.clamp(-max_x, max_x), offset.y.clamp(-max_y, max_y))
}

/// Returns `true` when `sector` matches `group` for legend highlighting, including
/// folders and `…smaller objects…` groups whose subtrees contain matching file categories.
fn sector_matches_legend_group(
    group: LegendGroup,
    sector: &SunburstSector,
    state: &AppState,
    tree: &ScanTree,
    layout: &SunburstLayout,
    folder_shares: &std::collections::HashMap<NodeId, [f32; 8]>,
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
                folder_shares,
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
                folder_shares,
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
                    .and_then(|id| folder_shares.get(&id))
                    .is_some_and(|shares| shares[cat_idx] > 0.0),
                SectorKind::SmallerObjects { parent_id, .. } => smaller_group_has_match(
                    state,
                    tree,
                    layout,
                    sector.ring,
                    parent_id,
                    folder_shares,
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
    folder_shares: &std::collections::HashMap<NodeId, [f32; 8]>,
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
        // Only check children that were actually folded into the SmallerObjects wedge
        // (i.e. not rendered as their own standalone sector on `ring`).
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
                    folder_shares
                        .get(&cid)
                        .is_some_and(|shares| shares[cat_idx] > 0.0)
                } else {
                    node.flags.is_file()
                        && !node.flags.is_hardlink_secondary()
                        && troy_model::FileCategory::from_name(tree.name(cid)) == cat
                }
            }
        }
    })
}

/// Computes normalized per-category byte proportions `[f32; 8]` (in
/// [`crate::map_key::ALL_FILE_CATEGORIES`] legend order) for every visible directory under
/// `root_id` (up to `max_cache_depth` levels), together with `[bool; 8]` indicating which
/// file categories exist at least once under `root_id`, in a single O(N) iterative pass.
pub(crate) fn compute_folder_category_shares_and_presence(
    state: &AppState,
    tree: &ScanTree,
    root_id: NodeId,
    max_cache_depth: u8,
) -> (std::collections::HashMap<NodeId, [f32; 8]>, [bool; 8]) {
    let filtering = state.is_owner_filter_active();
    let mut out = std::collections::HashMap::new();
    let mut present = [false; 8];

    struct DirAccum {
        id: NodeId,
        parent_idx: Option<usize>,
        depth: u16,
        bytes: [u64; 8],
        counts: [u32; 8],
    }

    let mut dirs: Vec<DirAccum> = Vec::new();
    let mut stack: Vec<(NodeId, Option<usize>, u16)> = vec![(root_id, None, 0)];

    while let Some((dir_id, parent_idx, depth)) = stack.pop() {
        let Some(dir_node) = tree.node(dir_id) else {
            continue;
        };
        if dir_node.flags.is_removed() || dir_node.flags.is_hidden_space() {
            continue;
        }
        if filtering && state.effective_node_bytes(dir_id) == 0 && dir_id != root_id {
            continue;
        }
        let my_idx = dirs.len();
        dirs.push(DirAccum {
            id: dir_id,
            parent_idx,
            depth,
            bytes: [0; 8],
            counts: [0; 8],
        });

        for child_id in tree.children(dir_id) {
            let Some(child) = tree.node(child_id) else {
                continue;
            };
            if child.flags.is_removed() || child.flags.is_hidden_space() {
                continue;
            }
            if child.flags.is_dir() {
                if !filtering || state.effective_node_bytes(child_id) > 0 {
                    stack.push((child_id, Some(my_idx), depth.saturating_add(1)));
                }
            } else if child.flags.is_file() && !child.flags.is_hardlink_secondary() {
                let eff = state.effective_node_bytes(child_id);
                if filtering && eff == 0 {
                    continue;
                }
                let cat = troy_model::FileCategory::from_name(tree.name(child_id));
                let c_idx = crate::map_key::file_category_index(cat);
                dirs[my_idx].bytes[c_idx] = dirs[my_idx].bytes[c_idx].saturating_add(eff);
                dirs[my_idx].counts[c_idx] = dirs[my_idx].counts[c_idx].saturating_add(1);
            }
        }
    }

    for idx in (0..dirs.len()).rev() {
        let bytes = dirs[idx].bytes;
        let counts = dirs[idx].counts;
        if let Some(p_idx) = dirs[idx].parent_idx {
            for c in 0..8 {
                dirs[p_idx].bytes[c] = dirs[p_idx].bytes[c].saturating_add(bytes[c]);
                dirs[p_idx].counts[c] = dirs[p_idx].counts[c].saturating_add(counts[c]);
            }
        } else {
            for c in 0..8 {
                present[c] = counts[c] > 0;
            }
        }
        if dirs[idx].depth <= u16::from(max_cache_depth) {
            let total_bytes: u64 = bytes.iter().copied().fold(0u64, u64::saturating_add);
            let mut shares = [0.0f32; 8];
            if total_bytes > 0 {
                let denom = total_bytes as f64;
                for c in 0..8 {
                    shares[c] = (bytes[c] as f64 / denom) as f32;
                }
            } else {
                let total_counts: u64 = counts.iter().map(|&n| u64::from(n)).sum();
                if total_counts > 0 {
                    let denom = total_counts as f64;
                    for c in 0..8 {
                        shares[c] = (f64::from(counts[c]) / denom) as f32;
                    }
                }
            }
            out.insert(dirs[idx].id, shares);
        }
    }

    (out, present)
}

/// Convenience wrapper returning only per-directory category shares.
pub(crate) fn compute_folder_category_shares(
    state: &AppState,
    tree: &ScanTree,
    root_id: NodeId,
    max_cache_depth: u8,
) -> std::collections::HashMap<NodeId, [f32; 8]> {
    compute_folder_category_shares_and_presence(state, tree, root_id, max_cache_depth).0
}

/// Returns the dominant [`troy_model::FileCategory`] for `folder_id` (used in tests/helpers).


/// Computes `(total_bytes, item_count)` matching `group` inside `state.current_root`
/// (honoring active owner filtering and avoiding double-counting nested folders).
pub(crate) fn legend_group_summary(
    state: &AppState,
    tree: &ScanTree,
    group: LegendGroup,
) -> (u64, u64) {
    let filtering = state.is_owner_filter_active();
    match group {
        LegendGroup::Folders => {
            let mut total_bytes = 0u64;
            let mut folder_count = 0u64;
            // Sum direct non-removed child folders to avoid double-counting nested subtrees,
            // while counting all visible folders under `current_root`.
            let mut stack: Vec<(NodeId, bool)> = tree
                .children(state.current_root)
                .map(|c| (c, true))
                .collect();
            while let Some((id, is_direct)) = stack.pop() {
                let Some(node) = tree.node(id) else {
                    continue;
                };
                if node.flags.is_removed() || node.flags.is_hidden_space() || !node.flags.is_dir() {
                    continue;
                }
                let eff = state.effective_node_bytes(id);
                if filtering && eff == 0 {
                    continue;
                }
                folder_count += 1;
                if is_direct {
                    total_bytes = total_bytes.saturating_add(eff);
                }
                for child in tree.children(id) {
                    stack.push((child, false));
                }
            }
            (total_bytes, folder_count)
        }
        LegendGroup::Files | LegendGroup::Type(_) => {
            let mut total_bytes = 0u64;
            let mut file_count = 0u64;
            let mut stack: Vec<NodeId> = tree.children(state.current_root).collect();
            while let Some(id) = stack.pop() {
                let Some(node) = tree.node(id) else {
                    continue;
                };
                if node.flags.is_removed() || node.flags.is_hidden_space() {
                    continue;
                }
                if node.flags.is_dir() {
                    if !filtering || state.effective_node_bytes(id) > 0 {
                        for child in tree.children(id) {
                            stack.push(child);
                        }
                    }
                    continue;
                }
                if !node.flags.is_file() || node.flags.is_hardlink_secondary() {
                    continue;
                }
                if let LegendGroup::Type(cat) = group {
                    if troy_model::FileCategory::from_name(tree.name(id)) != cat {
                        continue;
                    }
                }
                let eff = state.effective_node_bytes(id);
                if filtering && eff == 0 {
                    continue;
                }
                total_bytes = total_bytes.saturating_add(eff);
                file_count += 1;
            }
            (total_bytes, file_count)
        }
    }
}

fn legend_group_color(group: LegendGroup, pal: &ThemePalette) -> Color32 {
    let legend_pal = crate::map_key::canonical_legend_palette(pal);
    match group {
        LegendGroup::Folders | LegendGroup::Files => to_color32(legend_pal.accent_primary),
        LegendGroup::Type(cat) => to_color32(legend_pal.map_file_color(cat, 0, 0).to_srgba8()),
    }
}

fn legend_group_label(group: LegendGroup, strings: &dyn TroyStrings) -> String {
    match group {
        LegendGroup::Folders => strings.legend_folders().into_owned(),
        LegendGroup::Files => strings.legend_files().into_owned(),
        LegendGroup::Type(cat) => strings.file_category_label(cat).into_owned(),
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
    let unit_word = if is_folder {
        if count == 1 { "folder" } else { "folders" }
    } else if count == 1 {
        "file"
    } else {
        "files"
    };
    HoverReadout {
        badge: if is_folder {
            strings.readout_badge_folder().into_owned()
        } else {
            strings.readout_badge_file().into_owned()
        },
        full_path: label,
        meta: format!("{size}  ·  {pct}  ·  {} {unit_word}", troy_model::format_count(count)),
        icon: if is_folder { Icon::Folder } else { Icon::File },
        accent,
        active_hover: true,
        is_folder,
    }
}

/// Resolves `(total_bytes, free_bytes)` for the currently scanned volume or folder.
///
/// Prefers live volume stats stored directly on [`ScanTree`], falling back to the
/// longest-prefix matching entry in [`AppState::volumes`] when `tree.volume_total_bytes == 0`.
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

    if let ContextMenuTarget::Sector { node_id, .. } = menu.target {
        let Some(node) = tree.node(node_id) else {
            return false;
        };
        if node.flags.is_removed() {
            return false;
        }
    }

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

                    if let ContextMenuTarget::Sector { node_id, from_arc } = menu.target {
                        let node = tree.node(node_id).expect("validated above");
                        let flags = node.flags;
                        let is_staged = state.collector.contains_node(node_id);
                        let covered_by_parent = state
                            .collector
                            .covering_node(tree, node_id)
                            .is_some_and(|owner| owner != node_id);
                        let in_flight = state
                            .collector
                            .covering_in_flight_node(tree, node_id)
                            .is_some();
                        let protected =
                            policy.is_some_and(|p| p.check(&tree.full_path(node_id)).is_err());
                        let may_toggle = !in_flight
                            && !covered_by_parent
                            && !state.collector.is_countdown_active()
                            && (is_staged
                                || !(protected
                                    || flags.is_hidden_space()
                                    || flags.is_protected()
                                    || flags.is_hardlink_secondary()));

                        let toggle_label = if in_flight {
                            strings.tooltip_busy_in_task().into_owned()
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

                        let item_name = tree.name(node_id);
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

                        if flags.is_dir()
                            && ui
                                .add(
                                    egui::Button::new(strings.rescan_folder_action().as_ref())
                                        .min_size(vec2(btn_w, 24.0)),
                                )
                                .clicked()
                        {
                            actions.push(SunburstAction::RescanFolder(node_id));
                            close_menu = true;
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


