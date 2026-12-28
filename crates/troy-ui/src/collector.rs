use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::path::{Path, PathBuf};

use egui::{
    pos2, Align, Align2, Color32, Context, CornerRadius, Key, Layout, Pos2, Rect, RichText,
    ScrollArea, Sense, Shape, Stroke, Ui, Vec2, Window,
};
use troy_model::{
    format_size, format_unix_timestamp, redact_secrets, CollectorEntry, MotionPreset, NodeId,
    ThemePalette,
};
use troy_platform::DeleteMode;
use troy_state::{AppState, CollectorSortColumn, FailedEntryReason, DELETE_COUNTDOWN_SECS};

use crate::host::mask_path_for_streamer;
use crate::strings::{DefaultEnglishStrings, TroyStrings};
use crate::theme::{paint_ambient_glow, scale_alpha, to_color32};
use crate::widgets::{button, icon, measure_button_width, title, Icon, Kind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectorAction {
    ToggleExpanded,
    Unstage(NodeId),
    UnstagePath(PathBuf),
    RetryFailedItems,
    QuickPreview(NodeId),
    Clear,
    StartDelete,
    CancelDelete,
    SetSearchQuery(String),
    ToggleSort(CollectorSortColumn),
    ExportXlsx,
    OpenBackupDialog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectorOptions {
    pub streamer_mode: bool,
    pub delete_mode: DeleteMode,
}

impl Default for CollectorOptions {
    fn default() -> Self {
        Self {
            streamer_mode: false,
            delete_mode: DeleteMode::Permanent,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteConfirmOutcome {
    KeepOpen,
    Cancelled,
    Confirmed,
}

fn display_path_for_collector(
    path: &Path,
    streamer_mode: bool,
    strings: &dyn TroyStrings,
) -> String {
    let raw = path.to_string_lossy();
    if streamer_mode {
        mask_path_for_streamer(&raw, strings.streamer_hidden_label().as_ref())
    } else {
        raw.into_owned()
    }
}

fn sanitize_failure_message(
    entry_path: &Path,
    message: &str,
    streamer_mode: bool,
    strings: &dyn TroyStrings,
) -> String {
    let redacted = redact_secrets(message);
    if !streamer_mode {
        return redacted;
    }
    let raw_path = entry_path.to_string_lossy();
    let masked = mask_path_for_streamer(&raw_path, strings.streamer_hidden_label().as_ref());
    if !raw_path.is_empty() && redacted.contains(raw_path.as_ref()) {
        redacted.replace(raw_path.as_ref(), &masked)
    } else {
        redacted
    }
}

fn format_failure_hover_details(
    entry_path: &Path,
    reason: &FailedEntryReason,
    streamer_mode: bool,
    strings: &dyn TroyStrings,
) -> String {
    let message = sanitize_failure_message(entry_path, &reason.message, streamer_mode, strings);
    let mut detail_lines = Vec::new();
    if let Some(rich) = &reason.rich_error {
        let safe = rich.redacted(streamer_mode);
        if !safe.technical_detail.trim().is_empty() {
            detail_lines.push(sanitize_failure_message(
                entry_path,
                &safe.technical_detail,
                streamer_mode,
                strings,
            ));
        }
        if let Some(last_cause) = safe.cause_chain.last() {
            if !last_cause.summary.trim().is_empty() {
                detail_lines.push(sanitize_failure_message(
                    entry_path,
                    &last_cause.summary,
                    streamer_mode,
                    strings,
                ));
            }
        }
        detail_lines.push(strings.cl_failure_badge_copy_hint().into_owned());
    }
    strings.cl_failure_badge_tooltip(&message, &detail_lines.join("\n"))
}

fn format_entry_failure_report(
    entry_path: &Path,
    reason: &FailedEntryReason,
    streamer_mode: bool,
    strings: &dyn TroyStrings,
) -> String {
    if let Some(rich) = &reason.rich_error {
        let report = if streamer_mode {
            let hidden = strings.streamer_hidden_label();
            let mut masked = rich.clone();
            if let Some(path) = masked.affected_path_or_uri.take() {
                masked.affected_path_or_uri = Some(PathBuf::from(mask_path_for_streamer(
                    &path.to_string_lossy(),
                    hidden.as_ref(),
                )));
            }
            if let Some(path) = masked.secondary_path_or_uri.take() {
                masked.secondary_path_or_uri = Some(PathBuf::from(mask_path_for_streamer(
                    &path.to_string_lossy(),
                    hidden.as_ref(),
                )));
            }
            masked.format_text_report(true)
        } else {
            rich.format_text_report(false)
        };
        return sanitize_failure_message(entry_path, &report, streamer_mode, strings);
    }
    let shown_path = display_path_for_collector(entry_path, streamer_mode, strings);
    let msg = sanitize_failure_message(entry_path, &reason.message, streamer_mode, strings);
    format!("{shown_path}: {msg}")
}

fn format_all_failures_report(
    state: &AppState,
    streamer_mode: bool,
    strings: &dyn TroyStrings,
) -> Option<String> {
    let mut sections = Vec::new();
    for entry in state.collector.entries() {
        if let Some(reason) = state.collector.entry_failure_reason(&entry.path) {
            sections.push(format_entry_failure_report(
                &entry.path,
                reason,
                streamer_mode,
                strings,
            ));
        }
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n---\n\n"))
    }
}

fn duplicate_basename_collisions(entries: &[CollectorEntry]) -> (usize, Vec<String>) {
    let mut groups: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();
    for entry in entries {
        let name = entry
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(entry.name.as_str());
        if name.is_empty() {
            continue;
        }
        let key = if cfg!(windows) {
            name.to_lowercase()
        } else {
            name.to_string()
        };
        let parent_key = entry
            .path
            .parent()
            .map(|p| {
                let raw = p.to_string_lossy();
                if cfg!(windows) {
                    raw.to_lowercase()
                } else {
                    raw.into_owned()
                }
            })
            .unwrap_or_default();
        let slot = groups
            .entry(key)
            .or_insert_with(|| (name.to_string(), BTreeSet::new()));
        slot.1.insert(parent_key);
    }
    let mut colliding = Vec::new();
    for (_, (display_name, parents)) in groups {
        if parents.len() > 1 {
            colliding.push(display_name);
        }
    }
    let count = colliding.len();
    colliding.truncate(3);
    (count, colliding)
}

fn countdown_hint_text(
    delete_mode: DeleteMode,
    formatted_size: &str,
    strings: &dyn TroyStrings,
) -> String {
    match delete_mode {
        DeleteMode::Permanent => strings.deleting_permanent_hint(formatted_size),
        DeleteMode::SystemTrash => strings.cl_deleting_trash_hint(formatted_size),
    }
}

pub fn show_delete_confirm_dialog(
    ctx: &Context,
    state: &AppState,
    delete_mode: DeleteMode,
    palette: &ThemePalette,
) -> DeleteConfirmOutcome {
    show_delete_confirm_dialog_with_strings(ctx, state, delete_mode, palette, &DefaultEnglishStrings)
}

pub fn show_delete_confirm_dialog_with_strings(
    ctx: &Context,
    state: &AppState,
    delete_mode: DeleteMode,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> DeleteConfirmOutcome {
    let opts = CollectorOptions {
        streamer_mode: false,
        delete_mode,
    };
    show_delete_confirm_dialog_with_options(ctx, state, palette, strings, &opts)
}

pub fn show_delete_confirm_dialog_with_options(
    ctx: &Context,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
    opts: &CollectorOptions,
) -> DeleteConfirmOutcome {
    if state.collector.is_empty() {
        return DeleteConfirmOutcome::Cancelled;
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        return DeleteConfirmOutcome::Cancelled;
    }

    let delete_mode = opts.delete_mode;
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
        .constrain(true)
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
                                RichText::new(
                                    strings.item_count_summary(summary.item_count, &total_size),
                                )
                                .strong()
                                .color(primary),
                            );
                            ui.add_space(4.0);
                            let entries = state.collector.entries();
                            ScrollArea::vertical()
                                .id_salt("delete_confirm_paths")
                                .max_height(110.0)
                                .show_rows(ui, 20.0, entries.len(), |ui, row_range| {
                                    for idx in row_range {
                                        let Some(entry) = entries.get(idx) else {
                                            continue;
                                        };
                                        let shown_path = display_path_for_collector(
                                            &entry.path,
                                            opts.streamer_mode,
                                            strings,
                                        );
                                        ui.horizontal(|ui| {
                                            let path_w =
                                                (ui.available_width() - 84.0).max(120.0);
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(path_w, 18.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_max_width(path_w);
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&shown_path)
                                                                .small()
                                                                .color(muted),
                                                        )
                                                        .truncate(),
                                                    )
                                                    .on_hover_text(&shown_path);
                                                },
                                            );
                                            ui.with_layout(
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
                                        });
                                    }
                                });
                        });

                    ui.add_space(8.0);
                    let note = match delete_mode {
                        DeleteMode::Permanent => {
                            (strings.confirm_delete_permanent_note(), critical)
                        }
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

pub fn show_collector(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
) -> Vec<CollectorAction> {
    show_collector_with_strings(ui, state, palette, &DefaultEnglishStrings)
}

pub fn show_collector_with_strings(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> Vec<CollectorAction> {
    show_collector_with_options(ui, state, palette, strings, &CollectorOptions::default())
}

pub fn show_collector_with_options(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
    opts: &CollectorOptions,
) -> Vec<CollectorAction> {
    let mut actions = Vec::new();
    let summary = state.collector.summary();
    let failed_count = state.collector.failed_entry_count();
    let rejected = state.collector.last_rejected_reason().is_some();

    let is_expanded = state.collector.is_expanded() && !state.collector.is_empty();
    let border_color = if rejected || failed_count > 0 {
        to_color32(palette.critical)
    } else if state.collector.is_countdown_active() {
        to_color32(palette.warning)
    } else if is_expanded {
        crate::theme::staged_color(palette)
    } else {
        to_color32(palette.specular_rim)
    };
    let stroke_width = if is_expanded {
        2.0
    } else if rejected || failed_count > 0 || state.collector.is_countdown_active() {
        1.5
    } else {
        0.0
    };

    let mut frame = egui::Frame::NONE
        .fill(to_color32(palette.surface))
        .stroke(Stroke::new(stroke_width, border_color))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(6, 6));
    if is_expanded {
        frame = frame.shadow(egui::epaint::Shadow {
            offset: [0, -4],
            blur: 14,
            spread: 0,
            color: egui::Color32::from_black_alpha(if palette.is_dark { 110 } else { 36 }),
        });
    }

    frame.show(ui, |ui| {
        if state.collector.is_countdown_active() {
            render_orbital_fuse_bar(ui, state, palette, strings, opts, &mut actions);
            return;
        }

        if state.collector.is_expanded() && !state.collector.is_empty() {
            render_expanded_table(ui, state, palette, strings, opts, &mut actions);
            ui.separator();
        }

        let scale = state.clock.motion.pill_scale();
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width().max(1.0), 36.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                let accent = crate::theme::staged_color(palette);
                let primary_accent = to_color32(palette.accent_primary);
                let critical = to_color32(palette.critical);
                let muted = to_color32(palette.text_secondary);
                let empty = state.collector.is_empty();
                let has_items = !empty;

                if ui
                    .add_enabled(
                        has_items,
                        egui::Button::new(
                            RichText::new(strings.delete_button().as_ref())
                                .strong()
                                .color(if has_items { Color32::WHITE } else { muted }),
                        )
                        .min_size(Vec2::new(84., 34.))
                        .fill(if has_items {
                            critical
                        } else {
                            scale_alpha(muted, 0.12)
                        }),
                    )
                    .clicked()
                {
                    actions.push(CollectorAction::StartDelete);
                }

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

                if failed_count > 0 {
                    let retry_btn = egui::Button::new(
                        RichText::new(strings.cl_retry_failed_button().as_ref())
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(critical)
                    .min_size(Vec2::new(126., 34.));
                    if ui
                        .add(retry_btn)
                        .on_hover_text(strings.cl_retry_failed_tooltip().as_ref())
                        .clicked()
                    {
                        actions.push(CollectorAction::RetryFailedItems);
                    }
                }

                if has_items {
                    let expanded = state.collector.is_expanded();
                    let (label, arrow) = if expanded {
                        (strings.hide_button(), Icon::Down)
                    } else {
                        (strings.expand_button(), Icon::Up)
                    };
                    let expand_w = measure_button_width(ui, &label, true, 34.0, 88.0);
                    let (btn_rect, _) =
                        ui.allocate_exact_size(Vec2::new(expand_w, 34.), Sense::hover());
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
                                    RichText::new(reason.description()).small().color(critical),
                                )
                                .truncate(),
                            )
                            .on_hover_text(reason.description());
                        } else if failed_count > 0 {
                            let failed_text = strings.cl_failed_items_summary(failed_count);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&failed_text).small().strong().color(critical),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&failed_text);
                        } else if empty {
                            let hint = strings.collector_empty_hint();
                            ui.add(
                                egui::Label::new(RichText::new(hint.as_ref()).color(muted))
                                    .truncate(),
                            )
                            .on_hover_text(hint.as_ref());
                        } else {
                            let total =
                                format_size(summary.total_allocated_bytes, state.size_unit);
                            let summary_text =
                                strings.item_count_summary(summary.item_count, &total);
                            ui.add(
                                egui::Label::new(RichText::new(&summary_text).color(accent))
                                    .truncate(),
                            )
                            .on_hover_text(&summary_text);
                        }
                    },
                );
            },
        );
    });

    actions
}

fn table_cell(
    ui: &mut Ui,
    width: f32,
    height: f32,
    layout: Layout,
    add_contents: impl FnOnce(&mut Ui),
) -> Rect {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(1.0), height.max(1.0)), Sense::hover());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    add_contents(&mut child);
    rect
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
                egui::Button::new(RichText::new(label).size(14.0).strong().color(color))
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
    opts: &CollectorOptions,
    actions: &mut Vec<CollectorAction>,
) {
    let summary = state.collector.summary();
    let failed_count = state.collector.failed_entry_count();
    let muted = to_color32(palette.text_secondary);
    let primary = to_color32(palette.text_primary);
    let accent = to_color32(palette.accent_primary);
    let critical = to_color32(palette.critical);
    let warning = to_color32(palette.warning);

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
        .layout_no_wrap(
            strings.clear_button().into_owned(),
            btn_font.clone(),
            primary,
        )
        .size()
        .x
        + 24.0;
    let export_w = ui
        .painter()
        .layout_no_wrap(
            strings.export_xlsx_button().into_owned(),
            small_font,
            accent,
        )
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
        if !state.collector.search_query.is_empty()
            && ui
                .small_button("×")
                .on_hover_text(strings.cl_clear_search_tooltip().as_ref())
                .clicked()
        {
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
            let confirm_clear_id = egui::Id::NULL.with("troy_collector_confirm_clear");
            if ui.small_button(strings.clear_button().as_ref()).clicked() {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(confirm_clear_id, true));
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

    if failed_count > 0 {
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(scale_alpha(critical, 0.10))
            .stroke(Stroke::new(1.0, scale_alpha(critical, 0.35)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(strings.cl_failed_items_summary(failed_count))
                            .small()
                            .strong()
                            .color(critical),
                    );
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(strings.cl_retry_failed_button().as_ref())
                                    .small()
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(critical),
                        )
                        .on_hover_text(strings.cl_retry_failed_tooltip().as_ref())
                        .clicked()
                    {
                        actions.push(CollectorAction::RetryFailedItems);
                    }
                    if let Some(report) =
                        format_all_failures_report(state, opts.streamer_mode, strings)
                    {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(strings.cl_copy_report_button().as_ref())
                                        .small()
                                        .color(primary),
                                )
                                .fill(scale_alpha(primary, 0.08)),
                            )
                            .on_hover_text(strings.cl_copy_report_tooltip().as_ref())
                            .clicked()
                        {
                            ui.ctx().copy_text(report);
                        }
                    }
                });
            });
    }

    let (collision_count, collision_examples) = duplicate_basename_collisions(state.collector.entries());
    if collision_count > 0 {
        ui.add_space(4.0);
        let examples = collision_examples.join(", ");
        let warning_text = strings.cl_duplicate_names_warning(collision_count, &examples);
        egui::Frame::NONE
            .fill(scale_alpha(warning, 0.12))
            .stroke(Stroke::new(1.0, scale_alpha(warning, 0.4)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(&warning_text).small().color(warning))
                        .wrap(),
                );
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
    let col_widths_id = egui::Id::NULL.with("troy_collector_col_widths");
    let mut col_overrides: [Option<f32>; 5] = ui
        .ctx()
        .data_mut(|d| d.get_temp::<[Option<f32>; 5]>(col_widths_id))
        .unwrap_or([None; 5]);
    let default_act_w = 68.0_f32;
    let act_w = col_overrides[4].unwrap_or(default_act_w);
    let created_w = col_overrides[1].unwrap_or(created_w);
    let modified_w = col_overrides[2].unwrap_or(modified_w);
    let size_w = col_overrides[3].unwrap_or(size_w);
    let avail_content_w = (ui.available_width() - row_pad_x * 2.0 - scrollbar_reserve).max(220.0);
    let min_path_w = 140.0;
    let show_created =
        avail_content_w >= min_path_w + created_w + modified_w + size_w + act_w + col_gap * 4.0
            || col_overrides[1].is_some();
    let show_modified =
        avail_content_w >= min_path_w + modified_w + size_w + act_w + col_gap * 3.0
            || col_overrides[2].is_some();
    let mut fixed_w = size_w + act_w + col_gap * 2.0;
    if show_created {
        fixed_w += created_w + col_gap;
    }
    if show_modified {
        fixed_w += modified_w + col_gap;
    }
    let path_w = col_overrides[0].unwrap_or_else(|| (avail_content_w - fixed_w).max(120.0));
    let content_w = path_w + fixed_w;

    let sort_col = state.collector.sort_column;
    let sort_asc = state.collector.sort_ascending;
    let divider_color = scale_alpha(primary, 0.24);
    let header_bg = scale_alpha(accent, if palette.is_dark { 0.16 } else { 0.11 });
    let header_border = scale_alpha(accent, if palette.is_dark { 0.45 } else { 0.35 });

    ScrollArea::horizontal()
        .id_salt("collector_table_horiz_scroll")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_min_width(content_w + row_pad_x * 2.0);
            egui::Frame::NONE
                .fill(header_bg)
                .stroke(Stroke::new(1.0, header_border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(row_pad_x as i8, 6))
                .show(ui, |ui| {
                    ui.set_width((ui.available_width()).max(content_w));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = col_gap;
                        let mut draw_divider = |ui: &mut Ui, right_x: f32, top_y: f32, bottom_y: f32, col_idx: usize, cur_w: f32, min_w: f32| {
                            let handle = Rect::from_min_max(
                                pos2(right_x - 4.0, top_y),
                                pos2(right_x + 4.0, bottom_y),
                            );
                            let resp = ui.interact(
                                handle,
                                ui.make_persistent_id(("troy_collector_col_resize", col_idx)),
                                Sense::click_and_drag(),
                            );
                            let active = resp.hovered() || resp.dragged();
                            if active {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                            }
                            if resp.dragged() {
                                let base = col_overrides[col_idx].unwrap_or(cur_w);
                                col_overrides[col_idx] =
                                    Some((base + resp.drag_delta().x).clamp(min_w, 900.0));
                            }
                            if resp.double_clicked() {
                                col_overrides[col_idx] = None;
                            }
                            ui.painter().line_segment(
                                [pos2(right_x, top_y + 2.0), pos2(right_x, bottom_y - 2.0)],
                                Stroke::new(
                                    if active { 2.0 } else { 1.0 },
                                    if active { accent } else { divider_color },
                                ),
                            );
                        };

                        let r_path = table_cell(
                            ui,
                            path_w,
                            24.0,
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                if sort_header_button(
                                    ui,
                                    strings.col_full_path().as_ref(),
                                    sort_col == CollectorSortColumn::FullPath,
                                    sort_asc,
                                    false,
                                    primary,
                                    accent,
                                ) {
                                    actions.push(CollectorAction::ToggleSort(
                                        CollectorSortColumn::FullPath,
                                    ));
                                }
                            },
                        );
                        draw_divider(ui, r_path.right() + col_gap * 0.5, r_path.top(), r_path.bottom(), 0, path_w, 100.0);

                        if show_created {
                            let r_cr = table_cell(
                                ui,
                                created_w,
                                24.0,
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
                                        actions.push(CollectorAction::ToggleSort(
                                            CollectorSortColumn::Created,
                                        ));
                                    }
                                },
                            );
                            draw_divider(ui, r_cr.right() + col_gap * 0.5, r_cr.top(), r_cr.bottom(), 1, created_w, 90.0);
                        }
                        if show_modified {
                            let r_mod = table_cell(
                                ui,
                                modified_w,
                                24.0,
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
                            draw_divider(ui, r_mod.right() + col_gap * 0.5, r_mod.top(), r_mod.bottom(), 2, modified_w, 90.0);
                        }
                        let r_sz = table_cell(
                            ui,
                            size_w,
                            24.0,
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
                        draw_divider(ui, r_sz.right() + col_gap * 0.5, r_sz.top(), r_sz.bottom(), 3, size_w, 64.0);

                        let r_act = table_cell(
                            ui,
                            act_w,
                            26.0,
                            Layout::centered_and_justified(egui::Direction::LeftToRight),
                            |ui| {
                                ui.label(
                                    RichText::new(strings.col_actions().as_ref())
                                        .size(14.0)
                                        .strong()
                                        .color(primary),
                                );
                            },
                        );
                        draw_divider(ui, r_act.right(), r_act.top(), r_act.bottom(), 4, act_w, 56.0);
                    });
                });
            ui.ctx()
                .data_mut(|d| d.insert_temp(col_widths_id, col_overrides));

            if rows.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(strings.no_search_matches().as_ref())
                        .small()
                        .color(muted),
                );
                return;
            }

            let viewport_h = ui.ctx().content_rect().height().max(240.0);
            let max_safe_h = (viewport_h - 170.0).clamp(160.0, 720.0);
            let expanded_h = (viewport_h * 0.60 - 120.0).clamp(160.0, max_safe_h);

            ScrollArea::vertical()
                .id_salt("collector_table_scroll")
                .min_scrolled_height(expanded_h)
                .max_height(expanded_h)
                .auto_shrink([false, false])
                .show_rows(ui, 30.0, rows.len(), |ui, row_range| {
                    for idx in row_range {
                        let Some(entry) = rows.get(idx).copied() else {
                            continue;
                        };
                        let failure = state.collector.entry_failure_reason(&entry.path);
                        let row_bg = if failure.is_some() {
                            scale_alpha(critical, 0.08)
                        } else if idx % 2 == 1 {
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
                                    let shown_path = display_path_for_collector(
                                        &entry.path,
                                        opts.streamer_mode,
                                        strings,
                                    );
                                    table_cell(
                                        ui,
                                        path_w,
                                        24.0,
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            if let Some(reason) = failure {
                                                let hover_details = format_failure_hover_details(
                                                    &entry.path,
                                                    reason,
                                                    opts.streamer_mode,
                                                    strings,
                                                );
                                                let badge = ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(
                                                                strings.cl_failure_badge_label().as_ref(),
                                                            )
                                                            .small()
                                                            .strong()
                                                            .color(Color32::WHITE),
                                                        )
                                                        .fill(critical)
                                                        .corner_radius(CornerRadius::same(4)),
                                                    )
                                                    .on_hover_text(&hover_details);
                                                if badge.clicked() {
                                                    ui.ctx().copy_text(format_entry_failure_report(
                                                        &entry.path,
                                                        reason,
                                                        opts.streamer_mode,
                                                        strings,
                                                    ));
                                                }
                                                let short_msg = sanitize_failure_message(
                                                    &entry.path,
                                                    &reason.message,
                                                    opts.streamer_mode,
                                                    strings,
                                                );
                                                let path_and_err = format!("{shown_path} — {short_msg}");
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&path_and_err)
                                                            .size(15.0)
                                                            .color(critical),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(format!("{shown_path}\n{hover_details}"));
                                            } else {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&shown_path)
                                                            .size(15.0)
                                                            .color(primary),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(&shown_path);
                                            }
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
                                            if ui
                                                .small_button("×")
                                                .on_hover_text(strings.cl_remove_item_tooltip().as_ref())
                                                .clicked()
                                            {
                                                if let Some(node_id) = entry.node_id {
                                                    actions.push(CollectorAction::Unstage(node_id));
                                                } else {
                                                    actions.push(CollectorAction::UnstagePath(
                                                        entry.path.clone(),
                                                    ));
                                                }
                                            }
                                            if let Some(node_id) = entry.node_id {
                                                if open_icon_button(
                                                    ui,
                                                    palette,
                                                    strings.preview_button().as_ref(),
                                                    strings.quick_preview_action().as_ref(),
                                                ) {
                                                    actions.push(CollectorAction::QuickPreview(node_id));
                                                }
                                            }
                                        },
                                    );
                                });
                            });
                    }
                });
        });

    let confirm_clear_id = egui::Id::NULL.with("troy_collector_confirm_clear");
    let confirm_open = ui
        .ctx()
        .data_mut(|d| d.get_temp::<bool>(confirm_clear_id))
        .unwrap_or(false);
    if confirm_open {
        let mut close = false;
        if ui
            .ctx()
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
        {
            close = true;
        }
        Window::new(strings.confirm_clear_collector_title().as_ref())
            .id(egui::Id::NULL.with("troy_collector_confirm_clear_win"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::NONE
                    .fill(to_color32(palette.surface))
                    .stroke(Stroke::new(1.5, to_color32(palette.warning)))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(16))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 8],
                        blur: 24,
                        spread: 0,
                        color: Color32::from_black_alpha(if palette.is_dark { 150 } else { 55 }),
                    }),
            )
            .show(ui.ctx(), |ui| {
                ui.set_min_width(300.0);
                ui.label(
                    RichText::new(strings.confirm_clear_collector_prompt(summary.item_count))
                        .color(primary),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(strings.cancel_button().as_ref())
                                .min_size(Vec2::new(88.0, 30.0)),
                        )
                        .clicked()
                    {
                        close = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(strings.clear_button().as_ref())
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(critical)
                                .min_size(Vec2::new(96.0, 30.0)),
                            )
                            .clicked()
                        {
                            actions.push(CollectorAction::Clear);
                            close = true;
                        }
                    });
                });
            });
        if close {
            ui.ctx()
                .data_mut(|d| d.insert_temp(confirm_clear_id, false));
        }
    }
}

fn open_icon_button(ui: &mut Ui, palette: &ThemePalette, accessible_label: &str, tooltip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(24.0, 22.0), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), accessible_label)
    });
    let primary = to_color32(palette.text_primary);
    let accent = to_color32(palette.accent_primary);
    let color = if resp.hovered() { accent } else { primary };
    if resp.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(4),
            scale_alpha(accent, if palette.is_dark { 0.20 } else { 0.14 }),
        );
    }
    let c = rect.center();
    let stroke = Stroke::new(1.5, color);
    ui.painter().add(egui::Shape::line(
        vec![
            pos2(c.x + 1.0, c.y - 5.0),
            pos2(c.x - 5.0, c.y - 5.0),
            pos2(c.x - 5.0, c.y + 5.0),
            pos2(c.x + 5.0, c.y + 5.0),
            pos2(c.x + 5.0, c.y - 1.0),
        ],
        stroke,
    ));
    ui.painter().line_segment([pos2(c.x - 1.0, c.y + 1.0), pos2(c.x + 5.5, c.y - 5.5)], stroke);
    ui.painter().add(egui::Shape::line(
        vec![
            pos2(c.x + 1.5, c.y - 5.5),
            pos2(c.x + 5.5, c.y - 5.5),
            pos2(c.x + 5.5, c.y - 1.5),
        ],
        stroke,
    ));
    resp.on_hover_text(tooltip).clicked()
}

fn render_orbital_fuse_bar(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
    opts: &CollectorOptions,
    actions: &mut Vec<CollectorAction>,
) {
    let rem = state.collector.countdown_remaining_sec().unwrap_or(0.0);
    let progress = state.collector.countdown_progress();
    let total = state.collector.summary().total_allocated_bytes;
    let elapsed = (DELETE_COUNTDOWN_SECS - rem).max(0.0);
    let pulse = if state.clock.preset() == MotionPreset::Reduced {
        0.0
    } else {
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
            let hint = countdown_hint_text(
                opts.delete_mode,
                &format_size(total, state.size_unit),
                strings,
            );
            ui.label(
                RichText::new(hint)
                    .small()
                    .color(to_color32(palette.text_secondary)),
            );
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = strings.cancel_countdown_label(rem);
            let label_w = ui
                .painter()
                .layout_no_wrap(
                    label.clone(),
                    egui::FontId::proportional(14.0),
                    Color32::WHITE,
                )
                .size()
                .x;
            let base_size = Vec2::new((label_w + 34.0).ceil().max(136.0), 34.0);
            let (slot, _) = ui.allocate_exact_size(base_size, Sense::hover());
            let scaled_size = base_size * scale;
            let btn_rect = egui::Rect::from_min_size(
                Pos2::new(slot.right() - scaled_size.x, slot.bottom() - scaled_size.y),
                scaled_size,
            );
            let critical = to_color32(palette.critical);
            egui::Area::new(ui.scope_id().with("cancel_delete_pulse_btn"))
                .order(egui::Order::Middle)
                .constrain(true)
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
                        Stroke::new(1.5, scale_alpha(Color32::WHITE, 0.28 + 0.42 * pulse)),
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


