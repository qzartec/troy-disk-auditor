//! Calm Sonar / Orbital Sweep scanning screen (≤ 30 Hz, no convulsing rings).

use std::f32::consts::{FRAC_PI_2, TAU};

use crate::host::{mask_path_for_streamer, TroyUiHostConfig};
use crate::theme::{paint_ambient_glow, paint_card_frame};
use crate::widgets::{button, centered_line, icon, line, measure_button_width, sweep, title, Icon, Kind};
use egui::{pos2, vec2, Color32, FontId, Rect, ScrollArea, Sense, Stroke, Ui, Vec2};
use troy_model::MotionPreset;
use troy_model::{format_count, format_rate_files_per_sec, format_size, ThemePalette};
use troy_state::{ActiveScanSession, AppState};

use crate::theme::{scale_alpha, to_color32};

/// User action emitted by [`show_scanning`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanningAction {
    Cancel(u64),
    /// Stops collecting further entries and renders all items gathered so far.
    StopAndShowPartial(u64),
}

/// Renders active and HDD-queued scan sessions with calm orbital sweep indicators.
pub fn show_scanning(ui: &mut Ui, state: &AppState, palette: &ThemePalette) -> Vec<ScanningAction> {
    show_scanning_with_config(ui, state, palette, &TroyUiHostConfig::default())
}

/// Renders active scan sessions honoring [`TroyUiHostConfig`] (embedded "Stop & Show Collected",
/// protocol mode badge, Streamer Mode path masking, and localized labels).
pub fn show_scanning_with_config(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    host: &TroyUiHostConfig,
) -> Vec<ScanningAction> {
    let mut actions = Vec::new();

    let single = state.active_scans.len() == 1;
    let w = ui.available_width().min(864.);
    let avail_h = ui.available_height();
    let h = if single {
        avail_h.clamp(216., 340.)
    } else {
        avail_h.clamp(206., 242.)
    };
    let margin = if single {
        ((avail_h - h) * 0.4).max(0.)
    } else {
        8.
    };
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(margin);
            for scan in &state.active_scans {
                let (bounds, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                let card = Rect::from_center_size(bounds.center(), vec2(w, h));
                render_scan_card(ui, card, scan, state, palette, host, &mut actions);
                ui.add_space(12.);
            }
        });
    actions
}

fn render_scan_card(
    ui: &mut Ui,
    card: Rect,
    scan: &ActiveScanSession,
    state: &AppState,
    pal: &ThemePalette,
    host: &TroyUiHostConfig,
    actions: &mut Vec<ScanningAction>,
) {
    let color = if scan.is_admin {
        ThemePalette::admin_overlay(pal.is_dark).accent_primary
    } else {
        pal.accent_primary
    };
    let accent = to_color32(color);
    let fg = to_color32(pal.text_primary);
    let muted = to_color32(pal.text_secondary);
    let p = ui.painter().clone();
    paint_card_frame(&p, card, pal, None);
    let compact_h = card.height() < 260.;
    let footer_h = if compact_h { 78. } else { 106. };
    let head = card.height() - footer_h;
    let radar_col = head.min((card.width() * 0.36).max(if compact_h { 88. } else { 110. }));
    let center = pos2(card.left() + radar_col * 0.5 + 14., card.top() + head * 0.5);
    let r = (radar_col * 0.34).min(head * 0.32);
    let animated = state.clock.preset() != MotionPreset::Reduced && !scan.is_hdd_queued;
    let angle = if animated {
        state.clock.motion.scan_phase() * TAU
    } else {
        0.
    };
    let tip = angle - FRAC_PI_2;
    if animated && state.clock.preset() == MotionPreset::FullMotion {
        paint_ambient_glow(&p, center, r * 1.46, scale_alpha(accent, 0.17));
        paint_ambient_glow(
            &p,
            center + Vec2::angled(tip) * r,
            20.,
            scale_alpha(accent, 0.3),
        );
    }
    for i in 0..48 {
        let dir = Vec2::angled(i as f32 * TAU / 48.);
        p.line_segment(
            [
                center + dir * (r + 9.),
                center + dir * (r + if i % 4 == 0 { 15. } else { 12. }),
            ],
            Stroke::new(1., scale_alpha(muted, 0.55)),
        );
    }
    p.circle_stroke(center, r, Stroke::new(1., scale_alpha(accent, 0.25)));
    sweep(
        &p,
        center,
        r,
        tip - 3.8,
        3.8,
        5.,
        [Color32::TRANSPARENT, accent],
    );
    sweep(
        &p,
        center,
        r * 0.72,
        1.5 - angle * 2.,
        4.3,
        3.,
        [scale_alpha(accent, 0.58), Color32::TRANSPARENT],
    );
    p.circle_filled(center + Vec2::angled(tip) * r, 3., accent);
    icon(&p, center, Icon::Scan, accent);
    let s = host.strings.as_ref();
    let x = card.left() + radar_col + 22.;
    let right = card.right() - 24.;
    let base_state_label = if scan.is_hdd_queued {
        s.scanning_status_queued_hdd()
    } else if scan.is_admin {
        s.scanning_status_admin()
    } else {
        s.scanning_status_active()
    };
    let state_label = match scan.progress.protocol_mode.as_deref() {
        Some(mode) if !mode.is_empty() => format!("{base_state_label}  ·  {mode}"),
        _ => base_state_label.into_owned(),
    };
    let state_y = if compact_h {
        card.top() + 20.
    } else {
        center.y - 37.
    };
    line(
        &p,
        pos2(x, state_y),
        (right - x).max(1.0),
        &state_label,
        title(ui, if compact_h { 13.5 } else { 15. }),
        accent,
    );
    let display_label = if host.streamer_mode {
        mask_path_for_streamer(&scan.label, s.streamer_hidden_label().as_ref())
    } else {
        scan.label.clone()
    };
    let cancel_label = s.cancel_button();
    let cancel_w = measure_button_width(ui, &cancel_label, false, 36.0, 88.0);
    let partial_label = s.stop_and_show_collected();
    let partial_w = if host.embedded_mode {
        measure_button_width(ui, &partial_label, false, 36.0, 104.0)
    } else {
        0.0
    };
    let btn_gap = 8.0;
    let avail_btns = (right - x).max(40.0);
    let (eff_cancel_w, eff_partial_w) = if host.embedded_mode {
        if cancel_w + btn_gap + partial_w <= avail_btns {
            (cancel_w, partial_w)
        } else {
            let budget = (avail_btns - btn_gap).max(20.0);
            let total = (cancel_w + partial_w).max(1.0);
            let cw = (budget * (cancel_w / total))
                .max(10.0)
                .min((budget - 10.0).max(10.0));
            let pw = (budget - cw).max(10.0);
            (cw, pw)
        }
    } else {
        (cancel_w.min(avail_btns), 0.0)
    };
    let buttons_total = if host.embedded_mode {
        eff_cancel_w + btn_gap + eff_partial_w
    } else {
        eff_cancel_w
    };
    let content_w = avail_btns;
    let stack_buttons = content_w - buttons_total - 16.0 < 150.0;

    let label_y = if compact_h {
        card.top() + 44.
    } else if stack_buttons {
        center.y - 12.
    } else {
        center.y - 6.
    };
    let label_max_w = if stack_buttons {
        content_w
    } else {
        (content_w - buttons_total - 16.0).max(40.0)
    };
    line(
        &p,
        pos2(x, label_y),
        label_max_w,
        &display_label,
        title(ui, if compact_h { 20. } else { 26. }),
        fg,
    );

    let btn_h = if compact_h { 32. } else { 36. };
    let (btn_y, btn_right) = if stack_buttons {
        let y_pos = if compact_h {
            card.top() + head - btn_h * 0.5 - 10.
        } else {
            center.y + 46.
        };
        (y_pos, (x + buttons_total).min(right))
    } else if compact_h {
        (card.top() + 44., right)
    } else {
        (center.y - 8., right)
    };
    let btn = Rect::from_center_size(
        pos2(btn_right - eff_cancel_w * 0.5, btn_y),
        vec2(eff_cancel_w, btn_h),
    );
    let mut controls = ui.new_child(egui::UiBuilder::new().id_salt(scan.id).max_rect(btn));
    if button(&mut controls, pal, btn, &cancel_label, None, Kind::Soft).clicked() {
        actions.push(ScanningAction::Cancel(scan.id));
    }
    if host.embedded_mode {
        let partial_btn = Rect::from_center_size(
            pos2(btn.left() - btn_gap - eff_partial_w * 0.5, btn_y),
            vec2(eff_partial_w, btn_h),
        );
        let mut pctrl = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("partial", scan.id))
                .max_rect(partial_btn),
        );
        if button(
            &mut pctrl,
            pal,
            partial_btn,
            &partial_label,
            None,
            Kind::Soft,
        )
        .on_hover_text(s.stop_and_show_collected_tooltip().as_ref())
        .clicked()
        {
            actions.push(ScanningAction::StopAndShowPartial(scan.id));
        }
    }
    let progress = &scan.progress;
    let raw_path = if progress.current_path.is_empty() {
        scan.target_path.to_string_lossy().into_owned()
    } else {
        progress.current_path.clone()
    };
    let path = if host.streamer_mode {
        mask_path_for_streamer(&raw_path, s.streamer_hidden_label().as_ref())
    } else {
        raw_path
    };
    let path_y = if compact_h {
        card.top() + 70.
    } else if stack_buttons {
        center.y + 14.
    } else {
        center.y + 29.
    };
    line(
        &p,
        pos2(x, path_y),
        right - x,
        &path,
        FontId::proportional(if compact_h { 12.5 } else { 14. }),
        muted,
    );
    let y = card.top() + head;
    p.hline(
        card.x_range().shrink(28.),
        y,
        Stroke::new(1., to_color32(pal.divider)),
    );
    let stats = [
        (
            s.stat_space_analyzed(),
            format_size(progress.allocated_bytes, state.size_unit),
        ),
        (s.stat_files_scanned(), format_count(progress.scanned_files)),
        (
            s.stat_scan_speed(),
            format_rate_files_per_sec(progress.files_per_sec),
        ),
    ];
    let stat_col_w = (card.width() / 3.0 - 16.0).max(24.0);
    let stat_label_y = y + if compact_h { 24. } else { 31. };
    let stat_val_y = y + if compact_h { 50. } else { 62. };
    for (i, (label, value)) in stats.into_iter().enumerate() {
        let sx = card.left() + card.width() * (i as f32 + 0.5) / 3.;
        centered_line(
            &p,
            pos2(sx, stat_label_y),
            stat_col_w,
            label.as_ref(),
            FontId::proportional(if compact_h { 12.5 } else { 14. }),
            muted,
        );
        centered_line(
            &p,
            pos2(sx, stat_val_y),
            stat_col_w,
            &value,
            title(ui, if compact_h { 18. } else { 22. }),
            fg,
        );
    }
}
