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
use crate::widgets::{button, centered_line, icon_button, line, measure_button_width, title, Icon, Kind};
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
    measure_button_width(ui, label, has_icon, 34.0, min_width)
}

/// Measures the horizontal pill width needed for a status badge label.
fn measure_badge_width(ui: &Ui, label: &str, font_size: f32, min_width: f32, max_width: f32) -> f32 {
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), title(ui, font_size), egui::Color32::WHITE)
        .size()
        .x;
    (text_w + 26.0).ceil().clamp(min_width, max_width)
}

fn paint_centered_pill_text(
    p: &egui::Painter,
    rect: Rect,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
) {
    let max_w = (rect.width() - 12.0).max(1.0);
    centered_line(p, rect.center(), max_w, text, font, color);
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
    let avail_w = ui.available_width();
    let in_map = state.tree.is_some() && state.active_scans.is_empty();
    let show_nav_row = in_map || host.embedded_mode;

    // Pre-measure right-side and left-side toolbar controls so narrow windows or
    // high-DPI viewports wrap cleanly into two rows instead of colliding or clipping.
    let theme_label = (host.theme_override.is_none()).then(|| s.theme_label(state.theme_mode));
    let theme_w = theme_label
        .as_deref()
        .map_or(0.0, |l| measure_toolbar_button_width(ui, l, true, 80.0));
    let unit_label = s.size_unit_label(state.size_unit);
    let unit_w = measure_toolbar_button_width(ui, &unit_label, false, 44.0);
    let motion_label = s.motion_label(state.clock.preset());
    let motion_w = measure_toolbar_button_width(ui, &motion_label, true, 82.0);
    let show_rescan = show_nav_row && (in_map || host.source_info.is_some());
    let rescan_label = s.rescan_button();
    let rescan_w = if show_rescan {
        measure_toolbar_button_width(ui, &rescan_label, true, 86.0)
    } else {
        0.0
    };
    let show_node_cap = show_nav_row && state.tree.as_ref().is_some_and(|t| t.node_cap_reached);
    let node_cap_label = s.node_cap_badge();
    let node_cap_w = if show_node_cap {
        measure_badge_width(ui, &node_cap_label, 12.0, 74.0, 170.0)
    } else {
        0.0
    };
    let show_partial = show_nav_row && state.tree.as_ref().is_some_and(|t| t.is_partial);
    let partial_label = s.partial_badge();
    let partial_w = if show_partial {
        measure_badge_width(ui, &partial_label, 12.0, 66.0, 150.0)
    } else {
        0.0
    };
    let show_admin = show_nav_row && palette.is_admin;
    let admin_label = s.admin_badge();
    let admin_w = if show_admin {
        measure_badge_width(ui, &admin_label, 12.5, 68.0, 150.0)
    } else {
        0.0
    };

    let right_widths = [
        theme_w,
        unit_w,
        motion_w,
        rescan_w,
        node_cap_w,
        partial_w,
        admin_w,
    ];
    let right_count = right_widths.iter().filter(|&&w| w > 0.0).count();
    let right_sum_w: f32 = right_widths.iter().copied().filter(|&w| w > 0.0).sum();
    let right_gaps = (right_count.saturating_sub(1) as f32) * 4.0;
    let right_total = right_sum_w + (right_count as f32) * 4.0;

    let source_badge_text = if show_nav_row && host.embedded_mode {
        host.source_info.as_ref().map(|src| {
            src.effective_label(host.streamer_mode, s.streamer_hidden_label().as_ref())
        })
    } else {
        None
    };
    let up_label = s.up_button();
    let root_label = s.root_button();
    let back_label = s.back_button();

    let version_label = concat!("v", env!("CARGO_PKG_VERSION"));
    let (left_nav_w, mut source_badge_w) = if show_nav_row {
        if host.embedded_mode {
            let up_w = measure_toolbar_button_width(ui, &up_label, true, 64.0);
            let root_w = measure_toolbar_button_width(ui, &root_label, true, 64.0);
            let natural_badge_w = source_badge_text
                .as_deref()
                .map_or(0.0, |t| measure_badge_width(ui, t, 12.5, 84.0, 230.0));
            (up_w + 4.0 + root_w + 4.0, natural_badge_w)
        } else {
            let back_w = measure_toolbar_button_width(ui, &back_label, true, 76.0);
            (34.0 + 4.0 + back_w + 4.0, 0.0)
        }
    } else {
        let title_w = ui
            .painter()
            .layout_no_wrap(
                s.app_title().into_owned(),
                title(ui, 17.0),
                egui::Color32::WHITE,
            )
            .size()
            .x;
        let ver_w = ui
            .painter()
            .layout_no_wrap(version_label.to_owned(), title(ui, 11.0), egui::Color32::WHITE)
            .size()
            .x
            + 12.0;
        ((49.0 + title_w + 8.0 + ver_w + 4.0).max(230.0), 0.0)
    };

    let crumb_min = if in_map { 110.0 } else { 0.0 };
    let two_rows = if show_nav_row {
        let slack_for_badge = avail_w - right_total - left_nav_w - crumb_min - 12.0;
        if source_badge_w > 0.0 && slack_for_badge < source_badge_w {
            if slack_for_badge >= 108.0 {
                source_badge_w = slack_for_badge;
                false
            } else {
                true
            }
        } else {
            left_nav_w + source_badge_w + right_total + crumb_min + 12.0 > avail_w
        }
    } else {
        left_nav_w + right_total + 12.0 > avail_w
    };

    let row_h = 38.0;
    let total_h = if two_rows { row_h * 2.0 + 4.0 } else { row_h };
    let (bar, _) = ui.allocate_exact_size(vec2(avail_w, total_h), Sense::hover());
    let row1_y = bar.top() + row_h * 0.5;
    let row2_y = if two_rows {
        bar.top() + row_h + 4.0 + row_h * 0.5
    } else {
        row1_y
    };
    let p = ui.painter().clone();
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let right_scale = if right_sum_w + right_gaps > avail_w && right_sum_w > 0.0 {
        ((avail_w - right_gaps).max(1.0) / right_sum_w).clamp(0.35, 1.0)
    } else {
        1.0
    };
    let mut right = bar.right();
    let mut control = |w: f32| {
        let eff_w = (w * right_scale).floor().max(24.0);
        let left_x = (right - eff_w).max(bar.left());
        let rect_w = (right - left_x).max(1.0);
        right = (left_x - 4.0).max(bar.left());
        Rect::from_center_size(pos2(left_x + rect_w * 0.5, row2_y), vec2(rect_w, 34.))
    };
    if let Some(theme) = theme_label {
        let next = match state.theme_mode {
            ThemeMode::System => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::System,
        };
        if button(
            ui,
            palette,
            control(theme_w),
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
    if button(ui, palette, control(unit_w), &unit_label, None, Kind::Quiet)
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
    if button(
        ui,
        palette,
        control(motion_w),
        &motion_label,
        Some(Icon::Motion),
        Kind::Quiet,
    )
    .on_hover_text(s.motion_tooltip().as_ref())
    .clicked()
    {
        actions.push(ChromeAction::SetMotionPreset(next_motion));
    }

    if show_nav_row {
        if show_rescan
            && button(
                ui,
                palette,
                control(rescan_w),
                &rescan_label,
                Some(Icon::Rescan),
                Kind::Soft,
            )
            .on_hover_text(s.rescan_folder_action().as_ref())
            .clicked()
        {
            actions.push(ChromeAction::RescanCurrent);
        }
        if show_node_cap {
            let r = control(node_cap_w).shrink2(vec2(2., 3.));
            let w_col = to_color32(palette.warning);
            p.rect_filled(r, 14, scale_alpha(w_col, 0.16));
            paint_centered_pill_text(&p, r, node_cap_label.as_ref(), title(ui, 12.), w_col);
            ui.interact(r, ui.scope_id().with("node_cap_badge"), Sense::hover())
                .on_hover_text(s.node_cap_badge_tooltip().as_ref());
        }
        if show_partial {
            let r = control(partial_w).shrink2(vec2(2., 3.));
            let w_col = to_color32(palette.warning);
            p.rect_filled(r, 14, scale_alpha(w_col, 0.16));
            paint_centered_pill_text(&p, r, partial_label.as_ref(), title(ui, 12.), w_col);
            ui.interact(r, ui.scope_id().with("partial_badge"), Sense::hover())
                .on_hover_text(s.partial_badge_tooltip().as_ref());
        }
        if show_admin {
            let r = control(admin_w).shrink2(vec2(2., 3.));
            p.rect_filled(r, 15, scale_alpha(accent, 0.13));
            paint_centered_pill_text(&p, r, admin_label.as_ref(), title(ui, 12.5), accent);
        }
        let mut x = bar.left();
        let mut nav = |width: f32| {
            let r = Rect::from_center_size(pos2(x + width * 0.5, row1_y), vec2(width, 34.));
            x += width + 4.;
            r
        };

        if host.embedded_mode {
            // Source badge pill (respecting Streamer Mode masking)
            if let Some(ref badge_text) = source_badge_text {
                let effective_badge_w = if two_rows {
                    source_badge_w.min((bar.width() - left_nav_w - 16.0).max(96.0))
                } else {
                    source_badge_w
                };
                let r = nav(effective_badge_w).shrink2(vec2(0., 3.));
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
                    badge_text,
                    title(ui, 12.5),
                    accent,
                );
                ui.interact(r, ui.scope_id().with("embedded_source_badge"), Sense::hover())
                    .on_hover_text(badge_text);
            }

            // "Up" button: steps up in ScanTree, or navigates host to parent folder at NodeId::ROOT
            let can_up = (in_map && state.current_root != NodeId::ROOT)
                || host
                    .source_info
                    .as_ref()
                    .is_some_and(|src| src.can_navigate_parent);
            let up_w = measure_toolbar_button_width(ui, &up_label, true, 64.);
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
            let root_w = measure_toolbar_button_width(ui, &root_label, true, 64.);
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
            if icon_button(
                ui,
                palette,
                nav(34.),
                &s.overview_button(),
                Icon::DoubleLeft,
                Kind::Quiet,
            )
            .on_hover_text(s.overview_tooltip().as_ref())
            .clicked()
            {
                actions.push(ChromeAction::ReturnToOverview);
            }
            let can_step_up = state.current_root != NodeId::ROOT;
            let back_w = measure_toolbar_button_width(ui, &back_label, true, 76.);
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
            let crumb_right = if two_rows { bar.right() } else { right };
            let avail_crumbs = (crumb_right - x - 12.).max(0.);
            let count = crumbs
                .len()
                .min((avail_crumbs / 110.).clamp(1., 4.) as usize);
            let width = (avail_crumbs / count.max(1) as f32).max(1.);
            for crumb in crumbs.iter().skip(crumbs.len() - count) {
                let remaining = crumb_right - x - 12.;
                if remaining < 28. {
                    break;
                }
                let slot_w = width.min(remaining);
                let current = crumb.node_id == state.current_root;
                let display_label = if host.streamer_mode && crumb.node_id == NodeId::ROOT {
                    mask_path_for_streamer(&crumb.label, s.streamer_hidden_label().as_ref())
                } else {
                    crumb.label.clone()
                };
                let text_col = if current { primary } else { muted };
                let max_text_w = (slot_w - if current { 18. } else { 30. }).max(1.);
                let mut job = egui::text::LayoutJob::simple_singleline(
                    display_label.clone(),
                    title(ui, 14.),
                    text_col,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(max_text_w);
                let galley = p.layout_job(job);
                let hit_w = (galley.size().x + 16.).min(slot_w).max(20.);
                let r = Rect::from_center_size(
                    pos2(x + hit_w * 0.5, row1_y),
                    vec2(hit_w, 32.),
                );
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
                let text_rect =
                    egui::Align2::LEFT_CENTER.anchor_size(pos2(x + 8., row1_y), galley.size());
                p.galley(text_rect.min, galley, text_col);
                if !current {
                    crate::widgets::icon(&p, pos2(r.right() + 8., row1_y), Icon::Right, muted);
                    if resp.clicked() {
                        actions.push(ChromeAction::JumpBreadcrumb(crumb.node_id));
                    }
                }
                resp.on_hover_text(&display_label);
                x = r.right() + if current { 8. } else { 18. };
            }
        }
    } else {
        let c = pos2(bar.left() + 19., row1_y);
        crate::theme::paint_logo(&p, Rect::from_center_size(c, vec2(44., 44.)));
        p.text(
            c + vec2(30., -9.),
            egui::Align2::LEFT_CENTER,
            s.app_brand().as_ref(),
            title(ui, 10.),
            muted,
        );
        let title_pos = c + vec2(30., 7.);
        let title_rect = p.text(
            title_pos,
            egui::Align2::LEFT_CENTER,
            s.app_title().as_ref(),
            title(ui, 17.),
            primary,
        );
        let ver_galley = p.layout_no_wrap(version_label.to_owned(), title(ui, 11.), muted);
        let pill_w = ver_galley.size().x + 12.0;
        let pill_rect = Rect::from_center_size(
            pos2(title_rect.right() + 8.0 + pill_w * 0.5, title_pos.y),
            vec2(pill_w, 18.0),
        );
        p.rect_filled(pill_rect, 9, scale_alpha(muted, 0.12));
        p.rect_stroke(
            pill_rect,
            9,
            Stroke::new(1.0, scale_alpha(muted, 0.24)),
            egui::StrokeKind::Inside,
        );
        let ver_pos = egui::Align2::CENTER_CENTER
            .anchor_size(pill_rect.center(), ver_galley.size())
            .min;
        p.galley(ver_pos, ver_galley, muted);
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

    let vp = ctx.input(|i| i.viewport_rect());
    let max_w = 460.0_f32.min((vp.width() - 24.0).max(280.0));
    let max_h = (vp.height() - 24.0).max(200.0);

    Window::new(strings.quick_preview_title(&preview.title))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_size([max_w, 300.0_f32.min(max_h)])
        .max_width(max_w)
        .max_height(max_h)
        .frame(
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(14)),
        )
        .show(ctx, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(preview.path.to_string_lossy().into_owned())
                        .small()
                        .color(to_color32(palette.text_secondary)),
                )
                .truncate(),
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
                .max_height(175.0_f32.min((max_h - 140.0).max(60.0)))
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
