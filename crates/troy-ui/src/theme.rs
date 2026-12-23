//! "Luminous Precision" egui theme integration and 1-pass ambient glow rendering.

use std::f32::consts::TAU;
use std::hash::{Hash, Hasher};

use egui::epaint::{Mesh, Vertex};
use egui::{Color32, Context, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, Visuals};
use troy_model::{GaugeLevel, Rgba8, ThemeMode, ThemePalette};

/// Converts a domain [`Rgba8`] color into an [`egui::Color32`].
#[must_use]
pub fn to_color32(c: Rgba8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

/// Returns a copy of `c` with its alpha multiplied by `factor` (clamped to `[0, 1]`).
#[must_use]
pub fn scale_alpha(c: Color32, factor: f32) -> Color32 {
    c.gamma_multiply(factor.clamp(0.0, 1.0))
}

/// Resolves the active [`ThemePalette`] from user [`ThemeMode`], OS dark mode, and Admin state.
#[must_use]
pub const fn resolve_palette(mode: ThemeMode, is_admin: bool, system_dark: bool) -> ThemePalette {
    let dark = match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => system_dark,
    };
    if is_admin {
        ThemePalette::admin_overlay(dark)
    } else if dark {
        ThemePalette::obsidian_dark()
    } else {
        ThemePalette::daylight_light()
    }
}

/// Stable hash of a [`ThemePalette`] for use in sunburst geometry cache keys.
#[must_use]
pub fn theme_hash(palette: &ThemePalette) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    palette.canvas.to_array().hash(&mut hasher);
    palette.surface.to_array().hash(&mut hasher);
    palette.accent_primary.to_array().hash(&mut hasher);
    palette.is_dark.hash(&mut hasher);
    palette.is_admin.hash(&mut hasher);
    hasher.finish()
}

/// Maps a disk [`GaugeLevel`] to the semantic color token in `palette`.
#[must_use]
pub fn gauge_color(level: GaugeLevel, palette: &ThemePalette) -> Color32 {
    match level {
        GaugeLevel::Green => to_color32(palette.healthy),
        GaugeLevel::Yellow => to_color32(palette.warning),
        GaugeLevel::Orange => {
            if palette.is_dark {
                Color32::from_rgb(249, 115, 22)
            } else {
                Color32::from_rgb(234, 88, 12)
            }
        }
        GaugeLevel::Red => to_color32(palette.critical),
    }
}

/// Applies the "Luminous Precision" [`ThemePalette`] to an [`egui::Context`].
pub fn apply_theme(ctx: &Context, palette: &ThemePalette) {
    let mut visuals = if palette.is_dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    let canvas = to_color32(palette.canvas);
    let surface = to_color32(palette.surface);
    let rim = to_color32(palette.specular_rim);
    let text_primary = to_color32(palette.text_primary);
    let text_secondary = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);

    visuals.panel_fill = canvas;
    visuals.window_fill = surface;
    visuals.extreme_bg_color = canvas;
    visuals.faint_bg_color = surface;
    visuals.override_text_color = Some(text_primary);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.0, rim);
    visuals.selection.bg_fill = scale_alpha(accent, 0.25);
    visuals.selection.stroke = Stroke::new(1.0, accent);

    visuals.widgets.noninteractive.bg_fill = surface;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, text_secondary);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, to_color32(palette.divider));
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    let control_border = if palette.is_dark {
        text_secondary.lerp_to_gamma(accent, 0.55)
    } else {
        text_secondary.lerp_to_gamma(accent, 0.45)
    };
    let control_fill = if palette.is_dark {
        surface.lerp_to_gamma(Color32::WHITE, 0.06)
    } else {
        surface.lerp_to_gamma(Color32::BLACK, 0.04)
    };

    visuals.widgets.inactive.bg_fill = control_fill;
    visuals.widgets.inactive.weak_bg_fill = surface;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.5, text_primary);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.5, control_border);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = scale_alpha(accent, 0.16);
    visuals.widgets.hovered.weak_bg_fill = scale_alpha(accent, 0.16);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, text_primary);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, accent);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = scale_alpha(accent, 0.28);
    visuals.widgets.active.weak_bg_fill = scale_alpha(accent, 0.28);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, text_primary);
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, accent);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    visuals.widgets.open.bg_stroke = Stroke::new(1.5, accent);

    visuals.button_frame = true;
    visuals.widgets.hovered.expansion = 0.0;
    visuals.widgets.active.expansion = 0.0;
    ctx.global_style_mut(|style| {
        style.visuals = visuals;
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.item_spacing = egui::vec2(8.0, 5.0);
        style.spacing.interact_size.y = 30.0;
    });
}

/// Paints a card background with a crisp 1 px specular rim (zero blur / zero FBO).
pub fn paint_card_frame(
    painter: &Painter,
    rect: Rect,
    palette: &ThemePalette,
    highlight_stroke: Option<Color32>,
) {
    let radius = CornerRadius::same(12);
    painter.rect_filled(rect, radius, to_color32(palette.surface));
    let stroke_color = highlight_stroke.unwrap_or_else(|| to_color32(palette.specular_rim));
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, stroke_color),
        StrokeKind::Inside,
    );
}

/// Renders a strictly 1-pass vertex-colored radial fan [`Mesh`] for ambient glow.
///
/// Uses zero blur shaders, zero offscreen FBOs, and zero 3D pipelines.
pub fn paint_ambient_glow(painter: &Painter, center: Pos2, radius: f32, tint_rgba: Color32) {
    if radius <= 1.0 || tint_rgba.a() == 0 {
        return;
    }

    const SEGMENTS: usize = 36;
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(SEGMENTS + 1);
    mesh.indices.reserve(SEGMENTS * 3);

    let outer = Color32::from_rgba_unmultiplied(tint_rgba.r(), tint_rgba.g(), tint_rgba.b(), 0);
    mesh.vertices.push(Vertex {
        pos: center,
        uv: egui::epaint::WHITE_UV,
        color: tint_rgba,
    });

    for i in 0..SEGMENTS {
        let angle = (i as f32 / SEGMENTS as f32) * TAU;
        let (sin_a, cos_a) = angle.sin_cos();
        mesh.vertices.push(Vertex {
            pos: Pos2::new(center.x + radius * cos_a, center.y + radius * sin_a),
            uv: egui::epaint::WHITE_UV,
            color: outer,
        });
    }

    for i in 0..SEGMENTS {
        let curr = (i + 1) as u32;
        let next = if i + 1 == SEGMENTS { 1 } else { curr + 1 };
        mesh.indices.push(0);
        mesh.indices.push(curr);
        mesh.indices.push(next);
    }

    painter.add(egui::Shape::mesh(mesh));
}

/// Use the system UI faces where installed. Keep egui's bundled glyph fallbacks.
pub fn install_fonts(ctx: &Context) {
    use egui::{FontData, FontDefinitions, FontFamily, FontId, TextStyle};
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_default()
        .join("Fonts");
    let pairs = [
        (dir.join("segoeui.ttf"), dir.join("seguisb.ttf")),
        (
            "/usr/share/fonts/cantarell/Cantarell-Regular.otf".into(),
            "/usr/share/fonts/cantarell/Cantarell-Bold.otf".into(),
        ),
        (
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into(),
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf".into(),
        ),
    ];
    for (regular, strong) in pairs {
        let (Ok(body), Ok(title)) = (std::fs::read(regular), std::fs::read(strong)) else {
            continue;
        };
        let heading = FontFamily::Name("Troy Semibold".into());
        for (family, name, bytes) in [
            (FontFamily::Proportional, "body", body),
            (heading.clone(), "title", title),
        ] {
            fonts
                .font_data
                .insert(name.into(), FontData::from_owned(bytes).into());
            let mut list = fonts.families[&FontFamily::Proportional].clone();
            list.insert(0, name.into());
            fonts.families.insert(family, list);
        }
        ctx.set_fonts(fonts);
        ctx.all_styles_mut(|s| {
            s.text_styles
                .insert(TextStyle::Heading, FontId::new(21.0, heading.clone()));
            s.text_styles
                .insert(TextStyle::Body, FontId::proportional(14.0));
            s.text_styles
                .insert(TextStyle::Button, FontId::new(14.0, heading.clone()));
        });
        break;
    }
}

/// The native window uses the same artwork as the Windows executable.
pub fn window_icon() -> egui::IconData {
    static ICON: std::sync::OnceLock<egui::IconData> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let ico = include_bytes!("../assets/troy-app.ico");
        let image = image::load_from_memory(ico)
            .expect("invalid bundled Troy icon")
            .resize_exact(128, 128, image::imageops::FilterType::Lanczos3)
            .into_rgba8();
        egui::IconData {
            rgba: image.into_raw(),
            width: 128,
            height: 128,
        }
    })
    .clone()
}

pub(crate) fn paint_logo(painter: &Painter, rect: Rect) {
    let id = egui::Id::unique("qzartec-logo");
    let ctx = painter.ctx();
    let texture = ctx
        .data(|data| data.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let logo = image::load_from_memory(include_bytes!("../assets/qzartec-troy.png"))
                .expect("invalid bundled Qzartec logo")
                .resize_exact(128, 128, image::imageops::FilterType::Lanczos3)
                .into_rgba8();
            let image = egui::ColorImage::from_rgba_unmultiplied([128, 128], logo.as_raw());
            let handle = ctx.load_texture("Qzartec Troy", image, egui::TextureOptions::LINEAR);
            ctx.data_mut(|data| data.insert_temp(id, handle.clone()));
            handle
        });
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
        Color32::WHITE,
    );
}

/// Orange is reserved for files and folders queued for deletion on the map.
pub(crate) fn staged_color(palette: &ThemePalette) -> Color32 {
    if palette.is_dark {
        Color32::from_rgb(255, 148, 51)
    } else {
        Color32::from_rgb(187, 70, 5)
    }
}

/// Pale muted orange for files and folders already locked inside a running/queued task.
pub(crate) fn in_flight_color(palette: &ThemePalette) -> Color32 {
    if palette.is_dark {
        Color32::from_rgb(166, 120, 86)
    } else {
        Color32::from_rgb(212, 166, 132)
    }
}
