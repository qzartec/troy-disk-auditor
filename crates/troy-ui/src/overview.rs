//! Disks Overview screen with startup-first ordering, segmented capacity gauges,
//! hover free↔used cross-fade, Alt purgeable slice, Starred Folders, Cloud Drives,
//! and OS drag-and-drop folder ingestion.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::theme::paint_ambient_glow;
use crate::widgets::{button, hover, icon, line, sweep, title, Icon, Kind};
use egui::{
    pos2, vec2, Align, Align2, Color32, Context, CornerRadius, FontId, Key, Layout, Painter, Pos2,
    Rect, RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, Window,
};
use std::f32::consts::{FRAC_PI_2, TAU};
use troy_model::{format_size, DiskInfo, DriveMediaType, SourceKind, ThemePalette};
use troy_model::{GaugeLevel, MotionPreset};
use troy_platform::NetworkConnectResult;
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
    OpenNetworkFolderDialog,
    RevealPath(PathBuf),
    UnstarFolder(PathBuf),
    DropPaths(Vec<PathBuf>),
}

/// Thread-safe callback verifying/authenticating a local or UNC network folder path.
pub type NetworkFolderConnectFn =
    Arc<dyn Fn(&Path, Option<&str>, Option<&str>) -> NetworkConnectResult + Send + Sync>;

type PendingConnectSlot = Arc<Mutex<Option<(PathBuf, NetworkConnectResult)>>>;

/// Interactive state for the "Scan Local or Network Folder" dialog opened from Storage overview.
#[derive(Debug, Clone, Default)]
pub struct NetworkFolderDialogState {
    pub path_input: String,
    pub use_credentials: bool,
    pub username: String,
    pub password: String,
    pub show_password: bool,
    pub error: Option<String>,
    pending_connect: Option<PendingConnectSlot>,
}

impl NetworkFolderDialogState {
    /// Creates a new dialog pre-filled with the given folder or UNC share path.
    #[must_use]
    pub fn with_path(path_input: String) -> Self {
        Self {
            path_input,
            ..Self::default()
        }
    }

    /// Returns `true` while a background SMB authentication/probe call is in flight.
    #[must_use]
    pub fn is_connecting(&self) -> bool {
        self.pending_connect.is_some()
    }
}

/// Outcome emitted by [`show_network_folder_dialog`] each frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkFolderDialogOutcome {
    KeepOpen,
    Cancelled,
    Confirmed(PathBuf),
}

/// Normalizes and validates a user-entered local or UNC network folder path.
///
/// Trims whitespace and surrounding quotes, normalizes forward slashes in UNC paths
/// (`//server/share` -> `\\server\share`), and verifies that UNC paths include both
/// a server host and a share name.
pub fn normalize_scan_folder_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err("Enter a folder or network share path, or click Browse…".to_string());
    }

    let is_unc_like = trimmed.starts_with("\\\\") || trimmed.starts_with("//");
    if is_unc_like {
        let normalized = trimmed.replace('/', "\\");
        let after_prefix = if let Some(rest) = normalized.strip_prefix("\\\\?\\") {
            if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case("unc\\") {
                &rest[4..]
            } else {
                return Ok(PathBuf::from(normalized));
            }
        } else if normalized.starts_with("\\\\.\\") {
            return Err("Device namespace paths cannot be scanned directly.".to_string());
        } else {
            normalized.trim_start_matches('\\')
        };

        let mut parts = after_prefix.split('\\').filter(|s| !s.is_empty());
        let server = parts.next();
        let share = parts.next();
        if server.is_none() || share.is_none() {
            return Err(
                "Include both server and share name (for example: \\\\server\\share)."
                    .to_string(),
            );
        }
        return Ok(PathBuf::from(normalized));
    }

    #[cfg(windows)]
    {
        Ok(PathBuf::from(trimmed.replace('/', "\\")))
    }
    #[cfg(not(windows))]
    {
        Ok(PathBuf::from(trimmed))
    }
}

/// Renders the modal dialog allowing the user to browse for a local/network folder,
/// enter a UNC share path (`\\server\share\folder`), and authenticate with username/password
/// when required by the remote server.
pub fn show_network_folder_dialog(
    ctx: &Context,
    dialog: &mut NetworkFolderDialogState,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    connector: Option<&NetworkFolderConnectFn>,
) -> NetworkFolderDialogOutcome {
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        dialog.password.clear();
        return NetworkFolderDialogOutcome::Cancelled;
    }

    // Poll any in-flight background SMB authentication/reachability check.
    if let Some(slot) = &dialog.pending_connect {
        let finished = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some((path, res)) = finished {
            dialog.pending_connect = None;
            match res {
                NetworkConnectResult::Ready => {
                    dialog.password.clear();
                    return NetworkFolderDialogOutcome::Confirmed(path);
                }
                NetworkConnectResult::AuthRequired(msg) => {
                    dialog.use_credentials = true;
                    dialog.error = Some(msg);
                }
                NetworkConnectResult::Failed(msg) => {
                    dialog.error = Some(msg);
                }
            }
        }
    }

    let mut outcome = NetworkFolderDialogOutcome::KeepOpen;
    let mut is_open = true;
    let connecting = dialog.is_connecting();
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let err_col = to_color32(palette.critical);

    let dialog_h = if dialog.use_credentials { 320.0 } else { 236.0 };

    Window::new("Scan Local or Network Folder")
        .open(&mut is_open)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .min_size([520.0, dialog_h])
        .max_width(520.0)
        .frame(
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            ui.label(
                RichText::new("Enter a local folder, mapped drive, or UNC network share:")
                    .strong()
                    .color(primary),
            );
            ui.add_space(8.0);
            let mut submit = false;
            ui.horizontal(|ui| {
                let edit = ui.add_enabled(
                    !connecting,
                    egui::TextEdit::singleline(&mut dialog.path_input)
                        .desired_width(ui.available_width() - 108.0)
                        .hint_text(r"\\server\share\folder or D:\Data"),
                );
                if edit.changed() {
                    dialog.error = None;
                }
                if !connecting && edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                }
                if ui
                    .add_enabled(
                        !connecting,
                        egui::Button::new("Browse…").min_size(Vec2::new(100.0, 28.0)),
                    )
                    .on_hover_text("Open system folder picker (supports local and network folders)")
                    .clicked()
                {
                    if let Some(picker) = pick_folder.as_mut() {
                        if let Some(dir) = picker() {
                            dialog.path_input = dir.to_string_lossy().into_owned();
                            dialog.error = None;
                        }
                    }
                }
            });

            ui.add_space(8.0);
            ui.add_enabled(
                !connecting,
                egui::Checkbox::new(
                    &mut dialog.use_credentials,
                    RichText::new("Requires username & password").color(primary),
                ),
            );

            if dialog.use_credentials {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [82.0, 26.0],
                        egui::Label::new(RichText::new("Username:").small().color(muted)),
                    );
                    let u_edit = ui.add_enabled(
                        !connecting,
                        egui::TextEdit::singleline(&mut dialog.username)
                            .desired_width(ui.available_width())
                            .hint_text(r"DOMAIN\user or username"),
                    );
                    if u_edit.changed() {
                        dialog.error = None;
                    }
                    if !connecting && u_edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                    {
                        submit = true;
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [82.0, 26.0],
                        egui::Label::new(RichText::new("Password:").small().color(muted)),
                    );
                    let p_edit = ui.add_enabled(
                        !connecting,
                        egui::TextEdit::singleline(&mut dialog.password)
                            .password(!dialog.show_password)
                            .desired_width(ui.available_width() - 62.0)
                            .hint_text("Password"),
                    );
                    if p_edit.changed() {
                        dialog.error = None;
                    }
                    if !connecting && p_edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                    {
                        submit = true;
                    }
                    let toggle_lbl = if dialog.show_password { "Hide" } else { "Show" };
                    if ui
                        .add_enabled(
                            !connecting,
                            egui::Button::new(toggle_lbl).min_size(Vec2::new(54.0, 26.0)),
                        )
                        .clicked()
                    {
                        dialog.show_password = !dialog.show_password;
                    }
                });
            }

            ui.add_space(6.0);
            if connecting {
                ui.label(
                    RichText::new("Connecting to folder / authenticating…")
                        .small()
                        .italics()
                        .color(accent),
                );
            } else if let Some(ref err) = dialog.error {
                ui.label(RichText::new(err).small().color(err_col));
            } else {
                ui.label(
                    RichText::new(
                        "If a network share requires authentication, username and password fields open automatically.",
                    )
                    .small()
                    .color(muted),
                );
            }

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new("Cancel").min_size(Vec2::new(92.0, 30.0)))
                    .clicked()
                {
                    outcome = NetworkFolderDialogOutcome::Cancelled;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let btn_text = if connecting {
                        "Connecting…"
                    } else if dialog.use_credentials {
                        "Connect & Scan"
                    } else {
                        "Scan Folder"
                    };
                    let scan_btn = egui::Button::new(
                        RichText::new(btn_text).strong().color(Color32::WHITE),
                    )
                    .fill(accent)
                    .min_size(Vec2::new(136.0, 30.0));
                    if ui.add_enabled(!connecting, scan_btn).clicked() {
                        submit = true;
                    }
                });
            });

            if submit && !connecting {
                match normalize_scan_folder_path(&dialog.path_input) {
                    Ok(path) => {
                        if dialog.use_credentials && dialog.username.trim().is_empty() {
                            dialog.error = Some(
                                "Enter a username (or uncheck 'Requires username & password')."
                                    .to_string(),
                            );
                        } else if let Some(conn) = connector {
                            let slot: PendingConnectSlot = Arc::new(Mutex::new(None));
                            dialog.pending_connect = Some(Arc::clone(&slot));
                            dialog.error = None;
                            let conn = Arc::clone(conn);
                            let user = dialog
                                .use_credentials
                                .then(|| dialog.username.trim().to_string());
                            let pass = dialog.use_credentials.then(|| dialog.password.clone());
                            let repaint_ctx = ctx.clone();
                            let _ = thread::Builder::new()
                                .name("troy-net-connect".to_string())
                                .spawn(move || {
                                    let res = conn(&path, user.as_deref(), pass.as_deref());
                                    *slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some((path, res));
                                    repaint_ctx.request_repaint();
                                });
                        } else {
                            dialog.password.clear();
                            outcome = NetworkFolderDialogOutcome::Confirmed(path);
                        }
                    }
                    Err(err) => dialog.error = Some(err),
                }
            }
        });

    if !is_open || outcome == NetworkFolderDialogOutcome::Cancelled {
        dialog.password.clear();
        return NetworkFolderDialogOutcome::Cancelled;
    }
    outcome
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
    .on_hover_text("Choose any local or network folder to scan")
    .clicked()
    {
        actions.push(OverviewAction::ScanFolder);
    }
    let net_btn = Rect::from_center_size(pos2(scan.left() - 82., y), vec2(144., 42.));
    if button(
        ui,
        pal,
        net_btn,
        "Network Path…",
        Some(Icon::Folder),
        Kind::Soft,
    )
    .on_hover_text("Scan a UNC network share (\\\\server\\share) or custom path")
    .clicked()
    {
        actions.push(OverviewAction::OpenNetworkFolderDialog);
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
        drop.center() - vec2(0., 18. + over * 3.),
        Icon::Folder,
        accent,
    );
    p.text(
        drop.center() + vec2(0., 6.),
        Align2::CENTER_CENTER,
        if dropping {
            "Release to scan"
        } else {
            "Click to choose or drop a folder"
        },
        title(ui, 14.),
        muted.lerp_to_gamma(accent, over),
    );
    p.text(
        drop.center() + vec2(0., 24.),
        Align2::CENTER_CENTER,
        r"Local or network (\\server\share)",
        FontId::proportional(11.5),
        scale_alpha(muted, 0.85),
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


