//! Fine 45° cross-hatching for folders and crisp flat fills for files distinguish object types even when staged.
use crate::strings::TroyStrings;
use crate::theme::{scale_alpha, to_color32};
use crate::widgets::{hover, icon, title, Icon};
use egui::{vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, TextureHandle, Ui};
use troy_model::{FileCategory, NodeId, ThemePalette};
use troy_state::AppState;
use troy_sunburst::{SectorKind, SunburstSector};

const FOLDER_HATCH_TEX_RES: usize = 32;
/// Logical pixel period of the seamless repeating 45° cross-hatch tile for folders.
/// Parallel ±45° lines are spaced `FOLDER_HATCH_TILE_PX / √2 ≈ 5.66 px` apart.
pub const FOLDER_HATCH_TILE_PX: f32 = 8.0;

/// Builds a seamless repeating 32×32 anti-aliased ±45° cross-hatch tile for folder wedges:
/// - The diagonals pass through `(u + v) mod 1 = 0.5` and `(u - v) mod 1 = 0.5`, leaving a
///   wide pure-white diamond centered at `(0, 0)` so all files and overlays sampling `uv = (0, 0)`
///   remain 100% pure flat color.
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

#[derive(Debug, Clone, Copy, Hash)]
enum Group {
    Folders,
    Files,
    Type(FileCategory),
}

impl Group {
    fn matches(self, sector: &SunburstSector) -> bool {
        match self {
            Self::Folders => sector.kind == SectorKind::Folder,
            Self::Files => sector.kind == SectorKind::File,
            Self::Type(category) => sector.file_category == Some(category),
        }
    }
}

const ALL_FILE_CATEGORIES: &[FileCategory] = &[
    FileCategory::Video,
    FileCategory::Image,
    FileCategory::Audio,
    FileCategory::Archive,
    FileCategory::Document,
    FileCategory::Code,
    FileCategory::Application,
    FileCategory::Other,
];

#[derive(Default)]
pub struct MapKey {
    symbols: Vec<Symbol>,
    highlights: Vec<(Group, f32)>,
}

impl MapKey {
    pub fn clear(&mut self) {
        self.symbols.clear();
        self.highlights.clear();
    }

    pub fn record(&mut self, sector: &SunburstSector) {
        let radius = sector.mid_radius();
        // An upright icon must fit within the sector even at diagonal angles.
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

    pub fn paint_symbols(&self, p: &Painter, center: Pos2, state: &AppState) {
        for marker in &self.symbols {
            let lift = state
                .clock
                .motion
                .sector_lifts()
                .find(|(id, _)| Some(NodeId(*id as u32)) == marker.node)
                .map_or(0., |(_, px)| px);
            let at = center + egui::Vec2::angled(marker.angle) * (marker.radius + lift);
            icon(p, at, marker.glyph, scale_alpha(marker.ink, 0.92));
        }
    }

    pub fn is_highlighting(&self) -> bool {
        !self.highlights.is_empty()
    }

    pub fn dim(&self, sector: &SunburstSector) -> f32 {
        self.highlights
            .iter()
            .filter(|(group, _)| !group.matches(sector))
            .map(|(_, amount)| 0.69 * amount)
            .fold(0., f32::max)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_legend(
        &mut self,
        ui: &Ui,
        p: &Painter,
        area: Rect,
        pal: &ThemePalette,
        texture: &TextureHandle,
        compact: bool,
        hovered_sector: Option<(SectorKind, Option<FileCategory>)>,
        strings: &dyn TroyStrings,
    ) {
        let text = to_color32(pal.text_primary);
        let muted = to_color32(pal.text_secondary);
        let origin = area.min + vec2(20., if compact { 13. } else { 25. });
        self.highlights.clear();

        let sector_matches = |group: Group| -> bool {
            let Some((kind, cat)) = hovered_sector else {
                return false;
            };
            match group {
                Group::Folders => kind == SectorKind::Folder,
                // Hovering a file sector scales only the specific file category, not "Files".
                Group::Files => false,
                Group::Type(c) => cat == Some(c),
            }
        };

        // Direct legend hover highlights the legend item and dims unrelated sunburst wedges;
        // sunburst sector hover smoothly scales only "Folders" (text) or the matching file type.
        let mut interact_group = |group: Group, hit: Rect, color: Color32| -> f32 {
            let over_legend =
                ui.rect_contains_pointer(hit) && !ui.input(|i| i.pointer.any_down());
            let legend_k = hover(ui, ui.make_persistent_id(("map-legend", group)), over_legend);
            if legend_k > 0.001 {
                self.highlights.push((group, legend_k));
                p.rect_filled(hit, 6, scale_alpha(color, 0.16 * legend_k));
            }
            hover(
                ui,
                ui.make_persistent_id(("map-legend-sync", group)),
                sector_matches(group),
            )
        };

        let mut label = |at: Pos2, name: &str, group: Group| {
            let swatch = Rect::from_center_size(at, vec2(26., 22.));
            let tint = if pal.is_dark {
                Color32::from_rgb(116, 201, 255)
            } else {
                Color32::from_rgb(144, 207, 255)
            };
            let hit = Rect::from_min_size(
                at - vec2(18., 14.),
                if compact {
                    vec2(96., 28.)
                } else {
                    vec2(126., 45.)
                },
            );
            let sync_k = interact_group(group, hit, tint);
            if matches!(group, Group::Folders) {
                paint_folder_swatch(p, swatch, texture, tint);
            } else {
                p.rect_filled(swatch, 2, tint);
            }
            let text_size = if matches!(group, Group::Folders) {
                13. + 4.5 * sync_k
            } else {
                13.
            };
            p.text(
                at + vec2(21., 0.),
                Align2::LEFT_CENTER,
                name,
                title(ui, text_size),
                text,
            );
        };
        label(origin, strings.legend_folders().as_ref(), Group::Folders);
        let files = origin
            + if compact {
                vec2(100., 0.)
            } else {
                vec2(0., 58.)
            };
        label(files, strings.legend_files().as_ref(), Group::Files);
        if compact {
            for (index, &category) in ALL_FILE_CATEGORIES.iter().enumerate() {
                let at = files + vec2(98. + index as f32 * 24., 0.);
                if at.x + 12. > area.right() {
                    break;
                }
                let color = to_color32(pal.map_file_color(category, 0, 0).to_srgba8());
                let hit = Rect::from_center_size(at, vec2(23., 24.));
                let sync_k = interact_group(Group::Type(category), hit, color);
                p.circle_filled(at, 5.0 + 3.0 * sync_k, color);
                ui.interact(
                    hit,
                    ui.make_persistent_id(("type-dot", category)),
                    egui::Sense::hover(),
                )
                .on_hover_text(strings.file_category_label(category).as_ref());
            }
            return;
        }
        for (at, name) in [
            (origin, strings.legend_by_branch()),
            (files, strings.legend_by_extension()),
        ] {
            p.text(
                at + vec2(21., 18.),
                Align2::LEFT_CENTER,
                name.as_ref(),
                FontId::proportional(12.),
                muted,
            );
        }
        for (index, &category) in ALL_FILE_CATEGORIES.iter().enumerate() {
            let at = files + vec2(0., 49. + index as f32 * 23.);
            if at.y + 10. > area.bottom() {
                break;
            }
            let color = to_color32(pal.map_file_color(category, 0, 0).to_srgba8());
            let hit = Rect::from_min_size(at - vec2(12., 11.), vec2(132., 22.));
            let sync_k = interact_group(Group::Type(category), hit, color);
            p.circle_filled(at, 4.5 + 2.5 * sync_k, color);
            let font = if sync_k > 0.15 {
                title(ui, 12. + 4.0 * sync_k)
            } else {
                FontId::proportional(12. + 4.0 * sync_k)
            };
            p.text(
                at + vec2(13. + 2.5 * sync_k, 0.),
                Align2::LEFT_CENTER,
                strings.file_category_label(category).as_ref(),
                font,
                text,
            );
        }
    }
}

fn paint_folder_swatch(p: &Painter, swatch: Rect, texture: &TextureHandle, tint: Color32) {
    let mut mesh = egui::epaint::Mesh::with_texture(texture.id());
    let u1 = swatch.width() / FOLDER_HATCH_TILE_PX;
    let v1 = swatch.height() / FOLDER_HATCH_TILE_PX;
    // Fine 45° cross-hatching over flat folder color, matching folder wedges on the sunburst.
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


