//! Top toolbar (Overview, Back/Forward, pill-breadcrumbs, Rescan, toggles, Admin badge),
//! Quick Preview modal, Toast notifications, and ErrorBanner.

use std::path::PathBuf;

use egui::{Align, Context, CornerRadius, Layout, RichText, ScrollArea, Stroke, Ui, Window};
use troy_model::{format_size, MotionPreset, NodeId, SizeUnit, ThemeMode, ThemePalette};
use troy_platform::PreviewKind;
use troy_state::AppState;

use crate::host::{mask_path_for_streamer, TroyUiHostConfig};
use crate::strings::{DefaultEnglishStrings, TroyStrings};
use crate::theme::{scale_alpha, to_color32};
use crate::widgets::{button, line, title, Icon, Kind};
use egui::{pos2, vec2, Rect, Sense};

/// User action emitted by toolbar, Quick Preview, toast, or error banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromeAction {
    ReturnToOverview,
    StepUp,
    /// Embedded-mode action requesting the host to navigate up above the current scan root.
    NavigateParent,
    /// Embedded-mode action requesting the host to jump to the protocol/volume/bucket/share root.
    NavigateRoot,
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

/// Renders the top navigation & settings toolbar (standalone defaults).
pub fn show_toolbar(ui: &mut Ui, state: &AppState, palette: &ThemePalette) -> Vec<ChromeAction> {
    show_toolbar_with_config(ui, state, palette, &TroyUiHostConfig::default())
}

/// Measures the horizontal pill width needed for a toolbar button label so localized
/// strings in all languages (e.g. German, Russian, Spanish, Chinese) never clip or overlap.
fn measure_toolbar_button_width(ui: &Ui, label: &str, has_icon: bool, min_width: f32) -> f32 {
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), title(ui, 14.), egui::Color32::WHITE)
        .size()
        .x;
    let icon_gap = if has_icon && !label.is_empty() {
        25.0
    } else {
        0.0
    };
    (text_w + icon_gap + 22.0).ceil().max(min_width)
}

/// Measures the horizontal pill width needed for a status badge label.
fn measure_badge_width(ui: &Ui, label: &str, font_size: f32, min_width: f32, max_width: f32) -> f32 {
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), title(ui, font_size), egui::Color32::WHITE)
        .size()
        .x;
    (text_w + 22.0).ceil().clamp(min_width, max_width)
}

/// Renders the top navigation & settings toolbar honoring [`TroyUiHostConfig`].
pub fn show_toolbar_with_config(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    host: &TroyUiHostConfig,
) -> Vec<ChromeAction> {
    let mut actions = Vec::new();
    let s = host.strings.as_ref();
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
    let y = bar.center().y;
    let p = ui.painter().clone();
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let mut right = bar.right();
    let mut control = |w: f32| {
        right -= w + 4.;
        Rect::from_center_size(pos2(right + w * 0.5 + 4., y), vec2(w, 34.))
    };
    if host.theme_override.is_none() {
        let next = match state.theme_mode {
            ThemeMode::System => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::System,
        };
        let theme = s.theme_label(state.theme_mode);
        let w = measure_toolbar_button_width(ui, &theme, true, 88.);
        if button(
            ui,
            palette,
            control(w),
            &theme,
            Some(Icon::Theme),
            Kind::Quiet,
        )
        .on_hover_text(s.theme_tooltip().as_ref())
        .clicked()
        {
            actions.push(ChromeAction::SetTheme(next));
        }
    }
    let next_unit = match state.size_unit {
        SizeUnit::Si => SizeUnit::Iec,
        SizeUnit::Iec => SizeUnit::Si,
    };
    let unit = s.size_unit_label(state.size_unit);
    let unit_w = measure_toolbar_button_width(ui, &unit, false, 44.);
    if button(ui, palette, control(unit_w), &unit, None, Kind::Quiet)
        .on_hover_text(s.size_unit_tooltip().as_ref())
        .clicked()
    {
        actions.push(ChromeAction::SetSizeUnit(next_unit));
    }
    let next_motion = match state.clock.preset() {
        MotionPreset::FullMotion => MotionPreset::Eco,
        MotionPreset::Eco => MotionPreset::Reduced,
        MotionPreset::Reduced => MotionPreset::FullMotion,
    };
    let motion = s.motion_label(state.clock.preset());
    let motion_w = measure_toolbar_button_width(ui, &motion, true, 92.);
    if button(
        ui,
        palette,
        control(motion_w),
        &motion,
        Some(Icon::Motion),
        Kind::Quiet,
    )
    .on_hover_text(s.motion_tooltip().as_ref())
    .clicked()
    {
        actions.push(ChromeAction::SetMotionPreset(next_motion));
    }

    let in_map = state.tree.is_some() && state.active_scans.is_empty();
    if in_map || host.embedded_mode {
        if in_map || host.source_info.is_some() {
            let rescan = s.rescan_button();
            let rescan_w = measure_toolbar_button_width(ui, &rescan, true, 96.);
            if button(
                ui,
                palette,
                control(rescan_w),
                &rescan,
                Some(Icon::Rescan),
                Kind::Soft,
            )
            .clicked()
            {
                actions.push(ChromeAction::RescanCurrent);
            }
        }
        if let Some(tree) = &state.tree {
            if tree.node_cap_reached {
                let badge = s.node_cap_badge();
                let w = measure_badge_width(ui, &badge, 12., 82., 180.);
                let r = control(w).shrink2(vec2(3., 3.));
                let w = to_color32(palette.warning);
                p.rect_filled(r, 14, scale_alpha(w, 0.16));
                p.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    badge.as_ref(),
                    title(ui, 12.),
                    w,
                );
                ui.interact(r, ui.scope_id().with("node_cap_badge"), Sense::hover())
                    .on_hover_text(s.node_cap_badge_tooltip().as_ref());
            }
            if tree.is_partial {
                let badge = s.partial_badge();
                let w = measure_badge_width(ui, &badge, 12., 70., 160.);
                let r = control(w).shrink2(vec2(3., 3.));
                let w = to_color32(palette.warning);
                p.rect_filled(r, 14, scale_alpha(w, 0.16));
                p.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    badge.as_ref(),
                    title(ui, 12.),
                    w,
                );
                ui.interact(r, ui.scope_id().with("partial_badge"), Sense::hover())
                    .on_hover_text(s.partial_badge_tooltip().as_ref());
            }
        }
        if palette.is_admin {
            let badge = s.admin_badge();
            let w = measure_badge_width(ui, &badge, 13., 96., 180.);
            let r = control(w).shrink2(vec2(4., 3.));
            p.rect_filled(r, 15, scale_alpha(accent, 0.13));
            p.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                badge.as_ref(),
                title(ui, 13.),
                accent,
            );
        }
        let mut x = bar.left();
        let mut nav = |width: f32| {
            let r = Rect::from_center_size(pos2(x + width * 0.5, y), vec2(width, 34.));
            x += width + 4.;
            r
        };

        if host.embedded_mode {
            // Source badge pill (respecting Streamer Mode masking)
            if let Some(ref src) = host.source_info {
                let badge_text = src.effective_label(
                    host.streamer_mode,
                    s.streamer_hidden_label().as_ref(),
                );
                let badge_w = measure_badge_width(ui, &badge_text, 12.5, 84., 250.);
                let r = nav(badge_w).shrink2(vec2(0., 3.));
                p.rect_filled(r, 14, scale_alpha(accent, 0.14));
                p.rect_stroke(
                    r,
                    14,
                    Stroke::new(1.0, scale_alpha(accent, 0.35)),
                    egui::StrokeKind::Inside,
                );
                line(
                    &p,
                    pos2(r.left() + 10., r.center().y),
                    (r.width() - 18.).max(1.),
                    &badge_text,
                    title(ui, 12.5),
                    accent,
                );
                ui.interact(r, ui.scope_id().with("embedded_source_badge"), Sense::hover())
                    .on_hover_text(&badge_text);
            }

            // "Up" button: steps up in ScanTree, or navigates host to parent folder at NodeId::ROOT
            let can_up = (in_map && state.current_root != NodeId::ROOT)
                || host
                    .source_info
                    .as_ref()
                    .is_some_and(|src| src.can_navigate_parent);
            let up_label = s.up_button();
            let up_w = measure_toolbar_button_width(ui, &up_label, true, 68.);
            let up_rect = nav(up_w);
            let mut up_child = ui.new_child(egui::UiBuilder::new().max_rect(up_rect));
            if !can_up {
                up_child.disable();
            }
            if button(
                &mut up_child,
                palette,
                up_rect,
                &up_label,
                Some(Icon::Left),
                Kind::Soft,
            )
            .on_hover_text(s.up_parent_tooltip().as_ref())
            .clicked()
            {
                if in_map && state.current_root != NodeId::ROOT {
                    actions.push(ChromeAction::StepUp);
                } else {
                    actions.push(ChromeAction::NavigateParent);
                }
            }

            // "Root" button: jumps to NodeId::ROOT, or asks host to navigate to protocol/volume root
            let can_root = (in_map && state.current_root != NodeId::ROOT)
                || host
                    .source_info
                    .as_ref()
                    .is_some_and(|src| src.can_navigate_root);
            let root_label = s.root_button();
            let root_w = measure_toolbar_button_width(ui, &root_label, true, 68.);
            let root_rect = nav(root_w);
            let mut root_child = ui.new_child(egui::UiBuilder::new().max_rect(root_rect));
            if !can_root {
                root_child.disable();
            }
            if button(
                &mut root_child,
                palette,
                root_rect,
                &root_label,
                Some(Icon::DoubleLeft),
                Kind::Soft,
            )
            .on_hover_text(s.root_tooltip().as_ref())
            .clicked()
            {
                if in_map && state.current_root != NodeId::ROOT {
                    actions.push(ChromeAction::JumpBreadcrumb(NodeId::ROOT));
                } else {
                    actions.push(ChromeAction::NavigateRoot);
                }
            }
        } else {
            if button(
                ui,
                palette,
                nav(34.),
                &s.overview_button(),
                Some(Icon::DoubleLeft),
                Kind::Quiet,
            )
            .on_hover_text(s.overview_tooltip().as_ref())
            .clicked()
            {
                actions.push(ChromeAction::ReturnToOverview);
            }
            let can_step_up = state.current_root != NodeId::ROOT;
            let back_label = s.back_button();
            let back_w = measure_toolbar_button_width(ui, &back_label, true, 80.);
            let back_rect = nav(back_w);
            let mut back_child = ui.new_child(egui::UiBuilder::new().max_rect(back_rect));
            if !can_step_up {
                back_child.disable();
            }
            if button(
                &mut back_child,
                palette,
                back_rect,
                &back_label,
                Some(Icon::Left),
                Kind::Soft,
            )
            .on_hover_text(s.go_up_tooltip().as_ref())
            .clicked()
            {
                actions.push(ChromeAction::StepUp);
            }
        }

        if in_map {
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
                let display_label = if host.streamer_mode && crumb.node_id == NodeId::ROOT {
                    mask_path_for_streamer(&crumb.label, s.streamer_hidden_label().as_ref())
                } else {
                    crumb.label.clone()
                };
                let resp = ui.interact(
                    r,
                    ui.make_persistent_id(("crumb", crumb.node_id)),
                    Sense::click(),
                );
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, &display_label)
                });
                if resp.hovered() || resp.has_focus() {
                    p.rect_filled(r, 7, scale_alpha(accent, 0.10));
                }
                let shown = line(
                    &p,
                    pos2(x + 8., y),
                    (slot_w - 30.).max(1.),
                    &display_label,
                    title(ui, 14.),
                    if current { primary } else { muted },
                );
                if !current {
                    crate::widgets::icon(&p, pos2(shown.right() + 12., y), Icon::Right, muted);
                    if resp.clicked() {
                        actions.push(ChromeAction::JumpBreadcrumb(crumb.node_id));
                    }
                }
                resp.on_hover_text(&display_label);
                x = shown.right() + 24.;
            }
        }
    } else {
        let c = pos2(bar.left() + 19., y);
        crate::theme::paint_logo(&p, Rect::from_center_size(c, vec2(44., 44.)));
        p.text(
            c + vec2(30., -9.),
            egui::Align2::LEFT_CENTER,
            s.app_brand().as_ref(),
            title(ui, 10.),
            muted,
        );
        p.text(
            c + vec2(30., 7.),
            egui::Align2::LEFT_CENTER,
            s.app_title().as_ref(),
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
    show_toast_and_error_with_strings(ui, state, palette, &DefaultEnglishStrings)
}

/// Renders transient toast notifications and persistent error banners with localized strings.
pub fn show_toast_and_error_with_strings(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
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
                    RichText::new(strings.error_banner(err))
                        .strong()
                        .color(to_color32(palette.critical)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button(strings.dismiss_button().as_ref()).clicked() {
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
    show_quick_preview_with_strings(ctx, state, palette, &DefaultEnglishStrings)
}

/// Renders the modal Quick Preview popover with localized strings.
pub fn show_quick_preview_with_strings(
    ctx: &Context,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> Vec<ChromeAction> {
    let mut actions = Vec::new();
    let Some(preview) = &state.preview else {
        return actions;
    };

    Window::new(strings.quick_preview_title(&preview.title))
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
                            RichText::new(strings.quick_preview_image_info(format, *width, *height))
                                .monospace(),
                        );
                    }
                    PreviewKind::MetadataOnly => {
                        ui.label(
                            RichText::new(strings.quick_preview_metadata_only().as_ref())
                                .color(to_color32(palette.text_secondary)),
                        );
                    }
                });

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(strings.reveal_in_file_manager().as_ref()).clicked() {
                    actions.push(ChromeAction::RevealPath(preview.path.clone()));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(strings.close_esc().as_ref()).clicked() {
                        actions.push(ChromeAction::CloseQuickPreview);
                    }
                });
            });
        });

    actions
}
