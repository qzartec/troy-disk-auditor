//! 1-pass vertex-colored sunburst renderer with cached base mesh,
//! hover lift/spotlight overlay, and all "Zero-Waste Motion" animations.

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

use crate::theme::{paint_ambient_glow, scale_alpha, theme_hash, to_color32};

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
    collector_rev: u64,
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
            collector_rev: u64::MAX,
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
        let compact = area.width() - area.height() < 244. || area.height() < 327.;
        let mut rect = area;
        if compact {
            rect.min.y += (rect.height() * 0.25).min(28.);
        }
        let painter = ui.painter_at(area);

        let Some(tree) = &state.tree else {
            return actions;
        };

        let center_pos = rect.center();
        let max_radius = (rect.width().min(rect.height()) * 0.5 - 18.).max(16.);
        let is_admin = tree.is_admin || palette.is_admin;
        let motion = &state.clock.motion;
        let zoom = motion.zoom_morph();
        let zooming = zoom.active && zoom.progress.value < 0.999;
        let blossoming = (0..self.config.max_rings)
            .any(|r| (motion.blossom_ring_progress(r as usize) - 1.).abs() > 0.001);
        let moving = blossoming || zooming;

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
                tessellate_sector(
                    &mut self.base_mesh,
                    center_pos,
                    &sec,
                    0.,
                    growth,
                    growth.min(1.),
                    cfg.sector_gap_px,
                    SectorFill::from_sector(sector),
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

        // 3. Draw cached base mesh in 1 pass.
        if !self.base_mesh.is_empty() {
            painter.add(Shape::mesh(self.base_mesh.clone()));
        }

        // Top-left Owner multi-filter panel positioned directly above the map legend.
        let mut legend_area = area;
        let mut owner_panel_rect: Option<Rect> = None;
        if let Some(out_owners) = owner_actions {
            if state.owner_indexing || !state.owner_totals.is_empty() {
                let panel_w = 196.0_f32.min((area.width() * 0.32).max(140.0));
                let max_panel_h = if compact {
                    (area.height() * 0.42).clamp(76.0, 150.0)
                } else {
                    (area.height() - 310.0).clamp(96.0, 210.0)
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

        if !layout.sectors.is_empty() {
            let hovered_legend = response
                .hover_pos()
                .filter(|pos| !owner_panel_rect.is_some_and(|r| r.contains(*pos)))
                .and_then(|pos| match layout.hit_test(Point2::new(pos.x, pos.y)) {
                    HitResult::Sector(idx) => layout
                        .sectors
                        .get(idx)
                        .map(|s| (s.kind, s.file_category)),
                    _ => None,
                })
                .or_else(|| {
                    state.hovered_node.and_then(|id| {
                        let node = tree.node(id)?;
                        if node.flags.is_hidden_space() {
                            Some((SectorKind::HiddenSpace, None))
                        } else if node.flags.is_dir() {
                            Some((SectorKind::Folder, None))
                        } else {
                            Some((
                                SectorKind::File,
                                Some(troy_model::FileCategory::from_name(tree.name(id))),
                            ))
                        }
                    })
                });
            self.map_key.paint_legend(
                ui,
                &painter,
                legend_area,
                palette,
                folder_texture,
                compact,
                hovered_legend,
                strings,
            );
        }

        // 4. Lightweight overlay mesh: Lineage Spotlight dimming, hover lift, rim, collapse, ghosts.
        self.overlay_mesh.clear();
        if state.hovered_node.is_some() || motion.hub_crossfade() <= 0.001 || moving {
            self.last_focus = state.hovered_node;
        }
        let focus = self.last_focus.filter(|&id| tree.node(id).is_some());
        let selected_sector_idx = state
            .selected_node
            .and_then(|id| layout.sectors.iter().position(|s| s.node_id == Some(id)));
        let mut active_magnified_focus: Option<(usize, SunburstSector, f32)> = None;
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
                    let strength = if state.hovered_node.is_some() {
                        0.65
                    } else {
                        1.0
                    };
                    sources.push((sel_idx, &layout.sectors[sel_idx], strength, false));
                }
            }

            let dock_neighbors = state.clock.preset() == MotionPreset::FullMotion;
            let mut lifted: Vec<(usize, SunburstSector, f32, f32, bool)> = Vec::new();

            for (sec_idx, sector) in layout.sectors.iter().enumerate() {
                let mut amount = 0.0f32;
                let mut lineage = 0.0f32;
                let mut is_primary = false;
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
                        // Ring spans are nested. Overlap across levels (with a tiny epsilon
                        // so touching sibling seams don't falsely match) means ancestry.
                        if drives_spotlight
                            && sector.ring != source.ring
                            && source.start_angle + 1e-4 < sector.end_angle
                            && sector.start_angle + 1e-4 < source.end_angle
                        {
                            lineage += strength;
                        }
                        if sector.ring == source.ring && dock_neighbors {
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
                let neighbor_push_rad = max_pos_push - max_neg_push;

                let dim = if focus.is_some() || motion.sector_lifts().next().is_some() {
                    ((1. - motion.spotlight_dim()) * (1. - lineage.clamp(0., 1.)))
                        .max(self.map_key.dim(sector))
                } else {
                    self.map_key.dim(sector)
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
                }
                if amount > 0.002 {
                    let (mut mag_sec, lift) = if is_primary {
                        dock_magnify_sector(*sector, layout.inner_radius, amount)
                    } else {
                        dock_magnify_neighbor(
                            *sector,
                            layout.inner_radius,
                            amount,
                            neighbor_push_rad,
                            neighbor_scale_boost,
                        )
                    };
                    mag_sec = marked_sector(mag_sec, state, tree);
                    let is_active_focus =
                        sector.node_id.is_some() && sector.node_id == state.hovered_node;
                    if is_active_focus {
                        active_magnified_focus = Some((sec_idx, mag_sec, lift));
                    }
                    lifted.push((sec_idx, mag_sec, lift, amount, is_primary));
                }
            }

            // Draw neighbors first and the primary magnified sector last on top
            // so the expanded wedge cleanly overlaps neighbors.
            lifted.sort_by(|a, b| a.4.cmp(&b.4).then_with(|| a.3.total_cmp(&b.3)));

            let shadow_alpha_base = if palette.is_dark { 0.30 } else { 0.16 };
            for (sec_idx, sec, lift, amount, is_primary) in lifted {
                let resting = &layout.sectors[sec_idx];
                if is_primary {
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
                            shadow_alpha_base * amount,
                        )),
                    );
                }
                tessellate_sector(
                    &mut self.overlay_mesh,
                    center_pos,
                    &sec,
                    lift,
                    1.,
                    amount.sqrt(),
                    if is_primary {
                        cfg.sector_gap_px * (1.0 - 0.55 * narrow_sector_factor(resting) * amount)
                    } else {
                        cfg.sector_gap_px
                    },
                    SectorFill::from_sector(resting),
                );
                rims.push((sec, lift, scale_alpha(to_color32(sec.rim_color), amount)));
            }
            self.overlay_draws += 1;
        }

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

        // Compute live pointer hit before painting the under-donut readout bar
        // so the explicit folder/file & name label updates on the exact same frame.
        let pointer_pos = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
            .filter(|pos| !owner_panel_rect.is_some_and(|r| r.contains(*pos)));
        let live_hit = pointer_pos.map(|pos| {
            let mut hit = layout.hit_test(Point2::new(pos.x, pos.y));
            if hit == HitResult::Outside {
                if let Some((focus_idx, mag_sec, lift)) = active_magnified_focus {
                    if point_in_lifted_sector(pos, center_pos, &mag_sec, lift) {
                        hit = HitResult::Sector(focus_idx);
                    }
                }
            }
            hit
        });

        let readout =
            resolve_hover_readout(live_hit, layout, state, tree, palette, policy, strings);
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
        );

        let primary = egui::PointerButton::Primary;
        let (origin, now, down, cancel) = ui.input(|i| {
            (
                i.pointer.press_origin(),
                i.pointer.interact_pos(),
                i.pointer.primary_down(),
                i.key_pressed(egui::Key::Escape) || !i.focused,
            )
        });
        let released = response.drag_stopped_by(primary);
        if zooming || cancel || state.collector.is_countdown_active() || (!down && !released) {
            self.sweep = None;
        } else if response.drag_started_by(primary) {
            self.sweep = origin.and_then(|origin| {
                let HitResult::Sector(index) = layout.hit_test(Point2::new(origin.x, origin.y))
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
        if let (Some(pos), Some(hit)) = (pointer_pos, live_hit) {
            match hit {
                HitResult::Sector(idx) => {
                    let sec = &layout.sectors[idx];
                    if sec.kind != SectorKind::File {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if state.hovered_node != sec.node_id && response.hovered() {
                        actions.push(SunburstAction::Hover(sec.node_id));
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
                                let order: Vec<_> = ring.iter().filter_map(|s| s.node_id).collect();
                                let (anchor, ids) = selection::range(&order, state, target, policy);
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
                        let sector_in_flight = sec
                            .node_id
                            .is_some_and(|id| state.collector.covering_in_flight_node(tree, id).is_some());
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
                            actions.push(SunburstAction::ContextMenu { node_id: id, pos });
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
                }
                HitResult::Outside => {
                    if state.hovered_node.is_some() && response.hovered() {
                        actions.push(SunburstAction::Hover(None));
                    }
                }
            }
        } else if !response.hovered() && state.hovered_node.is_some() {
            // Keep hover when driven from Sidebar; do not clear here.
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

enum SectorFill {
    Surface { crosshatch: bool },
    Overlay(Color32),
}

impl SectorFill {
    /// Folders use fine 45° cross-hatching over flat color; files stay a clean flat fill.
    fn from_sector(sector: &SunburstSector) -> Self {
        Self::Surface {
            crosshatch: sector.kind == SectorKind::Folder,
        }
    }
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

    let (inner_c, outer_c, hatch_origin) = match fill {
        SectorFill::Overlay(color) => (color, color, None),
        SectorFill::Surface { crosshatch } => {
            let origin = crosshatch
                .then(|| center + egui::Vec2::angled(sector.mid_angle()) * lift_px);
            (
                scale_alpha(to_color32(sector.inner_color), alpha_mul),
                scale_alpha(to_color32(sector.outer_color), alpha_mul),
                origin,
            )
        }
    };
    tessellate_arc_strip(
        mesh,
        center,
        a0,
        a1,
        r_inner,
        r_outer,
        inner_c,
        outer_c,
        hatch_origin,
    );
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
    let span = (end_angle - start_angle).max(0.0);
    if span <= 1e-5 || outer_r <= inner_r {
        return;
    }

    let segs = ((span / TAU) * 180.0).ceil().clamp(2.0, 180.0) as usize;
    let base_idx = mesh.vertices.len() as u32;
    // A transparent fringe blends the circular and radial edges into the canvas.
    let aa = 0.55_f32.min((outer_r - inner_r) * 0.45);
    let da = (aa / ((inner_r + outer_r) * 0.5)).min(span * 0.24);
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
        for (radius, color) in [
            (inner_r - aa, Color32::TRANSPARENT),
            (inner_r + aa, inner_color),
            (outer_r - aa, outer_color),
            (outer_r + aa, Color32::TRANSPARENT),
        ] {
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
    let k = if focus.is_some() {
        state.clock.motion.hub_crossfade().clamp(0., 1.)
    } else {
        0.
    };
    let bytes = |id| state.effective_node_bytes(id);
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
    let r_out = sector.outer_radius + lift_px + 1.5;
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
    p.text(
        pos2(badge_rect.left() + 25.0, cy),
        Align2::LEFT_CENTER,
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


