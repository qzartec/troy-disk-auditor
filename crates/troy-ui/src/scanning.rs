//! Calm Sonar / Orbital Sweep scanning screen (≤ 30 Hz, no convulsing rings).

use std::f32::consts::{FRAC_PI_2, TAU};

use crate::theme::{paint_ambient_glow, paint_card_frame};
use crate::widgets::{button, icon, line, sweep, title, Icon, Kind};
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, ScrollArea, Sense, Stroke, Ui, Vec2};
use troy_model::MotionPreset;
use troy_model::{format_rate_files_per_sec, format_size, ThemePalette};
use troy_state::{ActiveScanSession, AppState};

use crate::theme::{scale_alpha, to_color32};

/// User action emitted by [`show_scanning`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanningAction {
    Cancel(u64),
}

/// Renders active and HDD-queued scan sessions with calm orbital sweep indicators.
pub fn show_scanning(ui: &mut Ui, state: &AppState, palette: &ThemePalette) -> Vec<ScanningAction> {
    let mut actions = Vec::new();

    let single = state.active_scans.len() == 1;
    let w = ui.available_width().min(864.);
    let h = if single { 340. } else { 242. };
    let margin = if single {
        ((ui.available_height() - h) * 0.4).max(0.)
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
                render_scan_card(ui, card, scan, state, palette, &mut actions);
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
    let head = card.height() - 106.;
    let center = pos2(card.left() + head * 0.5 + 15., card.top() + head * 0.5);
    let r = head * 0.32;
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
    let x = card.left() + head + 24.;
    let right = card.right() - 30.;
    let state_label = if scan.is_hdd_queued {
        "Queued (HDD)"
    } else if scan.is_admin {
        "Scanning as administrator"
    } else {
        "Scanning"
    };
    p.text(
        pos2(x, center.y - 37.),
        Align2::LEFT_CENTER,
        state_label,
        title(ui, 15.),
        accent,
    );
    line(
        &p,
        pos2(x, center.y - 6.),
        right - x - 128.,
        &scan.label,
        title(ui, 26.),
        fg,
    );
    let btn = Rect::from_center_size(pos2(right - 50., center.y - 8.), vec2(100., 36.));
    let mut controls = ui.new_child(egui::UiBuilder::new().id_salt(scan.id).max_rect(btn));
    if button(&mut controls, pal, btn, "Cancel", None, Kind::Soft).clicked() {
        actions.push(ScanningAction::Cancel(scan.id));
    }
    let progress = &scan.progress;
    let path = if progress.current_path.is_empty() {
        scan.target_path.to_string_lossy()
    } else {
        progress.current_path.as_str().into()
    };
    line(
        &p,
        pos2(x, center.y + 29.),
        right - x,
        &path,
        FontId::proportional(14.),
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
            "Space analyzed",
            format_size(progress.allocated_bytes, state.size_unit),
        ),
        ("Files scanned", progress.scanned_files.to_string()),
        (
            "Scan speed",
            format_rate_files_per_sec(progress.files_per_sec),
        ),
    ];
    for (i, (label, value)) in stats.into_iter().enumerate() {
        let sx = card.left() + card.width() * (i as f32 + 0.5) / 3.;
        p.text(
            pos2(sx, y + 31.),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.),
            muted,
        );
        p.text(
            pos2(sx, y + 62.),
            Align2::CENTER_CENTER,
            value,
            title(ui, 22.),
            fg,
        );
    }
}
