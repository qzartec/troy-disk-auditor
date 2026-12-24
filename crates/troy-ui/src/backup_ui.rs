//! Owner multi-filter bar, Backup configuration/confirmation modal, and
//! bottom-right asynchronous Task Queue progress overlay with dual-layer bars.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use egui::{
    vec2, Align, Align2, Color32, Context, CornerRadius, Layout, Rect, RichText, ScrollArea, Sense,
    Stroke, Ui, Vec2, Window,
};
use troy_model::{format_size, SizeUnit, ThemePalette};
use troy_platform::{
    connect_network_folder, default_backup_name_for_sources, extract_unc_share_root,
    query_available_space, resolve_backup_target_path, resolve_backup_target_path_for_kind,
    validate_backup_request_with_endpoint_info, BackupMode, BackupRequest, BackupSourceItem,
    NetworkConnectResult, TaskQueueSnapshot, TaskStatus, ZipCompressionLevel,
};
use troy_state::AppState;

use crate::host::{
    mask_path_for_streamer, RemoteBrowseOutcome, RemoteDestinationSelection, RemoteDirEntry,
    TroyUiHostConfig,
};
use crate::overview::NetworkFolderConnectFn;
use crate::strings::{DefaultEnglishStrings, TroyStrings};
use crate::theme::{scale_alpha, to_color32};

/// User action emitted by [`show_owner_filter_bar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerFilterAction {
    ToggleOwner(u16),
    SelectAll,
    ClearAll,
    /// Opt-in request to index file owners (used for deferred Network/SMB scans).
    RequestIndexOwners,
}

/// Renders the vertical Owner multi-filter panel positioned above the map legend.
pub fn show_owner_filter_bar(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
) -> Vec<OwnerFilterAction> {
    show_owner_filter_bar_with_strings(ui, state, palette, &DefaultEnglishStrings)
}

/// Renders the vertical Owner multi-filter panel with localized [`TroyStrings`].
pub fn show_owner_filter_bar_with_strings(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> Vec<OwnerFilterAction> {
    let mut actions = Vec::new();
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let primary = to_color32(palette.text_primary);

    egui::Frame::NONE
        .fill(scale_alpha(to_color32(palette.surface), 0.92))
        .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let filter_active = state.is_owner_filter_active();
            ui.allocate_ui_with_layout(
                vec2(ui.available_width().max(1.0), 24.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                if ui
                    .add_enabled(
                        filter_active,
                        egui::Button::new(strings.show_all_button().as_ref()).small(),
                    )
                    .on_hover_text(strings.show_all_owners_tooltip().as_ref())
                    .clicked()
                {
                    actions.push(OwnerFilterAction::SelectAll);
                }
                let title_w = ui.available_width().max(32.0);
                ui.allocate_ui_with_layout(
                    vec2(title_w, 20.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_max_width(title_w);
                        ui.add(
                            egui::Label::new(
                                RichText::new(strings.owners_header().as_ref())
                                    .strong()
                                    .color(primary),
                            )
                            .truncate(),
                        );
                    },
                );
            },
            );

            if state.owner_indexing && state.owner_totals.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(strings.indexing_owners().as_ref())
                        .small()
                        .italics()
                        .color(muted),
                );
                return;
            }

            ui.label(
                RichText::new(if filter_active {
                    strings.owners_selected_count(state.selected_owners.len())
                } else {
                    strings.owners_all_shown_hint().into_owned()
                })
                .small()
                .color(if filter_active { accent } else { muted }),
            );

            ui.add_space(4.0);
            let list_max_h = ui.available_height().max(44.0);
            ScrollArea::vertical()
                .id_salt("owner_filter_scroll")
                .max_height(list_max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let row_w = ui.available_width().max(80.0);
                    for (owner_idx, name, bytes) in &state.owner_totals {
                        let checked = state.selected_owners.contains(owner_idx);
                        let size_str = format_size(*bytes, state.size_unit);
                        let fill = if checked {
                            scale_alpha(accent, 0.20)
                        } else {
                            scale_alpha(muted, 0.08)
                        };
                        let stroke = if checked {
                            Stroke::new(1.0, scale_alpha(accent, 0.75))
                        } else {
                            Stroke::new(1.0, scale_alpha(muted, 0.25))
                        };
                        let text_color = if checked || !filter_active {
                            primary
                        } else {
                            muted
                        };

                        let (row_rect, resp) =
                            ui.allocate_exact_size(vec2(row_w, 24.0), Sense::click());
                        let resp = resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(format!("{name}  ·  {size_str}"));
                        ui.painter().rect(
                            row_rect,
                            CornerRadius::same(7),
                            fill,
                            stroke,
                            egui::StrokeKind::Inside,
                        );

                        let inner_rect = row_rect.shrink2(vec2(6.0, 2.0));
                        let mut row_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(inner_rect)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        let name_w = (inner_rect.width() - 56.0).max(40.0);
                        row_ui.allocate_ui_with_layout(
                            vec2(name_w, 20.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_max_width(name_w);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!(
                                            "{} {name}",
                                            if checked { "[x]" } else { "[ ]" }
                                        ))
                                        .small()
                                        .color(text_color),
                                    )
                                    .truncate()
                                    .selectable(false),
                                );
                            },
                        );
                        row_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&size_str).small().monospace().color(muted),
                                )
                                .selectable(false),
                            );
                        });

                        if resp.clicked() {
                            actions.push(OwnerFilterAction::ToggleOwner(*owner_idx));
                        }
                    }
                });
        });

    actions
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiskProbeKey {
    destination_dir: PathBuf,
    target_path: PathBuf,
}

#[derive(Debug, Clone)]
struct DiskProbeResult {
    key: DiskProbeKey,
    dest_is_dir: bool,
    available_bytes: Option<u64>,
    target_exists: bool,
    auth_required: Option<String>,
}

#[derive(Debug, Default)]
struct DiskProbeCache {
    requested: Option<DiskProbeKey>,
    result: Option<DiskProbeResult>,
}

type PendingBackupAuthSlot = Arc<Mutex<Option<NetworkConnectResult>>>;

/// Interactive state for the Backup modal dialog (supports local drives and SMB/UNC network shares).
#[derive(Debug, Clone)]
pub struct BackupDialogState {
    pub sources: Vec<BackupSourceItem>,
    pub destination_dir: String,
    pub is_zip: bool,
    pub compression: ZipCompressionLevel,
    pub folder_name: String,
    pub archive_name: String,
    pub delete_originals_after: bool,
    pub confirming: bool,
    pub prefilled_from_saved: bool,
    pub prefilled_dir_missing: bool,
    pub use_credentials: bool,
    pub username: String,
    pub password: String,
    pub show_password: bool,
    pub auth_error: Option<String>,
    /// When `true` (and a [`crate::DestinationPickerProvider`] is supplied by host),
    /// selects a host-provided saved connection instead of a local/UNC path.
    pub use_saved_connection: bool,
    pub selected_profile_id: Option<String>,
    pub remote_path: String,
    pub remote_entries: Vec<RemoteDirEntry>,
    pub remote_browse_error: Option<String>,
    pub remote_auth_required: bool,
    pub remote_inline_password: String,
    pub remote_show_password: bool,
    pub remote_free_space: Option<Option<u64>>,
    pub remote_browsing: bool,
    remote_loaded_key: Option<(String, String)>,
    pending_auth: Option<PendingBackupAuthSlot>,
    disk_probe: Arc<Mutex<DiskProbeCache>>,
}

impl BackupDialogState {
    /// Creates a new dialog initialized with the staged Collector items.
    #[must_use]
    pub fn from_sources(sources: Vec<BackupSourceItem>) -> Self {
        let folder_name = default_backup_name_for_sources(BackupMode::Copy, &sources);
        let archive_name = default_backup_name_for_sources(
            BackupMode::Zip(ZipCompressionLevel::Medium),
            &sources,
        );
        Self {
            sources,
            destination_dir: String::new(),
            is_zip: false,
            compression: ZipCompressionLevel::Medium,
            folder_name,
            archive_name,
            delete_originals_after: false,
            confirming: false,
            prefilled_from_saved: false,
            prefilled_dir_missing: false,
            use_credentials: false,
            username: String::new(),
            password: String::new(),
            show_password: false,
            auth_error: None,
            use_saved_connection: false,
            selected_profile_id: None,
            remote_path: "/".to_string(),
            remote_entries: Vec::new(),
            remote_browse_error: None,
            remote_auth_required: false,
            remote_inline_password: String::new(),
            remote_show_password: false,
            remote_free_space: None,
            remote_browsing: false,
            remote_loaded_key: None,
            pending_auth: None,
            disk_probe: Arc::new(Mutex::new(DiskProbeCache::default())),
        }
    }

    /// Returns `true` while a background network authentication call or remote folder browse is in flight.
    #[must_use]
    pub fn is_authenticating(&self) -> bool {
        self.pending_auth.is_some() || self.remote_browsing
    }

    /// Invalidates cached disk probe results so the destination is re-checked immediately.
    fn invalidate_probe(&self) {
        let mut cache = self.disk_probe.lock().unwrap_or_else(|e| e.into_inner());
        cache.requested = None;
        cache.result = None;
    }

    /// Queries cached disk probe results or dispatches a non-blocking background probe
    /// so the UI thread never stalls on `GetDiskFreeSpaceExW` / SMB reachability checks.
    fn poll_disk_probe(
        &mut self,
        ctx: &Context,
        req: &BackupRequest,
        connector: Option<&NetworkFolderConnectFn>,
    ) -> (Option<bool>, Option<u64>, bool, Option<String>) {
        if req.destination_dir.as_os_str().is_empty() {
            return (Some(false), None, false, None);
        }
        let key = DiskProbeKey {
            destination_dir: req.destination_dir.clone(),
            target_path: resolve_backup_target_path(req),
        };
        let mut cache = self.disk_probe.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref res) = cache.result {
            if res.key == key {
                return (
                    Some(res.dest_is_dir),
                    res.available_bytes,
                    res.target_exists,
                    res.auth_required.clone(),
                );
            }
        }
        if cache.requested.as_ref() != Some(&key) {
            cache.requested = Some(key.clone());
            let probe_arc = Arc::clone(&self.disk_probe);
            let repaint_ctx = ctx.clone();
            let conn = connector.cloned();
            let _ = thread::Builder::new()
                .name("troy-disk-probe".to_string())
                .spawn(move || {
                    let connect_res = if let Some(ref c) = conn {
                        c(&key.destination_dir, None, None)
                    } else {
                        connect_network_folder(&key.destination_dir, None, None)
                    };
                    let (dest_is_dir, available_bytes, target_exists, auth_required) =
                        match connect_res {
                            NetworkConnectResult::Ready => {
                                let avail = query_available_space(&key.destination_dir).ok();
                                let exists = key.target_path.exists();
                                (true, avail, exists, None)
                            }
                            NetworkConnectResult::AuthRequired(msg) => (false, None, false, Some(msg)),
                            NetworkConnectResult::Failed(_) => (false, None, false, None),
                        };
                    {
                        let mut guard = probe_arc.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.requested.as_ref() == Some(&key) {
                            guard.result = Some(DiskProbeResult {
                                key,
                                dest_is_dir,
                                available_bytes,
                                target_exists,
                                auth_required,
                            });
                        }
                    }
                    repaint_ctx.request_repaint();
                });
        }
        (None, None, false, None)
    }

    /// Builds a [`BackupRequest`] from the current dialog fields, normalizing quotes and
    /// forward slashes in UNC network paths (`//server/share` -> `\\server\share`).
    #[must_use]
    pub fn to_request(&self) -> BackupRequest {
        let mode = if self.is_zip {
            BackupMode::Zip(self.compression)
        } else {
            BackupMode::Copy
        };
        let target_name = if self.is_zip {
            self.archive_name.clone()
        } else {
            self.folder_name.clone()
        };
        let raw_dir = self.destination_dir.trim().trim_matches('"').trim();
        let dest_dir = if raw_dir.starts_with("\\\\") || raw_dir.starts_with("//") {
            PathBuf::from(raw_dir.replace('/', "\\"))
        } else {
            PathBuf::from(raw_dir)
        };
        BackupRequest {
            destination_dir: dest_dir,
            target_name,
            mode,
            sources: self.sources.clone(),
            delete_originals_after: self.delete_originals_after,
        }
    }
}

/// Outcome returned by [`show_backup_dialog`] on each frame.
pub enum BackupDialogOutcome {
    KeepOpen,
    Cancelled,
    Confirmed(BackupRequest),
    /// Confirmed backup targeting a host-provided saved remote connection (SSH/SFTP/FTP/S3/SMB).
    ConfirmedRemote {
        request: BackupRequest,
        destination: RemoteDestinationSelection,
    },
}

/// Renders the Backup modal dialog (directory picker, network share credentials,
/// live free-space check, Copy vs ZIP + 5 compression levels, and confirmation step).
pub fn show_backup_dialog(
    ctx: &Context,
    dialog: &mut BackupDialogState,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
) -> BackupDialogOutcome {
    show_backup_dialog_with_connector(ctx, dialog, size_unit, palette, pick_folder, None)
}

/// Renders the Backup modal dialog using an optional custom network connector (for tests/runtime).
pub fn show_backup_dialog_with_connector(
    ctx: &Context,
    dialog: &mut BackupDialogState,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    connector: Option<&NetworkFolderConnectFn>,
) -> BackupDialogOutcome {
    show_backup_dialog_with_host(
        ctx,
        dialog,
        size_unit,
        palette,
        pick_folder,
        connector,
        &TroyUiHostConfig::default(),
    )
}

/// Computes the current directory's display name (for the first row of the remote folder tree)
/// and its parent path (`None` when already at the root).
fn remote_dir_display_and_parent(remote_path: &str) -> (String, Option<String>) {
    let raw = remote_path.trim();
    if raw.is_empty() || raw == "/" {
        return ("/".to_string(), None);
    }
    if raw.contains('\\') {
        let trimmed = raw.trim_end_matches(['\\', '/']);
        if let Some(unc_body) = trimmed.strip_prefix("\\\\") {
            let parts: Vec<&str> = unc_body.split('\\').filter(|s| !s.is_empty()).collect();
            if parts.len() <= 2 {
                return (trimmed.to_string(), None);
            }
            let leaf = parts.last().copied().unwrap_or(trimmed).to_string();
            let parent = format!("\\\\{}", parts[..parts.len() - 1].join("\\"));
            return (leaf, Some(parent));
        }
        if trimmed.len() == 2 && trimmed.ends_with(':') {
            return (format!("{trimmed}\\"), None);
        }
        if let Some((par, leaf)) = trimmed.rsplit_once('\\') {
            let parent = if par.len() == 2 && par.ends_with(':') {
                format!("{par}\\")
            } else {
                par.to_string()
            };
            return (leaf.to_string(), Some(parent));
        }
        return (trimmed.to_string(), None);
    }
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        return ("/".to_string(), None);
    }
    if raw.starts_with('/') {
        match trimmed.rsplit_once('/') {
            Some(("", leaf)) => (leaf.to_string(), Some("/".to_string())),
            Some((par, leaf)) => (leaf.to_string(), Some(par.to_string())),
            None => (trimmed.to_string(), Some("/".to_string())),
        }
    } else {
        match trimmed.rsplit_once('/') {
            Some((par, leaf)) => (leaf.to_string(), Some(par.to_string())),
            None => (trimmed.to_string(), Some(String::new())),
        }
    }
}

/// Renders the Backup modal dialog honoring [`TroyUiHostConfig`] (optional saved-connection
/// [`crate::DestinationPickerProvider`], subfolder browser, inline password prompt, Streamer Mode,
/// and localized [`TroyStrings`]).
#[allow(clippy::too_many_arguments)]
pub fn show_backup_dialog_with_host(
    ctx: &Context,
    dialog: &mut BackupDialogState,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    connector: Option<&NetworkFolderConnectFn>,
    host: &TroyUiHostConfig,
) -> BackupDialogOutcome {
    let mut outcome = BackupDialogOutcome::KeepOpen;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        dialog.password.clear();
        dialog.remote_inline_password.clear();
        return BackupDialogOutcome::Cancelled;
    }

    let s = host.strings.as_ref();
    let has_remote_picker = host.destination_picker.is_some();
    if !has_remote_picker {
        dialog.use_saved_connection = false;
    }
    let remote_profiles = host
        .destination_picker
        .as_deref()
        .map(|p| p.list_profiles())
        .unwrap_or_default();

    // Poll any in-flight background SMB authentication call.
    if let Some(slot) = &dialog.pending_auth {
        let finished = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(res) = finished {
            dialog.pending_auth = None;
            match res {
                NetworkConnectResult::Ready => {
                    dialog.password.clear();
                    dialog.auth_error = None;
                    dialog.use_credentials = false;
                    dialog.invalidate_probe();
                }
                NetworkConnectResult::AuthRequired(msg) | NetworkConnectResult::Failed(msg) => {
                    dialog.use_credentials = true;
                    dialog.auth_error = Some(msg);
                }
            }
        }
    }

    let mut is_open = true;
    let mut req = dialog.to_request();
    let (mut dest_is_dir, mut available_bytes, mut target_exists, auth_required) =
        if dialog.use_saved_connection {
            (Some(true), dialog.remote_free_space.flatten(), false, None)
        } else {
            dialog.poll_disk_probe(ctx, &req, connector)
        };
    let is_unc_dest = !dialog.use_saved_connection
        && extract_unc_share_root(&req.destination_dir).is_some();
    if let Some(ref auth_msg) = auth_required {
        dialog.use_credentials = true;
        if dialog.auth_error.is_none() {
            dialog.auth_error = Some(auth_msg.clone());
        }
        dialog.prefilled_from_saved = false;
    } else if !dialog.use_saved_connection
        && dialog.prefilled_from_saved
        && dest_is_dir == Some(false)
        && !is_unc_dest
    {
        // Clear missing local saved directory so the user starts cleanly; keep UNC paths so
        // the user can inspect or authenticate to them.
        dialog.prefilled_from_saved = false;
        dialog.prefilled_dir_missing = true;
        dialog.destination_dir.clear();
        req = dialog.to_request();
        dest_is_dir = Some(false);
        available_bytes = None;
        target_exists = false;
    } else if dest_is_dir == Some(true) {
        dialog.prefilled_from_saved = false;
        dialog.auth_error = None;
    }

    if dialog.use_saved_connection {
        let valid_current = dialog.selected_profile_id.as_deref().is_some_and(|id| {
            remote_profiles
                .iter()
                .any(|p| p.id == id && p.blocked_by_policy.is_none())
        });
        if !valid_current {
            if let Some(first) = remote_profiles
                .iter()
                .find(|p| p.blocked_by_policy.is_none())
            {
                dialog.selected_profile_id = Some(first.id.clone());
                dialog.remote_path = first.default_path.clone();
                dialog.remote_auth_required = first.requires_password_prompt;
                dialog.remote_browse_error = None;
                dialog.remote_entries.clear();
                dialog.remote_free_space = None;
                dialog.remote_browsing = false;
                dialog.remote_loaded_key = None;
            }
        }
    }

    let mut selected_profile = dialog
        .selected_profile_id
        .as_deref()
        .and_then(|id| remote_profiles.iter().find(|p| p.id == id))
        .cloned();
    let saved_is_smb = selected_profile
        .as_ref()
        .is_some_and(|p| p.protocol.eq_ignore_ascii_case("SMB"));
    if dialog.use_saved_connection {
        let trimmed = dialog.remote_path.trim();
        req.destination_dir = if trimmed.is_empty() {
            PathBuf::from("/")
        } else if !saved_is_smb {
            PathBuf::from(trimmed.replace('\\', "/"))
        } else {
            PathBuf::from(trimmed)
        };
    }

    let authenticating = dialog.is_authenticating();
    let probe_pending = !dialog.use_saved_connection
        && dest_is_dir.is_none()
        && !req.destination_dir.as_os_str().is_empty();
    let source_is_remote = host
        .source_info
        .as_ref()
        .is_some_and(crate::host::HostSourceInfo::is_remote);
    let same_endpoint = !source_is_remote && !dialog.use_saved_connection;
    let mut validation = validate_backup_request_with_endpoint_info(
        &req,
        dest_is_dir,
        available_bytes,
        target_exists,
        same_endpoint,
    );
    if dialog.use_saved_connection {
        if !saved_is_smb {
            validation.resolved_target_path =
                resolve_backup_target_path_for_kind(&req, troy_model::SourceKind::CloudRemote);
        }
        let target_name = req.target_name.trim();
        let target_name_invalid = target_name == "."
            || target_name == ".."
            || target_name.chars().any(|c| {
                matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                    || c.is_control()
            });
        // Override local-only free-space error when targeting a saved remote connection.
        validation.error = None;
        if req.sources.is_empty() {
            validation.error = Some("No items staged for backup.".to_string());
        } else if selected_profile.is_none() {
            validation.error = Some("Select a saved destination connection.".to_string());
        } else if let Some(ref prof) = selected_profile {
            if let Some(ref reason) = prof.blocked_by_policy {
                validation.error = Some(reason.clone());
            } else if (prof.requires_password_prompt || dialog.remote_auth_required)
                && dialog.remote_inline_password.is_empty()
            {
                validation.error = Some("Enter password / passphrase for this connection.".to_string());
            } else if target_name.is_empty() {
                validation.error = Some("Please enter a target name.".to_string());
            } else if target_name_invalid {
                validation.error = Some(
                    "Target name contains invalid characters (< > : \" / \\ | ? *).".to_string(),
                );
            }
        }
    }
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let ok_color = Color32::from_rgb(52, 199, 89);
    let warn_color = to_color32(palette.warning);
    let err_color = to_color32(palette.critical);

    let show_creds_panel = !dialog.confirming
        && !dialog.use_saved_connection
        && (dialog.use_credentials || auth_required.is_some());
    let win_h: f32 = if dialog.use_saved_connection && !dialog.confirming {
        615.0
    } else if show_creds_panel {
        548.0
    } else if !dialog.confirming && is_unc_dest {
        470.0
    } else {
        440.0
    };
    let vp = ctx.input(|i| i.viewport_rect());
    let max_win_w = 540.0_f32.min((vp.width() - 24.0).max(320.0));
    let max_win_h = (vp.height() - 24.0).max(260.0);
    let target_h = win_h.min(max_win_h);
    let default_pos = egui::Pos2::new(
        (vp.center().x - max_win_w * 0.5).max(vp.left() + 12.0),
        (vp.center().y - target_h * 0.5).max(vp.top() + 12.0),
    );

    let win_title = if dialog.confirming {
        s.confirm_backup_title()
    } else {
        s.backup_dialog_title()
    };
    Window::new(win_title.as_ref())
    .open(&mut is_open)
    .collapsible(false)
    .resizable(false)
    .movable(true)
    .order(egui::Order::Middle)
    .default_pos(default_pos)
    .default_size([max_win_w, target_h])
    .max_width(max_win_w)
    .max_height(max_win_h)
    .frame(
        egui::Frame::NONE
            .fill(to_color32(palette.surface))
            .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::same(16)),
    )
    .show(ctx, |ui| {
        let total_size = format_size(validation.required_bytes, size_unit);
        ui.label(
            RichText::new(s.backup_selected_summary(dialog.sources.len(), &total_size))
                .strong()
                .color(primary),
        );
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        let body_max_h = (max_win_h - 156.0).max(110.0);
        if !dialog.confirming {
            ScrollArea::vertical()
                .id_salt("backup_setup_body_scroll")
                .max_height(body_max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
            if has_remote_picker {
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(
                            !dialog.use_saved_connection,
                            s.dest_tab_local_unc().as_ref(),
                        )
                        .clicked()
                    {
                        dialog.use_saved_connection = false;
                    }
                    if ui
                        .selectable_label(
                            dialog.use_saved_connection,
                            s.dest_tab_saved_connection().as_ref(),
                        )
                        .clicked()
                    {
                        dialog.use_saved_connection = true;
                        if dialog.selected_profile_id.is_none() {
                            if let Some(first) = remote_profiles
                                .iter()
                                .find(|p| p.blocked_by_policy.is_none())
                            {
                                dialog.selected_profile_id = Some(first.id.clone());
                                dialog.remote_path = first.default_path.clone();
                                dialog.remote_auth_required = first.requires_password_prompt;
                                dialog.remote_loaded_key = None;
                            }
                        }
                    }
                });
                ui.add_space(6.0);
            }

            if dialog.use_saved_connection {
                if remote_profiles.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(s.saved_connection_label().as_ref()).color(muted));
                        ui.label(
                            RichText::new(s.no_saved_connections().as_ref())
                                .small()
                                .color(muted),
                        );
                    });
                } else {
                    let format_profile_label =
                        |prof: &crate::host::SavedDestinationProfile| -> String {
                            if host.streamer_mode {
                                format!(
                                    "{} · {}",
                                    prof.protocol,
                                    s.streamer_hidden_label()
                                )
                            } else {
                                format!("[{}] {}", prof.protocol, prof.name)
                            }
                        };
                    let selected_text = selected_profile
                        .as_ref()
                        .map(format_profile_label)
                        .unwrap_or_else(|| "—".to_string());
                    let mut picked_profile: Option<crate::host::SavedDestinationProfile> = None;
                    ui.horizontal(|ui| {
                        let conn_lbl = ui.label(
                            RichText::new(s.saved_connection_label().as_ref()).color(muted),
                        );
                        let combo_w = ui.available_width().max(160.0);
                        let combo_resp = egui::ComboBox::from_id_salt("backup_remote_profile_combo")
                            .width(combo_w)
                            .height(240.0)
                            .truncate()
                            .selected_text(selected_text)
                            .show_ui(ui, |ui| {
                                for prof in &remote_profiles {
                                    let is_sel = dialog.selected_profile_id.as_deref()
                                        == Some(prof.id.as_str());
                                    let blocked = prof.blocked_by_policy.is_some();
                                    let shown_name = format_profile_label(prof);
                                    let mut resp = ui.add_enabled(
                                        !blocked,
                                        egui::Button::selectable(is_sel, shown_name),
                                    );
                                    if let Some(ref reason) = prof.blocked_by_policy {
                                        resp = resp.on_disabled_hover_text(reason);
                                    }
                                    if resp.clicked() {
                                        picked_profile = Some(prof.clone());
                                    }
                                }
                            });
                        combo_resp.response.labelled_by(conn_lbl.id);
                    });
                    if let Some(prof) = picked_profile {
                        dialog.selected_profile_id = Some(prof.id.clone());
                        dialog.remote_path = prof.default_path.clone();
                        dialog.remote_auth_required = prof.requires_password_prompt;
                        dialog.remote_inline_password.clear();
                        dialog.remote_browse_error = None;
                        dialog.remote_entries.clear();
                        dialog.remote_free_space = None;
                        dialog.remote_browsing = false;
                        dialog.remote_loaded_key = None;
                        selected_profile = Some(prof);
                    }
                }

                ui.add_space(6.0);
                let remote_path_lbl = ui.label(RichText::new(s.remote_path_label().as_ref()).color(muted));
                let mut trigger_browse = false;
                let mut path_edit_focused = false;
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width().max(1.0), 26.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                    if ui
                        .add(
                            egui::Button::new(s.browse_button().as_ref())
                                .min_size(Vec2::new(76.0, 26.0)),
                        )
                        .clicked()
                    {
                        trigger_browse = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(s.up_button().as_ref())
                                .min_size(Vec2::new(48.0, 26.0)),
                        )
                        .clicked()
                    {
                        let trimmed = dialog.remote_path.trim_end_matches('/');
                        dialog.remote_path = match trimmed.rsplit_once('/') {
                            Some(("", _)) | None => "/".to_string(),
                            Some((parent, _)) => parent.to_string(),
                        };
                        trigger_browse = true;
                    }
                    let edit = ui
                        .add_sized(
                            [ui.available_width().max(80.0), 26.0],
                            egui::TextEdit::singleline(&mut dialog.remote_path)
                                .hint_text("/backups"),
                        )
                        .labelled_by(remote_path_lbl.id);
                    path_edit_focused = edit.has_focus();
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        trigger_browse = true;
                    }
                },
                );

                let needs_inline_pw = selected_profile
                    .as_ref()
                    .is_some_and(|p| p.requires_password_prompt)
                    || dialog.remote_auth_required;
                let mut pw_edit_focused = false;
                if needs_inline_pw {
                    ui.add_space(6.0);
                    let pw_lbl = ui.label(
                        RichText::new(s.remote_inline_password_label().as_ref())
                            .small()
                            .color(muted),
                    );
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width().max(1.0), 26.0),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                        if ui
                            .add(
                                egui::Button::new(s.connect_button().as_ref())
                                    .min_size(Vec2::new(76.0, 26.0)),
                            )
                            .clicked()
                        {
                            trigger_browse = true;
                        }
                        let toggle = if dialog.remote_show_password {
                            s.hide_password()
                        } else {
                            s.show_password()
                        };
                        if ui
                            .add(
                                egui::Button::new(toggle.as_ref())
                                    .min_size(Vec2::new(54.0, 26.0)),
                            )
                            .clicked()
                        {
                            dialog.remote_show_password = !dialog.remote_show_password;
                        }
                        let pw = ui
                            .add_sized(
                                [ui.available_width().max(80.0), 26.0],
                                egui::TextEdit::singleline(&mut dialog.remote_inline_password)
                                    .password(!dialog.remote_show_password)
                                    .hint_text(s.password_label().as_ref()),
                            )
                            .labelled_by(pw_lbl.id);
                        pw_edit_focused = pw.has_focus();
                        if pw.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            trigger_browse = true;
                        }
                    },
                    );
                    ui.label(
                        RichText::new(s.remote_inline_password_note().as_ref())
                            .small()
                            .color(muted),
                    );
                }

                // Auto-load subfolders when profile/path changes (never mid-keystroke while typing).
                let current_profile_id = dialog.selected_profile_id.clone();
                if let (Some(picker), Some(ref prof_id)) =
                    (host.destination_picker.as_deref(), &current_profile_id)
                {
                    let key = (prof_id.clone(), dialog.remote_path.clone());
                    let auto_load = dialog.remote_loaded_key.as_ref() != Some(&key)
                        && !path_edit_focused
                        && !pw_edit_focused
                        && (!needs_inline_pw || !dialog.remote_inline_password.is_empty());
                    if trigger_browse || auto_load {
                        let secret = (!dialog.remote_inline_password.is_empty())
                            .then_some(dialog.remote_inline_password.as_str());
                        match picker.browse_subfolders(prof_id, &dialog.remote_path, secret) {
                            RemoteBrowseOutcome::Loading => {
                                dialog.remote_browsing = true;
                                dialog.remote_browse_error = None;
                            }
                            RemoteBrowseOutcome::Entries(entries) => {
                                dialog.remote_browsing = false;
                                dialog.remote_entries = entries;
                                dialog.remote_browse_error = None;
                                dialog.remote_auth_required = false;
                                let newly_loaded = dialog.remote_loaded_key.as_ref() != Some(&key);
                                dialog.remote_loaded_key = Some(key);
                                if newly_loaded || trigger_browse {
                                    dialog.remote_free_space = picker
                                        .probe_free_space(prof_id, &dialog.remote_path, secret)
                                        .ok();
                                }
                            }
                            RemoteBrowseOutcome::AuthRequired(msg) => {
                                dialog.remote_browsing = false;
                                dialog.remote_auth_required = true;
                                dialog.remote_browse_error = Some(msg);
                                dialog.remote_loaded_key = Some(key);
                            }
                            RemoteBrowseOutcome::Error(msg) => {
                                dialog.remote_browsing = false;
                                dialog.remote_browse_error = Some(msg);
                                dialog.remote_loaded_key = Some(key);
                            }
                        }
                    }
                } else {
                    dialog.remote_browsing = false;
                }

                if dialog.remote_browsing {
                    ui.label(
                        RichText::new(s.connecting_label().as_ref())
                            .small()
                            .italics()
                            .color(accent),
                    );
                } else if let Some(ref berr) = dialog.remote_browse_error {
                    ui.label(RichText::new(berr).small().color(err_color));
                }
                let dir_entries: Vec<_> = dialog
                    .remote_entries
                    .iter()
                    .filter(|e| e.is_dir)
                    .collect();
                let (current_dir_raw, parent_path) =
                    remote_dir_display_and_parent(&dialog.remote_path);
                let has_parent = parent_path.is_some();
                let current_dir_label = if host.streamer_mode && current_dir_raw != "/" {
                    mask_path_for_streamer(&current_dir_raw, s.streamer_hidden_label().as_ref())
                } else {
                    current_dir_raw
                };
                if !dir_entries.is_empty() || has_parent {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(s.remote_subfolders_label().as_ref())
                            .small()
                            .color(muted),
                    );
                    let mut clicked_sub: Option<String> = None;
                    let folder_amber = Color32::from_rgb(232, 184, 74);
                    let guide_col = scale_alpha(muted, 0.35);
                    let hover_bg = scale_alpha(accent, 0.14);
                    let row_h = 22.0_f32;
                    egui::Frame::NONE
                        .fill(scale_alpha(to_color32(palette.canvas), 0.72))
                        .stroke(Stroke::new(1.0, scale_alpha(muted, 0.25)))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(6, 5))
                        .show(ui, |ui| {
                            ScrollArea::vertical()
                                .id_salt("backup_remote_subfolders")
                                .max_height(136.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    let row_w = ui.available_width().max(120.0);

                                    // First row: current directory name; clicking navigates up one level
                                    let (rect, resp) = ui.allocate_exact_size(
                                        vec2(row_w, row_h),
                                        if has_parent {
                                            egui::Sense::click()
                                        } else {
                                            egui::Sense::hover()
                                        },
                                    );
                                    resp.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::Role::Button,
                                            has_parent,
                                            current_dir_label.clone(),
                                        )
                                    });
                                    if has_parent && resp.hovered() {
                                        ui.painter().rect_filled(
                                            rect,
                                            CornerRadius::same(4),
                                            hover_bg,
                                        );
                                    }
                                    let p = ui.painter();
                                    let ic = egui::Rect::from_min_size(
                                        egui::pos2(rect.left() + 8.0, rect.center().y - 6.0),
                                        vec2(14.0, 12.0),
                                    );
                                    let root_ic_col = if has_parent && resp.hovered() {
                                        accent
                                    } else {
                                        folder_amber
                                    };
                                    // Folder tab + body for current directory
                                    p.rect_filled(
                                        egui::Rect::from_min_max(
                                            ic.min,
                                            egui::pos2(ic.left() + 6.5, ic.top() + 3.2),
                                        ),
                                        CornerRadius::same(1),
                                        root_ic_col,
                                    );
                                    p.rect_filled(
                                        egui::Rect::from_min_max(
                                            egui::pos2(ic.left(), ic.top() + 2.5),
                                            ic.max,
                                        ),
                                        CornerRadius::same(2),
                                        scale_alpha(root_ic_col, 0.88),
                                    );
                                    let text_left = ic.right() + 7.0;
                                    let right_pad = if has_parent { 20.0 } else { 8.0 };
                                    let text_rect = egui::Rect::from_min_max(
                                        egui::pos2(text_left, rect.top()),
                                        egui::pos2(
                                            (rect.right() - right_pad).max(text_left + 20.0),
                                            rect.bottom(),
                                        ),
                                    );
                                    let clipped_painter = p.with_clip_rect(text_rect);
                                    clipped_painter.text(
                                        egui::pos2(text_left, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        &current_dir_label,
                                        egui::FontId::proportional(12.5),
                                        if has_parent && resp.hovered() {
                                            accent
                                        } else {
                                            primary
                                        },
                                    );
                                    if has_parent {
                                        crate::widgets::icon(
                                            p,
                                            egui::pos2(rect.right() - 12.0, rect.center().y),
                                            crate::widgets::Icon::Up,
                                            if resp.hovered() {
                                                accent
                                            } else {
                                                scale_alpha(muted, 0.65)
                                            },
                                        );
                                        if resp.clicked() {
                                            clicked_sub = parent_path.clone();
                                        }
                                    }

                                    let total = dir_entries.len();
                                    for (idx, entry) in dir_entries.iter().enumerate() {
                                        let lbl = if host.streamer_mode {
                                            mask_path_for_streamer(
                                                &entry.name,
                                                s.streamer_hidden_label().as_ref(),
                                            )
                                        } else {
                                            entry.name.clone()
                                        };
                                        let (rect, resp) = ui.allocate_exact_size(
                                            vec2(row_w, row_h),
                                            egui::Sense::click(),
                                        );
                                        resp.widget_info(|| {
                                            egui::WidgetInfo::labeled(
                                                egui::Role::Button,
                                                true,
                                                lbl.clone(),
                                            )
                                        });
                                        if resp.hovered() {
                                            ui.painter().rect_filled(
                                                rect,
                                                CornerRadius::same(4),
                                                hover_bg,
                                            );
                                        }
                                        let p = ui.painter();
                                        let is_last = idx + 1 == total;
                                        let tree_x = rect.left() + 10.0;
                                        let mid_y = rect.center().y;
                                        // Vertical tree guide line
                                        p.line_segment(
                                            [
                                                egui::pos2(tree_x, rect.top()),
                                                egui::pos2(
                                                    tree_x,
                                                    if is_last { mid_y } else { rect.bottom() + 1.0 },
                                                ),
                                            ],
                                            Stroke::new(1.0, guide_col),
                                        );
                                        // Horizontal branch tick
                                        p.line_segment(
                                            [
                                                egui::pos2(tree_x, mid_y),
                                                egui::pos2(tree_x + 9.0, mid_y),
                                            ],
                                            Stroke::new(1.0, guide_col),
                                        );
                                        // Painted vector folder icon (SSH Explorer style)
                                        let ic = egui::Rect::from_min_size(
                                            egui::pos2(tree_x + 12.0, mid_y - 6.0),
                                            vec2(14.0, 12.0),
                                        );
                                        let icon_col = if resp.hovered() {
                                            accent
                                        } else {
                                            folder_amber
                                        };
                                        // Folder tab
                                        p.rect_filled(
                                            egui::Rect::from_min_max(
                                                ic.min,
                                                egui::pos2(ic.left() + 6.5, ic.top() + 3.2),
                                            ),
                                            CornerRadius::same(1),
                                            icon_col,
                                        );
                                        // Folder body
                                        p.rect_filled(
                                            egui::Rect::from_min_max(
                                                egui::pos2(ic.left(), ic.top() + 2.5),
                                                ic.max,
                                            ),
                                            CornerRadius::same(2),
                                            scale_alpha(icon_col, 0.88),
                                        );
                                        // Folder name (clipped cleanly before right chevron)
                                        let text_left = ic.right() + 7.0;
                                        let text_rect = egui::Rect::from_min_max(
                                            egui::pos2(text_left, rect.top()),
                                            egui::pos2((rect.right() - 18.0).max(text_left + 20.0), rect.bottom()),
                                        );
                                        let clipped_painter = p.with_clip_rect(text_rect);
                                        clipped_painter.text(
                                            egui::pos2(text_left, mid_y),
                                            egui::Align2::LEFT_CENTER,
                                            &lbl,
                                            egui::FontId::proportional(12.5),
                                            if resp.hovered() { primary } else { scale_alpha(primary, 0.92) },
                                        );
                                        // Subtle right chevron
                                        p.text(
                                            egui::pos2(rect.right() - 8.0, mid_y),
                                            egui::Align2::RIGHT_CENTER,
                                            "›",
                                            egui::FontId::proportional(13.0),
                                            if resp.hovered() { accent } else { scale_alpha(muted, 0.55) },
                                        );
                                        if resp.clicked() {
                                            clicked_sub = Some(entry.full_path.clone());
                                        }
                                    }
                                });
                        });
                    if let Some(next_path) = clicked_sub {
                        dialog.remote_path = next_path;
                        dialog.remote_loaded_key = None;
                    }
                }
            } else {
            // Destination directory (local drive or UNC network share) + system folder picker
            ui.label(RichText::new(s.dest_folder_label().as_ref()).color(muted));
            ui.allocate_ui_with_layout(
                vec2(ui.available_width().max(1.0), 28.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                if ui
                    .add(
                        egui::Button::new(s.browse_button().as_ref())
                            .min_size(Vec2::new(86.0, 28.0)),
                    )
                    .on_hover_text(s.browse_tooltip().as_ref())
                    .clicked()
                {
                    if let Some(picker) = pick_folder.as_mut() {
                        if let Some(dir) = picker() {
                            dialog.destination_dir = dir.to_string_lossy().into_owned();
                            dialog.auth_error = None;
                        }
                    }
                }
                let edit = ui.add_sized(
                    [ui.available_width().max(100.0), 28.0],
                    egui::TextEdit::singleline(&mut dialog.destination_dir)
                        .hint_text(s.dest_folder_hint().as_ref()),
                );
                if edit.changed() {
                    dialog.auth_error = None;
                }
            },
            );

            // Optional / auto-expanded network share credentials section
            if is_unc_dest || dialog.use_credentials || auth_required.is_some() {
                ui.add_space(4.0);
                ui.add_enabled(
                    !authenticating,
                    egui::Checkbox::new(
                        &mut dialog.use_credentials,
                        RichText::new(s.network_creds_checkbox().as_ref())
                            .small()
                            .color(primary),
                    ),
                );
            }
            if show_creds_panel {
                ui.add_space(4.0);
                let mut do_connect = false;
                egui::Frame::NONE
                    .fill(scale_alpha(accent, 0.06))
                    .stroke(Stroke::new(1.0, scale_alpha(accent, 0.25)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        let small_font = egui::TextStyle::Small.resolve(ui.style());
                        let u_w = ui
                            .painter()
                            .layout_no_wrap(
                                s.username_label().into_owned(),
                                small_font.clone(),
                                muted,
                            )
                            .size()
                            .x;
                        let p_w = ui
                            .painter()
                            .layout_no_wrap(s.password_label().into_owned(), small_font, muted)
                            .size()
                            .x;
                        let label_w = (u_w.max(p_w) + 8.0).ceil().clamp(76.0, 150.0);

                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(
                                vec2(label_w, 24.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(s.username_label().as_ref())
                                                .small()
                                                .color(muted),
                                        )
                                        .selectable(false)
                                        .truncate(),
                                    );
                                },
                            );
                            let u_edit = ui.add_enabled(
                                !authenticating,
                                egui::TextEdit::singleline(&mut dialog.username)
                                    .desired_width(ui.available_width().max(80.0))
                                    .hint_text(r"DOMAIN\user or username"),
                            );
                            if u_edit.lost_focus()
                                && !authenticating
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                do_connect = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(
                                vec2(label_w, 24.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(s.password_label().as_ref())
                                                .small()
                                                .color(muted),
                                        )
                                        .selectable(false)
                                        .truncate(),
                                    );
                                },
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let conn_label = if authenticating {
                                    s.connecting_label()
                                } else {
                                    s.connect_button()
                                };
                                if ui
                                    .add_enabled(
                                        !authenticating && !dialog.username.trim().is_empty(),
                                        egui::Button::new(
                                            RichText::new(conn_label.as_ref())
                                                .small()
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(accent)
                                        .min_size(Vec2::new(76.0, 24.0)),
                                    )
                                    .clicked()
                                {
                                    do_connect = true;
                                }
                                let toggle = if dialog.show_password {
                                    s.hide_password()
                                } else {
                                    s.show_password()
                                };
                                if ui
                                    .add_enabled(
                                        !authenticating,
                                        egui::Button::new(toggle.as_ref())
                                            .min_size(Vec2::new(50.0, 24.0)),
                                    )
                                    .clicked()
                                {
                                    dialog.show_password = !dialog.show_password;
                                }
                                let p_edit = ui.add_enabled(
                                    !authenticating,
                                    egui::TextEdit::singleline(&mut dialog.password)
                                        .password(!dialog.show_password)
                                        .desired_width(ui.available_width().max(80.0))
                                        .hint_text(s.password_label().as_ref()),
                                );
                                if p_edit.lost_focus()
                                    && !authenticating
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    do_connect = true;
                                }
                            });
                        });
                        if let Some(ref aerr) = dialog.auth_error {
                            ui.add_space(4.0);
                            ui.label(RichText::new(aerr).small().color(err_color));
                        }
                    });
                if do_connect && !authenticating && !dialog.username.trim().is_empty() {
                    let slot: PendingBackupAuthSlot = Arc::new(Mutex::new(None));
                    dialog.pending_auth = Some(Arc::clone(&slot));
                    dialog.auth_error = None;
                    let target = req.destination_dir.clone();
                    let user = dialog.username.trim().to_string();
                    let pass = dialog.password.clone();
                    let conn = connector.cloned();
                    let repaint_ctx = ctx.clone();
                    let _ = thread::Builder::new()
                        .name("troy-backup-net-connect".to_string())
                        .spawn(move || {
                            let res = if let Some(ref c) = conn {
                                c(&target, Some(&user), Some(&pass))
                            } else {
                                connect_network_folder(&target, Some(&user), Some(&pass))
                            };
                            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
                            repaint_ctx.request_repaint();
                        });
                }
            }

            } // end local/UNC vs saved-connection branch

            // Live free-space readout
            ui.add_space(4.0);
            if let Some(avail) = validation.available_bytes {
                let avail_str = format_size(avail, size_unit);
                if validation.has_enough_space {
                    let after = format_size(avail.saturating_sub(validation.required_bytes), size_unit);
                    ui.label(
                        RichText::new(format!(
                            "OK: Available space: {avail_str}  (enough - ~{after} remaining after backup)"
                        ))
                        .small()
                        .color(ok_color),
                    );
                } else {
                    let deficit = format_size(validation.deficit_bytes, size_unit);
                    ui.label(
                        RichText::new(format!(
                            "Warning: Available space: {avail_str}  (need {total_size}, short by {deficit})"
                        ))
                        .small()
                        .color(if dialog.is_zip && dialog.compression != ZipCompressionLevel::None {
                            warn_color
                        } else {
                            err_color
                        }),
                    );
                }
            } else if probe_pending {
                ui.label(
                    RichText::new("Checking destination free space…")
                        .small()
                        .italics()
                        .color(muted),
                );
            } else if auth_required.is_some() {
                ui.label(
                    RichText::new(
                        "Authentication required — enter username & password above and click Connect.",
                    )
                    .small()
                    .color(warn_color),
                );
            } else if is_unc_dest && dest_is_dir == Some(true) {
                ui.label(
                    RichText::new("Network share connected (free space not reported by server).")
                        .small()
                        .color(warn_color),
                );
            } else if !dialog.destination_dir.trim().is_empty() {
                ui.label(
                    RichText::new("Warning: Cannot read free space for this directory.")
                        .small()
                        .color(err_color),
                );
            }

            ui.add_space(8.0);
            ui.label(RichText::new(s.backup_mode_label().as_ref()).color(muted));
            ui.horizontal(|ui| {
                if ui
                    .radio(!dialog.is_zip, s.mode_copy_folder().as_ref())
                    .clicked()
                {
                    dialog.is_zip = false;
                }
                ui.add_space(16.0);
                if ui
                    .radio(dialog.is_zip, s.mode_zip_archive().as_ref())
                    .clicked()
                {
                    dialog.is_zip = true;
                }
            });

            if dialog.is_zip {
                ui.add_space(6.0);
                ui.label(RichText::new(s.zip_compression_label().as_ref()).color(muted));
                ui.horizontal_wrapped(|ui| {
                    for level in ZipCompressionLevel::ALL {
                        let selected = dialog.compression == level;
                        let btn = egui::Button::new(
                            RichText::new(s.zip_level_label(level).as_ref())
                                .small()
                                .color(if selected { primary } else { muted }),
                        )
                        .fill(if selected {
                            scale_alpha(accent, 0.22)
                        } else {
                            scale_alpha(muted, 0.08)
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if selected {
                                accent
                            } else {
                                scale_alpha(muted, 0.25)
                            },
                        ));
                        if ui.add(btn).clicked() {
                            dialog.compression = level;
                        }
                    }
                });
            }

            ui.add_space(8.0);
            if dialog.is_zip {
                ui.label(RichText::new(s.archive_filename_label().as_ref()).color(muted));
                ui.add_sized(
                    [ui.available_width(), 28.0],
                    egui::TextEdit::singleline(&mut dialog.archive_name)
                        .hint_text("backup.zip"),
                );
            } else {
                ui.label(RichText::new(s.subfolder_name_label().as_ref()).color(muted));
                ui.add_sized(
                    [ui.available_width(), 28.0],
                    egui::TextEdit::singleline(&mut dialog.folder_name)
                        .hint_text("TroyBackup_folder"),
                );
            }

            if !dialog.destination_dir.trim().is_empty() {
                ui.label(
                    RichText::new(format!(
                        "Target: {}",
                        validation.resolved_target_path.to_string_lossy()
                    ))
                    .small()
                    .color(muted),
                );
            }

            ui.add_space(8.0);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 24.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    if dialog.delete_originals_after {
                        let job = red_sheen_text_job(
                            ctx,
                            ui,
                            s.delete_originals_checkbox().as_ref(),
                            err_color,
                        );
                        ui.checkbox(&mut dialog.delete_originals_after, job);
                    } else {
                        ui.checkbox(
                            &mut dialog.delete_originals_after,
                            RichText::new(s.delete_originals_checkbox().as_ref()).color(primary),
                        );
                    }
                },
            );
            if dialog.delete_originals_after {
                ui.label(
                    RichText::new(s.delete_originals_note().as_ref())
                        .small()
                        .color(err_color),
                );
            }

            ui.add_space(6.0);
            if let Some(err) = &validation.error {
                ui.label(RichText::new(s.error_banner(err)).small().color(err_color));
            } else if let Some(warn) = &validation.warning {
                ui.label(RichText::new(format!("Warning: {warn}")).small().color(warn_color));
            }
                });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button(s.cancel_button().as_ref()).clicked() {
                    outcome = BackupDialogOutcome::Cancelled;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_continue = validation.error.is_none()
                        && !probe_pending
                        && !authenticating;
                    if ui
                        .add_enabled(
                            can_continue,
                            egui::Button::new(RichText::new(s.continue_button().as_ref()).strong())
                                .min_size(Vec2::new(110.0, 30.0)),
                        )
                        .clicked()
                    {
                        dialog.confirming = true;
                    }
                });
            });
        } else {
            // Step 2: Explicit confirmation summary
            ScrollArea::vertical()
                .id_salt("backup_confirm_body_scroll")
                .max_height(body_max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
            ui.label(RichText::new(s.review_confirm_heading().as_ref()).strong());
            ui.add_space(8.0);
            egui::Frame::NONE
                .fill(scale_alpha(accent, 0.08))
                .stroke(Stroke::new(1.0, scale_alpha(accent, 0.3)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    let mode_desc = match req.mode {
                        BackupMode::Copy => s.mode_copy_folder().into_owned(),
                        BackupMode::Zip(lvl) => {
                            format!("{} — {}", s.mode_zip_archive(), s.zip_level_label(lvl))
                        }
                    };
                    ui.label(format!("Items: {} ({total_size})", req.sources.len()));
                    ui.label(format!("Mode: {mode_desc}"));
                    ui.label(format!(
                        "Destination: {}",
                        validation.resolved_target_path.to_string_lossy()
                    ));
                    if let Some(avail) = validation.available_bytes {
                        ui.label(format!(
                            "Free space on drive: {}",
                            format_size(avail, size_unit)
                        ));
                    }
                });

            ui.add_space(8.0);
            if req.delete_originals_after {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 24.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let job = red_sheen_text_job(
                            ctx,
                            ui,
                            s.confirm_move_warning().as_ref(),
                            err_color,
                        );
                        ui.label(job);
                    },
                );
                ui.label(
                    RichText::new(s.delete_originals_note().as_ref())
                        .small()
                        .color(muted),
                );
            } else {
                ui.label(
                    RichText::new(
                        "Backup runs asynchronously in the background. Source files are never modified, and you can continue browsing or queue more tasks.",
                    )
                    .small()
                    .color(muted),
                );
            }
            if let Some(warn) = &validation.warning {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("Warning: {warn}")).small().color(warn_color));
            }
                });

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button(s.back_step_button().as_ref()).clicked() {
                    dialog.confirming = false;
                }
                if ui.button(s.cancel_button().as_ref()).clicked() {
                    outcome = BackupDialogOutcome::Cancelled;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let start_label = if req.delete_originals_after {
                        s.confirm_and_move_button()
                    } else {
                        s.confirm_and_start_button()
                    };
                    let start_text_color = if req.delete_originals_after {
                        Color32::WHITE
                    } else {
                        Color32::BLACK
                    };
                    let start_btn = egui::Button::new(
                        RichText::new(start_label.as_ref())
                            .strong()
                            .color(start_text_color),
                    )
                    .fill(if req.delete_originals_after {
                        err_color
                    } else {
                        accent
                    })
                    .min_size(Vec2::new(136.0, 32.0));
                    if ui
                        .add_enabled(validation.error.is_none() && !probe_pending, start_btn)
                        .clicked()
                    {
                        if dialog.use_saved_connection {
                            if let Some(ref prof) = selected_profile {
                                let secret = (!dialog.remote_inline_password.is_empty())
                                    .then(|| std::mem::take(&mut dialog.remote_inline_password));
                                outcome = BackupDialogOutcome::ConfirmedRemote {
                                    request: req.clone(),
                                    destination: RemoteDestinationSelection {
                                        profile_id: prof.id.clone(),
                                        profile_name: prof.name.clone(),
                                        protocol: prof.protocol.clone(),
                                        remote_path: dialog.remote_path.clone(),
                                        inline_secret: secret,
                                    },
                                };
                            }
                        } else {
                            outcome = BackupDialogOutcome::Confirmed(req);
                        }
                    }
                });
            });
        }
    });

    if !is_open || matches!(outcome, BackupDialogOutcome::Cancelled) {
        dialog.password.clear();
        dialog.remote_inline_password.clear();
        return BackupDialogOutcome::Cancelled;
    }
    if matches!(
        outcome,
        BackupDialogOutcome::Confirmed(_) | BackupDialogOutcome::ConfirmedRemote { .. }
    ) {
        dialog.password.clear();
        dialog.remote_inline_password.clear();
    }
    outcome
}

/// User action emitted by [`show_task_queue_overlay`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskQueueAction {
    Pause(u64),
    Resume(u64),
    Retry(u64),
    SkipFile(u64),
    Cancel(u64),
    RequestCancelAll,
    Dismiss(u64),
    DismissCompleted,
}

/// Outcome of the modal confirmation dialog shown when clicking `Cancel All`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelAllConfirmOutcome {
    KeepOpen,
    ContinueTasks,
    ConfirmCancelAll,
}

/// Renders the modal confirmation dialog pausing all tasks until the user decides
/// whether to cancel all active tasks or continue running them.
pub fn show_cancel_all_confirm_dialog(
    ctx: &Context,
    active_count: usize,
    palette: &ThemePalette,
) -> CancelAllConfirmOutcome {
    show_cancel_all_confirm_dialog_with_strings(ctx, active_count, palette, &DefaultEnglishStrings)
}

/// Renders the Cancel All Tasks confirmation modal using localized [`TroyStrings`].
pub fn show_cancel_all_confirm_dialog_with_strings(
    ctx: &Context,
    active_count: usize,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> CancelAllConfirmOutcome {
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return CancelAllConfirmOutcome::ContinueTasks;
    }

    let mut outcome = CancelAllConfirmOutcome::KeepOpen;
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let err_color = to_color32(palette.critical);

    let vp = ctx.input(|i| i.viewport_rect());
    let max_w = 440.0_f32.min((vp.width() - 24.0).max(280.0));
    let max_h = (vp.height() - 24.0).max(180.0);

    Window::new(strings.cancel_all_tasks_title().as_ref())
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_size([max_w, 200.0_f32.min(max_h)])
        .max_width(max_w)
        .max_height(max_h)
        .frame(
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, err_color))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            ScrollArea::vertical()
                .id_salt("cancel_all_body_scroll")
                .max_height((max_h - 104.0).max(60.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(strings.cancel_all_tasks_prompt(active_count))
                            .strong()
                            .color(primary),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(strings.cancel_all_tasks_body().as_ref())
                            .small()
                            .color(muted),
                    );
                });
            ui.add_space(12.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(strings.continue_tasks_button().as_ref())
                            .min_size(Vec2::new(104.0, 32.0)),
                    )
                    .clicked()
                {
                    outcome = CancelAllConfirmOutcome::ContinueTasks;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let cancel_btn = egui::Button::new(
                        RichText::new(strings.cancel_all_button().as_ref())
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(err_color)
                    .min_size(Vec2::new(124.0, 32.0));
                    if ui.add(cancel_btn).clicked() {
                        outcome = CancelAllConfirmOutcome::ConfirmCancelAll;
                    }
                });
            });
        });

    outcome
}

/// Formats transfer byte progress with higher decimal resolution for MB/GB+ totals
/// so multi-gigabyte copy/archive counters visibly advance on every frame.
#[must_use]
fn format_progress_size(bytes: u64, unit: SizeUnit) -> String {
    let base = unit.base();
    let suffixes = unit.suffixes();
    if (bytes as f64) < base {
        return format!("{bytes} {}", suffixes[0]);
    }
    let mut value = bytes as f64;
    let mut idx = 0usize;
    while value >= base && idx < suffixes.len() - 1 {
        value /= base;
        idx += 1;
    }
    if idx >= 3 {
        format!("{value:.2} {}", suffixes[idx])
    } else if idx == 2 {
        format!("{value:.1} {}", suffixes[idx])
    } else if value < 10.0 {
        format!("{value:.2} {}", suffixes[idx])
    } else {
        format!("{value:.1} {}", suffixes[idx])
    }
}

/// Formats seconds into human-readable ETA (e.g. `~12s`, `~3m 20s`, `~1h 05m`).
#[must_use]
pub fn format_eta(eta_secs: Option<f64>) -> String {
    let Some(secs) = eta_secs else {
        return "calculating…".to_string();
    };
    if !secs.is_finite() || secs < 0.0 {
        return "calculating…".to_string();
    }
    let total = secs.round() as u64;
    if total == 0 {
        return "done".to_string();
    }
    if total < 60 {
        return format!("~{total}s");
    }
    let mins = total / 60;
    let rem_s = total % 60;
    if mins < 60 {
        return format!("~{mins}m {rem_s:02}s");
    }
    let hrs = mins / 60;
    let rem_m = mins % 60;
    format!("~{hrs}h {rem_m:02}m")
}

/// Renders the bottom-right asynchronous Task Queue progress panel with:
/// - aggregate totals & ETA across all tasks,
/// - per-task cards with dual-layer progress bar (soft thick overall bar + vivid thin per-file bar),
/// - extended error diagnosis + remediation + Retry / Skip / Pause / Resume / Cancel controls.
pub fn show_task_queue_overlay(
    ctx: &Context,
    snapshot: &TaskQueueSnapshot,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    _expanded: &mut bool,
) -> Vec<TaskQueueAction> {
    let mut dummy_pos = None;
    let mut dummy_changed = false;
    show_task_queue_overlay_positioned(
        ctx,
        snapshot,
        size_unit,
        palette,
        &mut dummy_pos,
        &mut dummy_changed,
    )
}

/// Renders the movable, static-width Task Queue overlay, persisting its screen position
/// and falling back to the default bottom-right corner if the saved position is off-screen.
pub fn show_task_queue_overlay_positioned(
    ctx: &Context,
    snapshot: &TaskQueueSnapshot,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    saved_pos: &mut Option<[f32; 2]>,
    pos_changed: &mut bool,
) -> Vec<TaskQueueAction> {
    show_task_queue_overlay_positioned_with_strings(
        ctx,
        snapshot,
        size_unit,
        palette,
        saved_pos,
        pos_changed,
        &DefaultEnglishStrings,
    )
}

/// Renders the movable Task Queue overlay using localized [`TroyStrings`].
pub fn show_task_queue_overlay_positioned_with_strings(
    ctx: &Context,
    snapshot: &TaskQueueSnapshot,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    saved_pos: &mut Option<[f32; 2]>,
    pos_changed: &mut bool,
    strings: &dyn TroyStrings,
) -> Vec<TaskQueueAction> {
    let mut actions = Vec::new();
    if !snapshot.has_any() {
        return actions;
    }

    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let warn = to_color32(palette.warning);
    let err_col = to_color32(palette.critical);
    let ok_col = Color32::from_rgb(52, 199, 89);

    let panel_width = 480.0;
    let vp = ctx.input(|i| i.viewport_rect());
    let est_h = (110.0 + (snapshot.tasks.len().min(3) as f32) * 108.0)
        .min((vp.height() - 96.0).max(160.0));
    let default_pos = egui::Pos2::new(
        (vp.right() - (panel_width + 24.0) - 16.0).max(vp.left() + 12.0),
        (vp.bottom() - est_h - 76.0).max(vp.top() + 12.0),
    );

    let is_on_screen = |p: [f32; 2]| {
        p[0].is_finite()
            && p[1].is_finite()
            && p[0] >= vp.left() - 20.0
            && p[1] >= vp.top()
            && p[0] + 160.0 <= vp.right()
            && p[1] + 80.0 <= vp.bottom()
    };

    let mut reset_to_default = false;
    let initial_pos = match *saved_pos {
        Some(p) if is_on_screen(p) => egui::Pos2::new(p[0], p[1]),
        Some(_) => {
            *saved_pos = None;
            *pos_changed = true;
            reset_to_default = true;
            default_pos
        }
        None => default_pos,
    };

    let mut area = egui::Area::new(egui::Id::NULL.with("troy_task_queue_overlay"))
        .order(egui::Order::Middle)
        .movable(true)
        .constrain(true)
        .default_pos(initial_pos);
    if reset_to_default {
        area = area.current_pos(default_pos);
    }

    let area_resp = area.show(ctx, |ui| {
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.2, to_color32(palette.specular_rim)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_min_width(panel_width);
                    ui.set_max_width(panel_width);

                    // Aggregate header
                    let agg = &snapshot.aggregate;
                    ui.horizontal(|ui| {
                        let status_text = if agg.errored_count > 0 {
                            strings.tasks_attention_header(agg.errored_count)
                        } else if agg.active_count > 0 || agg.queued_count > 0 {
                            strings.tasks_active_header(agg.active_count, agg.queued_count)
                        } else {
                            strings.tasks_completed_header(snapshot.tasks.len())
                        };
                        ui.label(
                            RichText::new(status_text)
                                .strong()
                                .color(if agg.errored_count > 0 { err_col } else { primary }),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let has_active = snapshot
                                .tasks
                                .iter()
                                .any(|t| t.status.is_active_or_queued());
                            if has_active
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(strings.cancel_all_button().as_ref())
                                                .small()
                                                .color(err_col),
                                        )
                                        .fill(scale_alpha(err_col, 0.14)),
                                    )
                                    .clicked()
                            {
                                actions.push(TaskQueueAction::RequestCancelAll);
                            }
                            if snapshot.tasks.iter().any(|t| t.status.is_terminal())
                                && ui
                                    .small_button(strings.clear_done_button().as_ref())
                                    .clicked()
                            {
                                actions.push(TaskQueueAction::DismissCompleted);
                            }
                        });
                    });

                    // Aggregate totals & ETA bar
                    if agg.total_bytes > 0 {
                        let agg_pct = agg.overall_fraction() * 100.0;
                        let speed_str = if agg.speed_bytes_per_sec > 1.0 {
                            format!(
                                "  ·  {}/s",
                                format_size(agg.speed_bytes_per_sec as u64, size_unit)
                            )
                        } else {
                            String::new()
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "Total: {} / {} ({agg_pct:.1}%){speed_str}  ·  ETA: {}",
                                    format_progress_size(agg.completed_bytes, size_unit),
                                    format_progress_size(agg.total_bytes, size_unit),
                                    format_eta(agg.eta_secs),
                                ))
                                .small()
                                .color(muted),
                            )
                            .truncate(),
                        );
                        paint_dual_progress_bar(
                            ui,
                            panel_width,
                            10.0,
                            agg.overall_fraction(),
                            0.0,
                            accent,
                            palette,
                            false,
                        );
                    }

                    ui.add_space(6.0);
                    ui.separator();

                    let card_inner_w = panel_width - 16.0;
                    let mut render_tasks = |ui: &mut Ui| {
                        for task in &snapshot.tasks {
                            ui.add_space(4.0);
                            let card_stroke = match &task.status {
                                TaskStatus::PausedWithError(_) => Stroke::new(1.2, err_col),
                                TaskStatus::Completed | TaskStatus::Cancelled => {
                                    Stroke::new(1.0, scale_alpha(ok_col, 0.55))
                                }
                                _ => Stroke::new(1.0, scale_alpha(muted, 0.2)),
                            };
                            egui::Frame::NONE
                                .fill(scale_alpha(to_color32(palette.canvas), 0.55))
                                .stroke(card_stroke)
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_min_width(card_inner_w);
                                    ui.set_max_width(card_inner_w);
                                    ui.allocate_ui_with_layout(
                                        vec2(card_inner_w, 22.0),
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
                                            let is_completed = matches!(
                                                task.status,
                                                TaskStatus::Completed
                                                    | TaskStatus::CompletedWithSkipped { .. }
                                            );
                                            if task.status.is_terminal() {
                                                if !is_completed && ui.small_button("×").clicked() {
                                                    actions
                                                        .push(TaskQueueAction::Dismiss(task.id));
                                                }
                                            } else {
                                                if ui
                                                    .small_button(strings.cancel_button().as_ref())
                                                    .clicked()
                                                {
                                                    actions
                                                        .push(TaskQueueAction::Cancel(task.id));
                                                }
                                                match &task.status {
                                                    TaskStatus::Running
                                                    | TaskStatus::Preparing
                                                        if ui.small_button("Pause").clicked() =>
                                                    {
                                                        actions
                                                            .push(TaskQueueAction::Pause(task.id));
                                                    }
                                                    TaskStatus::Paused
                                                        if ui.small_button("Resume").clicked() =>
                                                    {
                                                        actions.push(TaskQueueAction::Resume(
                                                            task.id,
                                                        ));
                                                    }
                                                    _ => {}
                                                }
                                            }
                                            let title_w = ui.available_width().max(80.0);
                                            ui.allocate_ui_with_layout(
                                                vec2(title_w, 20.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.set_max_width(title_w);
                                                    if is_completed {
                                                        ui.label(
                                                            RichText::new(
                                                                strings.task_done_badge().as_ref(),
                                                            )
                                                            .strong()
                                                            .small()
                                                            .color(ok_col),
                                                        );
                                                    }
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&task.title)
                                                                .strong()
                                                                .small()
                                                                .color(primary),
                                                        )
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                        },
                                    );

                                    // Current file & progress metrics (single truncated line so height never jumps)
                                    if matches!(task.status, TaskStatus::Cancelled) {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("CANCELED")
                                                    .strong()
                                                    .size(15.0)
                                                    .color(ok_col),
                                            );
                                            if !task.current_file_name.is_empty() {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&task.current_file_name)
                                                            .small()
                                                            .color(muted),
                                                    )
                                                    .truncate(),
                                                );
                                            }
                                        });
                                    } else {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&task.current_file_name)
                                                    .small()
                                                    .color(muted),
                                            )
                                            .truncate(),
                                        );
                                    }

                                    let bar_color = match &task.status {
                                        TaskStatus::Completed | TaskStatus::Cancelled => ok_col,
                                        TaskStatus::CompletedWithSkipped { .. }
                                        | TaskStatus::Paused => warn,
                                        TaskStatus::PausedWithError(_) => err_col,
                                        _ => accent,
                                    };
                                    if task.ram_batch_active
                                        && matches!(task.status, TaskStatus::Running)
                                    {
                                        paint_dual_progress_bar(
                                            ui,
                                            card_inner_w,
                                            16.0,
                                            task.buffered_fraction(),
                                            task.overall_fraction(),
                                            bar_color,
                                            palette,
                                            true,
                                        );
                                    } else {
                                        paint_dual_progress_bar(
                                            ui,
                                            card_inner_w,
                                            16.0,
                                            task.overall_fraction(),
                                            if matches!(task.status, TaskStatus::Running) {
                                                task.current_file_fraction()
                                            } else {
                                                0.0
                                            },
                                            bar_color,
                                            palette,
                                            false,
                                        );
                                    }

                                    let file_part = if task.ram_batch_active
                                        && matches!(task.status, TaskStatus::Running)
                                    {
                                        format!(
                                            "RAM Read: {}  ->  ",
                                            format_progress_size(
                                                task.buffered_bytes.max(task.completed_bytes),
                                                size_unit
                                            ),
                                        )
                                    } else if task.current_file_total > 0
                                        && matches!(task.status, TaskStatus::Running)
                                    {
                                        format!(
                                            "File: {} / {}  ·  ",
                                            format_progress_size(task.current_file_bytes, size_unit),
                                            format_progress_size(task.current_file_total, size_unit),
                                        )
                                    } else {
                                        String::new()
                                    };
                                    let pct_part = if matches!(task.status, TaskStatus::Running)
                                        && task.total_bytes > 0
                                    {
                                        format!(" ({:.1}%)", task.overall_fraction() * 100.0)
                                    } else {
                                        String::new()
                                    };
                                    let speed_part = if task.speed_bytes_per_sec > 1.0 {
                                        format!(
                                            "  ·  {}/s  ·  ETA: {}",
                                            format_size(
                                                task.speed_bytes_per_sec as u64,
                                                size_unit
                                            ),
                                            format_eta(task.eta_secs)
                                        )
                                    } else if matches!(task.status, TaskStatus::Queued) {
                                        "  ·  Queued".to_string()
                                    } else {
                                        String::new()
                                    };
                                    let overall_label = if task.ram_batch_active
                                        && matches!(task.status, TaskStatus::Running)
                                    {
                                        "Written"
                                    } else {
                                        "Overall"
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "{file_part}{overall_label}: {} / {}{pct_part} ({}/{} files){speed_part}",
                                                format_progress_size(task.completed_bytes, size_unit),
                                                format_progress_size(task.total_bytes, size_unit),
                                                task.completed_files,
                                                task.total_files,
                                            ))
                                            .small()
                                            .monospace()
                                            .color(muted),
                                        )
                                        .truncate(),
                                    );

                                    // Extended Error & Recovery panel
                                    if let TaskStatus::PausedWithError(detail) = &task.status {
                                        ui.add_space(4.0);
                                        egui::Frame::NONE
                                            .fill(scale_alpha(err_col, 0.12))
                                            .stroke(Stroke::new(1.0, err_col))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(egui::Margin::same(8))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(&detail.summary)
                                                        .small()
                                                        .strong()
                                                        .color(err_col),
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!(
                                                            "Path: {}",
                                                            detail.path.to_string_lossy()
                                                        ))
                                                        .small()
                                                        .color(primary),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.label(
                                                    RichText::new(format!(
                                                        "How to fix: {}",
                                                        detail.remediation
                                                    ))
                                                    .small()
                                                    .color(muted),
                                                );
                                                ui.add_space(4.0);
                                                ui.horizontal(|ui| {
                                                    if ui
                                                        .button(
                                                            RichText::new("Retry")
                                                                .strong()
                                                                .color(Color32::WHITE),
                                                        )
                                                        .clicked()
                                                    {
                                                        actions
                                                            .push(TaskQueueAction::Retry(task.id));
                                                    }
                                                    if ui.button("Skip File").clicked() {
                                                        actions.push(TaskQueueAction::SkipFile(
                                                            task.id,
                                                        ));
                                                    }
                                                    if ui.button("Cancel Job").clicked() {
                                                        actions
                                                            .push(TaskQueueAction::Cancel(task.id));
                                                    }
                                                });
                                            });
                                    }
                                });
                        }
                    };

                    if snapshot.tasks.len() <= 3 {
                        render_tasks(ui);
                    } else {
                        ScrollArea::vertical()
                            .id_salt("troy_task_queue_scroll")
                            .min_scrolled_height(360.0)
                            .max_height(360.0)
                            .auto_shrink([false, false])
                            .show(ui, render_tasks);
                    }
                });
        });

    if area_resp.response.drag_stopped() {
        let pos = area_resp.response.rect.min;
        let new_pos = [pos.x.round(), pos.y.round()];
        if *saved_pos != Some(new_pos) {
            *saved_pos = Some(new_pos);
            *pos_changed = true;
        }
    }

    actions
}

/// Builds a fixed-size red [`egui::text::LayoutJob`] with a smooth left-to-right sheen
/// sweeping across the label once every 2 seconds, without changing font size or layout bounds.
fn red_sheen_text_job(
    ctx: &Context,
    ui: &Ui,
    text: &str,
    base_red: Color32,
) -> egui::text::LayoutJob {
    const CYCLE_SECS: f32 = 2.0;
    const SWEEP_SECS: f32 = 0.72;
    const BAND_HALF_WIDTH: f32 = 0.16;

    let t = ctx.input(|i| i.time) as f32;
    let phase_t = t.rem_euclid(CYCLE_SECS);
    let sweeping = phase_t < SWEEP_SECS;

    if sweeping {
        ctx.request_repaint();
    } else {
        let wait = (CYCLE_SECS - phase_t).max(0.016);
        ctx.request_repaint_after(std::time::Duration::from_secs_f32(wait));
    }

    let font_id = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    if text.is_empty() {
        return job;
    }

    let center = if sweeping {
        let progress = phase_t / SWEEP_SECS;
        -BAND_HALF_WIDTH + progress * (1.0 + 2.0 * BAND_HALF_WIDTH)
    } else {
        -10.0
    };
    let glint = Color32::from_rgb(255, 235, 235);
    let char_count = text.chars().count();
    let denom = (char_count.saturating_sub(1)).max(1) as f32;

    for (idx, (byte_idx, ch)) in text.char_indices().enumerate() {
        let color = if sweeping {
            let u = idx as f32 / denom;
            let dist = (u - center).abs() / BAND_HALF_WIDTH;
            if dist < 1.0 {
                let intensity = 0.5 * (1.0 + (dist * std::f32::consts::PI).cos());
                base_red.lerp_to_gamma(glint, 0.85 * intensity)
            } else {
                base_red
            }
        } else {
            base_red
        };
        let end = byte_idx + ch.len_utf8();
        job.append(
            &text[byte_idx..end],
            0.0,
            egui::TextFormat::simple(font_id.clone(), color),
        );
    }

    job
}

/// Paints the custom dual-layer progress bar:
/// - Standard streaming mode (`ram_batch = false`):
///   soft wide translucent fill for overall task progress + narrow bright bottom strip for current file.
/// - RAM-batch mode (`ram_batch = true`):
///   soft wide translucent fill (`wide_frac`) shows reading into RAM ahead, while a prominent
///   vivid blue bar (`chase_frac`) chases and catches up as bytes are written to disk.
#[allow(clippy::too_many_arguments)]
fn paint_dual_progress_bar(
    ui: &mut Ui,
    width: f32,
    height: f32,
    wide_frac: f32,
    chase_frac: f32,
    accent: Color32,
    palette: &ThemePalette,
    ram_batch: bool,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(width.max(40.0), height), Sense::hover());
    let p = ui.painter();
    let rounding = (height * 0.35).min(5.0);

    // Base track
    p.rect_filled(
        rect,
        rounding,
        scale_alpha(to_color32(palette.text_primary), 0.08),
    );

    // Wide soft translucent layer (overall progress in streaming mode, or RAM Read progress in batch mode)
    let wide_w = (rect.width() * wide_frac.clamp(0.0, 1.0)).max(0.0);
    if wide_w > 0.5 {
        let wide_rect = Rect::from_min_size(rect.min, vec2(wide_w, rect.height()));
        p.rect_filled(wide_rect, rounding, scale_alpha(accent, if ram_batch { 0.28 } else { 0.32 }));
    }

    // Vivid blue chasing bar: prominent write progress in RAM-batch mode, or thin per-file strip in streaming mode
    let chase_w = (rect.width() * chase_frac.clamp(0.0, 1.0)).max(0.0);
    if chase_w > 0.5 {
        let strip_h = if ram_batch {
            (height * 0.56).clamp(6.0, 10.0)
        } else {
            (height * 0.28).clamp(3.0, 4.5)
        };
        let strip_rect = Rect::from_min_size(
            egui::pos2(rect.left(), rect.bottom() - strip_h),
            vec2(chase_w, strip_h),
        );
        p.rect_filled(strip_rect, strip_h * 0.5, accent);
    }
}


