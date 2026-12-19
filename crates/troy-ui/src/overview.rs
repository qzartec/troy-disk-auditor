//! Disks Overview screen with startup-first ordering, segmented capacity gauges,
//! hover free↔used cross-fade, Alt purgeable slice, Starred Folders, Cloud Drives,
//! and OS drag-and-drop folder ingestion.

use std::path::PathBuf;

use crate::theme::paint_ambient_glow;
use crate::widgets::{button, hover, icon, line, sweep, title, Icon, Kind};
use egui::{
    pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, ScrollArea, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};
use std::f32::consts::{FRAC_PI_2, TAU};
use troy_model::{format_size, DiskInfo, DriveMediaType, SourceKind, ThemePalette};
use troy_model::{GaugeLevel, MotionPreset};
use troy_state::AppState;

use crate::theme::{gauge_color, paint_card_frame, scale_alpha, to_color32};

/// User action emitted by [`show_overview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverviewAction {
    ScanVolume {
        path: PathBuf,
        label: String,
        is_admin: bool,
        is_hdd: bool,
    },
    QuickRescan {
        path: PathBuf,
        label: String,
        is_admin: bool,
    },
    ScanFolder,
    RevealPath(PathBuf),
    UnstarFolder(PathBuf),
    DropPaths(Vec<PathBuf>),
}

pub fn show_overview(ui: &mut Ui, state: &AppState, palette: &ThemePalette) -> Vec<OverviewAction> {
    overview_with_intro(ui, state, palette, 1.)
}

pub(crate) fn overview_with_intro(
    ui: &mut Ui,
    state: &AppState,
    pal: &ThemePalette,
    intro: f32,
) -> Vec<OverviewAction> {
    let mut actions = Vec::new();
    let dropped: Vec<_> = ui.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    });
    if !dropped.is_empty() {
        actions.push(OverviewAction::DropPaths(dropped));
    }
    let dropping = ui.input(|i| !i.raw.hovered_files.is_empty());
    let mut local: Vec<_> = state
        .volumes
        .iter()
        .filter(|v| v.source_kind != SourceKind::CloudRemote)
        .collect();
    local.sort_by_key(|v| !v.is_system);
    let cloud: Vec<_> = state
        .volumes
        .iter()
        .filter(|v| v.source_kind == SourceKind::CloudRemote)
        .collect();

    let area = ui.available_rect_before_wrap();
    let w = area.width().min(1380.);
    let x = area.center().x - w * 0.5;
    let y = area.top() + 22.;
    let p = ui.painter().clone();
    let fg = to_color32(pal.text_primary);
    let muted = to_color32(pal.text_secondary);
    let accent = to_color32(pal.accent_primary);
    p.text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        "Storage overview",
        title(ui, 30.),
        fg,
    );
    let scan = Rect::from_center_size(pos2(x + w - 76., y), vec2(152., 42.));
    if button(
        ui,
        pal,
        scan,
        "+ Scan Folder…",
        Some(Icon::Folder),
        Kind::Primary,
    )
    .clicked()
    {
        actions.push(OverviewAction::ScanFolder);
    }
    let left = (w * 0.3).clamp(265., 395.);
    let top = y + 44.;
    let h = (area.bottom() - top).clamp(370., 714.);
    let drop_h = if h < 520. { 72. } else { 106. };
    let summary = Rect::from_min_size(pos2(x, top), vec2(left, h - drop_h - 16.));
    paint_card_frame(&p, summary, pal, None);
    let total = local
        .iter()
        .fold(0u64, |t, d| t.saturating_add(d.total_bytes));
    let used = local
        .iter()
        .fold(0u64, |t, d| t.saturating_add(d.used_bytes))
        .min(total);
    let ratio = if total == 0 {
        0.
    } else {
        used as f32 / total as f32
    };
    let cx = summary.center().x;
    let compact = summary.height() < 430.;
    let row = if compact { 32. } else { 41. };
    let stats_y = summary.bottom() - 3. * row - 12.;
    let cy = (stats_y + top + 36.) * 0.5;
    let center = pos2(cx, cy);
    let r = ((stats_y - top - 86.) * 0.5).min(left * 0.35).max(38.);
    let blue = Color32::from_rgb(77, 115, 255);
    let mint = if pal.is_dark {
        Color32::from_rgb(56, 232, 210)
    } else {
        Color32::from_rgb(0, 167, 170)
    };
    let track = fg.lerp_to_gamma(to_color32(pal.surface), 0.88);
    p.text(
        pos2(cx, top + 26.),
        Align2::CENTER_CENTER,
        "Local storage",
        title(ui, 17.),
        fg,
    );
    if state.clock.preset() == MotionPreset::FullMotion {
        paint_ambient_glow(&p, center, r * 1.37, scale_alpha(accent, 0.1));
    }
    let thickness = (r * 0.145).clamp(8., 19.);
    let start = -FRAC_PI_2;
    let progress = 1. - (1. - intro).powi(3);
    for i in 0..80 {
        let t = i as f32 / 80.;
        let dir = Vec2::angled(start + t * TAU);
        let a = r + thickness * 0.5 + 7.;
        let b = a + if i % 5 == 0 { 7. } else { 3. };
        let color = if t < ratio * progress {
            blue.lerp_to_gamma(mint, t)
        } else {
            muted
        };
        p.line_segment(
            [center + dir * a, center + dir * b],
            Stroke::new(1., scale_alpha(color, 0.56)),
        );
    }
    sweep(&p, center, r, start, TAU, thickness, [track, track]);
    let span = TAU * ratio * progress;
    if span > 0.001 {
        sweep(&p, center, r, start, span, thickness, [blue, mint]);
        let end = center + Vec2::angled(start + span) * r;
        if state.clock.preset() == MotionPreset::FullMotion {
            paint_ambient_glow(&p, end, thickness * 1.65, scale_alpha(mint, 0.35));
        }
        p.circle_filled(end, thickness * 0.24, Color32::WHITE);
    }
    let pct = if total > 0 {
        format!("{:.0}%", ratio * 100.)
    } else {
        "—".into()
    };
    p.text(
        center - vec2(0., r * 0.07),
        Align2::CENTER_CENTER,
        pct,
        title(ui, (r * 0.46).min(54.)),
        fg,
    );
    p.text(
        center + vec2(0., r * 0.27),
        Align2::CENTER_CENTER,
        "Used",
        FontId::proportional(if compact { 12. } else { 15. }),
        muted,
    );
    p.hline(
        summary.x_range().shrink(22.),
        stats_y,
        Stroke::new(1., to_color32(pal.divider)),
    );
    for (index, (label, value, tint)) in [
        ("Capacity", total, None),
        ("Used", used, Some(accent)),
        ("Free", total - used, Some(track)),
    ]
    .into_iter()
    .enumerate()
    {
        let sy = stats_y + row * (index as f32 + 0.60);
        if let Some(color) = tint {
            p.circle_filled(pos2(x + 27., sy), 4.5, color);
        }
        p.text(
            pos2(x + if tint.is_some() { 41. } else { 22. }, sy),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(15.),
            muted,
        );
        p.text(
            pos2(summary.right() - 22., sy),
            Align2::RIGHT_CENTER,
            format_size(value, state.size_unit),
            title(ui, 16.),
            fg,
        );
    }

    let drop = Rect::from_min_size(pos2(x, summary.bottom() + 16.), vec2(left, drop_h));
    let resp = ui
        .interact(drop, ui.make_persistent_id("folder_drop"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Choose folder"));
    let over = hover(ui, resp.id, dropping || resp.hovered() || resp.has_focus());
    p.rect(
        drop,
        12,
        scale_alpha(accent, 0.035 + over * 0.065),
        Stroke::new(1., scale_alpha(accent, 0.25 + over * 0.5)),
        StrokeKind::Inside,
    );
    icon(
        &p,
        drop.center() - vec2(0., 12. + over * 3.),
        Icon::Folder,
        accent,
    );
    p.text(
        drop.center() + vec2(0., 13.),
        Align2::CENTER_CENTER,
        if dropping {
            "Release to scan"
        } else {
            "Drop a folder here to scan"
        },
        title(ui, 14.),
        muted.lerp_to_gamma(accent, over),
    );
    if resp.clicked() {
        actions.push(OverviewAction::ScanFolder);
    }

    let list = Rect::from_min_max(
        pos2(summary.right() + 22., top),
        pos2(x + w, area.bottom().max(top + 80.)),
    );
    ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
        ui.spacing_mut().item_spacing.y = 10.;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 6.).max(1.));
                if local.is_empty() && cloud.is_empty() {
                    ui.label(
                        egui::RichText::new("No mounted drives. Choose a folder to scan.")
                            .color(muted),
                    );
                }
                let count = local.len() + cloud.len();
                let height = ((list.height() + 10.) / count.max(1) as f32 - 10.).clamp(56., 102.);
                for (i, vol) in local.iter().enumerate() {
                    let k = ((intro - i.min(7) as f32 * 0.045) / 0.68).clamp(0., 1.);
                    render_volume_card(
                        ui,
                        vol,
                        state,
                        pal,
                        height,
                        1. - (1. - k).powi(3),
                        &mut actions,
                    );
                }
                if !state.starred_folders.is_empty() {
                    ui.heading("Starred folders");
                    for path in &state.starred_folders {
                        render_starred_card(ui, path, pal, &mut actions);
                    }
                }
                if !cloud.is_empty() {
                    ui.heading("Cloud drives");
                    for vol in cloud {
                        render_volume_card(ui, vol, state, pal, height, progress, &mut actions);
                    }
                }
            });
    });
    actions
}

fn render_volume_card(
    ui: &mut Ui,
    vol: &DiskInfo,
    state: &AppState,
    pal: &ThemePalette,
    h: f32,
    progress: f32,
    actions: &mut Vec<OverviewAction>,
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter().clone();
    let accent = to_color32(pal.accent_primary);
    let fg = to_color32(pal.text_primary);
    let muted = to_color32(pal.text_secondary);
    let active = hover(ui, resp.id, resp.contains_pointer());
    let edge = to_color32(pal.specular_rim).lerp_to_gamma(scale_alpha(accent, 0.54), active);
    paint_card_frame(&p, rect, pal, Some(edge));
    p.rect_filled(rect, 12, scale_alpha(accent, active * 0.032));
    let y = rect.center().y;
    let compact = rect.width() < 700.;
    let name_x = rect.left() + if compact { 64. } else { 82. };
    let info_w = (rect.width() * 0.26).clamp(135., 250.);
    let gauge_x = name_x + info_w;
    let gauge_end = rect.right() - if compact { 141. } else { 155. };
    let gauge = Rect::from_min_size(
        pos2(gauge_x, y - 13.),
        vec2((gauge_end - gauge_x).max(1.), 7.),
    );
    let base = match vol.gauge_level() {
        GaugeLevel::Green if pal.is_dark => Color32::from_rgb(55, 218, 173),
        GaugeLevel::Red if pal.is_dark => Color32::from_rgb(255, 99, 123),
        _ => gauge_color(vol.gauge_level(), pal),
    };
    let drive_center = pos2(
        rect.left() + if compact { 33. } else { 42. },
        y - active * 2.,
    );
    drive_icon(&p, drive_center, base, pal);
    let path = vol.mount_path.to_string_lossy();
    let name = if vol.name == path || vol.name.is_empty() {
        if vol.is_removable {
            "Removable drive"
        } else {
            "Local drive"
        }
    } else {
        &vol.name
    };
    let label = if cfg!(windows) && path.ends_with('\\') {
        format!("{} ({})", name, path.trim_end_matches('\\'))
    } else {
        name.to_owned()
    };
    let name_rect = line(
        &p,
        pos2(name_x, y - 11.),
        info_w - 14.,
        &label,
        title(ui, 16.),
        fg,
    );
    let show_badge = vol.is_system && name_rect.right() + 58. < gauge_x;
    if show_badge {
        let badge = Rect::from_center_size(pos2(name_rect.right() + 31., y - 11.), vec2(49., 19.));
        p.rect_filled(badge, 5, scale_alpha(accent, 0.11));
        p.text(
            badge.center(),
            Align2::CENTER_CENTER,
            "System",
            title(ui, 11.),
            accent,
        );
    }
    let media = match vol.media_type {
        DriveMediaType::Ssd => "SSD",
        DriveMediaType::Hdd => "HDD",
        DriveMediaType::Network => "Network",
        DriveMediaType::Cloud => "Cloud",
        DriveMediaType::Unknown => "",
    };
    let mount = if cfg!(windows) && path.ends_with('\\') {
        ""
    } else {
        &path
    };
    let meta = [
        media,
        vol.filesystem.as_str(),
        if vol.is_system && !show_badge {
            "System"
        } else {
            ""
        },
        mount,
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("  ·  ");
    line(
        &p,
        pos2(name_x, y + 12.),
        info_w - 14.,
        &meta,
        FontId::proportional(13.),
        muted,
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Group,
            true,
            format!(
                "{label}, {meta}, {} free of {}",
                format_size(vol.available_bytes, state.size_unit),
                format_size(vol.total_bytes, state.size_unit)
            ),
        )
    });
    resp.on_hover_text(format!("{}   {}", vol.name, path));

    let ratio = vol.usage_ratio() as f32;
    p.rect_filled(gauge, 4, scale_alpha(fg, 0.10));
    let width = gauge.width() * ratio * progress;
    if width > 0.1 {
        let fill = Rect::from_min_size(gauge.min, vec2(width, gauge.height()));
        let from = match vol.gauge_level() {
            GaugeLevel::Green => Color32::from_rgb(15, 171, 170),
            GaugeLevel::Yellow => Color32::from_rgb(255, 194, 77),
            GaugeLevel::Orange => Color32::from_rgb(255, 177, 69),
            GaugeLevel::Red => Color32::from_rgb(255, 128, 86),
        };
        let r = (width * 0.5).min(fill.height() * 0.5);
        let mut mesh = egui::Mesh::default();
        let mid = fill.shrink2(vec2(r, 0.));
        for (point, col) in [
            (mid.left_top(), from),
            (mid.left_bottom(), from),
            (mid.right_top(), base),
            (mid.right_bottom(), base),
        ] {
            mesh.colored_vertex(point, col);
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 1, 2, 3]);
        p.add(egui::Shape::mesh(mesh));
        p.circle_filled(mid.left_center(), r, from);
        p.circle_filled(mid.right_center(), r, base);
    }
    let alt = (state.alt_purgeable_held || ui.input(|i| i.modifiers.alt))
        && vol.purgeable_bytes > 0
        && vol.total_bytes > 0;
    if alt {
        let purge =
            (gauge.width() * vol.purgeable_bytes as f32 / vol.total_bytes as f32).min(width);
        p.rect_filled(
            Rect::from_min_size(
                gauge.min + vec2(width - purge, 0.),
                vec2(purge, gauge.height()),
            ),
            4,
            accent,
        );
    }
    let pct_color = if pal.is_dark {
        base
    } else {
        base.lerp_to_gamma(fg, 0.38)
    };
    let pct = p.text(
        pos2(gauge_end, y + 11.),
        Align2::RIGHT_CENTER,
        format!("{:.1}%", ratio * 100.),
        title(ui, 13.),
        pct_color,
    );
    let k = hover(
        ui,
        ui.make_persistent_id(("gauge", &vol.id)),
        ui.rect_contains_pointer(gauge.expand(6.)),
    );
    let total = format_size(vol.total_bytes, state.size_unit);
    for (caption, opacity) in [
        (
            if alt {
                format!(
                    "{} purgeable",
                    format_size(vol.purgeable_bytes, state.size_unit)
                )
            } else {
                format!(
                    "{} free of {total}",
                    format_size(vol.available_bytes, state.size_unit)
                )
            },
            1. - k,
        ),
        (
            format!(
                "{} used of {total}",
                format_size(vol.used_bytes, state.size_unit)
            ),
            k,
        ),
    ] {
        if opacity > 0.001 {
            line(
                &p,
                pos2(gauge_x, y + 11.),
                pct.left() - gauge_x - 5.,
                &caption,
                FontId::proportional(13.),
                scale_alpha(muted, opacity),
            );
        }
    }

    {
        let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt(&vol.id).max_rect(rect));
        let scan = |is_admin| OverviewAction::ScanVolume {
            path: vol.mount_path.clone(),
            label: vol.name.clone(),
            is_admin,
            is_hdd: vol.media_type == DriveMediaType::Hdd,
        };
        let btn = Rect::from_center_size(pos2(rect.right() - 87., y), vec2(89., 36.));
        if button(ui, pal, btn, "Scan", Some(Icon::Scan), Kind::Soft).clicked() {
            actions.push(scan(false));
        }
        let more = button(
            ui,
            pal,
            Rect::from_center_size(pos2(rect.right() - 25., y), Vec2::splat(32.)),
            "v",
            Some(Icon::More),
            Kind::Quiet,
        )
        .on_hover_text("Drive options");
        egui::Popup::menu(&more).show(|ui| {
            if ui.button("Scan as Administrator").clicked() {
                actions.push(scan(true));
                ui.close();
            }
            if ui.button("Quick Rescan").clicked() {
                actions.push(OverviewAction::QuickRescan {
                    path: vol.mount_path.clone(),
                    label: vol.name.clone(),
                    is_admin: false,
                });
                ui.close();
            }
            if ui.button("Reveal in File Manager").clicked() {
                actions.push(OverviewAction::RevealPath(vol.mount_path.clone()));
                ui.close();
            }
        });
    }
}

fn drive_icon(p: &Painter, c: Pos2, led: Color32, pal: &ThemePalette) {
    let top = if pal.is_dark {
        Color32::from_rgb(111, 135, 166)
    } else {
        Color32::from_rgb(174, 193, 215)
    };
    let bottom = Color32::from_rgb(50, 65, 91);
    let face = Color32::from_rgb(34, 44, 64);
    let body = Rect::from_center_size(c + vec2(0., 7.), vec2(40., 15.));
    p.rect(body, 4, face, Stroke::new(1., top), StrokeKind::Inside);
    let mut mesh = egui::Mesh::default();
    for (x, y, col) in [
        (-19., 3., bottom),
        (19., 3., bottom),
        (14., -13., top),
        (-14., -13., top),
    ] {
        mesh.colored_vertex(c + vec2(x, y), col);
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    p.add(Shape::mesh(mesh));
    p.add(Shape::closed_line(
        [(-19., 3.), (19., 3.), (14., -13.), (-14., -13.)]
            .into_iter()
            .map(|(x, y)| c + vec2(x, y))
            .collect(),
        Stroke::new(1., top),
    ));
    for i in 0..3 {
        let x = -12. + i as f32 * 3.;
        p.line_segment([c + vec2(x, 7.), c + vec2(x, 11.)], Stroke::new(1.4, top));
    }
    let light = c + vec2(12., 9.);
    paint_ambient_glow(p, light, 6., scale_alpha(led, 0.28));
    p.circle_filled(light, 1.9, led);
}
fn render_starred_card(
    ui: &mut Ui,
    path: &std::path::Path,
    palette: &ThemePalette,
    actions: &mut Vec<OverviewAction>,
) {
    let label = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Folder")
        .to_string();

    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 70.), Sense::hover());
    let p = ui.painter();
    paint_card_frame(p, rect, palette, None);
    icon(
        p,
        rect.left_center() + vec2(32., 0.),
        Icon::Folder,
        to_color32(palette.warning),
    );
    let x = rect.left() + 62.;
    let y = rect.center().y;
    let width = rect.width() - 260.;
    line(
        p,
        pos2(x, y - 11.),
        width,
        &label,
        title(ui, 16.),
        to_color32(palette.text_primary),
    );
    line(
        p,
        pos2(x, y + 11.),
        width,
        &path.to_string_lossy(),
        FontId::proportional(13.),
        to_color32(palette.text_secondary),
    );
    resp.on_hover_text(path.to_string_lossy());
    let ui = &mut ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("star", path))
            .max_rect(rect),
    );
    let scan = Rect::from_center_size(pos2(rect.right() - 140., y), vec2(90., 36.));
    if button(ui, palette, scan, "Scan", Some(Icon::Scan), Kind::Soft).clicked() {
        actions.push(OverviewAction::ScanVolume {
            path: path.to_path_buf(),
            label,
            is_admin: false,
            is_hdd: false,
        });
    }
    let unpin = Rect::from_center_size(pos2(rect.right() - 50., y), vec2(80., 36.));
    if button(ui, palette, unpin, "Unpin", None, Kind::Quiet).clicked() {
        actions.push(OverviewAction::UnstarFolder(path.to_path_buf()));
    }
}
