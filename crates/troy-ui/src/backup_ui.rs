use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use egui::{
    vec2, Align, Align2, Color32, Context, CornerRadius, Layout, Rect, RichText, ScrollArea, Sense,
    Stroke, Ui, Vec2, Window,
};
use troy_model::{
    format_size, is_blocked_windows_device_path, CleanupStatus, RichError, SizeUnit, ThemePalette,
};
use troy_platform::backup::{
    validate_backup_request_with_options, BackupOptions, SkippedItemRecord,
};
use troy_platform::{
    connect_network_folder, default_backup_name_for_sources, extract_unc_share_root,
    query_available_space, resolve_backup_target_path, resolve_backup_target_path_for_kind,
    BackupMode, BackupRequest, BackupSourceItem, NetworkConnectResult, SmbSessionRegistry,
    TaskKindSummary, TaskQueueSnapshot, TaskStatus, ZipCompressionLevel,
};
use troy_state::AppState;

use crate::host::{
    mask_path_for_streamer, DestinationPickerProvider, HostSourceInfo, RemoteBrowseOutcome,
    RemoteDestinationSelection, RemoteDirEntry, SavedDestinationProfile, TroyUiHostConfig,
};
use crate::overview::NetworkFolderConnectFn;
use crate::strings::{DefaultEnglishStrings, TroyStrings};
use crate::theme::{scale_alpha, to_color32};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerFilterAction {
    ToggleOwner(u16),
    SelectAll,
    ClearAll,
    RequestIndexOwners,
}

pub fn show_owner_filter_bar(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
) -> Vec<OwnerFilterAction> {
    show_owner_filter_bar_with_strings(ui, state, palette, &DefaultEnglishStrings)
}

pub fn show_owner_filter_bar_with_strings(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> Vec<OwnerFilterAction> {
    show_owner_filter_bar_with_options(ui, state, palette, strings, false)
}

pub fn show_owner_filter_bar_with_options(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
    can_request_index_owners: bool,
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

            if state.owner_totals.is_empty() && can_request_index_owners {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(strings.bk_owner_index_hint().as_ref())
                        .small()
                        .color(muted),
                );
                ui.add_space(4.0);
                if ui
                    .add(egui::Button::new(strings.index_owners_button().as_ref()).small())
                    .clicked()
                {
                    actions.push(OwnerFilterAction::RequestIndexOwners);
                }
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

const REMOTE_POLL_MIN_INTERVAL_SECS: f64 = 0.1;
const REMOTE_POLL_MAX_PASS_GAP: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiskProbeKey {
    destination_dir: PathBuf,
    target_path: PathBuf,
    check_recursion: bool,
}

#[derive(Debug, Clone)]
struct DiskProbeResult {
    key: DiskProbeKey,
    dest_is_dir: bool,
    available_bytes: Option<u64>,
    target_exists: bool,
    auth_required: Option<String>,
    connect_error: Option<String>,
    self_recursion: bool,
}

#[derive(Debug, Clone, Default)]
struct DiskProbeView {
    dest_is_dir: Option<bool>,
    available_bytes: Option<u64>,
    target_exists: bool,
    auth_required: Option<String>,
    connect_error: Option<String>,
    self_recursion: bool,
}

#[derive(Debug, Default)]
struct DiskProbeCache {
    requested: Option<DiskProbeKey>,
    result: Option<DiskProbeResult>,
}

type PendingBackupAuthSlot = Arc<Mutex<Option<NetworkConnectResult>>>;

type RemoteKey = (String, String);

#[derive(Debug, Clone, PartialEq)]
struct RemoteInFlight {
    key: RemoteKey,
    last_time: f64,
    last_pass: u64,
}

#[derive(Debug, Default)]
struct RemoteSpaceSlot {
    requested: Option<RemoteKey>,
    result: Option<(RemoteKey, Result<Option<u64>, String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NameCollision {
    entries: Vec<(PathBuf, String)>,
}

fn remote_poll_due(
    in_flight: Option<&RemoteInFlight>,
    key: &RemoteKey,
    now: f64,
    pass: u64,
) -> bool {
    match in_flight {
        Some(flight) if &flight.key == key => {
            now - flight.last_time >= REMOTE_POLL_MIN_INTERVAL_SECS
                || pass.saturating_sub(flight.last_pass) >= REMOTE_POLL_MAX_PASS_GAP
        }
        _ => true,
    }
}

fn source_root_name(src: &BackupSourceItem) -> String {
    if src.name.is_empty() {
        src.path
            .file_name()
            .map_or_else(|| "item".to_string(), |s| s.to_string_lossy().into_owned())
    } else {
        src.name.clone()
    }
}

fn preview_stored_names(sources: &[BackupSourceItem]) -> Vec<String> {
    let mut used: HashMap<String, usize> = HashMap::new();
    sources
        .iter()
        .map(|src| {
            let clean = source_root_name(src);
            let count = used.entry(clean.to_lowercase()).or_insert(0);
            *count += 1;
            let n = *count;
            if n == 1 {
                return clean;
            }
            if !src.is_dir {
                if let Some(dot) = clean.rfind('.') {
                    if dot > 0 && dot + 1 < clean.len() {
                        let stem = clean.get(..dot).unwrap_or(clean.as_str());
                        let ext = clean.get(dot + 1..).unwrap_or("");
                        return format!("{stem}_{n}.{ext}");
                    }
                }
            }
            format!("{clean}_{n}")
        })
        .collect()
}

fn compute_name_collisions(sources: &[BackupSourceItem]) -> Vec<NameCollision> {
    let stored = preview_stored_names(sources);
    let mut groups: Vec<NameCollision> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (src, stored_name) in sources.iter().zip(stored.iter()) {
        let key = source_root_name(src).to_lowercase();
        let idx = *index.entry(key).or_insert_with(|| {
            groups.push(NameCollision {
                entries: Vec::new(),
            });
            groups.len() - 1
        });
        if let Some(group) = groups.get_mut(idx) {
            group.entries.push((src.path.clone(), stored_name.clone()));
        }
    }
    groups.retain(|g| g.entries.len() > 1);
    groups
}

fn normalized_components(path: &Path) -> Vec<String> {
    let raw = path.to_string_lossy();
    let stripped =
        troy_model::strip_windows_verbatim_prefix(&raw).unwrap_or_else(|_| raw.to_string());
    let mut parts: Vec<String> = Vec::new();
    let unc_marker = "\\\\";
    if stripped.starts_with(unc_marker) {
        parts.push(unc_marker.to_string());
    }
    for seg in stripped.split(['/', '\\']).filter(|s| !s.is_empty() && *s != ".") {
        if seg == ".." {
            if parts.last().is_some_and(|last| last != unc_marker) {
                parts.pop();
            }
            continue;
        }
        parts.push(if cfg!(windows) {
            seg.to_lowercase()
        } else {
            seg.to_string()
        });
    }
    parts
}

fn path_is_within(child: &Path, ancestor: &Path) -> bool {
    if ancestor.as_os_str().is_empty() {
        return false;
    }
    let c = normalized_components(child);
    let a = normalized_components(ancestor);
    a.len() <= c.len() && c.iter().zip(a.iter()).all(|(x, y)| x == y)
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    path_is_within(a, b) || path_is_within(b, a)
}

fn canonicalize_lenient(path: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        match std::fs::canonicalize(&current) {
            Ok(mut base) => {
                for part in tail.iter().rev() {
                    base.push(part);
                }
                return base;
            }
            Err(_) => {
                let name = current.file_name().map(ToOwned::to_owned);
                let parent = current.parent().map(Path::to_path_buf);
                match (name, parent) {
                    (Some(name), Some(parent)) => {
                        tail.push(name);
                        current = parent;
                    }
                    _ => return path.to_path_buf(),
                }
            }
        }
    }
}

fn canonical_self_recursion(sources: &[PathBuf], target: &Path) -> bool {
    let canon_target = canonicalize_lenient(target);
    sources
        .iter()
        .any(|src| path_is_within(&canon_target, &canonicalize_lenient(src)))
}

fn lexical_target_inside_sources(target: &Path, sources: &[BackupSourceItem]) -> bool {
    sources.iter().any(|src| path_is_within(target, &src.path))
}

fn is_device_destination(raw: &str) -> bool {
    is_blocked_windows_device_path(raw.trim().trim_matches('"').trim())
}

fn protocol_family(protocol: &str) -> String {
    let upper = protocol.trim().to_ascii_uppercase();
    if upper == "SFTP" {
        "SSH".to_string()
    } else {
        upper
    }
}

fn source_host_token(label: &str) -> String {
    let after_at = label.rsplit_once('@').map_or(label, |(_, rest)| rest);
    after_at
        .split([':', '/'])
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

fn endpoints_match(info: &HostSourceInfo, profile: &SavedDestinationProfile) -> bool {
    if protocol_family(&info.protocol) != protocol_family(&profile.protocol) {
        return false;
    }
    let host = source_host_token(&info.display_label);
    let name = profile.name.trim().to_lowercase();
    if host.is_empty() || name.is_empty() {
        return true;
    }
    name.contains(&host) || host.contains(&name)
}

fn final_target_name(req: &BackupRequest) -> String {
    let clean = req.target_name.trim();
    match req.mode {
        BackupMode::Copy => clean.to_string(),
        BackupMode::Zip(_) => {
            if clean.is_empty() || clean.to_ascii_lowercase().ends_with(".zip") {
                clean.to_string()
            } else {
                format!("{clean}.zip")
            }
        }
    }
}

fn remote_target_exists(
    entries: &[RemoteDirEntry],
    req: &BackupRequest,
    case_insensitive: bool,
) -> bool {
    let name = final_target_name(req);
    if name.is_empty() {
        return false;
    }
    entries.iter().any(|e| {
        if case_insensitive {
            e.name.eq_ignore_ascii_case(&name)
        } else {
            e.name == name
        }
    })
}

fn rollback_connection(target: &Path) {
    if let Some(share) = extract_unc_share_root(target) {
        let _ = SmbSessionRegistry::new().disconnect_share(&share);
    }
}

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
    pub connect_error: Option<String>,
    pub use_saved_connection: bool,
    pub selected_profile_id: Option<String>,
    pub remote_path: String,
    pub remote_entries: Vec<RemoteDirEntry>,
    pub remote_browse_error: Option<String>,
    pub remote_auth_required: bool,
    pub remote_inline_password: String,
    pub remote_show_password: bool,
    pub remote_free_space: Option<Option<u64>>,
    pub remote_space_error: Option<String>,
    pub remote_browsing: bool,
    pub remote_oauth_pending: Option<String>,
    pub hydrate_cloud_placeholders: bool,
    pub keep_generations: Option<u16>,
    pub read_back_verify: bool,
    remote_loaded_key: Option<RemoteKey>,
    remote_in_flight: Option<RemoteInFlight>,
    remote_space: Arc<(Mutex<RemoteSpaceSlot>, Condvar)>,
    pending_auth: Option<PendingBackupAuthSlot>,
    auth_cancel: Arc<AtomicBool>,
    disk_probe: Arc<Mutex<DiskProbeCache>>,
    active_targets: Vec<PathBuf>,
    collisions: Option<(usize, Arc<Vec<NameCollision>>)>,
}

impl BackupDialogState {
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
            connect_error: None,
            use_saved_connection: false,
            selected_profile_id: None,
            remote_path: "/".to_string(),
            remote_entries: Vec::new(),
            remote_browse_error: None,
            remote_auth_required: false,
            remote_inline_password: String::new(),
            remote_show_password: false,
            remote_free_space: None,
            remote_space_error: None,
            remote_browsing: false,
            remote_oauth_pending: None,
            hydrate_cloud_placeholders: false,
            keep_generations: None,
            read_back_verify: true,
            remote_loaded_key: None,
            remote_in_flight: None,
            remote_space: Arc::new((Mutex::new(RemoteSpaceSlot::default()), Condvar::new())),
            pending_auth: None,
            auth_cancel: Arc::new(AtomicBool::new(false)),
            disk_probe: Arc::new(Mutex::new(DiskProbeCache::default())),
            active_targets: Vec::new(),
            collisions: None,
        }
    }

    #[must_use]
    pub fn is_authenticating(&self) -> bool {
        self.pending_auth.is_some() || (self.use_saved_connection && self.remote_browsing)
    }

    #[must_use]
    pub fn to_options(&self) -> BackupOptions {
        BackupOptions {
            hydrate_cloud_placeholders: self.hydrate_cloud_placeholders,
            keep_generations: self.keep_generations,
            read_back_verify: self.read_back_verify || self.delete_originals_after,
            write_manifest: true,
        }
    }

    pub fn set_active_tasks(&mut self, snapshot: &TaskQueueSnapshot) {
        self.active_targets = snapshot
            .tasks
            .iter()
            .filter(|t| t.status.is_active_or_queued())
            .filter_map(|t| match &t.kind {
                TaskKindSummary::BackupCopy { target_path }
                | TaskKindSummary::BackupZip { target_path, .. } => Some(target_path.clone()),
                TaskKindSummary::Delete { .. } => None,
            })
            .collect();
    }

    fn active_target_conflict(&self, target: &Path) -> bool {
        !target.as_os_str().is_empty()
            && self
                .active_targets
                .iter()
                .any(|active| paths_overlap(active, target))
    }

    fn cancel_background(&mut self) {
        self.auth_cancel.store(true, Ordering::SeqCst);
        self.pending_auth = None;
    }

    fn name_collisions(&mut self) -> Arc<Vec<NameCollision>> {
        let len = self.sources.len();
        if let Some((cached_len, cached)) = &self.collisions {
            if *cached_len == len {
                return Arc::clone(cached);
            }
        }
        let fresh = Arc::new(compute_name_collisions(&self.sources));
        self.collisions = Some((len, Arc::clone(&fresh)));
        fresh
    }

    fn invalidate_probe(&self) {
        let mut cache = self.disk_probe.lock().unwrap_or_else(|e| e.into_inner());
        cache.requested = None;
        cache.result = None;
    }

    fn reset_remote_browse(&mut self) {
        self.remote_browse_error = None;
        self.remote_entries.clear();
        self.remote_free_space = None;
        self.remote_space_error = None;
        self.remote_browsing = false;
        self.remote_loaded_key = None;
        self.remote_in_flight = None;
        self.remote_oauth_pending = None;
        let mut slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
        slot.requested = None;
        slot.result = None;
    }

    fn current_remote_key(&self) -> Option<RemoteKey> {
        self.selected_profile_id
            .clone()
            .map(|id| (id, self.remote_path.clone()))
    }

    fn remote_space_pending(&self) -> bool {
        let current = self.current_remote_key();
        let slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
        current.is_some() && slot.requested == current
    }

    fn poll_remote_space(&mut self) {
        let current = self.current_remote_key();
        let taken = {
            let mut slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
            let taken = slot.result.take();
            if let Some((ref key, _)) = taken {
                if slot.requested.as_ref() == Some(key) {
                    slot.requested = None;
                }
            }
            taken
        };
        if let Some((key, res)) = taken {
            if Some(&key) == current.as_ref() {
                match res {
                    Ok(value) => {
                        self.remote_free_space = Some(value);
                        self.remote_space_error = None;
                    }
                    Err(err) => {
                        self.remote_free_space = None;
                        self.remote_space_error = Some(err);
                    }
                }
            }
        }
    }

    fn start_remote_space_probe(
        &mut self,
        ctx: &Context,
        picker: Arc<dyn DestinationPickerProvider>,
        profile_id: &str,
        path: &str,
        secret: Option<String>,
    ) -> Result<(), String> {
        let key: RemoteKey = (profile_id.to_string(), path.to_string());
        self.remote_free_space = None;
        self.remote_space_error = None;
        {
            let mut slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
            slot.requested = Some(key.clone());
            slot.result = None;
        }
        let slot_arc = Arc::clone(&self.remote_space);
        let repaint_ctx = ctx.clone();
        let profile = profile_id.to_string();
        let remote_path = path.to_string();
        let thread_key = key.clone();
        let spawn = thread::Builder::new()
            .name("troy-backup-remote-space".to_string())
            .spawn(move || {
                let res = picker.probe_free_space(&profile, &remote_path, secret.as_deref());
                {
                    let mut guard = slot_arc.0.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.requested.as_ref() == Some(&thread_key) {
                        guard.result = Some((thread_key, res));
                    }
                    slot_arc.1.notify_all();
                }
                repaint_ctx.request_repaint();
            });
        match spawn {
            Ok(_) => {
                let guard = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
                let _ = self.remote_space.1.wait_timeout_while(
                    guard,
                    Duration::from_millis(12),
                    |s| s.requested.as_ref() == Some(&key) && s.result.is_none(),
                );
                self.poll_remote_space();
                Ok(())
            }
            Err(err) => {
                let mut slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
                slot.requested = None;
                Err(err.to_string())
            }
        }
    }

    fn poll_disk_probe(
        &mut self,
        ctx: &Context,
        req: &BackupRequest,
        connector: Option<&NetworkFolderConnectFn>,
        check_recursion: bool,
        strings: &dyn TroyStrings,
    ) -> DiskProbeView {
        if req.destination_dir.as_os_str().is_empty() {
            return DiskProbeView {
                dest_is_dir: Some(false),
                ..DiskProbeView::default()
            };
        }
        let key = DiskProbeKey {
            destination_dir: req.destination_dir.clone(),
            target_path: resolve_backup_target_path(req),
            check_recursion,
        };
        let mut cache = self.disk_probe.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref res) = cache.result {
            if res.key == key {
                return DiskProbeView {
                    dest_is_dir: Some(res.dest_is_dir),
                    available_bytes: res.available_bytes,
                    target_exists: res.target_exists,
                    auth_required: res.auth_required.clone(),
                    connect_error: res.connect_error.clone(),
                    self_recursion: res.self_recursion,
                };
            }
        }
        if cache.requested.as_ref() != Some(&key) {
            cache.requested = Some(key.clone());
            let probe_arc = Arc::clone(&self.disk_probe);
            let repaint_ctx = ctx.clone();
            let conn = connector.cloned();
            let source_paths: Vec<PathBuf> = self.sources.iter().map(|s| s.path.clone()).collect();
            let thread_key = key.clone();
            let spawn = thread::Builder::new()
                .name("troy-disk-probe".to_string())
                .spawn(move || {
                    let key = thread_key;
                    let connect_res = if let Some(ref c) = conn {
                        c(&key.destination_dir, None, None)
                    } else {
                        connect_network_folder(&key.destination_dir, None, None)
                    };
                    let mut result = DiskProbeResult {
                        key: key.clone(),
                        dest_is_dir: false,
                        available_bytes: None,
                        target_exists: false,
                        auth_required: None,
                        connect_error: None,
                        self_recursion: false,
                    };
                    match connect_res {
                        NetworkConnectResult::Ready => {
                            result.dest_is_dir = true;
                            result.available_bytes = query_available_space(&key.destination_dir).ok();
                            result.target_exists = key.target_path.exists();
                            result.self_recursion = key.check_recursion
                                && canonical_self_recursion(&source_paths, &key.target_path);
                        }
                        NetworkConnectResult::AuthRequired(msg) => {
                            result.auth_required = Some(msg);
                        }
                        NetworkConnectResult::Failed(msg) => {
                            result.connect_error = Some(msg);
                        }
                    }
                    {
                        let mut guard = probe_arc.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.requested.as_ref() == Some(&key) {
                            guard.result = Some(result);
                        }
                    }
                    repaint_ctx.request_repaint();
                });
            if let Err(err) = spawn {
                cache.result = Some(DiskProbeResult {
                    key,
                    dest_is_dir: false,
                    available_bytes: None,
                    target_exists: false,
                    auth_required: None,
                    connect_error: Some(strings.bk_thread_spawn_failed(&err.to_string())),
                    self_recursion: false,
                });
            }
        }
        DiskProbeView::default()
    }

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

pub enum BackupDialogOutcome {
    KeepOpen,
    Cancelled,
    Confirmed(BackupRequest),
    ConfirmedRemote {
        request: BackupRequest,
        destination: RemoteDestinationSelection,
    },
}

pub fn show_backup_dialog(
    ctx: &Context,
    dialog: &mut BackupDialogState,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
) -> BackupDialogOutcome {
    show_backup_dialog_with_connector(ctx, dialog, size_unit, palette, pick_folder, None)
}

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
    let esc_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let esc_owned_by_popup = esc_pressed && egui::Popup::is_any_open(ctx);
    let confirming_at_start = dialog.confirming;
    dialog.poll_remote_space();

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
                NetworkConnectResult::AuthRequired(msg) => {
                    dialog.use_credentials = true;
                    dialog.auth_error = Some(msg);
                }
                NetworkConnectResult::Failed(msg) => {
                    dialog.use_credentials = true;
                    dialog.connect_error = Some(msg.clone());
                    dialog.auth_error = Some(msg);
                }
            }
        }
    }

    let mut is_open = true;
    let mut req = dialog.to_request();
    let source_is_remote = host
        .source_info
        .as_ref()
        .is_some_and(HostSourceInfo::is_remote);
    let device_path_blocked =
        !dialog.use_saved_connection && is_device_destination(&dialog.destination_dir);
    let probe_view = if dialog.use_saved_connection {
        DiskProbeView {
            dest_is_dir: Some(true),
            available_bytes: dialog.remote_free_space.flatten(),
            ..DiskProbeView::default()
        }
    } else if device_path_blocked {
        DiskProbeView {
            dest_is_dir: Some(false),
            ..DiskProbeView::default()
        }
    } else {
        dialog.poll_disk_probe(ctx, &req, connector, !source_is_remote, s)
    };
    let DiskProbeView {
        mut dest_is_dir,
        mut available_bytes,
        mut target_exists,
        auth_required,
        connect_error: probe_connect_error,
        self_recursion,
    } = probe_view;
    if !dialog.use_saved_connection {
        if probe_connect_error.is_some() {
            dialog.connect_error.clone_from(&probe_connect_error);
        } else if dest_is_dir == Some(true) || device_path_blocked {
            dialog.connect_error = None;
        }
    }
    let is_unc_dest = !dialog.use_saved_connection
        && !device_path_blocked
        && extract_unc_share_root(&req.destination_dir).is_some();
    if let Some(ref auth_msg) = auth_required {
        dialog.use_credentials = true;
        if dialog.auth_error.is_none() {
            dialog.auth_error = Some(auth_msg.clone());
        }
        dialog.prefilled_from_saved = false;
    } else if !dialog.use_saved_connection
        && !device_path_blocked
        && dialog.prefilled_from_saved
        && dest_is_dir == Some(false)
        && !is_unc_dest
    {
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
                dialog.reset_remote_browse();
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

    if dialog.delete_originals_after {
        dialog.read_back_verify = true;
    }

    let authenticating = dialog.is_authenticating();
    let remote_space_pending = dialog.use_saved_connection && dialog.remote_space_pending();
    let probe_pending = (!dialog.use_saved_connection
        && !device_path_blocked
        && dest_is_dir.is_none()
        && !req.destination_dir.as_os_str().is_empty())
        || remote_space_pending;
    let same_endpoint = if dialog.use_saved_connection {
        match (source_is_remote, host.source_info.as_ref(), selected_profile.as_ref()) {
            (true, Some(info), Some(prof)) => endpoints_match(info, prof),
            _ => false,
        }
    } else {
        !source_is_remote
    };
    let target_exists = if dialog.use_saved_connection {
        remote_target_exists(&dialog.remote_entries, &req, saved_is_smb)
    } else {
        target_exists
    };
    let backup_options = dialog.to_options();
    let remote_space_unknown = dialog.use_saved_connection && available_bytes.is_none();
    let mut validation = validate_backup_request_with_options(
        &req,
        &backup_options,
        dest_is_dir,
        if remote_space_unknown {
            Some(u64::MAX)
        } else {
            available_bytes
        },
        target_exists,
        same_endpoint,
    );
    if remote_space_unknown {
        validation.available_bytes = None;
        validation.has_enough_space = false;
        validation.deficit_bytes = 0;
    }
    if device_path_blocked {
        validation.error = Some(s.bk_err_device_path_blocked().into_owned());
    } else if !dialog.use_saved_connection
        && dest_is_dir == Some(false)
        && !req.sources.is_empty()
        && !req.destination_dir.as_os_str().is_empty()
        && validation.error.is_some()
    {
        if let Some(ref msg) = probe_connect_error {
            validation.error = Some(msg.clone());
        } else if let Some(ref msg) = dialog.connect_error {
            validation.error = Some(msg.clone());
        }
    }
    if !dialog.use_saved_connection && self_recursion {
        validation.error = Some(s.bk_err_self_recursion().into_owned());
    }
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
        let remote_recursion = same_endpoint
            && lexical_target_inside_sources(&validation.resolved_target_path, &req.sources);
        if req.sources.is_empty() {
            validation.error = Some(s.bk_err_no_items().into_owned());
        } else if selected_profile.is_none() {
            validation.error = Some(s.bk_err_select_saved_connection().into_owned());
        } else if let Some(ref prof) = selected_profile {
            if let Some(ref reason) = prof.blocked_by_policy {
                validation.error = Some(reason.clone());
            } else if dialog.remote_oauth_pending.is_some() {
                validation.error = Some(s.bk_err_oauth_pending().into_owned());
            } else if (prof.requires_password_prompt || dialog.remote_auth_required)
                && dialog.remote_inline_password.is_empty()
            {
                validation.error = Some(s.bk_err_enter_remote_password().into_owned());
            } else if target_name.is_empty() {
                validation.error = Some(s.bk_err_enter_target_name().into_owned());
            } else if target_name_invalid {
                validation.error = Some(s.bk_err_invalid_target_name().into_owned());
            } else if remote_recursion {
                validation.error = Some(s.bk_err_self_recursion().into_owned());
            }
        }
    }
    if validation.error.is_none()
        && dialog.active_target_conflict(&validation.resolved_target_path)
    {
        validation.error = Some(s.bk_err_active_task_conflict().into_owned());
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
        670.0
    } else if show_creds_panel {
        610.0
    } else if !dialog.confirming && is_unc_dest {
        540.0
    } else {
        510.0
    };
    let vp = ctx.input(|i| i.viewport_rect());
    let max_win_w = 560.0_f32.min((vp.width() - 24.0).max(320.0));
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
    let collisions = dialog.name_collisions();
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
                                    dialog.remote_browsing = false;
                                    dialog.remote_in_flight = None;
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
                                            dialog.remote_auth_required =
                                                first.requires_password_prompt;
                                            dialog.reset_remote_browse();
                                            selected_profile = Some(first.clone());
                                        }
                                    }
                                }
                            });
                            ui.add_space(6.0);
                        }

                        if dialog.use_saved_connection {
                            if remote_profiles.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(s.saved_connection_label().as_ref())
                                            .color(muted),
                                    );
                                    ui.label(
                                        RichText::new(s.no_saved_connections().as_ref())
                                            .small()
                                            .color(muted),
                                    );
                                });
                            } else {
                                let format_profile_label =
                                    |prof: &SavedDestinationProfile| -> String {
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
                                let mut picked_profile: Option<SavedDestinationProfile> = None;
                                ui.horizontal(|ui| {
                                    let conn_lbl = ui.label(
                                        RichText::new(s.saved_connection_label().as_ref())
                                            .color(muted),
                                    );
                                    let combo_w = ui.available_width().max(160.0);
                                    let combo_resp = egui::ComboBox::from_id_salt(
                                        "backup_remote_profile_combo",
                                    )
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
                                    dialog.reset_remote_browse();
                                    selected_profile = Some(prof);
                                }
                            }

                            ui.add_space(6.0);
                            let remote_path_lbl = ui.label(
                                RichText::new(s.remote_path_label().as_ref()).color(muted),
                            );
                            let mut trigger_browse = false;
                            let mut path_edit_focused = false;
                            let (_, up_parent) =
                                remote_dir_display_and_parent(&dialog.remote_path);
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width().max(1.0), 26.0),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(
                                            !dialog.remote_browsing,
                                            egui::Button::new(s.browse_button().as_ref())
                                                .min_size(Vec2::new(76.0, 26.0)),
                                        )
                                        .clicked()
                                    {
                                        trigger_browse = true;
                                    }
                                    if ui
                                        .add_enabled(
                                            up_parent.is_some() && !dialog.remote_browsing,
                                            egui::Button::new(s.up_button().as_ref())
                                                .min_size(Vec2::new(48.0, 26.0)),
                                        )
                                        .clicked()
                                    {
                                        if let Some(parent) = up_parent.clone() {
                                            dialog.remote_path = parent;
                                            dialog.remote_in_flight = None;
                                            trigger_browse = true;
                                        }
                                    }
                                    let edit = ui
                                        .add_enabled(
                                            !dialog.remote_browsing,
                                            egui::TextEdit::singleline(&mut dialog.remote_path)
                                                .desired_width(ui.available_width().max(80.0))
                                                .hint_text("/backups"),
                                        )
                                        .labelled_by(remote_path_lbl.id);
                                    path_edit_focused = edit.has_focus();
                                    if edit.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    {
                                        trigger_browse = true;
                                    }
                                },
                            );

                            let needs_inline_pw = dialog.remote_oauth_pending.is_none()
                                && (selected_profile
                                    .as_ref()
                                    .is_some_and(|p| p.requires_password_prompt)
                                    || dialog.remote_auth_required);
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
                                            dialog.remote_show_password =
                                                !dialog.remote_show_password;
                                        }
                                        let pw = ui
                                            .add_sized(
                                                [ui.available_width().max(80.0), 26.0],
                                                egui::TextEdit::singleline(
                                                    &mut dialog.remote_inline_password,
                                                )
                                                .password(!dialog.remote_show_password)
                                                .hint_text(s.password_label().as_ref()),
                                            )
                                            .labelled_by(pw_lbl.id);
                                        pw_edit_focused = pw.has_focus();
                                        if pw.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                        {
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

                            let current_profile_id = dialog.selected_profile_id.clone();
                            let mut cancel_oauth = false;
                            if let Some(oauth_msg) = dialog.remote_oauth_pending.clone() {
                                ui.add_space(6.0);
                                egui::Frame::NONE
                                    .fill(scale_alpha(accent, 0.10))
                                    .stroke(Stroke::new(1.0, scale_alpha(accent, 0.45)))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(egui::Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(s.bk_oauth_heading().as_ref())
                                                .small()
                                                .strong()
                                                .color(accent),
                                        );
                                        ui.label(RichText::new(&oauth_msg).small().color(primary));
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            if let (Some(picker), Some(ref prof_id)) = (
                                                host.destination_picker.as_ref(),
                                                &current_profile_id,
                                            ) {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(
                                                                s.bk_reopen_browser_button()
                                                                    .as_ref(),
                                                            )
                                                            .small()
                                                            .strong()
                                                            .color(contrast_on(accent)),
                                                        )
                                                        .fill(accent),
                                                    )
                                                    .clicked()
                                                {
                                                    picker.reopen_oauth_browser(prof_id);
                                                }
                                            }
                                            if ui
                                                .add(
                                                    egui::Button::new(s.cancel_button().as_ref())
                                                        .small(),
                                                )
                                                .clicked()
                                            {
                                                cancel_oauth = true;
                                            }
                                        });
                                    });
                            }
                            if cancel_oauth {
                                dialog.remote_oauth_pending = None;
                                dialog.remote_browsing = false;
                                dialog.remote_in_flight = None;
                                if let Some(ref prof_id) = current_profile_id {
                                    dialog.remote_loaded_key =
                                        Some((prof_id.clone(), dialog.remote_path.clone()));
                                }
                            }

                            if let (Some(picker), Some(ref prof_id)) =
                                (host.destination_picker.as_ref(), &current_profile_id)
                            {
                                let key = (prof_id.clone(), dialog.remote_path.clone());
                                let now = ctx.input(|i| i.time);
                                let pass = ctx.cumulative_pass_nr();
                                let poll_due = remote_poll_due(
                                    dialog.remote_in_flight.as_ref(),
                                    &key,
                                    now,
                                    pass,
                                );
                                let auto_load = dialog.remote_loaded_key.as_ref() != Some(&key)
                                    && !path_edit_focused
                                    && !pw_edit_focused
                                    && (!needs_inline_pw
                                        || !dialog.remote_inline_password.is_empty())
                                    && poll_due;
                                if trigger_browse || auto_load {
                                    let secret = (!dialog.remote_inline_password.is_empty())
                                        .then_some(dialog.remote_inline_password.as_str());
                                    match picker.browse_subfolders(
                                        prof_id,
                                        &dialog.remote_path,
                                        secret,
                                    ) {
                                        RemoteBrowseOutcome::Loading => {
                                            dialog.remote_browsing = true;
                                            dialog.remote_browse_error = None;
                                            dialog.remote_oauth_pending = None;
                                            dialog.remote_in_flight = Some(RemoteInFlight {
                                                key,
                                                last_time: now,
                                                last_pass: pass,
                                            });
                                        }
                                        RemoteBrowseOutcome::OAuthPending(msg) => {
                                            dialog.remote_browsing = false;
                                            dialog.remote_auth_required = false;
                                            dialog.remote_browse_error = None;
                                            dialog.remote_oauth_pending = Some(msg);
                                            dialog.remote_in_flight = Some(RemoteInFlight {
                                                key,
                                                last_time: now,
                                                last_pass: pass,
                                            });
                                        }
                                        RemoteBrowseOutcome::Entries(entries) => {
                                            dialog.remote_browsing = false;
                                            dialog.remote_in_flight = None;
                                            dialog.remote_oauth_pending = None;
                                            dialog.remote_entries = entries;
                                            dialog.remote_browse_error = None;
                                            dialog.remote_auth_required = false;
                                            let newly_loaded =
                                                dialog.remote_loaded_key.as_ref() != Some(&key);
                                            dialog.remote_loaded_key = Some(key);
                                            if newly_loaded || trigger_browse {
                                                let path_copy = dialog.remote_path.clone();
                                                let secret_owned = secret.map(str::to_owned);
                                                if let Err(err) = dialog.start_remote_space_probe(
                                                    ctx,
                                                    Arc::clone(picker),
                                                    prof_id,
                                                    &path_copy,
                                                    secret_owned,
                                                ) {
                                                    dialog.remote_space_error = Some(
                                                        s.bk_thread_spawn_failed(&err),
                                                    );
                                                }
                                            }
                                        }
                                        RemoteBrowseOutcome::AuthRequired(msg) => {
                                            dialog.remote_browsing = false;
                                            dialog.remote_in_flight = None;
                                            dialog.remote_oauth_pending = None;
                                            dialog.remote_auth_required = true;
                                            dialog.remote_browse_error = Some(msg);
                                            dialog.remote_loaded_key = Some(key);
                                        }
                                        RemoteBrowseOutcome::Error(msg) => {
                                            dialog.remote_browsing = false;
                                            dialog.remote_in_flight = None;
                                            dialog.remote_oauth_pending = None;
                                            dialog.remote_browse_error = Some(msg);
                                            dialog.remote_loaded_key = Some(key);
                                        }
                                    }
                                }
                                if dialog.remote_browsing || dialog.remote_oauth_pending.is_some() {
                                    ctx.request_repaint_after(Duration::from_millis(66));
                                }
                            } else {
                                dialog.remote_browsing = false;
                                dialog.remote_in_flight = None;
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
                            let current_dir_label = if host.streamer_mode && current_dir_raw != "/"
                            {
                                mask_path_for_streamer(
                                    &current_dir_raw,
                                    s.streamer_hidden_label().as_ref(),
                                )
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
                                                    egui::pos2(
                                                        rect.left() + 8.0,
                                                        rect.center().y - 6.0,
                                                    ),
                                                    vec2(14.0, 12.0),
                                                );
                                                let root_ic_col = if has_parent && resp.hovered() {
                                                    accent
                                                } else {
                                                    folder_amber
                                                };
                                                p.rect_filled(
                                                    egui::Rect::from_min_max(
                                                        ic.min,
                                                        egui::pos2(
                                                            ic.left() + 6.5,
                                                            ic.top() + 3.2,
                                                        ),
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
                                                        (rect.right() - right_pad)
                                                            .max(text_left + 20.0),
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
                                                        egui::pos2(
                                                            rect.right() - 12.0,
                                                            rect.center().y,
                                                        ),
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
                                                for (idx, entry) in dir_entries.iter().enumerate()
                                                {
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
                                                    p.line_segment(
                                                        [
                                                            egui::pos2(tree_x, rect.top()),
                                                            egui::pos2(
                                                                tree_x,
                                                                if is_last {
                                                                    mid_y
                                                                } else {
                                                                    rect.bottom() + 1.0
                                                                },
                                                            ),
                                                        ],
                                                        Stroke::new(1.0, guide_col),
                                                    );
                                                    p.line_segment(
                                                        [
                                                            egui::pos2(tree_x, mid_y),
                                                            egui::pos2(tree_x + 9.0, mid_y),
                                                        ],
                                                        Stroke::new(1.0, guide_col),
                                                    );
                                                    let ic = egui::Rect::from_min_size(
                                                        egui::pos2(tree_x + 12.0, mid_y - 6.0),
                                                        vec2(14.0, 12.0),
                                                    );
                                                    let icon_col = if resp.hovered() {
                                                        accent
                                                    } else {
                                                        folder_amber
                                                    };
                                                    p.rect_filled(
                                                        egui::Rect::from_min_max(
                                                            ic.min,
                                                            egui::pos2(
                                                                ic.left() + 6.5,
                                                                ic.top() + 3.2,
                                                            ),
                                                        ),
                                                        CornerRadius::same(1),
                                                        icon_col,
                                                    );
                                                    p.rect_filled(
                                                        egui::Rect::from_min_max(
                                                            egui::pos2(ic.left(), ic.top() + 2.5),
                                                            ic.max,
                                                        ),
                                                        CornerRadius::same(2),
                                                        scale_alpha(icon_col, 0.88),
                                                    );
                                                    let text_left = ic.right() + 7.0;
                                                    let text_rect = egui::Rect::from_min_max(
                                                        egui::pos2(text_left, rect.top()),
                                                        egui::pos2(
                                                            (rect.right() - 18.0)
                                                                .max(text_left + 20.0),
                                                            rect.bottom(),
                                                        ),
                                                    );
                                                    let clipped_painter =
                                                        p.with_clip_rect(text_rect);
                                                    clipped_painter.text(
                                                        egui::pos2(text_left, mid_y),
                                                        egui::Align2::LEFT_CENTER,
                                                        &lbl,
                                                        egui::FontId::proportional(12.5),
                                                        if resp.hovered() {
                                                            primary
                                                        } else {
                                                            scale_alpha(primary, 0.92)
                                                        },
                                                    );
                                                    p.text(
                                                        egui::pos2(rect.right() - 8.0, mid_y),
                                                        egui::Align2::RIGHT_CENTER,
                                                        "›",
                                                        egui::FontId::proportional(13.0),
                                                        if resp.hovered() {
                                                            accent
                                                        } else {
                                                            scale_alpha(muted, 0.55)
                                                        },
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
                                    dialog.remote_in_flight = None;
                                }
                            }
                        } else {
                            ui.label(RichText::new(s.dest_folder_label().as_ref()).color(muted));
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width().max(1.0), 28.0),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(
                                            !authenticating,
                                            egui::Button::new(s.browse_button().as_ref())
                                                .min_size(Vec2::new(86.0, 28.0)),
                                        )
                                        .on_hover_text(s.browse_tooltip().as_ref())
                                        .clicked()
                                    {
                                        if let Some(picker) = pick_folder.as_mut() {
                                            if let Some(dir) = picker() {
                                                dialog.destination_dir =
                                                    dir.to_string_lossy().into_owned();
                                                dialog.auth_error = None;
                                                dialog.connect_error = None;
                                            }
                                        }
                                    }
                                    let edit = ui.add_enabled(
                                        !authenticating,
                                        egui::TextEdit::singleline(&mut dialog.destination_dir)
                                            .desired_width(ui.available_width().max(100.0))
                                            .hint_text(s.dest_folder_hint().as_ref()),
                                    );
                                    if edit.changed() {
                                        dialog.auth_error = None;
                                        dialog.connect_error = None;
                                    }
                                },
                            );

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
                                            .layout_no_wrap(
                                                s.password_label().into_owned(),
                                                small_font,
                                                muted,
                                            )
                                            .size()
                                            .x;
                                        let label_w =
                                            (u_w.max(p_w) + 8.0).ceil().clamp(76.0, 150.0);

                                        ui.horizontal(|ui| {
                                            ui.allocate_ui_with_layout(
                                                vec2(label_w, 24.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(
                                                                s.username_label().as_ref(),
                                                            )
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
                                                            RichText::new(
                                                                s.password_label().as_ref(),
                                                            )
                                                            .small()
                                                            .color(muted),
                                                        )
                                                        .selectable(false)
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let conn_label = if authenticating {
                                                        s.connecting_label()
                                                    } else {
                                                        s.connect_button()
                                                    };
                                                    if ui
                                                        .add_enabled(
                                                            !authenticating
                                                                && !dialog
                                                                    .username
                                                                    .trim()
                                                                    .is_empty(),
                                                            egui::Button::new(
                                                                RichText::new(conn_label.as_ref())
                                                                    .small()
                                                                    .strong()
                                                                    .color(contrast_on(accent)),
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
                                                        dialog.show_password =
                                                            !dialog.show_password;
                                                    }
                                                    let p_edit = ui.add_enabled(
                                                        !authenticating,
                                                        egui::TextEdit::singleline(
                                                            &mut dialog.password,
                                                        )
                                                        .password(!dialog.show_password)
                                                        .desired_width(
                                                            ui.available_width().max(80.0),
                                                        )
                                                        .hint_text(s.password_label().as_ref()),
                                                    );
                                                    if p_edit.lost_focus()
                                                        && !authenticating
                                                        && ui.input(|i| {
                                                            i.key_pressed(egui::Key::Enter)
                                                        })
                                                    {
                                                        do_connect = true;
                                                    }
                                                },
                                            );
                                        });
                                        if let Some(ref aerr) = dialog.auth_error {
                                            ui.add_space(4.0);
                                            ui.label(RichText::new(aerr).small().color(err_color));
                                        }
                                    });
                                if do_connect && !authenticating && !dialog.username.trim().is_empty()
                                {
                                    let slot: PendingBackupAuthSlot = Arc::new(Mutex::new(None));
                                    let cancel_flag = Arc::new(AtomicBool::new(false));
                                    dialog.auth_cancel = Arc::clone(&cancel_flag);
                                    dialog.pending_auth = Some(Arc::clone(&slot));
                                    dialog.auth_error = None;
                                    dialog.connect_error = None;
                                    let target = req.destination_dir.clone();
                                    let user = dialog.username.trim().to_string();
                                    let mut pass = dialog.password.clone();
                                    let conn = connector.cloned();
                                    let repaint_ctx = ctx.clone();
                                    let spawn = thread::Builder::new()
                                        .name("troy-backup-net-connect".to_string())
                                        .spawn(move || {
                                            let res = if let Some(ref c) = conn {
                                                c(&target, Some(&user), Some(&pass))
                                            } else {
                                                connect_network_folder(
                                                    &target,
                                                    Some(&user),
                                                    Some(&pass),
                                                )
                                            };
                                            pass.clear();
                                            if cancel_flag.load(Ordering::SeqCst) {
                                                if matches!(res, NetworkConnectResult::Ready) {
                                                    rollback_connection(&target);
                                                }
                                                return;
                                            }
                                            *slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                                Some(res);
                                            repaint_ctx.request_repaint();
                                        });
                                    if let Err(err) = spawn {
                                        dialog.pending_auth = None;
                                        let msg = s.bk_thread_spawn_failed(&err.to_string());
                                        dialog.auth_error = Some(msg.clone());
                                        dialog.connect_error = Some(msg);
                                    }
                                }
                            }
                        }

                        ui.add_space(4.0);
                        if let Some(avail) = validation.available_bytes {
                            let avail_str = format_size(avail, size_unit);
                            if validation.has_enough_space {
                                let after = format_size(
                                    avail.saturating_sub(validation.required_bytes),
                                    size_unit,
                                );
                                ui.label(
                                    RichText::new(s.bk_space_ok(&avail_str, &after))
                                        .small()
                                        .color(ok_color),
                                );
                            } else {
                                let deficit = format_size(validation.deficit_bytes, size_unit);
                                ui.label(
                                    RichText::new(s.bk_space_short(
                                        &avail_str,
                                        &total_size,
                                        &deficit,
                                    ))
                                    .small()
                                    .color(
                                        if dialog.is_zip
                                            && dialog.compression != ZipCompressionLevel::None
                                        {
                                            warn_color
                                        } else {
                                            err_color
                                        },
                                    ),
                                );
                            }
                        } else if probe_pending {
                            ui.label(
                                RichText::new(s.bk_space_checking().as_ref())
                                    .small()
                                    .italics()
                                    .color(muted),
                            );
                        } else if dialog.use_saved_connection {
                            if let Some(ref rerr) = dialog.remote_space_error {
                                ui.label(
                                    RichText::new(s.bk_space_remote_error(rerr))
                                        .small()
                                        .color(warn_color),
                                );
                            } else if dialog.remote_free_space == Some(None) {
                                ui.label(
                                    RichText::new(s.bk_space_remote_unknown().as_ref())
                                        .small()
                                        .color(muted),
                                );
                            }
                        } else if auth_required.is_some() {
                            ui.label(
                                RichText::new(s.bk_space_auth_required().as_ref())
                                    .small()
                                    .color(warn_color),
                            );
                        } else if is_unc_dest && dest_is_dir == Some(true) {
                            ui.label(
                                RichText::new(s.bk_space_unc_unknown().as_ref())
                                    .small()
                                    .color(warn_color),
                            );
                        } else if !dialog.destination_dir.trim().is_empty() && !device_path_blocked
                        {
                            if let Some(ref cerr) = dialog.connect_error {
                                ui.label(RichText::new(cerr).small().color(err_color));
                            } else {
                                ui.label(
                                    RichText::new(s.bk_space_unreadable().as_ref())
                                        .small()
                                        .color(err_color),
                                );
                            }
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
                            ui.label(
                                RichText::new(s.zip_compression_label().as_ref()).color(muted),
                            );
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
                            ui.label(
                                RichText::new(s.archive_filename_label().as_ref()).color(muted),
                            );
                            ui.add_sized(
                                [ui.available_width(), 28.0],
                                egui::TextEdit::singleline(&mut dialog.archive_name)
                                    .hint_text("backup.zip"),
                            );
                        } else {
                            ui.label(
                                RichText::new(s.subfolder_name_label().as_ref()).color(muted),
                            );
                            ui.add_sized(
                                [ui.available_width(), 28.0],
                                egui::TextEdit::singleline(&mut dialog.folder_name)
                                    .hint_text("TroyBackup_folder"),
                            );
                        }

                        let show_target_line = (!dialog.use_saved_connection
                            && !dialog.destination_dir.trim().is_empty())
                            || (dialog.use_saved_connection && selected_profile.is_some());
                        if show_target_line {
                            let target_raw = validation.resolved_target_path.to_string_lossy();
                            let shown_target = if host.streamer_mode {
                                mask_path_for_streamer(
                                    &target_raw,
                                    s.streamer_hidden_label().as_ref(),
                                )
                            } else {
                                target_raw.into_owned()
                            };
                            ui.label(
                                RichText::new(s.bk_target_label(&shown_target))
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
                                        RichText::new(s.delete_originals_checkbox().as_ref())
                                            .color(primary),
                                    );
                                }
                            },
                        );
                        if dialog.delete_originals_after {
                            dialog.read_back_verify = true;
                            ui.label(
                                RichText::new(s.delete_originals_note().as_ref())
                                    .small()
                                    .color(err_color),
                            );
                        }

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if dialog.delete_originals_after {
                                let mut locked_verify = true;
                                ui.add_enabled(
                                    false,
                                    egui::Checkbox::new(
                                        &mut locked_verify,
                                        RichText::new(s.bk_read_back_verify_checkbox().as_ref())
                                            .small()
                                            .color(primary),
                                    ),
                                )
                                .on_disabled_hover_text(
                                    s.bk_read_back_verify_locked_note().as_ref(),
                                );
                            } else {
                                ui.checkbox(
                                    &mut dialog.read_back_verify,
                                    RichText::new(s.bk_read_back_verify_checkbox().as_ref())
                                        .small()
                                        .color(primary),
                                );
                            }

                            let mut keep_enabled = dialog.keep_generations.is_some();
                            if ui
                                .checkbox(
                                    &mut keep_enabled,
                                    RichText::new(s.bk_keep_generations_checkbox().as_ref())
                                        .small()
                                        .color(primary),
                                )
                                .changed()
                            {
                                dialog.keep_generations = if keep_enabled { Some(3) } else { None };
                            }
                            if let Some(ref mut count) = dialog.keep_generations {
                                let gen_lbl = ui.label(
                                    RichText::new(s.bk_keep_generations_count_label().as_ref())
                                        .small()
                                        .color(muted),
                                );
                                ui.add(egui::DragValue::new(count).range(1..=99).speed(0.1))
                                    .labelled_by(gen_lbl.id);
                            }
                        });

                        ui.checkbox(
                            &mut dialog.hydrate_cloud_placeholders,
                            RichText::new(s.bk_hydrate_placeholders_checkbox().as_ref())
                                .small()
                                .color(primary),
                        );
                        if dialog.hydrate_cloud_placeholders {
                            ui.label(
                                RichText::new(s.bk_hydrate_placeholders_warning().as_ref())
                                    .small()
                                    .color(warn_color),
                            );
                        }

                        if !collisions.is_empty() {
                            ui.add_space(6.0);
                            egui::Frame::NONE
                                .fill(scale_alpha(warn_color, 0.10))
                                .stroke(Stroke::new(1.0, scale_alpha(warn_color, 0.45)))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(
                                            s.bk_name_collisions_heading(collisions.len()),
                                        )
                                        .small()
                                        .strong()
                                        .color(warn_color),
                                    );
                                    ui.add_space(4.0);
                                    ScrollArea::vertical()
                                        .id_salt("backup_name_collisions_scroll")
                                        .max_height(88.0)
                                        .auto_shrink([false, true])
                                        .show(ui, |ui| {
                                            egui::Grid::new("backup_name_collisions_grid")
                                                .num_columns(2)
                                                .spacing([10.0, 2.0])
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(
                                                            s.bk_collision_source_col().as_ref(),
                                                        )
                                                        .small()
                                                        .strong()
                                                        .color(muted),
                                                    );
                                                    ui.label(
                                                        RichText::new(
                                                            s.bk_collision_stored_col().as_ref(),
                                                        )
                                                        .small()
                                                        .strong()
                                                        .color(muted),
                                                    );
                                                    ui.end_row();
                                                    for group in collisions.iter() {
                                                        for (src_path, stored_name) in
                                                            &group.entries
                                                        {
                                                            let raw_src =
                                                                src_path.to_string_lossy();
                                                            let shown_src = if host.streamer_mode {
                                                                mask_path_for_streamer(
                                                                    &raw_src,
                                                                    s.streamer_hidden_label()
                                                                        .as_ref(),
                                                                )
                                                            } else {
                                                                middle_truncate_keep_filename(
                                                                    &raw_src, 38,
                                                                )
                                                            };
                                                            ui.label(
                                                                RichText::new(shown_src)
                                                                    .small()
                                                                    .color(muted),
                                                            );
                                                            ui.label(
                                                                RichText::new(stored_name)
                                                                    .small()
                                                                    .monospace()
                                                                    .color(primary),
                                                            );
                                                            ui.end_row();
                                                        }
                                                    }
                                                });
                                        });
                                });
                        }

                        ui.add_space(6.0);
                        if let Some(err) = &validation.error {
                            ui.label(RichText::new(s.error_banner(err)).small().color(err_color));
                        } else if let Some(warn) = &validation.warning {
                            ui.label(
                                RichText::new(s.bk_warning_banner(warn))
                                    .small()
                                    .color(warn_color),
                            );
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
                        let can_continue =
                            validation.error.is_none() && !probe_pending && !authenticating;
                        if ui
                            .add_enabled(
                                can_continue,
                                egui::Button::new(
                                    RichText::new(s.continue_button().as_ref()).strong(),
                                )
                                .min_size(Vec2::new(110.0, 30.0)),
                            )
                            .clicked()
                        {
                            dialog.confirming = true;
                        }
                    });
                });
            } else {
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
                                        format!(
                                            "{} — {}",
                                            s.mode_zip_archive(),
                                            s.zip_level_label(lvl)
                                        )
                                    }
                                };
                                let dest_raw = validation.resolved_target_path.to_string_lossy();
                                let shown_dest = if host.streamer_mode {
                                    mask_path_for_streamer(
                                        &dest_raw,
                                        s.streamer_hidden_label().as_ref(),
                                    )
                                } else {
                                    dest_raw.into_owned()
                                };
                                ui.label(s.bk_confirm_items(req.sources.len(), &total_size));
                                ui.label(s.bk_confirm_mode(&mode_desc));
                                ui.label(s.bk_confirm_destination(&shown_dest));
                                if let Some(avail) = validation.available_bytes {
                                    let avail_str = format_size(avail, size_unit);
                                    ui.label(s.bk_confirm_free_space(&avail_str));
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
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(s.bk_confirm_delete_list_heading(req.sources.len()))
                                    .small()
                                    .strong()
                                    .color(err_color),
                            );
                            egui::Frame::NONE
                                .fill(scale_alpha(err_color, 0.08))
                                .stroke(Stroke::new(1.0, scale_alpha(err_color, 0.35)))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ScrollArea::vertical()
                                        .id_salt("backup_confirm_delete_paths")
                                        .max_height(110.0)
                                        .auto_shrink([false, true])
                                        .show(ui, |ui| {
                                            for src in &req.sources {
                                                let raw = src.path.to_string_lossy();
                                                let shown = if host.streamer_mode {
                                                    mask_path_for_streamer(
                                                        &raw,
                                                        s.streamer_hidden_label().as_ref(),
                                                    )
                                                } else {
                                                    raw.into_owned()
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(shown)
                                                            .small()
                                                            .monospace()
                                                            .color(primary),
                                                    )
                                                    .selectable(true),
                                                );
                                            }
                                        });
                                });
                        } else {
                            ui.label(
                                RichText::new(s.bk_confirm_async_note().as_ref())
                                    .small()
                                    .color(muted),
                            );
                        }
                        if let Some(err) = &validation.error {
                            ui.add_space(4.0);
                            ui.label(RichText::new(s.error_banner(err)).small().color(err_color));
                        } else if let Some(warn) = &validation.warning {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(s.bk_warning_banner(warn))
                                    .small()
                                    .color(warn_color),
                            );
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
                        let start_bg = if req.delete_originals_after {
                            err_color
                        } else {
                            accent
                        };
                        let start_text_color = contrast_on(start_bg);
                        let start_btn = egui::Button::new(
                            RichText::new(start_label.as_ref())
                                .strong()
                                .color(start_text_color),
                        )
                        .fill(start_bg)
                        .min_size(Vec2::new(136.0, 32.0));
                        let can_confirm =
                            validation.error.is_none() && !probe_pending && !authenticating;
                        if ui.add_enabled(can_confirm, start_btn).clicked() {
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

    if esc_pressed && !esc_owned_by_popup && matches!(outcome, BackupDialogOutcome::KeepOpen) {
        if confirming_at_start {
            dialog.confirming = false;
        } else {
            outcome = BackupDialogOutcome::Cancelled;
        }
    }

    if !is_open || matches!(outcome, BackupDialogOutcome::Cancelled) {
        dialog.cancel_background();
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
    RestoreFromTask(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelAllConfirmOutcome {
    KeepOpen,
    ContinueTasks,
    ConfirmCancelAll,
}

pub fn show_cancel_all_confirm_dialog(
    ctx: &Context,
    active_count: usize,
    palette: &ThemePalette,
) -> CancelAllConfirmOutcome {
    show_cancel_all_confirm_dialog_with_strings(ctx, active_count, palette, &DefaultEnglishStrings)
}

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

#[derive(Debug, Clone, Copy, Default)]
pub struct TaskOverlayContext<'a> {
    pub streamer_mode: bool,
    pub skipped_items: Option<&'a HashMap<u64, Vec<SkippedItemRecord>>>,
}

fn srgb_channel_linear(c: u8) -> f32 {
    let v = f32::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(c: Color32) -> f32 {
    0.2126 * srgb_channel_linear(c.r())
        + 0.7152 * srgb_channel_linear(c.g())
        + 0.0722 * srgb_channel_linear(c.b())
}

fn contrast_on(bg: Color32) -> Color32 {
    let dark = Color32::from_rgb(16, 18, 22);
    let bg_l = relative_luminance(bg);
    let white_ratio = (1.0 + 0.05) / (bg_l + 0.05);
    let dark_l = relative_luminance(dark);
    let dark_ratio = (bg_l + 0.05) / (dark_l + 0.05);
    if white_ratio >= dark_ratio {
        Color32::WHITE
    } else {
        dark
    }
}

fn middle_truncate_keep_filename(raw: &str, max_chars: usize) -> String {
    let total = raw.chars().count();
    if total <= max_chars || max_chars < 6 {
        return raw.to_string();
    }
    let sep_pos = raw.rfind(['/', '\\']);
    let Some(pos) = sep_pos else {
        let keep = max_chars.saturating_sub(1);
        let tail: String = raw
            .chars()
            .skip(total.saturating_sub(keep))
            .collect();
        return format!("…{tail}");
    };
    let sep = &raw[pos..=pos];
    let dir_part = &raw[..pos];
    let file_part = &raw[pos + 1..];
    let file_len = file_part.chars().count();
    let needed_for_file = file_len + 2;
    if needed_for_file >= max_chars {
        let keep = max_chars.saturating_sub(1);
        let tail: String = file_part
            .chars()
            .skip(file_len.saturating_sub(keep))
            .collect();
        return format!("…{tail}");
    }
    let budget = max_chars.saturating_sub(needed_for_file);
    let prefix: String = dir_part.chars().take(budget).collect();
    format!("{prefix}…{sep}{file_part}")
}

fn mask_task_title_for_streamer(title: &str, hidden_token: &str) -> String {
    if let Some((left, right)) = title.split_once(" -> ") {
        format!("{left} -> {}", mask_path_for_streamer(right, hidden_token))
    } else {
        title.to_string()
    }
}

fn mask_current_file_for_streamer(raw: &str, hidden_token: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    if let Some((prefix, rhs)) = raw.split_once(": ") {
        let masked_rhs = if rhs.contains(['/', '\\', ':']) {
            mask_path_for_streamer(rhs, hidden_token)
        } else {
            hidden_token.to_string()
        };
        return format!("{prefix}: {masked_rhs}");
    }
    if raw.contains(['/', '\\']) || (raw.len() >= 2 && raw.as_bytes().get(1) == Some(&b':')) {
        return mask_path_for_streamer(raw, hidden_token);
    }
    raw.to_string()
}

fn format_rich_error_summary(rich: &RichError, streamer_mode: bool) -> String {
    let safe = rich.redacted(streamer_mode);
    if !safe.technical_detail.is_empty() {
        format!("{:?}: {}", safe.code, safe.technical_detail)
    } else if !safe.summary_i18n_key.is_empty() {
        format!("{:?} ({})", safe.code, safe.summary_i18n_key)
    } else {
        format!("{:?}", safe.code)
    }
}

fn is_backup_task_kind(kind: &TaskKindSummary) -> bool {
    matches!(
        kind,
        TaskKindSummary::BackupCopy { .. } | TaskKindSummary::BackupZip { .. }
    )
}

pub fn show_task_queue_overlay_positioned_with_strings(
    ctx: &Context,
    snapshot: &TaskQueueSnapshot,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    saved_pos: &mut Option<[f32; 2]>,
    pos_changed: &mut bool,
    strings: &dyn TroyStrings,
) -> Vec<TaskQueueAction> {
    show_task_queue_overlay_with_context(
        ctx,
        snapshot,
        size_unit,
        palette,
        saved_pos,
        pos_changed,
        strings,
        &TaskOverlayContext::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn show_task_queue_overlay_with_context(
    ctx: &Context,
    snapshot: &TaskQueueSnapshot,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    saved_pos: &mut Option<[f32; 2]>,
    pos_changed: &mut bool,
    strings: &dyn TroyStrings,
    overlay_ctx: &TaskOverlayContext<'_>,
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
    let streamer_mode = overlay_ctx.streamer_mode;
    let hidden_token = strings.streamer_hidden_label();
    let now_time = ctx.input(|i| i.time);

    let panel_width = 480.0;
    let vp = ctx.input(|i| i.viewport_rect());
    let est_h = (110.0 + (snapshot.tasks.len().min(3) as f32) * 116.0)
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
                            .color(if agg.errored_count > 0 {
                                err_col
                            } else {
                                primary
                            }),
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
                        let all_completed_ok = !has_active
                            && agg.errored_count == 0
                            && !snapshot.tasks.is_empty()
                            && snapshot
                                .tasks
                                .iter()
                                .all(|t| matches!(t.status, TaskStatus::Completed));
                        if all_completed_ok {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(strings.done_close_button().as_ref())
                                            .small()
                                            .strong()
                                            .color(ok_col),
                                    )
                                    .fill(scale_alpha(ok_col, 0.18))
                                    .stroke(Stroke::new(1.0, scale_alpha(ok_col, 0.7))),
                                )
                                .clicked()
                            {
                                actions.push(TaskQueueAction::DismissCompleted);
                            }
                        } else if snapshot.tasks.iter().any(|t| t.status.is_terminal())
                            && ui
                                .small_button(strings.clear_done_button().as_ref())
                                .clicked()
                        {
                            actions.push(TaskQueueAction::DismissCompleted);
                        }
                    });
                });

                if agg.total_bytes > 0 {
                    let agg_pct = agg.overall_fraction() * 100.0;
                    let speed_str = if agg.speed_bytes_per_sec.is_finite()
                        && agg.speed_bytes_per_sec > 1.0
                    {
                        format!(
                            "  ·  {}/s",
                            format_size(agg.speed_bytes_per_sec as u64, size_unit)
                        )
                    } else {
                        String::new()
                    };
                    let done_s = format_progress_size(agg.completed_bytes, size_unit);
                    let tot_s = format_progress_size(agg.total_bytes, size_unit);
                    let eta_s = format_eta(agg.eta_secs);
                    ui.add(
                        egui::Label::new(
                            RichText::new(strings.bk_task_total_summary(
                                &done_s, &tot_s, agg_pct, &speed_str, &eta_s,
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
                            TaskStatus::PausedWithError(_) | TaskStatus::Failed(_) => {
                                Stroke::new(1.2, err_col)
                            }
                            TaskStatus::Reconnecting { .. }
                            | TaskStatus::CompletedWithSkipped { .. } => Stroke::new(1.2, warn),
                            TaskStatus::Completed => Stroke::new(1.0, scale_alpha(ok_col, 0.55)),
                            TaskStatus::Cancelled => Stroke::new(1.0, scale_alpha(muted, 0.45)),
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
                                        let is_completed_clean =
                                            matches!(task.status, TaskStatus::Completed);
                                        let is_completed_skipped = matches!(
                                            task.status,
                                            TaskStatus::CompletedWithSkipped { .. }
                                        );
                                        let can_restore = (is_completed_clean
                                            || is_completed_skipped)
                                            && is_backup_task_kind(&task.kind);
                                        if task.status.is_terminal() {
                                            if !is_completed_clean
                                                && ui.small_button("×").clicked()
                                            {
                                                actions.push(TaskQueueAction::Dismiss(task.id));
                                            }
                                            if can_restore
                                                && ui
                                                    .small_button(
                                                        strings.bk_task_restore_button().as_ref(),
                                                    )
                                                    .clicked()
                                            {
                                                actions.push(TaskQueueAction::RestoreFromTask(
                                                    task.id,
                                                ));
                                            }
                                        } else {
                                            if ui
                                                .small_button(strings.cancel_button().as_ref())
                                                .clicked()
                                            {
                                                actions.push(TaskQueueAction::Cancel(task.id));
                                            }
                                            match &task.status {
                                                TaskStatus::Running | TaskStatus::Preparing
                                                    if ui
                                                        .small_button(
                                                            strings.bk_task_pause_button().as_ref(),
                                                        )
                                                        .clicked() =>
                                                {
                                                    actions.push(TaskQueueAction::Pause(task.id));
                                                }
                                                TaskStatus::Paused
                                                    if ui
                                                        .small_button(
                                                            strings
                                                                .bk_task_resume_button()
                                                                .as_ref(),
                                                        )
                                                        .clicked() =>
                                                {
                                                    actions.push(TaskQueueAction::Resume(task.id));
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
                                                match &task.status {
                                                    TaskStatus::Completed => {
                                                        ui.label(
                                                            RichText::new(
                                                                strings.task_done_badge().as_ref(),
                                                            )
                                                            .strong()
                                                            .small()
                                                            .color(ok_col),
                                                        );
                                                    }
                                                    TaskStatus::CompletedWithSkipped { skipped } => {
                                                        ui.label(
                                                            RichText::new(
                                                                strings.bk_task_done_skipped_badge(
                                                                    *skipped,
                                                                ),
                                                            )
                                                            .strong()
                                                            .small()
                                                            .color(warn),
                                                        );
                                                    }
                                                    TaskStatus::Failed(_) => {
                                                        ui.label(
                                                            RichText::new(
                                                                strings
                                                                    .bk_task_failed_badge()
                                                                    .as_ref(),
                                                            )
                                                            .strong()
                                                            .small()
                                                            .color(err_col),
                                                        );
                                                    }
                                                    TaskStatus::Cancelled => {
                                                        ui.label(
                                                            RichText::new(
                                                                strings
                                                                    .bk_task_cancelled_badge()
                                                                    .as_ref(),
                                                            )
                                                            .strong()
                                                            .small()
                                                            .color(muted),
                                                        );
                                                    }
                                                    _ => {}
                                                }
                                                let shown_title = if streamer_mode {
                                                    mask_task_title_for_streamer(
                                                        &task.title,
                                                        hidden_token.as_ref(),
                                                    )
                                                } else {
                                                    task.title.clone()
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(shown_title)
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

                                let shown_current_file = if streamer_mode {
                                    mask_current_file_for_streamer(
                                        &task.current_file_name,
                                        hidden_token.as_ref(),
                                    )
                                } else {
                                    task.current_file_name.clone()
                                };
                                if !shown_current_file.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(middle_truncate_keep_filename(
                                                &shown_current_file,
                                                64,
                                            ))
                                            .small()
                                            .color(muted),
                                        )
                                        .truncate(),
                                    );
                                }

                                let bar_color = match &task.status {
                                    TaskStatus::Completed => ok_col,
                                    TaskStatus::Cancelled => muted,
                                    TaskStatus::CompletedWithSkipped { .. }
                                    | TaskStatus::Paused
                                    | TaskStatus::Reconnecting { .. } => warn,
                                    TaskStatus::PausedWithError(_) | TaskStatus::Failed(_) => {
                                        err_col
                                    }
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
                                    let buf_s = format_progress_size(
                                        task.buffered_bytes.max(task.completed_bytes),
                                        size_unit,
                                    );
                                    strings.bk_task_ram_read_prefix(&buf_s)
                                } else if task.current_file_total > 0
                                    && matches!(task.status, TaskStatus::Running)
                                {
                                    let done_s =
                                        format_progress_size(task.current_file_bytes, size_unit);
                                    let tot_s =
                                        format_progress_size(task.current_file_total, size_unit);
                                    strings.bk_task_file_progress_prefix(&done_s, &tot_s)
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
                                let speed_part = if task.speed_bytes_per_sec.is_finite()
                                    && task.speed_bytes_per_sec > 1.0
                                {
                                    format!(
                                        "  ·  {}/s  ·  ETA: {}",
                                        format_size(task.speed_bytes_per_sec as u64, size_unit),
                                        format_eta(task.eta_secs)
                                    )
                                } else if matches!(task.status, TaskStatus::Queued) {
                                    format!("  ·  {}", strings.bk_task_queued_label())
                                } else {
                                    String::new()
                                };
                                let overall_label = if task.ram_batch_active
                                    && matches!(task.status, TaskStatus::Running)
                                {
                                    strings.bk_task_written_label()
                                } else {
                                    strings.bk_task_overall_label()
                                };
                                let files_suffix = strings
                                    .bk_task_files_suffix(task.completed_files, task.total_files);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!(
                                            "{file_part}{overall_label}: {} / {}{pct_part} {files_suffix}{speed_part}",
                                            format_progress_size(task.completed_bytes, size_unit),
                                            format_progress_size(task.total_bytes, size_unit),
                                        ))
                                        .small()
                                        .monospace()
                                        .color(muted),
                                    )
                                    .truncate(),
                                );

                                if let TaskStatus::Reconnecting {
                                    attempt,
                                    max_attempts,
                                    reason,
                                } = &task.status
                                {
                                    let timer_id = egui::Id::NULL
                                        .with(("troy_reconn_start", task.id, *attempt));
                                    let started = ui.data_mut(|d| {
                                        *d.get_temp_mut_or_insert_with(timer_id, || now_time)
                                    });
                                    let elapsed_secs =
                                        (now_time - started).max(0.0).floor() as u64;
                                    ctx.request_repaint_after(Duration::from_millis(250));
                                    ui.add_space(4.0);
                                    egui::Frame::NONE
                                        .fill(scale_alpha(warn, 0.14))
                                        .stroke(Stroke::new(1.0, warn))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(
                                                    strings.bk_task_reconnecting_badge(
                                                        *attempt,
                                                        *max_attempts,
                                                        elapsed_secs,
                                                    ),
                                                )
                                                .small()
                                                .strong()
                                                .color(warn),
                                            );
                                            let shown_reason = if streamer_mode {
                                                troy_model::redact_secrets(reason)
                                            } else {
                                                reason.clone()
                                            };
                                            ui.label(
                                                RichText::new(shown_reason).small().color(primary),
                                            );
                                        });
                                }

                                if let TaskStatus::PausedWithError(detail) = &task.status {
                                    ui.add_space(4.0);
                                    egui::Frame::NONE
                                        .fill(scale_alpha(err_col, 0.12))
                                        .stroke(Stroke::new(1.0, err_col))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            let shown_summary = if streamer_mode {
                                                troy_model::redact_secrets(&detail.summary)
                                            } else {
                                                detail.summary.clone()
                                            };
                                            ui.label(
                                                RichText::new(shown_summary)
                                                    .small()
                                                    .strong()
                                                    .color(err_col),
                                            );
                                            let raw_path = detail.path.to_string_lossy();
                                            let safe_path = if streamer_mode {
                                                mask_path_for_streamer(
                                                    &raw_path,
                                                    hidden_token.as_ref(),
                                                )
                                            } else {
                                                raw_path.into_owned()
                                            };
                                            let display_path =
                                                middle_truncate_keep_filename(&safe_path, 56);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(
                                                        strings.bk_task_path_label(&display_path),
                                                    )
                                                    .small()
                                                    .color(primary),
                                                )
                                                .selectable(true),
                                            )
                                            .on_hover_text(safe_path);
                                            ui.label(
                                                RichText::new(
                                                    strings.bk_task_fix_label(&detail.remediation),
                                                )
                                                .small()
                                                .color(muted),
                                            );
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(
                                                                strings
                                                                    .bk_task_retry_button()
                                                                    .as_ref(),
                                                            )
                                                            .strong()
                                                            .color(contrast_on(accent)),
                                                        )
                                                        .fill(accent),
                                                    )
                                                    .clicked()
                                                {
                                                    actions.push(TaskQueueAction::Retry(task.id));
                                                }
                                                if ui
                                                    .button(
                                                        strings.bk_task_skip_file_button().as_ref(),
                                                    )
                                                    .clicked()
                                                {
                                                    actions
                                                        .push(TaskQueueAction::SkipFile(task.id));
                                                }
                                                if ui
                                                    .button(
                                                        strings
                                                            .bk_task_cancel_job_button()
                                                            .as_ref(),
                                                    )
                                                    .clicked()
                                                {
                                                    actions.push(TaskQueueAction::Cancel(task.id));
                                                }
                                            });
                                        });
                                }

                                if let TaskStatus::Failed(rich) = &task.status {
                                    ui.add_space(4.0);
                                    egui::Frame::NONE
                                        .fill(scale_alpha(err_col, 0.12))
                                        .stroke(Stroke::new(1.0, err_col))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format_rich_error_summary(
                                                    rich,
                                                    streamer_mode,
                                                ))
                                                .small()
                                                .strong()
                                                .color(err_col),
                                            );
                                            if let Some(ref affected) = rich.affected_path_or_uri {
                                                let raw_path = affected.to_string_lossy();
                                                let safe_path = if streamer_mode {
                                                    mask_path_for_streamer(
                                                        &raw_path,
                                                        hidden_token.as_ref(),
                                                    )
                                                } else {
                                                    raw_path.into_owned()
                                                };
                                                let display_path =
                                                    middle_truncate_keep_filename(&safe_path, 56);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(
                                                            strings
                                                                .bk_task_path_label(&display_path),
                                                        )
                                                        .small()
                                                        .color(primary),
                                                    )
                                                    .selectable(true),
                                                )
                                                .on_hover_text(safe_path);
                                            }
                                            ui.add_space(3.0);
                                            ui.horizontal_wrapped(|ui| {
                                                let (orig_txt, orig_col) =
                                                    if rich.integrity.originals_intact {
                                                        (
                                                            strings.bk_task_integrity_originals_ok(),
                                                            ok_col,
                                                        )
                                                    } else {
                                                        (
                                                            strings
                                                                .bk_task_integrity_originals_modified(),
                                                            warn,
                                                        )
                                                    };
                                                ui.label(
                                                    RichText::new(orig_txt.as_ref())
                                                        .small()
                                                        .strong()
                                                        .color(orig_col),
                                                );
                                                ui.label(RichText::new("·").small().color(muted));
                                                let (prev_txt, prev_col) =
                                                    if rich.integrity.previous_artifact_intact {
                                                        (
                                                            strings.bk_task_integrity_prev_ok(),
                                                            ok_col,
                                                        )
                                                    } else {
                                                        (
                                                            strings
                                                                .bk_task_integrity_prev_modified(),
                                                            warn,
                                                        )
                                                    };
                                                ui.label(
                                                    RichText::new(prev_txt.as_ref())
                                                        .small()
                                                        .color(prev_col),
                                                );
                                                match &rich.cleanup {
                                                    CleanupStatus::NotApplicable => {}
                                                    CleanupStatus::Clean => {
                                                        ui.label(
                                                            RichText::new("·").small().color(muted),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                strings
                                                                    .bk_task_cleanup_clean()
                                                                    .as_ref(),
                                                            )
                                                            .small()
                                                            .color(ok_col),
                                                        );
                                                    }
                                                    CleanupStatus::RestoredFromStaging {
                                                        restored_count,
                                                    } => {
                                                        ui.label(
                                                            RichText::new("·").small().color(muted),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                strings.bk_task_cleanup_restored(
                                                                    *restored_count,
                                                                ),
                                                            )
                                                            .small()
                                                            .color(ok_col),
                                                        );
                                                    }
                                                    CleanupStatus::PartialLeftovers {
                                                        remaining_paths,
                                                        ..
                                                    } => {
                                                        ui.label(
                                                            RichText::new("·").small().color(muted),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                strings.bk_task_cleanup_leftovers(
                                                                    remaining_paths.len(),
                                                                ),
                                                            )
                                                            .small()
                                                            .color(warn),
                                                        );
                                                    }
                                                }
                                            });
                                            ui.add_space(4.0);
                                            let copied_id = egui::Id::NULL
                                                .with(("troy_copied_report", task.id));
                                            let copied_until: f64 = ui
                                                .data(|d| d.get_temp(copied_id).unwrap_or(0.0));
                                            let just_copied = now_time < copied_until;
                                            ui.horizontal(|ui| {
                                                let btn_lbl = if just_copied {
                                                    strings.bk_task_copied_badge()
                                                } else {
                                                    strings.bk_task_copy_report_button()
                                                };
                                                if ui.small_button(btn_lbl.as_ref()).clicked() {
                                                    ctx.copy_text(
                                                        rich.format_text_report(streamer_mode),
                                                    );
                                                    ui.data_mut(|d| {
                                                        d.insert_temp(copied_id, now_time + 2.0);
                                                    });
                                                }
                                            });
                                        });
                                }

                                if let TaskStatus::CompletedWithSkipped { skipped } = &task.status {
                                    if let Some(items) = overlay_ctx
                                        .skipped_items
                                        .and_then(|map| map.get(&task.id))
                                    {
                                        if !items.is_empty() {
                                            ui.add_space(4.0);
                                            egui::CollapsingHeader::new(
                                                RichText::new(strings.bk_task_skipped_toggle(
                                                    items.len().max(*skipped),
                                                ))
                                                .small()
                                                .color(warn),
                                            )
                                            .id_salt(("troy_skipped_items", task.id))
                                            .show(ui, |ui| {
                                                ScrollArea::vertical()
                                                    .id_salt(("troy_skipped_scroll", task.id))
                                                    .max_height(110.0)
                                                    .auto_shrink([false, true])
                                                    .show(ui, |ui| {
                                                        for (idx, item) in items.iter().enumerate()
                                                        {
                                                            let raw_path =
                                                                item.path.to_string_lossy();
                                                            let safe_path = if streamer_mode {
                                                                mask_path_for_streamer(
                                                                    &raw_path,
                                                                    hidden_token.as_ref(),
                                                                )
                                                            } else {
                                                                raw_path.into_owned()
                                                            };
                                                            let disp =
                                                                middle_truncate_keep_filename(
                                                                    &safe_path, 48,
                                                                );
                                                            let shown_reason = if streamer_mode {
                                                                troy_model::redact_secrets(
                                                                    &item.reason,
                                                                )
                                                            } else {
                                                                item.reason.clone()
                                                            };
                                                            ui.horizontal(|ui| {
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(format!(
                                                                            "{disp} — {shown_reason}"
                                                                        ))
                                                                        .small()
                                                                        .color(muted),
                                                                    )
                                                                    .selectable(true),
                                                                )
                                                                .on_hover_text(safe_path);
                                                                if let Some(ref rich) =
                                                                    item.rich_error
                                                                {
                                                                    ui.push_id(idx, |ui| {
                                                                        if ui
                                                                            .small_button(
                                                                                strings
                                                                                    .bk_task_copy_report_button(
                                                                                    )
                                                                                    .as_ref(),
                                                                            )
                                                                            .clicked()
                                                                        {
                                                                            ctx.copy_text(
                                                                                rich.format_text_report(
                                                                                    streamer_mode,
                                                                                ),
                                                                            );
                                                                        }
                                                                    });
                                                                }
                                                            });
                                                        }
                                                    });
                                            });
                                        }
                                    }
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

    p.rect_filled(
        rect,
        rounding,
        scale_alpha(to_color32(palette.text_primary), 0.08),
    );

    let wide_w = (rect.width() * wide_frac.clamp(0.0, 1.0)).max(0.0);
    if wide_w > 0.5 {
        let wide_rect = Rect::from_min_size(rect.min, vec2(wide_w, rect.height()));
        p.rect_filled(wide_rect, rounding, scale_alpha(accent, if ram_batch { 0.28 } else { 0.32 }));
    }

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


