//! Top toolbar (Overview, Back/Forward, pill-breadcrumbs, Rescan, toggles, Admin badge),
//! Quick Preview modal, Toast notifications, and ErrorBanner.

use std::path::PathBuf;

use egui::{Align, Context, CornerRadius, Layout, RichText, ScrollArea, Stroke, Ui, Window};
use troy_model::{format_size, MotionPreset, NodeId, SizeUnit, ThemeMode, ThemePalette};
use troy_platform::PreviewKind;
use troy_state::AppState;

use crate::theme::{scale_alpha, to_color32};
use crate::widgets::{button, line, title, Icon, Kind};
use egui::{pos2, vec2, Rect, Sense};

/// User action emitted by toolbar, Quick Preview, toast, or error banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromeAction {
    ReturnToOverview,
    GoBack,
    GoForward,
    JumpBreadcrumb(NodeId),
    RescanCurrent,
    SetTheme(ThemeMode),
    SetSizeUnit(SizeUnit),
    SetMotionPreset(MotionPreset),
    CloseQuickPreview,
    RevealPath(PathBuf),
    DismissError,
}

/// Renders the top navigation & settings toolbar.
pub fn show_toolbar(ui: &mut Ui, state: &AppState, palette: &ThemePalette) -> Vec<ChromeAction> {
    let mut actions = Vec::new();
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
    let y = bar.center().y;
    let p = ui.painter().clone();
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let mut right = bar.right();
    let mut control = |w: f32| {
        right -= w + 4.;
        Rect::from_center_size(pos2(right + w * 0.5 + 4., y), vec2(w, 34.))
    };
    let (theme, next) = match state.theme_mode {
        ThemeMode::System => ("System", ThemeMode::Dark),
        ThemeMode::Dark => ("Dark", ThemeMode::Light),
        ThemeMode::Light => ("Light", ThemeMode::System),
    };
    if button(
        ui,
        palette,
        control(94.),
        theme,
        Some(Icon::Theme),
        Kind::Quiet,
    )
    .on_hover_text("Change color theme")
    .clicked()
    {
        actions.push(ChromeAction::SetTheme(next));
    }
    let (unit, next) = match state.size_unit {
        SizeUnit::Si => ("SI", SizeUnit::Iec),
        SizeUnit::Iec => ("IEC", SizeUnit::Si),
    };
    if button(ui, palette, control(44.), unit, None, Kind::Quiet)
        .on_hover_text("Switch between decimal and binary sizes")
        .clicked()
    {
        actions.push(ChromeAction::SetSizeUnit(next));
    }
    let (motion, next) = match state.clock.preset() {
        MotionPreset::FullMotion => ("Full", MotionPreset::Eco),
        MotionPreset::Eco => ("Eco", MotionPreset::Reduced),
        MotionPreset::Reduced => ("Reduced", MotionPreset::FullMotion),
    };
    if button(
        ui,
        palette,
        control(104.),
        motion,
        Some(Icon::Motion),
        Kind::Quiet,
    )
    .on_hover_text("Motion preset")
    .clicked()
    {
        actions.push(ChromeAction::SetMotionPreset(next));
    }
    if state.tree.is_some() && state.active_scans.is_empty() {
        if button(
            ui,
            palette,
            control(100.),
            "Rescan",
            Some(Icon::Rescan),
            Kind::Soft,
        )
        .clicked()
        {
            actions.push(ChromeAction::RescanCurrent);
        }
        if palette.is_admin {
            let r = control(113.).shrink2(vec2(4., 3.));
            let a = to_color32(palette.accent_primary);
            p.rect_filled(r, 15, scale_alpha(a, 0.13));
            p.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                "Administrator",
                title(ui, 13.),
                a,
            );
        }
        let mut x = bar.left();
        let mut nav = |width: f32| {
            let r = Rect::from_center_size(pos2(x + width * 0.5, y), vec2(width, 34.));
            x += width + 4.;
            r
        };
        if button(
            ui,
            palette,
            nav(112.),
            "‹ Overview",
            Some(Icon::Left),
            Kind::Soft,
        )
        .clicked()
        {
            actions.push(ChromeAction::ReturnToOverview);
        }
        for (enabled, label, glyph, action) in [
            (
                !state.history_back.is_empty(),
                "<",
                Icon::Left,
                ChromeAction::GoBack,
            ),
            (
                !state.history_forward.is_empty(),
                ">",
                Icon::Right,
                ChromeAction::GoForward,
            ),
        ] {
            let r = nav(32.);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
            if !enabled {
                child.disable();
            }
            if button(&mut child, palette, r, label, Some(glyph), Kind::Quiet)
                .on_hover_text(if label == "<" {
                    "Go back"
                } else {
                    "Go forward"
                })
                .clicked()
            {
                actions.push(action);
            }
        }
        let crumbs = state.breadcrumbs();
        let avail_crumbs = (right - x - 12.).max(0.);
        let count = crumbs
            .len()
            .min((avail_crumbs / 110.).clamp(1., 4.) as usize);
        let width = (avail_crumbs / count.max(1) as f32).max(1.);
        for crumb in crumbs.iter().skip(crumbs.len() - count) {
            let remaining = right - x - 12.;
            if remaining < 28. {
                break;
            }
            let slot_w = width.min(remaining);
            let current = crumb.node_id == state.current_root;
            let r = Rect::from_center_size(
                pos2(x + slot_w * 0.5, y),
                vec2((slot_w - 4.).max(1.), 32.),
            );
            let resp = ui.interact(
                r,
                ui.make_persistent_id(("crumb", crumb.node_id)),
                Sense::click(),
            );
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &crumb.label));
            if resp.hovered() || resp.has_focus() {
                p.rect_filled(r, 7, scale_alpha(to_color32(palette.accent_primary), 0.10));
            }
            let shown = line(
                &p,
                pos2(x + 8., y),
                (slot_w - 30.).max(1.),
                &crumb.label,
                title(ui, 14.),
                if current { primary } else { muted },
            );
            if !current {
                crate::widgets::icon(&p, pos2(shown.right() + 12., y), Icon::Right, muted);
                if resp.clicked() {
                    actions.push(ChromeAction::JumpBreadcrumb(crumb.node_id));
                }
            }
            resp.on_hover_text(&crumb.label);
            x = shown.right() + 24.;
        }
    } else {
        let c = pos2(bar.left() + 19., y);
        crate::theme::paint_logo(&p, Rect::from_center_size(c, vec2(44., 44.)));
        p.text(
            c + vec2(30., -9.),
            egui::Align2::LEFT_CENTER,
            "QZARTEC",
            title(ui, 10.),
            muted,
        );
        p.text(
            c + vec2(30., 7.),
            egui::Align2::LEFT_CENTER,
            "Troy Disk Auditor",
            title(ui, 17.),
            primary,
        );
    }
    actions
}

/// Renders transient toast notifications and persistent error banners.
pub fn show_toast_and_error(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
) -> Vec<ChromeAction> {
    let mut actions = Vec::new();

    if let Some(err) = &state.last_error {
        let frame = egui::Frame::NONE
            .fill(scale_alpha(to_color32(palette.critical), 0.16))
            .stroke(Stroke::new(1.0, to_color32(palette.critical)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(12, 8));
        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Error: {err}"))
                        .strong()
                        .color(to_color32(palette.critical)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Dismiss").clicked() {
                        actions.push(ChromeAction::DismissError);
                    }
                });
            });
        });
        ui.add_space(6.0);
    }

    if let Some(toast) = state
        .toast
        .as_ref()
        .filter(|t| Some(&t.text) != state.last_error.as_ref())
    {
        let tint = if toast.is_error {
            palette.critical
        } else {
            palette.accent_primary
        };
        let frame = egui::Frame::NONE
            .fill(scale_alpha(to_color32(tint), 0.16))
            .stroke(Stroke::new(1.0, to_color32(tint)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(12, 6));
        frame.show(ui, |ui| {
            ui.label(RichText::new(&toast.text).small());
        });
        ui.add_space(4.0);
    }

    actions
}

/// Renders the modal Quick Preview popover when `state.preview` is present.
pub fn show_quick_preview(
    ctx: &Context,
    state: &AppState,
    palette: &ThemePalette,
) -> Vec<ChromeAction> {
    let mut actions = Vec::new();
    let Some(preview) = &state.preview else {
        return actions;
    };

    Window::new(format!("Quick Preview — {}", preview.title))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .fixed_size([460.0, 300.0])
        .frame(
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(14)),
        )
        .show(ctx, |ui| {
            ui.label(
                RichText::new(preview.path.to_string_lossy().into_owned())
                    .small()
                    .color(to_color32(palette.text_secondary)),
            );
            ui.label(
                RichText::new(format!(
                    "{} • {}",
                    format_size(preview.size_bytes, state.size_unit),
                    preview.mime_hint
                ))
                .monospace()
                .small()
                .color(to_color32(palette.text_secondary)),
            );
            ui.separator();

            ScrollArea::vertical()
                .max_height(175.0)
                .show(ui, |ui| match &preview.kind {
                    PreviewKind::TextSnippet(snippet) => {
                        ui.label(RichText::new(snippet).monospace().small());
                    }
                    PreviewKind::ImageInfo {
                        width,
                        height,
                        format,
                    } => {
                        ui.label(
                            RichText::new(format!("Image: {format} • {width} × {height} px"))
                                .monospace(),
                        );
                    }
                    PreviewKind::MetadataOnly => {
                        ui.label(
                            RichText::new("Binary / folder metadata only (no inline preview)")
                                .color(to_color32(palette.text_secondary)),
                        );
                    }
                });

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Reveal in File Manager").clicked() {
                    actions.push(ChromeAction::RevealPath(preview.path.clone()));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close (Esc)").clicked() {
                        actions.push(ChromeAction::CloseQuickPreview);
                    }
                });
            });
        });

    actions
}
