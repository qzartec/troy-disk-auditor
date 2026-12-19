//! Smooth radial folder gradients and clean flat file fills distinguish object types even when staged.
use crate::theme::{scale_alpha, to_color32};
use crate::widgets::{hover, icon, title, Icon};
use egui::{vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, TextureHandle, Ui};
use troy_model::{FileCategory, NodeId, ThemePalette};
use troy_state::AppState;
use troy_sunburst::{SectorKind, SunburstSector};

const FOLDER_TEX_WIDTH: usize = 64;
const FOLDER_GRADIENT_START_PX: usize = 4;

/// Start U coordinate of the smooth folder gradient inside [`folder_texture`]
/// (strictly separated from `u = 0.0`, which stays pure white for files and overlays).
pub const FOLDER_GRADIENT_U_START: f32 = (FOLDER_GRADIENT_START_PX as f32 + 0.5) / FOLDER_TEX_WIDTH as f32;
/// End U coordinate of the smooth folder gradient inside [`folder_texture`].
pub const FOLDER_GRADIENT_U_END: f32 = (FOLDER_TEX_WIDTH as f32 - 0.5) / FOLDER_TEX_WIDTH as f32;

/// Smooth 1D radial shading gradient for folder wedges:
/// - `u = 0.0` (texels `0..4`) stays pure white so files, overlays, and edges are untouched.
/// - `u ∈ [FOLDER_GRADIENT_U_START, FOLDER_GRADIENT_U_END]` glides smoothly from a bright
///   luminous inner lip (`255`) down to a deep shaded outer edge (`148`), giving nested
///   folder rings clear dimensional depth without repeating stripes.
pub fn folder_texture(ui: &Ui) -> TextureHandle {
    let mut tile = egui::ColorImage::filled([FOLDER_TEX_WIDTH, 1], Color32::WHITE);
    let span = (FOLDER_TEX_WIDTH - 1 - FOLDER_GRADIENT_START_PX) as f32;
    for x in FOLDER_GRADIENT_START_PX..FOLDER_TEX_WIDTH {
        let t = (x - FOLDER_GRADIENT_START_PX) as f32 / span;
        let smooth = t * t * (3.0 - 2.0 * t);
        let ease = 0.45 * t + 0.55 * smooth;
        let gray = (255.0 - 107.0 * ease).round() as u8;
        tile[(x, 0)] = Color32::from_gray(gray);
    }
    ui.ctx()
        .load_texture("folder-gradient", tile, egui::TextureOptions::LINEAR)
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

#[derive(Default)]
pub struct MapKey {
    symbols: Vec<Symbol>,
    categories: Vec<FileCategory>,
    highlights: Vec<(Group, f32)>,
}

impl MapKey {
    pub fn clear(&mut self) {
        self.symbols.clear();
        self.categories.clear();
        self.highlights.clear();
    }

    pub fn record(&mut self, sector: &SunburstSector) {
        if let Some(category) = sector.file_category {
            if !self.categories.contains(&category) {
                self.categories.push(category);
            }
        }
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

    pub fn paint_legend(
        &mut self,
        ui: &Ui,
        p: &Painter,
        area: Rect,
        pal: &ThemePalette,
        texture: &TextureHandle,
        compact: bool,
    ) {
        let text = to_color32(pal.text_primary);
        let muted = to_color32(pal.text_secondary);
        let origin = area.min + vec2(20., if compact { 13. } else { 25. });
        self.highlights.clear();
        let mut highlight = |group: Group, hit: Rect, color: Color32| {
            let over = ui.rect_contains_pointer(hit) && !ui.input(|i| i.pointer.any_down());
            let k = hover(ui, ui.make_persistent_id(("map-legend", group)), over);
            if k > 0.001 {
                self.highlights.push((group, k));
                p.rect_filled(hit, 6, scale_alpha(color, 0.16 * k));
            }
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
            highlight(group, hit, tint);
            if matches!(group, Group::Folders) {
                paint_folder_swatch(p, swatch, texture, tint);
            } else {
                p.rect_filled(swatch, 2, tint);
            }
            p.text(
                at + vec2(21., 0.),
                Align2::LEFT_CENTER,
                name,
                title(ui, 13.),
                text,
            );
        };
        label(origin, "Folders", Group::Folders);
        let files = origin
            + if compact {
                vec2(100., 0.)
            } else {
                vec2(0., 58.)
            };
        label(files, "Files", Group::Files);
        if compact {
            for (index, &category) in self.categories.iter().enumerate() {
                let at = files + vec2(98. + index as f32 * 24., 0.);
                if at.x + 12. > area.right() {
                    break;
                }
                let color = to_color32(pal.map_file_color(category, 0, 0).to_srgba8());
                let hit = Rect::from_center_size(at, vec2(23., 24.));
                highlight(Group::Type(category), hit, color);
                p.circle_filled(at, 5., color);
                ui.interact(
                    hit,
                    ui.make_persistent_id(("type-dot", category)),
                    egui::Sense::hover(),
                )
                .on_hover_text(category.label());
            }
            return;
        }
        for (at, name) in [(origin, "By branch"), (files, "By extension")] {
            p.text(
                at + vec2(21., 18.),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(12.),
                muted,
            );
        }
        for (index, &category) in self.categories.iter().enumerate() {
            let at = files + vec2(0., 49. + index as f32 * 23.);
            if at.y + 10. > area.bottom() {
                break;
            }
            let color = to_color32(pal.map_file_color(category, 0, 0).to_srgba8());
            let hit = Rect::from_min_size(at - vec2(12., 11.), vec2(124., 22.));
            highlight(Group::Type(category), hit, color);
            p.circle_filled(at, 4.5, color);
            p.text(
                at + vec2(13., 0.),
                Align2::LEFT_CENTER,
                match category {
                    FileCategory::Archive => "Archive / ISO",
                    _ => category.label(),
                },
                FontId::proportional(12.),
                text,
            );
        }
    }
}

fn paint_folder_swatch(p: &Painter, swatch: Rect, texture: &TextureHandle, tint: Color32) {
    let mut mesh = egui::epaint::Mesh::with_texture(texture.id());
    let u0 = FOLDER_GRADIENT_U_START;
    let u1 = FOLDER_GRADIENT_U_END;
    // Bright luminous inner edge (bottom) smoothly deepening toward the outer edge (top),
    // matching the radial gradient on folder sectors in the sunburst.
    mesh.vertices.extend_from_slice(&[
        egui::epaint::Vertex {
            pos: swatch.left_bottom(),
            uv: Pos2::new(u0, 0.5),
            color: tint,
        },
        egui::epaint::Vertex {
            pos: swatch.right_bottom(),
            uv: Pos2::new(u0, 0.5),
            color: tint,
        },
        egui::epaint::Vertex {
            pos: swatch.left_top(),
            uv: Pos2::new(u1, 0.5),
            color: tint,
        },
        egui::epaint::Vertex {
            pos: swatch.right_top(),
            uv: Pos2::new(u1, 0.5),
            color: tint,
        },
    ]);
    mesh.indices.extend_from_slice(&[0, 1, 2, 2, 1, 3]);
    p.add(Shape::mesh(mesh));
}


