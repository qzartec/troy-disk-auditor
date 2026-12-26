use crate::strings::TroyStrings;
use crate::theme::{scale_alpha, to_color32};
use crate::widgets::{hover, icon, title, Icon};
use egui::{vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, TextureHandle, Ui};
use troy_model::{FileCategory, NodeId, ThemePalette};
use troy_state::AppState;
use troy_sunburst::{SectorKind, SunburstSector};

const FOLDER_HATCH_TEX_RES: usize = 32;
pub const FOLDER_HATCH_TILE_PX: f32 = 8.0;

pub fn folder_texture(ui: &Ui) -> TextureHandle {
    let mut tile =
        egui::ColorImage::filled([FOLDER_HATCH_TEX_RES, FOLDER_HATCH_TEX_RES], Color32::WHITE);
    let diag_scale = FOLDER_HATCH_TILE_PX * std::f32::consts::FRAC_1_SQRT_2;
    for y in 0..FOLDER_HATCH_TEX_RES {
        let v = (y as f32 + 0.5) / FOLDER_HATCH_TEX_RES as f32;
        for x in 0..FOLDER_HATCH_TEX_RES {
            let u = (x as f32 + 0.5) / FOLDER_HATCH_TEX_RES as f32;
            let d1 = ((u + v).rem_euclid(1.0) - 0.5).abs() * diag_scale;
            let d2 = ((u - v).rem_euclid(1.0) - 0.5).abs() * diag_scale;
            let dist_px = d1.min(d2);
            let t = ((dist_px - 0.35) / 0.50).clamp(0.0, 1.0);
            let smooth = t * t * (3.0 - 2.0 * t);
            let gray = (240.0 + 15.0 * smooth).round().clamp(240.0, 255.0) as u8;
            tile[(x, y)] = Color32::from_gray(gray);
        }
    }
    ui.ctx().load_texture(
        "folder-crosshatch",
        tile,
        egui::TextureOptions::LINEAR_REPEAT,
    )
}

struct Symbol {
    node: Option<NodeId>,
    glyph: Icon,
    ink: Color32,
    angle: f32,
    radius: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LegendGroup {
    Folders,
    Files,
    Type(FileCategory),
}

pub(crate) const ALL_FILE_CATEGORIES: [FileCategory; 8] = [
    FileCategory::Video,
    FileCategory::Image,
    FileCategory::Audio,
    FileCategory::Archive,
    FileCategory::Document,
    FileCategory::Code,
    FileCategory::Application,
    FileCategory::Other,
];

#[must_use]
pub(crate) const fn file_category_index(category: FileCategory) -> usize {
    match category {
        FileCategory::Video => 0,
        FileCategory::Image => 1,
        FileCategory::Audio => 2,
        FileCategory::Archive => 3,
        FileCategory::Document => 4,
        FileCategory::Code => 5,
        FileCategory::Application => 6,
        FileCategory::Other => 7,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct HoveredLegendState {
    pub kind: Option<SectorKind>,
    pub category_shares: [f32; 8],
}

impl HoveredLegendState {
    #[must_use]
    pub(crate) fn for_file(category: Option<FileCategory>) -> Self {
        let mut shares = [0.0f32; 8];
        if let Some(cat) = category {
            shares[file_category_index(cat)] = 1.0;
        }
        Self {
            kind: Some(SectorKind::File),
            category_shares: shares,
        }
    }

    #[must_use]
    pub(crate) const fn for_folder(category_shares: [f32; 8]) -> Self {
        Self {
            kind: Some(SectorKind::Folder),
            category_shares,
        }
    }
}

#[must_use]
pub(crate) fn canonical_legend_palette(pal: &ThemePalette) -> ThemePalette {
    if pal.canvas.relative_luminance() < 0.35 {
        ThemePalette::obsidian_dark()
    } else {
        ThemePalette::daylight_light()
    }
}

#[must_use]
pub(crate) fn legend_swatch_tint(is_dark: bool) -> Color32 {
    if is_dark {
        Color32::from_rgb(116, 201, 255)
    } else {
        Color32::from_rgb(144, 207, 255)
    }
}

#[must_use]
pub(crate) fn vertical_legend_width(ui: &Ui, strings: &dyn TroyStrings) -> f32 {
    let p = ui.painter();
    let header_font = title(ui, 13.0);
    let sub_font = FontId::proportional(12.0);
    let cat_font = FontId::proportional(12.0);

    let mut max_right = 132.0_f32;
    for label in [strings.legend_folders(), strings.legend_files()] {
        let w = p
            .layout_no_wrap(label.into_owned(), header_font.clone(), Color32::WHITE)
            .size()
            .x;
        max_right = max_right.max(41.0 + w + 8.0);
    }
    for sub in [strings.legend_by_branch(), strings.legend_by_extension()] {
        let w = p
            .layout_no_wrap(sub.into_owned(), sub_font.clone(), Color32::WHITE)
            .size()
            .x;
        max_right = max_right.max(41.0 + w + 8.0);
    }
    for category in ALL_FILE_CATEGORIES {
        let w = p
            .layout_no_wrap(
                strings.file_category_label(category).into_owned(),
                cat_font.clone(),
                Color32::WHITE,
            )
            .size()
            .x;
        max_right = max_right.max(33.0 + w + 8.0);
    }
    max_right.clamp(132.0, 196.0)
}

#[derive(Debug, Clone, Copy)]
struct VerticalLegendMetrics {
    top_pad: f32,
    swatch_size: egui::Vec2,
    subtitle_dy: f32,
    files_gap: f32,
    cat_start: f32,
    cat_step: f32,
    header_font: f32,
    sub_font: f32,
    cat_font: f32,
    dot_r: f32,
    header_hit_top: f32,
    header_hit_h: f32,
    cat_hit_h: f32,
}

impl VerticalLegendMetrics {
    const FULL_HEIGHT_PX: f32 = 304.0;
    const MIN_HEIGHT_PX: f32 = 192.0;

    fn for_height(avail_h: f32) -> Self {
        let t = ((avail_h - Self::MIN_HEIGHT_PX) / (Self::FULL_HEIGHT_PX - Self::MIN_HEIGHT_PX))
            .clamp(0.0, 1.0);
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        Self {
            top_pad: lerp(13.0, 25.0),
            swatch_size: vec2(lerp(22.0, 26.0), lerp(18.0, 22.0)),
            subtitle_dy: lerp(14.0, 18.0),
            files_gap: lerp(38.0, 58.0),
            cat_start: lerp(30.0, 49.0),
            cat_step: lerp(14.8, 23.0),
            header_font: lerp(12.0, 13.0),
            sub_font: lerp(10.5, 12.0),
            cat_font: lerp(11.0, 12.0),
            dot_r: lerp(3.8, 4.5),
            header_hit_top: lerp(11.0, 14.0),
            header_hit_h: lerp(32.0, 45.0),
            cat_hit_h: lerp(14.5, 22.0),
        }
    }
}

fn paint_clamped_text(
    p: &Painter,
    pos: Pos2,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> f32 {
    let full = p.layout_no_wrap(text.to_owned(), font.clone(), color);
    let full_w = full.size().x;
    if max_width <= 0.0 || full_w <= max_width {
        let rect = Align2::LEFT_CENTER.anchor_size(pos, full.size());
        p.galley(rect.min, full, color);
        return full_w;
    }

    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    let mut best = String::from("…");
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push('…');
        let w = p
            .layout_no_wrap(candidate.clone(), font.clone(), color)
            .size()
            .x;
        if w <= max_width {
            best = candidate;
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let galley = p.layout_no_wrap(best, font, color);
    let drawn_w = galley.size().x;
    let rect = Align2::LEFT_CENTER.anchor_size(pos, galley.size());
    p.galley(rect.min, galley, color);
    drawn_w
}

fn legend_scale_anim(ui: &Ui, id: egui::Id, target: f32) -> f32 {
    let target = target.clamp(0.0, 1.0);
    let base = ui.style().animation_time;
    if base <= 0.0 {
        return target;
    }
    let duration = (base * 1.4).clamp(0.08, 0.24);
    ui.ctx()
        .animate_value_with_time(id, target, duration)
        .clamp(0.0, 1.0)
}

#[derive(Default)]
pub struct MapKey {
    symbols: Vec<Symbol>,
    highlights: Vec<(LegendGroup, f32)>,
    pinned: Option<LegendGroup>,
    active_group: Option<LegendGroup>,
    pointer_over_legend: bool,
    enlarged: Vec<EnlargedLabel>,
}

enum EnlargedLabel {
    Header {
        at: Pos2,
        text: String,
        sync_k: f32,
        base_size: f32,
        compact: bool,
        ink: Color32,
        right: f32,
    },
    Category {
        at: Pos2,
        color: Color32,
        label: String,
        sync_k: f32,
        cat_font: f32,
        dot_r: f32,
        ink: Color32,
        right: f32,
    },
}

impl EnlargedLabel {
    fn sync_k(&self) -> f32 {
        match self {
            Self::Header { sync_k, .. } | Self::Category { sync_k, .. } => *sync_k,
        }
    }
}

impl MapKey {
    pub fn clear(&mut self) {
        self.symbols.clear();
        self.highlights.clear();
        self.pointer_over_legend = false;
        self.enlarged.clear();
    }

    pub(crate) fn release_pointer(&mut self) {
        self.pointer_over_legend = false;
        self.enlarged.clear();
        self.active_group = self.pinned;
    }

    pub(crate) fn active_group(&self) -> Option<LegendGroup> {
        self.active_group
    }

    pub(crate) fn clear_pinned(&mut self) {
        self.pinned = None;
        self.active_group = None;
    }

    pub(crate) fn pointer_over_legend(&self) -> bool {
        self.pointer_over_legend
    }

    pub fn record(&mut self, sector: &SunburstSector) {
        let radius = sector.mid_radius();
        if sector.outer_radius - sector.inner_radius < 28. || radius * sector.angular_span() < 37. {
            return;
        }
        let glyph = match sector.kind {
            _ if sector.flags.is_restricted() => Icon::Lock,
            SectorKind::Folder | SectorKind::File => return,
            SectorKind::SmallerObjects { .. } => Icon::More,
            SectorKind::HiddenSpace => Icon::Lock,
        };
        let ink = if sector.outer_color.relative_luminance() > 0.16 {
            Color32::from_rgb(7, 23, 46)
        } else {
            Color32::WHITE
        };
        self.symbols.push(Symbol {
            node: sector.node_id,
            glyph,
            ink,
            angle: sector.mid_angle(),
            radius,
        });
    }

    #[allow(dead_code)]
    pub fn paint_symbols(&self, p: &Painter, center: Pos2, state: &AppState) {
        let lifts: Vec<(usize, f32)> = state.clock.motion.sector_lifts().collect();
        self.paint_symbols_with_lifts(p, center, &lifts);
    }

    pub(crate) fn paint_symbols_with_lifts(&self, p: &Painter, center: Pos2, lifts: &[(usize, f32)]) {
        for marker in &self.symbols {
            let lift = lifts
                .iter()
                .find(|(id, _)| Some(NodeId(*id as u32)) == marker.node)
                .map_or(0., |&(_, px)| px);
            let at = center + egui::Vec2::angled(marker.angle) * (marker.radius + lift);
            icon(p, at, marker.glyph, scale_alpha(marker.ink, 0.92));
        }
    }

    pub fn is_highlighting(&self) -> bool {
        !self.highlights.is_empty()
    }

    pub(crate) fn dim_with(
        &self,
        sector: &SunburstSector,
        matches_fn: impl Fn(LegendGroup, &SunburstSector) -> bool,
    ) -> f32 {
        self.highlights
            .iter()
            .filter(|(group, _)| !matches_fn(*group, sector))
            .map(|(_, amount)| 0.69 * amount)
            .fold(0., f32::max)
    }

    pub(crate) fn active_highlight_match(
        &self,
        sector: &SunburstSector,
        pal: &ThemePalette,
        matches_fn: impl Fn(LegendGroup, &SunburstSector) -> bool,
    ) -> Option<(LegendGroup, Color32, f32)> {
        let legend_pal = canonical_legend_palette(pal);
        self.highlights
            .iter()
            .filter(|(group, amount)| *amount > 0.01 && matches_fn(*group, sector))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|&(group, amount)| {
                let col = match group {
                    LegendGroup::Folders | LegendGroup::Files => {
                        legend_swatch_tint(legend_pal.is_dark)
                    }
                    LegendGroup::Type(cat) => {
                        to_color32(legend_pal.map_file_color(cat, 0, 0).to_srgba8())
                    }
                };
                (group, col, amount)
            })
    }

    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn paint_legend(
        &mut self,
        ui: &Ui,
        p: &Painter,
        area: Rect,
        pal: &ThemePalette,
        texture: &TextureHandle,
        compact: bool,
        hovered: HoveredLegendState,
        present_categories: [bool; 8],
        strings: &dyn TroyStrings,
    ) {
        self.paint_legend_deferred(
            ui,
            p,
            area,
            pal,
            texture,
            compact,
            hovered,
            present_categories,
            strings,
        );
        self.paint_deferred_labels(ui, p);
    }

    pub(crate) fn paint_deferred_labels(&mut self, ui: &Ui, p: &Painter) {
        let mut items = std::mem::take(&mut self.enlarged);
        items.sort_by(|a, b| a.sync_k().total_cmp(&b.sync_k()));
        for item in items {
            match item {
                EnlargedLabel::Header {
                    at,
                    text,
                    sync_k,
                    base_size,
                    compact,
                    ink,
                    right,
                } => {
                    let text_size = base_size * (1.0 + sync_k);
                    let text_pos = if compact {
                        at + vec2(21. + 2.0 * sync_k, 0.)
                    } else {
                        at + vec2(21. + 2.0 * sync_k, -2.5 * sync_k)
                    };
                    if compact {
                        p.text(text_pos, Align2::LEFT_CENTER, text, title(ui, text_size), ink);
                    } else {
                        let avail_w = (right - text_pos.x - 2.0).max(40.0);
                        let _ = paint_clamped_text(
                            p,
                            text_pos,
                            &text,
                            title(ui, text_size),
                            ink,
                            avail_w * (1.0 + 1.35 * sync_k),
                        );
                    }
                }
                EnlargedLabel::Category {
                    at,
                    color,
                    label,
                    sync_k,
                    cat_font,
                    dot_r,
                    ink,
                    right,
                } => {
                    let scaled_dot_r = dot_r * (1.0 + 0.65 * sync_k);
                    p.circle_filled(at, scaled_dot_r, color);
                    let text_size = cat_font * (1.0 + sync_k);
                    let font = if sync_k > 0.05 {
                        title(ui, text_size)
                    } else {
                        FontId::proportional(text_size)
                    };
                    let text_pos = at + vec2(13. + 3.5 * sync_k, 0.);
                    let base_avail = (right - text_pos.x - 2.0).max(40.0);
                    let avail_cat_w = base_avail * (1.0 + 1.35 * sync_k);
                    let _ = paint_clamped_text(p, text_pos, &label, font, ink, avail_cat_w);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_legend_deferred(
        &mut self,
        ui: &Ui,
        p: &Painter,
        area: Rect,
        pal: &ThemePalette,
        texture: &TextureHandle,
        compact: bool,
        hovered: HoveredLegendState,
        present_categories: [bool; 8],
        strings: &dyn TroyStrings,
    ) {
        self.enlarged.clear();
        if let Some(LegendGroup::Type(cat)) = self.pinned {
            if !present_categories
                .get(file_category_index(cat))
                .copied()
                .unwrap_or(false)
            {
                self.pinned = None;
            }
        }
        let legend_pal = canonical_legend_palette(pal);
        let text = to_color32(legend_pal.text_primary);
        let muted = to_color32(legend_pal.text_secondary);
        let tint = legend_swatch_tint(legend_pal.is_dark);
        let metrics = VerticalLegendMetrics::for_height(area.height());
        let origin = area.min + vec2(20., if compact { 13. } else { metrics.top_pad });
        self.highlights.clear();
        self.pointer_over_legend = false;
        let mut hovered_legend_group: Option<LegendGroup> = None;

        let sector_weight = |group: LegendGroup| -> f32 {
            match group {
                LegendGroup::Folders => f32::from(hovered.kind == Some(SectorKind::Folder)),
                LegendGroup::Files => f32::from(hovered.kind == Some(SectorKind::File)),
                LegendGroup::Type(c) => hovered.category_shares[file_category_index(c)].clamp(0.0, 1.0),
            }
        };

        let mut interact_group =
            |group: LegendGroup, hit: Rect, color: Color32| -> (f32, egui::Response) {
            let resp = ui.interact(
                hit,
                ui.make_persistent_id(("map-legend-hit", group)),
                egui::Sense::click(),
            );
            let inside = resp.hovered();
            if inside {
                self.pointer_over_legend = true;
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                self.pointer_over_legend = true;
                if self.pinned == Some(group) {
                    self.pinned = None;
                } else {
                    self.pinned = Some(group);
                }
            }
            let over_legend = inside && !ui.input(|i| i.pointer.any_down());
            if over_legend {
                hovered_legend_group = Some(group);
            }
            let is_pinned = self.pinned == Some(group);
            let legend_k = hover(
                ui,
                ui.make_persistent_id(("map-legend", group)),
                over_legend || is_pinned,
            );
            let eff_k = if is_pinned { 1.0 } else { legend_k };
            if eff_k > 0.001 {
                self.highlights.push((group, eff_k));
                p.rect_filled(
                    hit,
                    6,
                    scale_alpha(color, if is_pinned { 0.24 } else { 0.16 * eff_k }),
                );
                if is_pinned {
                    p.rect_stroke(
                        hit,
                        6,
                        egui::Stroke::new(1.0, scale_alpha(color, 0.78)),
                        egui::StrokeKind::Inside,
                    );
                }
            }
            let target_weight = if is_pinned { 1.0 } else { sector_weight(group) };
            let sync = legend_scale_anim(
                ui,
                ui.make_persistent_id(("map-legend-sync", group)),
                target_weight,
            );
            (sync, resp)
        };

        let mut deferred_enlarged: Vec<EnlargedLabel> = Vec::new();
        let max_header_hit_w = (area.width() - 4.0).max(96.0);
        let mut label = |at: Pos2, name: &str, subtitle: Option<&str>, group: LegendGroup| {
            let swatch_size = if compact {
                vec2(26., 22.)
            } else {
                metrics.swatch_size
            };
            let hit = if compact {
                Rect::from_min_size(at - vec2(18., 14.), vec2(96., 28.))
            } else {
                let name_w = p
                    .layout_no_wrap(name.to_owned(), title(ui, metrics.header_font), text)
                    .size()
                    .x;
                let sub_w = subtitle.map_or(0.0, |sub| {
                    p.layout_no_wrap(sub.to_owned(), FontId::proportional(metrics.sub_font), muted)
                        .size()
                        .x
                });
                let hit_w = (39.0 + name_w.max(sub_w) + 8.0)
                    .clamp(126.0_f32.min(max_header_hit_w), max_header_hit_w);
                Rect::from_min_size(
                    at - vec2(18., metrics.header_hit_top),
                    vec2(hit_w, metrics.header_hit_h),
                )
            };
            let (sync_k, _) = interact_group(group, hit, tint);
            let draw_swatch = Rect::from_center_size(at, swatch_size * (1.0 + 0.14 * sync_k));
            if matches!(group, LegendGroup::Folders) {
                paint_folder_swatch(p, draw_swatch, texture, tint);
            } else {
                p.rect_filled(draw_swatch, 2, tint);
            }
            let base_size = if compact { 13.0 } else { metrics.header_font };
            let text_pos = if compact {
                at + vec2(21. + 2.0 * sync_k, 0.)
            } else {
                at + vec2(21. + 2.0 * sync_k, -2.5 * sync_k)
            };
            if sync_k > 0.01 {
                deferred_enlarged.push(EnlargedLabel::Header {
                    at,
                    text: name.to_owned(),
                    sync_k,
                    base_size,
                    compact,
                    ink: text,
                    right: area.right(),
                });
            } else if compact {
                p.text(text_pos, Align2::LEFT_CENTER, name, title(ui, base_size), text);
            } else {
                let avail_w = (area.right() - text_pos.x - 2.0).max(40.0);
                let _ = paint_clamped_text(
                    p,
                    text_pos,
                    name,
                    title(ui, base_size),
                    text,
                    avail_w,
                );
            }
            if !compact {
                let avail_w = (area.right() - text_pos.x - 2.0).max(40.0);
                if let Some(sub) = subtitle {
                    let _ = paint_clamped_text(
                        p,
                        at + vec2(21., metrics.subtitle_dy + 5.0 * sync_k),
                        sub,
                        FontId::proportional(metrics.sub_font),
                        muted,
                        avail_w,
                    );
                }
            }
        };

        let folders_sub = strings.legend_by_branch();
        let files_sub = strings.legend_by_extension();
        label(
            origin,
            strings.legend_folders().as_ref(),
            (!compact).then_some(folders_sub.as_ref()),
            LegendGroup::Folders,
        );
        let files = origin
            + if compact {
                vec2(100., 0.)
            } else {
                vec2(0., metrics.files_gap)
            };
        label(
            files,
            strings.legend_files().as_ref(),
            (!compact).then_some(files_sub.as_ref()),
            LegendGroup::Files,
        );
        if compact {
            for (visible_idx, category) in ALL_FILE_CATEGORIES
                .into_iter()
                .filter(|&cat| present_categories[file_category_index(cat)])
                .enumerate()
            {
                let at = files + vec2(98. + visible_idx as f32 * 24., 0.);
                if at.x + 12. > area.right() {
                    break;
                }
                let color = to_color32(legend_pal.map_file_color(category, 0, 0).to_srgba8());
                let hit = Rect::from_center_size(at, vec2(23., 24.));
                let (sync_k, resp) = interact_group(LegendGroup::Type(category), hit, color);
                p.circle_filled(at, 5.0 * (1.0 + 0.8 * sync_k), color);
                resp.on_hover_text(strings.file_category_label(category).as_ref());
            }
            self.enlarged = deferred_enlarged;
            self.active_group = hovered_legend_group.or(self.pinned);
            return;
        }
        let max_cat_hit_w = (area.width() - 8.0).max(96.0);
        for (visible_idx, category) in ALL_FILE_CATEGORIES
            .into_iter()
            .filter(|&cat| present_categories[file_category_index(cat)])
            .enumerate()
        {
            let at = files + vec2(0., metrics.cat_start + visible_idx as f32 * metrics.cat_step);
            if at.y + metrics.cat_hit_h * 0.45 > area.bottom() + 1.0 {
                break;
            }
            let color = to_color32(legend_pal.map_file_color(category, 0, 0).to_srgba8());
            let cat_label = strings.file_category_label(category);
            let resting_w = p
                .layout_no_wrap(
                    cat_label.as_ref().to_owned(),
                    FontId::proportional(metrics.cat_font),
                    text,
                )
                .size()
                .x;
            let hit_w = (25.0 + resting_w + 8.0)
                .clamp(132.0_f32.min(max_cat_hit_w), max_cat_hit_w);
            let hit = Rect::from_min_size(
                at - vec2(12., metrics.cat_hit_h * 0.5),
                vec2(hit_w, metrics.cat_hit_h),
            );
            let (sync_k, _) = interact_group(LegendGroup::Type(category), hit, color);
            if sync_k > 0.01 {
                deferred_enlarged.push(EnlargedLabel::Category {
                    at,
                    color,
                    label: cat_label.into_owned(),
                    sync_k,
                    cat_font: metrics.cat_font,
                    dot_r: metrics.dot_r,
                    ink: text,
                    right: area.right(),
                });
            } else {
                p.circle_filled(at, metrics.dot_r, color);
                let text_pos = at + vec2(13., 0.);
                let avail_cat_w = (area.right() - text_pos.x - 2.0).max(40.0);
                let _ = paint_clamped_text(
                    p,
                    text_pos,
                    cat_label.as_ref(),
                    FontId::proportional(metrics.cat_font),
                    text,
                    avail_cat_w,
                );
            }
        }
        self.enlarged = deferred_enlarged;
        self.active_group = hovered_legend_group.or(self.pinned);
    }
}

fn paint_folder_swatch(p: &Painter, swatch: Rect, texture: &TextureHandle, tint: Color32) {
    let mut mesh = egui::epaint::Mesh::with_texture(texture.id());
    let u1 = swatch.width() / FOLDER_HATCH_TILE_PX;
    let v1 = swatch.height() / FOLDER_HATCH_TILE_PX;
    mesh.vertices.extend_from_slice(&[
        egui::epaint::Vertex {
            pos: swatch.left_top(),
            uv: Pos2::new(0.0, 0.0),
            color: tint,
        },
        egui::epaint::Vertex {
            pos: swatch.right_top(),
            uv: Pos2::new(u1, 0.0),
            color: tint,
        },
        egui::epaint::Vertex {
            pos: swatch.left_bottom(),
            uv: Pos2::new(0.0, v1),
            color: tint,
        },
        egui::epaint::Vertex {
            pos: swatch.right_bottom(),
            uv: Pos2::new(u1, v1),
            color: tint,
        },
    ]);
    mesh.indices.extend_from_slice(&[0, 1, 2, 2, 1, 3]);
    p.add(Shape::mesh(mesh));
}


