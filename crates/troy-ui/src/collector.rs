//! Bottom Collector dock: collapsed pill with spring bounce, expandable sortable/searchable
//! table with XLSX export, Backup trigger, and 5-second Orbital Fuse radial countdown timer.

use std::f32::consts::{FRAC_PI_2, TAU};

use egui::{
    Align, Align2, Color32, Context, CornerRadius, Key, Layout, Pos2, RichText, ScrollArea, Sense,
    Shape, Stroke, Ui, Vec2, Window,
};
use troy_model::{
    format_size, format_unix_timestamp, MotionPreset, NodeId, ThemePalette,
};
use troy_platform::DeleteMode;
use troy_state::{AppState, CollectorSortColumn, DELETE_COUNTDOWN_SECS};

use crate::strings::{DefaultEnglishStrings, TroyStrings};
use crate::theme::{paint_ambient_glow, scale_alpha, to_color32};
use crate::widgets::{button, icon, measure_button_width, title, Icon, Kind};

/// User action emitted by [`show_collector`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectorAction {
    ToggleExpanded,
    Unstage(NodeId),
    QuickPreview(NodeId),
    Clear,
    StartDelete,
    CancelDelete,
    SetSearchQuery(String),
    ToggleSort(CollectorSortColumn),
    ExportXlsx,
    OpenBackupDialog,
}

/// Outcome of rendering the delete confirmation modal dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteConfirmOutcome {
    KeepOpen,
    Cancelled,
    Confirmed,
}

/// Renders the modal confirmation dialog shown before deleting staged Collector items.
pub fn show_delete_confirm_dialog(
    ctx: &Context,
    state: &AppState,
    delete_mode: DeleteMode,
    palette: &ThemePalette,
) -> DeleteConfirmOutcome {
    show_delete_confirm_dialog_with_strings(ctx, state, delete_mode, palette, &DefaultEnglishStrings)
}

/// Renders the delete confirmation modal dialog using localized [`TroyStrings`].
pub fn show_delete_confirm_dialog_with_strings(
    ctx: &Context,
    state: &AppState,
    delete_mode: DeleteMode,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> DeleteConfirmOutcome {
    if state.collector.is_empty() {
        return DeleteConfirmOutcome::Cancelled;
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        return DeleteConfirmOutcome::Cancelled;
    }

    let mut outcome = DeleteConfirmOutcome::KeepOpen;
    let summary = state.collector.summary();
    let total_size = format_size(summary.total_allocated_bytes, state.size_unit);
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let critical = to_color32(palette.critical);

    let vp = ctx.input(|i| i.viewport_rect());
    let max_w = 460.0_f32.min((vp.width() - 24.0).max(280.0));
    let max_h = (vp.height() - 24.0).max(200.0);

    Window::new(strings.confirm_deletion_title().as_ref())
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_size([max_w, 290.0_f32.min(max_h)])
        .max_width(max_w)
        .max_height(max_h)
        .frame(
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, critical))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            ScrollArea::vertical()
                .id_salt("delete_confirm_body_scroll")
                .max_height((max_h - 104.0).max(80.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
            let prompt = match delete_mode {
                DeleteMode::Permanent => strings.confirm_delete_permanent_prompt(),
                DeleteMode::SystemTrash => strings.confirm_delete_trash_prompt(),
            };
            ui.label(RichText::new(prompt.as_ref()).strong().color(primary));
            ui.add_space(8.0);

            egui::Frame::NONE
                .fill(scale_alpha(critical, 0.08))
                .stroke(Stroke::new(1.0, scale_alpha(critical, 0.3)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(strings.item_count_summary(summary.item_count, &total_size))
                            .strong()
                            .color(primary),
                    );
                    ui.add_space(4.0);
                    let entries = state.collector.entries();
                    ScrollArea::vertical()
                        .id_salt("delete_confirm_paths")
                        .max_height(110.0)
                        .show_rows(ui, 20.0, entries.len(), |ui, row_range| {
                            for entry in &entries[row_range] {
                                let path_str = entry.path.to_string_lossy();
                                ui.horizontal(|ui| {
                                    let path_w = (ui.available_width() - 84.0).max(120.0);
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(path_w, 18.0),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.set_max_width(path_w);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(path_str.as_ref())
                                                        .small()
                                                        .color(muted),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(path_str.as_ref());
                                        },
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format_size(
                                                entry.allocated_bytes,
                                                state.size_unit,
                                            ))
                                            .small()
                                            .monospace()
                                            .color(primary),
                                        );
                                    });
                                });
                            }
                        });
                });

            ui.add_space(8.0);
            let note = match delete_mode {
                DeleteMode::Permanent => (strings.confirm_delete_permanent_note(), critical),
                DeleteMode::SystemTrash => (strings.confirm_delete_trash_note(), muted),
            };
            ui.label(RichText::new(note.0.as_ref()).small().color(note.1));
                });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(strings.cancel_button().as_ref())
                            .min_size(Vec2::new(92.0, 32.0)),
                    )
                    .clicked()
                {
                    outcome = DeleteConfirmOutcome::Cancelled;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let confirm_btn = egui::Button::new(
                        RichText::new(strings.confirm_delete_button().as_ref())
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(critical)
                    .min_size(Vec2::new(136.0, 32.0));
                    if ui.add(confirm_btn).clicked() {
                        outcome = DeleteConfirmOutcome::Confirmed;
                    }
                });
            });
        });

    outcome
}

/// Renders the bottom Collector dock.
pub fn show_collector(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
) -> Vec<CollectorAction> {
    show_collector_with_strings(ui, state, palette, &DefaultEnglishStrings)
}

/// Renders the bottom Collector dock using localized [`TroyStrings`].
pub fn show_collector_with_strings(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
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
            render_orbital_fuse_bar(ui, state, palette, strings, &mut actions);
            return;
        }

        // Expanded sortable & searchable table drawer
        if state.collector.is_expanded() && !state.collector.is_empty() {
            render_expanded_table(ui, state, palette, strings, &mut actions);
            ui.separator();
        }

        // Compact pill row (with spring bounce indicator):
        // Lay out right-aligned action buttons first so long localized hints on the left
        // truncate cleanly and never clip or squash Backup / Delete / Expand buttons.
        let scale = state.clock.motion.pill_scale();
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width().max(1.0), 36.0),
            Layout::right_to_left(Align::Center),
            |ui| {
            let accent = crate::theme::staged_color(palette);
            let primary_accent = to_color32(palette.accent_primary);
            let muted = to_color32(palette.text_secondary);
            let empty = state.collector.is_empty();
            let has_items = !empty;

            // Rightmost: Delete
            if ui
                .add_enabled(
                    has_items,
                    egui::Button::new(
                        RichText::new(strings.delete_button().as_ref()).color(if has_items {
                            to_color32(palette.critical)
                        } else {
                            muted
                        }),
                    )
                    .min_size(Vec2::new(84., 34.))
                    .fill(scale_alpha(
                        to_color32(if has_items {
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

            // Immediately before Delete: Backup
            if ui
                .add_enabled(
                    has_items,
                    egui::Button::new(
                        RichText::new(strings.backup_button().as_ref()).color(if has_items {
                            primary_accent
                        } else {
                            muted
                        }),
                    )
                    .min_size(Vec2::new(84., 34.))
                    .fill(scale_alpha(
                        if has_items { primary_accent } else { muted },
                        0.14,
                    )),
                )
                .on_hover_text(strings.backup_tooltip().as_ref())
                .clicked()
            {
                actions.push(CollectorAction::OpenBackupDialog);
            }

            if has_items {
                let expanded = state.collector.is_expanded();
                let (label, arrow) = if expanded {
                    (strings.hide_button(), Icon::Down)
                } else {
                    (strings.expand_button(), Icon::Up)
                };
                let expand_w = measure_button_width(ui, &label, true, 34.0, 88.0);
                let (btn_rect, _) = ui.allocate_exact_size(Vec2::new(expand_w, 34.), Sense::hover());
                if button(ui, palette, btn_rect, &label, Some(arrow), Kind::Quiet).clicked() {
                    actions.push(CollectorAction::ToggleExpanded);
                }
            }

            let left_w = ui.available_width().max(40.0);
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, 36.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_max_width(left_w);
                    let (tray, _) = ui.allocate_exact_size(Vec2::splat(36.), Sense::hover());
                    ui.painter()
                        .circle_filled(tray.center(), 17. * scale, scale_alpha(accent, 0.12));
                    icon(
                        ui.painter(),
                        tray.center(),
                        Icon::Tray,
                        if empty { muted } else { accent },
                    );
                    ui.label(
                        RichText::new(strings.collector_title().as_ref()).font(title(ui, 16.)),
                    );
                    if let Some(reason) = state.collector.last_rejected_reason() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(reason.description())
                                    .small()
                                    .color(to_color32(palette.critical)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(reason.description());
                    } else if empty {
                        let hint = strings.collector_empty_hint();
                        ui.add(
                            egui::Label::new(RichText::new(hint.as_ref()).color(muted)).truncate(),
                        )
                        .on_hover_text(hint.as_ref());
                    } else {
                        let total = format_size(summary.total_allocated_bytes, state.size_unit);
                        let summary_text = strings.item_count_summary(summary.item_count, &total);
                        ui.add(
                            egui::Label::new(RichText::new(&summary_text).color(accent)).truncate(),
                        )
                        .on_hover_text(&summary_text);
                    }
                },
            );
        });
    });

    actions
}

fn table_cell(
    ui: &mut Ui,
    width: f32,
    height: f32,
    layout: Layout,
    add_contents: impl FnOnce(&mut Ui),
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(layout),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    add_contents(&mut child);
}

fn sort_header_button(
    ui: &mut Ui,
    label: &str,
    active: bool,
    ascending: bool,
    right_aligned: bool,
    primary: Color32,
    accent: Color32,
) -> bool {
    let color = if active { accent } else { primary };
    let mut clicked = false;
    let layout = if right_aligned {
        Layout::right_to_left(Align::Center)
    } else {
        Layout::left_to_right(Align::Center)
    };
    ui.with_layout(layout, |ui| {
        if right_aligned && active {
            let (arrow_rect, _) = ui.allocate_exact_size(Vec2::new(12.0, 14.0), Sense::hover());
            icon(
                ui.painter(),
                arrow_rect.center(),
                if ascending { Icon::Up } else { Icon::Down },
                accent,
            );
        }
        if ui
            .add(
                egui::Button::new(RichText::new(label).small().strong().color(color))
                    .frame(false),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            clicked = true;
        }
        if !right_aligned && active {
            let (arrow_rect, _) = ui.allocate_exact_size(Vec2::new(12.0, 14.0), Sense::hover());
            icon(
                ui.painter(),
                arrow_rect.center(),
                if ascending { Icon::Up } else { Icon::Down },
                accent,
            );
        }
    });
    clicked
}

fn render_expanded_table(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
    actions: &mut Vec<CollectorAction>,
) {
    let summary = state.collector.summary();
    let muted = to_color32(palette.text_secondary);
    let primary = to_color32(palette.text_primary);
    let accent = to_color32(palette.accent_primary);

    // Top controls row: title, search box, Export XLSX, Clear, Collapse.
    // Wraps search onto a second row on narrow / high-DPI viewports so buttons never collide.
    let header_title = format!(
        "{} — {}",
        strings.collector_title(),
        strings.item_count_summary(
            summary.item_count,
            &format_size(summary.total_allocated_bytes, state.size_unit)
        )
    );
    let avail_header_w = ui.available_width().max(120.0);
    let collapse_label = strings.collapse_button();
    let collapse_w = measure_button_width(ui, &collapse_label, true, 26.0, 88.0);
    let btn_font = egui::TextStyle::Button.resolve(ui.style());
    let small_font = egui::TextStyle::Small.resolve(ui.style());
    let clear_w = ui
        .painter()
        .layout_no_wrap(strings.clear_button().into_owned(), btn_font.clone(), primary)
        .size()
        .x
        + 24.0;
    let export_w = ui
        .painter()
        .layout_no_wrap(strings.export_xlsx_button().into_owned(), small_font, accent)
        .size()
        .x
        + 28.0;
    let title_w = ui
        .painter()
        .layout_no_wrap(
            header_title.clone(),
            egui::TextStyle::Body.resolve(ui.style()),
            primary,
        )
        .size()
        .x;
    let right_btns_w = collapse_w + clear_w + export_w + 24.0;
    let single_row_header = avail_header_w >= title_w.min(260.0) + 170.0 + right_btns_w + 24.0;

    let render_search_box = |ui: &mut Ui, desired_w: f32, actions: &mut Vec<CollectorAction>| {
        let mut query = state.collector.search_query.clone();
        let search_resp = ui.add_sized(
            [desired_w.max(90.0), 24.0],
            egui::TextEdit::singleline(&mut query).hint_text(strings.search_hint().as_ref()),
        );
        if search_resp.changed() {
            actions.push(CollectorAction::SetSearchQuery(query));
        }
        if !state.collector.search_query.is_empty() && ui.small_button("×").clicked() {
            actions.push(CollectorAction::SetSearchQuery(String::new()));
        }
    };

    ui.allocate_ui_with_layout(
        Vec2::new(avail_header_w, 28.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            let (collapse_rect, _) =
                ui.allocate_exact_size(Vec2::new(collapse_w, 26.0), Sense::hover());
            if button(
                ui,
                palette,
                collapse_rect,
                &collapse_label,
                Some(Icon::Down),
                Kind::Quiet,
            )
            .clicked()
            {
                actions.push(CollectorAction::ToggleExpanded);
            }
            if ui.small_button(strings.clear_button().as_ref()).clicked() {
                actions.push(CollectorAction::Clear);
            }
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(strings.export_xlsx_button().as_ref())
                            .small()
                            .color(accent),
                    )
                    .fill(scale_alpha(accent, 0.12)),
                )
                .on_hover_text(strings.export_xlsx_tooltip().as_ref())
                .clicked()
            {
                actions.push(CollectorAction::ExportXlsx);
            }

            let left_w = ui.available_width().max(40.0);
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, 26.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_max_width(left_w);
                    if single_row_header {
                        let max_title = (left_w - 196.0).max(80.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(title_w.min(max_title) + 8.0, 24.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(RichText::new(&header_title).strong())
                                        .truncate(),
                                );
                            },
                        );
                        ui.add_space(6.0);
                        let sw = (ui.available_width()
                            - if state.collector.search_query.is_empty() {
                                4.0
                            } else {
                                30.0
                            })
                        .clamp(120.0, 210.0);
                        render_search_box(ui, sw, actions);
                    } else {
                        ui.add(
                            egui::Label::new(RichText::new(&header_title).strong()).truncate(),
                        );
                    }
                },
            );
        },
    );

    if !single_row_header {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let sw = (ui.available_width()
                - if state.collector.search_query.is_empty() {
                    4.0
                } else {
                    30.0
                })
            .max(100.0);
            render_search_box(ui, sw, actions);
        });
    }

    ui.add_space(6.0);
    let rows = state.collector.filtered_sorted_entries();
    let row_pad_x = 8.0;
    let col_gap = 12.0;
    let scrollbar_reserve = 14.0;
    let created_w = 152.0;
    let modified_w = 152.0;
    let size_w = 88.0;
    let preview_w = ui
        .painter()
        .layout_no_wrap(
            strings.preview_button().into_owned(),
            btn_font,
            primary,
        )
        .size()
        .x;
    let act_w = (preview_w + 52.0).ceil().max(104.0);
    let avail_content_w = (ui.available_width() - row_pad_x * 2.0 - scrollbar_reserve).max(220.0);
    let min_path_w = 140.0;
    let show_created =
        avail_content_w >= min_path_w + created_w + modified_w + size_w + act_w + col_gap * 4.0;
    let show_modified =
        avail_content_w >= min_path_w + modified_w + size_w + act_w + col_gap * 3.0;
    let mut fixed_w = size_w + act_w + col_gap * 2.0;
    if show_created {
        fixed_w += created_w + col_gap;
    }
    if show_modified {
        fixed_w += modified_w + col_gap;
    }
    let path_w = (avail_content_w - fixed_w).max(80.0);
    let content_w = path_w + fixed_w;

    // Sortable table header (exact same column geometry as every row below).
    let sort_col = state.collector.sort_column;
    let sort_asc = state.collector.sort_ascending;

    egui::Frame::NONE
        .fill(scale_alpha(primary, 0.05))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(row_pad_x as i8, 4))
        .show(ui, |ui| {
            ui.set_width((ui.available_width()).max(content_w));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = col_gap;
                table_cell(ui, path_w, 22.0, Layout::left_to_right(Align::Center), |ui| {
                    if sort_header_button(
                        ui,
                        strings.col_full_path().as_ref(),
                        sort_col == CollectorSortColumn::FullPath,
                        sort_asc,
                        false,
                        primary,
                        accent,
                    ) {
                        actions.push(CollectorAction::ToggleSort(CollectorSortColumn::FullPath));
                    }
                });
                if show_created {
                    table_cell(
                        ui,
                        created_w,
                        22.0,
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            if sort_header_button(
                                ui,
                                strings.col_created().as_ref(),
                                sort_col == CollectorSortColumn::Created,
                                sort_asc,
                                false,
                                primary,
                                accent,
                            ) {
                                actions
                                    .push(CollectorAction::ToggleSort(CollectorSortColumn::Created));
                            }
                        },
                    );
                }
                if show_modified {
                    table_cell(
                        ui,
                        modified_w,
                        22.0,
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            if sort_header_button(
                                ui,
                                strings.col_modified().as_ref(),
                                sort_col == CollectorSortColumn::Modified,
                                sort_asc,
                                false,
                                primary,
                                accent,
                            ) {
                                actions.push(CollectorAction::ToggleSort(
                                    CollectorSortColumn::Modified,
                                ));
                            }
                        },
                    );
                }
                table_cell(
                    ui,
                    size_w,
                    22.0,
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if sort_header_button(
                            ui,
                            strings.col_size().as_ref(),
                            sort_col == CollectorSortColumn::Size,
                            sort_asc,
                            true,
                            primary,
                            accent,
                        ) {
                            actions.push(CollectorAction::ToggleSort(CollectorSortColumn::Size));
                        }
                    },
                );
                table_cell(
                    ui,
                    act_w,
                    22.0,
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new(strings.col_actions().as_ref())
                                .small()
                                .strong()
                                .color(muted),
                        );
                    },
                );
            });
        });

    if rows.is_empty() {
        ui.add_space(8.0);
        ui.label(
            RichText::new(strings.no_search_matches().as_ref())
                .small()
                .color(muted),
        );
        return;
    }

    ScrollArea::vertical()
        .id_salt("collector_table_scroll")
        .max_height(210.0)
        .auto_shrink([false, true])
        .show_rows(ui, 28.0, rows.len(), |ui, row_range| {
            for idx in row_range {
                let entry = rows[idx];
                let row_bg = if idx % 2 == 1 {
                    scale_alpha(primary, 0.025)
                } else {
                    egui::Color32::TRANSPARENT
                };
                egui::Frame::NONE
                    .fill(row_bg)
                    .inner_margin(egui::Margin::symmetric(row_pad_x as i8, 2))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = col_gap;
                            let full_path = entry.path.to_string_lossy();
                            table_cell(
                                ui,
                                path_w,
                                24.0,
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(full_path.as_ref()).small(),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(full_path.as_ref());
                                },
                            );
                            if show_created {
                                table_cell(
                                    ui,
                                    created_w,
                                    24.0,
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format_unix_timestamp(
                                                    entry.created_unix_secs,
                                                ))
                                                .small()
                                                .monospace()
                                                .color(muted),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                            }
                            if show_modified {
                                table_cell(
                                    ui,
                                    modified_w,
                                    24.0,
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format_unix_timestamp(
                                                    entry.modified_unix_secs,
                                                ))
                                                .small()
                                                .monospace()
                                                .color(muted),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                            }
                            table_cell(
                                ui,
                                size_w,
                                24.0,
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(format_size(
                                            entry.allocated_bytes,
                                            state.size_unit,
                                        ))
                                        .small()
                                        .monospace()
                                        .color(primary),
                                    );
                                },
                            );
                            table_cell(
                                ui,
                                act_w,
                                24.0,
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    if let Some(node_id) = entry.node_id {
                                        if ui.small_button("×").clicked() {
                                            actions.push(CollectorAction::Unstage(node_id));
                                        }
                                        if ui.small_button(strings.preview_button().as_ref()).clicked() {
                                            actions.push(CollectorAction::QuickPreview(node_id));
                                        }
                                    }
                                },
                            );
                        });
                    });
            }
        });
}

fn render_orbital_fuse_bar(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
    actions: &mut Vec<CollectorAction>,
) {
    let rem = state.collector.countdown_remaining_sec().unwrap_or(0.0);
    let progress = state.collector.countdown_progress();
    let total = state.collector.summary().total_allocated_bytes;
    let elapsed = (DELETE_COUNTDOWN_SECS - rem).max(0.0);
    let pulse = if state.clock.preset() == MotionPreset::Reduced {
        0.0
    } else {
        // Smooth dock-style magnification wave (1.0x <-> 2.0x).
        0.5 - 0.5 * (elapsed * TAU * 0.65).cos()
    };
    let scale = 1.0 + pulse;

    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
        paint_orbital_fuse(ui.painter(), rect.center(), 11.5, progress, palette);

        ui.vertical(|ui| {
            ui.label(
                RichText::new(strings.deleting_in_secs(rem))
                    .monospace()
                    .strong()
                    .color(to_color32(palette.warning)),
            );
            ui.label(
                RichText::new(
                    strings.deleting_permanent_hint(&format_size(total, state.size_unit)),
                )
                .small()
                .color(to_color32(palette.text_secondary)),
            );
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = strings.cancel_countdown_label(rem);
            let label_w = ui
                .painter()
                .layout_no_wrap(label.clone(), egui::FontId::proportional(14.0), Color32::WHITE)
                .size()
                .x;
            let base_size = Vec2::new((label_w + 34.0).ceil().max(136.0), 34.0);
            let (slot, _) = ui.allocate_exact_size(base_size, Sense::hover());
            let scaled_size = base_size * scale;
            // Expand upward & leftward from the bottom-right corner like a dock icon
            // so the button never clips below the bottom panel or off the right edge.
            let btn_rect = egui::Rect::from_min_size(
                Pos2::new(slot.right() - scaled_size.x, slot.bottom() - scaled_size.y),
                scaled_size,
            );
            let critical = to_color32(palette.critical);
            egui::Area::new(ui.scope_id().with("cancel_delete_pulse_btn"))
                .order(egui::Order::Foreground)
                .fixed_pos(btn_rect.min)
                .show(ui.ctx(), |ui| {
                    let (r, resp) = ui.allocate_exact_size(btn_rect.size(), Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, &label)
                    });
                    let p = ui.painter();
                    if pulse > 0.05 {
                        paint_ambient_glow(
                            p,
                            r.center(),
                            r.width().max(r.height()) * 0.65,
                            scale_alpha(critical, 0.28 * pulse),
                        );
                    }
                    let fill = if resp.hovered() {
                        critical.lerp_to_gamma(Color32::WHITE, 0.14)
                    } else {
                        critical
                    };
                    p.rect(
                        r,
                        CornerRadius::same((10.0 * scale).round().min(20.0) as u8),
                        fill,
                        Stroke::new(
                            1.5,
                            scale_alpha(Color32::WHITE, 0.28 + 0.42 * pulse),
                        ),
                        egui::StrokeKind::Inside,
                    );
                    p.text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        &label,
                        egui::FontId::proportional(14.0 * (1.0 + 0.55 * pulse)),
                        Color32::WHITE,
                    );
                    if resp.clicked() {
                        actions.push(CollectorAction::CancelDelete);
                    }
                });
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
