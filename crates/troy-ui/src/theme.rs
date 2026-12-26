use std::f32::consts::TAU;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use egui::epaint::{Mesh, Vertex};
use egui::{Color32, Context, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, Visuals};
use troy_model::{GaugeLevel, Rgba8, ThemeMode, ThemePalette};

#[must_use]
pub fn to_color32(c: Rgba8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

#[must_use]
pub fn scale_alpha(c: Color32, factor: f32) -> Color32 {
    let f = if factor.is_finite() {
        factor.clamp(0.0, 1.0)
    } else {
        0.0
    };
    c.gamma_multiply(f)
}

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

#[must_use]
pub fn theme_hash(palette: &ThemePalette) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    palette.canvas.to_array().hash(&mut hasher);
    palette.surface.to_array().hash(&mut hasher);
    palette.specular_rim.to_array().hash(&mut hasher);
    palette.divider.to_array().hash(&mut hasher);
    palette.text_primary.to_array().hash(&mut hasher);
    palette.text_secondary.to_array().hash(&mut hasher);
    palette.accent_primary.to_array().hash(&mut hasher);
    palette.accent_secondary.to_array().hash(&mut hasher);
    palette.healthy.to_array().hash(&mut hasher);
    palette.warning.to_array().hash(&mut hasher);
    palette.critical.to_array().hash(&mut hasher);
    palette.is_dark.hash(&mut hasher);
    palette.is_admin.hash(&mut hasher);
    hasher.finish()
}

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

pub fn paint_ambient_glow(painter: &Painter, center: Pos2, radius: f32, tint_rgba: Color32) {
    if !radius.is_finite()
        || !center.x.is_finite()
        || !center.y.is_finite()
        || radius <= 1.0
        || tint_rgba.a() == 0
    {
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

fn cjk_fallback_candidates(win_fonts_dir: &Path) -> Vec<PathBuf> {
    vec![
        win_fonts_dir.join("msyh.ttc"),
        win_fonts_dir.join("msyhl.ttc"),
        win_fonts_dir.join("simsun.ttc"),
        win_fonts_dir.join("YuGothR.ttc"),
        win_fonts_dir.join("malgun.ttf"),
        PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
        PathBuf::from("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"),
        PathBuf::from("/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc"),
        PathBuf::from("/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc"),
        PathBuf::from("/System/Library/Fonts/PingFang.ttc"),
    ]
}

fn load_first_readable(paths: &[PathBuf]) -> Option<Vec<u8>> {
    for path in paths {
        if let Ok(bytes) = std::fs::read(path) {
            if !bytes.is_empty() {
                return Some(bytes);
            }
        }
    }
    None
}

fn build_font_definitions(
    primary_pair: Option<(Vec<u8>, Vec<u8>)>,
    cjk_fallback: Option<Vec<u8>>,
) -> Option<(egui::FontDefinitions, Option<egui::FontFamily>)> {
    use egui::{FontData, FontDefinitions, FontFamily};
    if primary_pair.is_none() && cjk_fallback.is_none() {
        return None;
    }
    let mut fonts = FontDefinitions::default();
    let heading = primary_pair
        .as_ref()
        .map(|_| FontFamily::Name("Troy Semibold".into()));
    if let Some((body, title)) = primary_pair {
        let heading_family = heading
            .clone()
            .unwrap_or_else(|| FontFamily::Name("Troy Semibold".into()));
        let base_list = fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        for (family, name, bytes) in [
            (FontFamily::Proportional, "body", body),
            (heading_family, "title", title),
        ] {
            fonts
                .font_data
                .insert(name.into(), FontData::from_owned(bytes).into());
            let mut list = base_list.clone();
            list.insert(0, name.into());
            fonts.families.insert(family, list);
        }
    }
    if let Some(cjk_bytes) = cjk_fallback {
        let cjk_name = "troy_cjk_fallback".to_string();
        fonts
            .font_data
            .insert(cjk_name.clone(), FontData::from_owned(cjk_bytes).into());
        for family in fonts.families.values_mut() {
            if !family.iter().any(|existing| existing == &cjk_name) {
                family.push(cjk_name.clone());
            }
        }
    }
    Some((fonts, heading))
}

pub fn install_fonts(ctx: &Context) {
    use egui::{FontId, TextStyle};
    let dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Fonts");
    let pairs = [
        (dir.join("segoeui.ttf"), dir.join("seguisb.ttf")),
        (
            PathBuf::from("/usr/share/fonts/cantarell/Cantarell-Regular.otf"),
            PathBuf::from("/usr/share/fonts/cantarell/Cantarell-Bold.otf"),
        ),
        (
            PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
            PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"),
        ),
    ];
    let primary_pair = pairs.into_iter().find_map(|(regular, strong)| {
        let body = std::fs::read(regular).ok()?;
        let title = std::fs::read(strong).ok()?;
        Some((body, title))
    });
    let cjk_fallback = load_first_readable(&cjk_fallback_candidates(&dir));
    if let Some((fonts, heading)) = build_font_definitions(primary_pair, cjk_fallback) {
        ctx.set_fonts(fonts);
        if let Some(heading_family) = heading {
            ctx.all_styles_mut(|s| {
                s.text_styles
                    .insert(TextStyle::Heading, FontId::new(21.0, heading_family.clone()));
                s.text_styles
                    .insert(TextStyle::Body, FontId::proportional(14.0));
                s.text_styles
                    .insert(TextStyle::Button, FontId::new(14.0, heading_family.clone()));
            });
        }
    }
}

fn decode_icon_rgba(bytes: &[u8]) -> egui::IconData {
    match image::load_from_memory(bytes) {
        Ok(decoded) => {
            let rgba = decoded
                .resize_exact(128, 128, image::imageops::FilterType::Lanczos3)
                .into_rgba8();
            egui::IconData {
                rgba: rgba.into_raw(),
                width: 128,
                height: 128,
            }
        }
        Err(_) => egui::IconData {
            rgba: vec![0, 0, 0, 0],
            width: 1,
            height: 1,
        },
    }
}

fn decode_logo_image(bytes: &[u8]) -> egui::ColorImage {
    match image::load_from_memory(bytes) {
        Ok(decoded) => {
            let rgba = decoded
                .resize_exact(128, 128, image::imageops::FilterType::Lanczos3)
                .into_rgba8();
            egui::ColorImage::from_rgba_unmultiplied([128, 128], rgba.as_raw())
        }
        Err(_) => egui::ColorImage::new([1, 1], vec![Color32::TRANSPARENT]),
    }
}

pub fn window_icon() -> egui::IconData {
    static ICON: std::sync::OnceLock<egui::IconData> = std::sync::OnceLock::new();
    ICON.get_or_init(|| decode_icon_rgba(include_bytes!("../assets/troy-app.ico")))
        .clone()
}

pub(crate) fn paint_logo(painter: &Painter, rect: Rect) {
    let id = egui::Id::unique("qzartec-logo");
    let ctx = painter.ctx();
    let texture = ctx
        .data(|data| data.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let image = decode_logo_image(include_bytes!("../assets/qzartec-troy.png"));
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

pub(crate) fn staged_color(palette: &ThemePalette) -> Color32 {
    if palette.is_dark {
        Color32::from_rgb(255, 148, 51)
    } else {
        Color32::from_rgb(187, 70, 5)
    }
}

pub(crate) fn in_flight_color(palette: &ThemePalette) -> Color32 {
    if palette.is_dark {
        Color32::from_rgb(166, 120, 86)
    } else {
        Color32::from_rgb(212, 166, 132)
    }
}


