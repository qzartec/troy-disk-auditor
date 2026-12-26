use std::f32::consts::TAU;

use egui::{
    vec2, Align2, AsIdSalt, Color32, FontId, Painter, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};
use troy_model::ThemePalette;

use crate::theme::{scale_alpha, to_color32};

pub fn title(ui: &Ui, size: f32) -> FontId {
    FontId::new(size, egui::TextStyle::Heading.resolve(ui.style()).family)
}

pub fn line(p: &Painter, at: Pos2, width: f32, text: &str, font: FontId, color: Color32) -> Rect {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    let galley = p.layout_job(job);
    let rect = Align2::LEFT_CENTER.anchor_size(at, galley.size());
    p.galley(rect.min, galley, color);
    rect
}

pub fn centered_line(
    p: &Painter,
    center: Pos2,
    width: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> Rect {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    let galley = p.layout_job(job);
    let rect = Align2::CENTER_CENTER.anchor_size(center, galley.size());
    p.galley(rect.min, galley, color);
    rect
}

pub fn hover(ui: &Ui, id: egui::Id, on: bool) -> f32 {
    let duration = ui.style().animation_time;
    if duration <= 0.0 {
        return f32::from(on);
    }
    let t = ui.ctx().animate_bool_with_time(id, on, duration);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Copy)]
pub enum Icon {
    Folder,
    File,
    More,
    Left,
    DoubleLeft,
    Right,
    Up,
    Down,
    Motion,
    Theme,
    Rescan,
    Tray,
    Check,
    Plus,
    Lock,
    Link,
    Scan,
}

pub fn icon(p: &Painter, c: Pos2, i: Icon, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    let path = |pts: &[(f32, f32)]| {
        p.add(Shape::line(
            pts.iter().map(|&(x, y)| c + vec2(x, y)).collect(),
            stroke,
        ));
    };
    match i {
        Icon::Folder => path(&[
            (-8., 5.),
            (-8., -6.),
            (-2., -6.),
            (0., -4.),
            (8., -4.),
            (8., 6.),
            (-8., 6.),
            (-8., 5.),
        ]),
        Icon::File => {
            path(&[
                (-6., -7.),
                (1., -7.),
                (6., -2.),
                (6., 7.),
                (-6., 7.),
                (-6., -7.),
            ]);
            path(&[(1., -7.), (1., -2.), (6., -2.)]);
        }
        Icon::More => {
            for x in [-6., 0., 6.] {
                p.circle_filled(c + vec2(x, 0.), 1.5, color);
            }
        }
        Icon::Left => path(&[(2.5, -5.), (-2.5, 0.), (2.5, 5.)]),
        Icon::DoubleLeft => {
            path(&[(0.5, -5.), (-4.5, 0.), (0.5, 5.)]);
            path(&[(5.5, -5.), (0.5, 0.), (5.5, 5.)]);
        }
        Icon::Right => path(&[(-2.5, -5.), (2.5, 0.), (-2.5, 5.)]),
        Icon::Up => path(&[(-5., 2.5), (0., -2.5), (5., 2.5)]),
        Icon::Down => path(&[(-5., -2.5), (0., 2.5), (5., -2.5)]),
        Icon::Motion => {
            path(&[
                (-8., 0.),
                (-5., 0.),
                (-2., -6.),
                (2., 6.),
                (5., 0.),
                (8., 0.),
            ]);
        }
        Icon::Theme => {
            p.circle_stroke(c, 6.5, stroke);
            let pts = (0..=16)
                .map(|i| c + Vec2::angled(TAU * (i as f32 / 32.0 + 0.25)) * 5.8)
                .collect();
            p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Rescan => {
            p.add(Shape::line(
                (0..=26)
                    .map(|i| c + Vec2::angled(i as f32 * 0.21) * 6.5)
                    .collect(),
                stroke,
            ));
            path(&[(4.5, -9.), (4.5, -4.), (-0.5, -4.)]);
        }
        Icon::Tray => {
            path(&[
                (-8., 0.),
                (-5., -6.),
                (5., -6.),
                (8., 0.),
                (8., 6.),
                (-8., 6.),
                (-8., 0.),
                (-3., 0.),
                (-2., 2.),
                (2., 2.),
                (3., 0.),
                (8., 0.),
            ]);
        }
        Icon::Check => path(&[(-5., 0.), (-1., 4.), (6., -4.)]),
        Icon::Plus => {
            path(&[(-5., 0.), (5., 0.)]);
            path(&[(0., -5.), (0., 5.)]);
        }
        Icon::Lock => {
            p.rect_stroke(
                Rect::from_center_size(c + vec2(0., 2.), vec2(13., 10.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
            path(&[(-3., -2.), (-3., -6.), (0., -8.), (3., -6.), (3., -2.)]);
        }
        Icon::Link => {
            path(&[(-6., 5.), (-6., 0.), (5., 0.)]);
            path(&[(1., -4.), (5., 0.), (1., 4.)]);
        }
        Icon::Scan => {
            for x in [-1., 1.] {
                for y in [-1., 1.] {
                    path(&[(3. * x, 7. * y), (7. * x, 7. * y), (7. * x, 3. * y)]);
                }
            }
            path(&[(-5., 0.), (5., 0.)]);
        }
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    Primary,
    Soft,
    Quiet,
}

fn display_label(label: &str, icon_only: bool) -> &str {
    if icon_only {
        ""
    } else {
        match label {
            "v" | "<" | ">" => "",
            _ => label,
        }
    }
}

pub fn measure_button_width(
    ui: &Ui,
    label: &str,
    has_icon: bool,
    height: f32,
    min_width: f32,
) -> f32 {
    let display = display_label(label, false);
    let size = if height >= 38. { 15. } else { 14. };
    let text_w = if display.is_empty() {
        0.0
    } else {
        ui.painter()
            .layout_no_wrap(display.to_owned(), title(ui, size), Color32::WHITE)
            .size()
            .x
    };
    let gap = if has_icon && !display.is_empty() {
        25.0
    } else if has_icon {
        16.0
    } else {
        0.0
    };
    (text_w + gap + 24.0).ceil().max(min_width)
}

pub fn icon_button(
    ui: &mut Ui,
    pal: &ThemePalette,
    rect: Rect,
    accessible_label: &str,
    symbol: Icon,
    kind: Kind,
) -> Response {
    icon_button_with_id(ui, pal, rect, accessible_label, accessible_label, symbol, kind)
}

#[allow(clippy::too_many_arguments)]
pub fn icon_button_with_id(
    ui: &mut Ui,
    pal: &ThemePalette,
    rect: Rect,
    id_salt: impl AsIdSalt,
    accessible_label: &str,
    symbol: Icon,
    kind: Kind,
) -> Response {
    button_impl(
        ui,
        pal,
        rect,
        ui.make_persistent_id(id_salt),
        accessible_label,
        Some(symbol),
        kind,
        true,
    )
}

pub fn button(
    ui: &mut Ui,
    pal: &ThemePalette,
    rect: Rect,
    label: &str,
    symbol: Option<Icon>,
    kind: Kind,
) -> Response {
    button_with_id(ui, pal, rect, label, label, symbol, kind)
}

#[allow(clippy::too_many_arguments)]
pub fn button_with_id(
    ui: &mut Ui,
    pal: &ThemePalette,
    rect: Rect,
    id_salt: impl AsIdSalt,
    label: &str,
    symbol: Option<Icon>,
    kind: Kind,
) -> Response {
    button_impl(
        ui,
        pal,
        rect,
        ui.make_persistent_id(id_salt),
        label,
        symbol,
        kind,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn button_impl(
    ui: &mut Ui,
    pal: &ThemePalette,
    rect: Rect,
    id: egui::Id,
    label: &str,
    symbol: Option<Icon>,
    kind: Kind,
    icon_only: bool,
) -> Response {
    let enabled = ui.is_enabled();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, id, sense).on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::Default
    });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let k = if enabled {
        hover(ui, resp.id, resp.hovered() || resp.has_focus())
    } else {
        0.0
    };
    let rect = rect.shrink(if enabled && resp.is_pointer_button_down_on() {
        1.0
    } else {
        0.0
    });
    let p = ui.painter_at(rect);
    let accent = to_color32(pal.accent_primary);
    let ink = if pal.is_dark {
        accent
    } else {
        accent.lerp_to_gamma(to_color32(pal.text_primary), 0.23)
    };
    let (mut bg, mut fg, mut edge) = match kind {
        Kind::Primary => (
            ink.lerp_to_gamma(
                Color32::WHITE,
                if pal.is_dark { 0.14 * k } else { 0.04 * k },
            ),
            if pal.is_dark {
                to_color32(pal.canvas)
            } else {
                Color32::WHITE
            },
            Color32::TRANSPARENT,
        ),
        Kind::Soft => (
            scale_alpha(accent, 0.09 + 0.09 * k),
            ink,
            scale_alpha(accent, 0.18 + 0.38 * k),
        ),
        Kind::Quiet => (
            scale_alpha(accent, 0.10 * k),
            to_color32(pal.text_secondary).lerp_to_gamma(to_color32(pal.text_primary), k),
            Color32::TRANSPARENT,
        ),
    };
    if !enabled {
        bg = scale_alpha(bg, 0.45);
        fg = scale_alpha(fg, 0.45);
        edge = scale_alpha(edge, 0.45);
    }
    p.rect(
        rect,
        9,
        bg,
        Stroke::new(
            1.,
            if enabled && resp.has_focus() {
                to_color32(pal.text_primary)
            } else {
                edge
            },
        ),
        StrokeKind::Inside,
    );
    let display = display_label(label, icon_only);
    let size = if rect.height() >= 38. { 15. } else { 14. };
    let gap = if symbol.is_some() && !display.is_empty() {
        25.
    } else {
        0.
    };
    let max_text_w = (rect.width() - gap - 14.0).max(1.0);
    let mut job = egui::text::LayoutJob::simple_singleline(display.into(), title(ui, size), fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_text_w);
    let text = p.layout_job(job);
    let center = rect.center();
    if let Some(i) = symbol {
        icon(
            &p,
            if display.is_empty() {
                center
            } else {
                center - vec2((text.size().x + gap) * 0.5 - 8., 0.)
            },
            i,
            fg,
        );
    }
    p.galley(center + vec2(gap * 0.5, 0.) - text.size() * 0.5, text, fg);
    resp
}

pub fn sweep(p: &Painter, c: Pos2, r: f32, start: f32, span: f32, w: f32, colors: [Color32; 2]) {
    if !c.x.is_finite()
        || !c.y.is_finite()
        || !r.is_finite()
        || !start.is_finite()
        || !span.is_finite()
        || !w.is_finite()
        || span <= 0.001
        || r <= 0.0
        || w <= 0.0
    {
        return;
    }
    let count = (span * r / 2.5).ceil().clamp(4., 360.) as usize;
    let mut mesh = egui::Mesh::default();
    for i in 0..=count {
        let t = i as f32 / count as f32;
        let dir = Vec2::angled(start + span * t);
        let color = colors[0].lerp_to_gamma(colors[1], t);
        for offset in [-w * 0.5 - 0.8, -w * 0.5 + 0.2, w * 0.5 - 0.2, w * 0.5 + 0.8] {
            mesh.colored_vertex(
                c + dir * (r + offset),
                if offset.abs() > w * 0.5 {
                    Color32::TRANSPARENT
                } else {
                    color
                },
            );
        }
        if i > 0 {
            for k in 0..3 {
                let a = (i as u32 - 1) * 4 + k;
                mesh.indices
                    .extend_from_slice(&[a, a + 1, a + 4, a + 4, a + 1, a + 5]);
            }
        }
    }
    p.add(Shape::mesh(mesh));
    for (angle, color) in [(start, colors[0]), (start + span, colors[1])] {
        p.circle_filled(c + Vec2::angled(angle) * r, w * 0.5, color);
    }
}


