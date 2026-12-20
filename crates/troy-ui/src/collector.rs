//! Bottom Collector dock: collapsed pill with spring bounce, expandable item list,
//! and 5-second Orbital Fuse radial countdown timer.

use std::f32::consts::{FRAC_PI_2, TAU};

use egui::{Align, CornerRadius, Layout, Pos2, ScrollArea, Sense, Shape, Stroke, Ui, Vec2};
use troy_model::{format_size, NodeId, ThemePalette};
use troy_state::AppState;

use crate::theme::{scale_alpha, to_color32};
use crate::widgets::{icon, title, Icon};

/// User action emitted by [`show_collector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectorAction {
    ToggleExpanded,
    Unstage(NodeId),
    QuickPreview(NodeId),
    Clear,
    StartDelete,
    CancelDelete,
}

/// Renders the bottom Collector dock.
pub fn show_collector(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
) -> Vec<CollectorAction> {
    let mut actions = Vec::new();
    let summary = state.collector.summary();
    let rejected = state.collector.last_rejected_reason().is_some();

    let border_color = if rejected {
        to_color32(palette.critical)
    } else if state.collector.is_countdown_active() {
        to_color32(palette.warning)
    } else {
        to_color32(palette.specular_rim)
    };

    let frame = egui::Frame::NONE
        .fill(to_color32(palette.surface))
        .stroke(Stroke::new(
            if rejected || state.collector.is_countdown_active() {
                1.5
            } else {
                0.0
            },
            border_color,
        ))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(6, 6));

    frame.show(ui, |ui| {
        if state.collector.is_countdown_active() {
            render_orbital_fuse_bar(ui, state, palette, &mut actions);
            return;
        }

        // Expanded list drawer
        if state.collector.is_expanded() && !state.collector.is_empty() {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Collector — {} item(s) • {}",
                        summary.item_count,
                        format_size(summary.total_allocated_bytes, state.size_unit)
                    ))
                    .strong(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Clear").clicked() {
                        actions.push(CollectorAction::Clear);
                    }
                    if ui.small_button("v Collapse").clicked() {
                        actions.push(CollectorAction::ToggleExpanded);
                    }
                });
            });
            ui.separator();

            ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                for entry in state.collector.entries() {
                    ui.horizontal(|ui| {
                        let label = egui::Label::new(
                            egui::RichText::new(entry.path.to_string_lossy()).size(14.),
                        )
                        .truncate();
                        ui.add_sized([(ui.available_width() - 255.).max(1.), 28.], label)
                            .on_hover_text(entry.path.to_string_lossy());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(node_id) = entry.node_id {
                                if ui.small_button("×").clicked() {
                                    actions.push(CollectorAction::Unstage(node_id));
                                }
                                if ui.small_button("Preview").clicked() {
                                    actions.push(CollectorAction::QuickPreview(node_id));
                                }
                            }
                            ui.label(
                                egui::RichText::new(format_size(
                                    entry.allocated_bytes,
                                    state.size_unit,
                                ))
                                .monospace()
                                .small()
                                .color(to_color32(palette.text_secondary)),
                            );
                        });
                    });
                }
            });
            ui.separator();
        }

        // Compact pill row (with spring bounce indicator)
        let scale = state.clock.motion.pill_scale();
        ui.horizontal(|ui| {
            let accent = crate::theme::staged_color(palette);
            let muted = to_color32(palette.text_secondary);
            let empty = state.collector.is_empty();
            let (tray, _) = ui.allocate_exact_size(Vec2::splat(36.), Sense::hover());
            ui.painter()
                .circle_filled(tray.center(), 17. * scale, scale_alpha(accent, 0.12));
            icon(
                ui.painter(),
                tray.center(),
                Icon::Tray,
                if empty { muted } else { accent },
            );
            ui.label(egui::RichText::new("Collector").font(title(ui, 16.)));
            if empty {
                ui.label(
                    egui::RichText::new(
                        "Mark for deletion  ·  Ctrl + click to toggle  ·  Shift + click for range  ·  Drag to select",
                    )
                    .color(muted),
                );
            } else {
                let count = summary.item_count;
                let total = format_size(summary.total_allocated_bytes, state.size_unit);
                let label = if count == 1 { "item" } else { "items" };
                ui.label(egui::RichText::new(format!("{count} {label}  ·  {total}")).color(accent));
            }
            if let Some(reason) = state.collector.last_rejected_reason() {
                ui.label(
                    egui::RichText::new(reason.description())
                        .small()
                        .color(to_color32(palette.critical)),
                );
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can_delete = !state.collector.is_empty();
                if ui
                    .add_enabled(
                        can_delete,
                        egui::Button::new(egui::RichText::new("Delete").color(if can_delete {
                            to_color32(palette.critical)
                        } else {
                            muted
                        }))
                        .min_size(Vec2::new(92., 34.))
                        .fill(scale_alpha(
                            to_color32(if can_delete {
                                palette.critical
                            } else {
                                palette.text_secondary
                            }),
                            0.12,
                        )),
                    )
                    .clicked()
                {
                    actions.push(CollectorAction::StartDelete);
                }
                if !state.collector.is_empty() {
                    let toggle_label = if state.collector.is_expanded() {
                        "v Hide"
                    } else {
                        "^ Expand"
                    };
                    if ui.button(toggle_label).clicked() {
                        actions.push(CollectorAction::ToggleExpanded);
                    }
                }
            });
        });
    });

    actions
}

fn render_orbital_fuse_bar(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    actions: &mut Vec<CollectorAction>,
) {
    let rem = state.collector.countdown_remaining_sec().unwrap_or(0.0);
    let progress = state.collector.countdown_progress();
    let total = state.collector.summary().total_allocated_bytes;

    ui.horizontal(|ui| {
        // Radial Orbital Fuse gauge
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
        paint_orbital_fuse(ui.painter(), rect.center(), 11.5, progress, palette);

        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new(format!("Deleting in {rem:.1}s…"))
                    .monospace()
                    .strong()
                    .color(to_color32(palette.warning)),
            );
            ui.label(
                egui::RichText::new(format!(
                    "{} will be permanently deleted",
                    format_size(total, state.size_unit)
                ))
                .small()
                .color(to_color32(palette.text_secondary)),
            );
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let cancel_btn = egui::Button::new(
                egui::RichText::new("Cancel (Esc)")
                    .strong()
                    .color(egui::Color32::WHITE),
            )
            .fill(to_color32(palette.critical));
            if ui.add(cancel_btn).clicked() {
                actions.push(CollectorAction::CancelDelete);
            }
        });
    });
}

fn paint_orbital_fuse(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    progress: f32,
    palette: &ThemePalette,
) {
    painter.circle_stroke(
        center,
        radius,
        Stroke::new(2.5, to_color32(palette.divider)),
    );
    let remaining_frac = (1.0 - progress).clamp(0.0, 1.0);
    if remaining_frac > 0.01 {
        let start = -FRAC_PI_2;
        let span = remaining_frac * TAU;
        const SEGS: usize = 24;
        let mut pts = Vec::with_capacity(SEGS + 1);
        for i in 0..=SEGS {
            let a = start + (i as f32 / SEGS as f32) * span;
            let (s, c) = a.sin_cos();
            pts.push(Pos2::new(center.x + radius * c, center.y + radius * s));
        }
        painter.add(Shape::line(
            pts,
            Stroke::new(2.8, to_color32(palette.warning)),
        ));
    }
}
