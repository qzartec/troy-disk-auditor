//! Runtime assembly, background scan worker bridge, diagnostics, and action dispatch.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread;

use crossbeam_channel::{unbounded, Receiver, Sender};
use egui::ViewportBuilder;
use serde::Serialize;
use troy_model::{DiskInfo, MotionPreset, Node, NodeId, ScanStreamEvent, ScanTree};
use troy_platform::{
    DeletionService, MotionPreferencesProvider, OsFileManagerBridge, OsMotionPreferencesProvider,
    OsPreviewProvider, OsSystemPathsPolicy, OsTrashProvider, OsVolumeMonitor, VolumeMonitor,
};
use troy_scanner::{
    scan, CancellationToken, DeviceProbe, FsBackend, OsDeviceProbe, OsFsBackend, ScanOptions,
    ScanResult, ScanScheduler,
};
use troy_state::RepaintSchedule;
use troy_sunburst::MotionController;
use troy_ui::{TroyUiApp, UiServices};

use crate::cli::{usage_text, version_text, AppConfig, CliAction};

/// Structured diagnostics payload emitted by `--diagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiagnosticsReport {
    pub app_name: &'static str,
    pub version: String,
    pub os: &'static str,
    pub arch: &'static str,
    pub node_size_bytes: usize,
    pub motion_controller_size_bytes: usize,
    pub detected_motion_preset: String,
    pub cloud_feature_enabled: bool,
    pub cloud_providers: Vec<String>,
    pub volumes_count: usize,
}

/// Summary produced by a headless filesystem scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeadlessScanSummary {
    pub root_path: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub hidden_space_bytes: u64,
    pub top_entries: Vec<(String, u64)>,
}

/// Messages sent from background scan threads to [`AppRuntime`].
pub enum ScanWorkerMessage {
    Event(ScanStreamEvent),
    PathWarning(String),
    Completed {
        session_id: u64,
        tree: ScanTree,
    },
    OwnersIndexed {
        tree_revision: u64,
        owners: Vec<String>,
        node_owners: Vec<u16>,
    },
}

/// Returns the list of compiled-in cloud providers.
#[must_use]
pub fn cloud_provider_names() -> Vec<String> {
    #[cfg(feature = "cloud")]
    {
        use troy_cloud::CloudProviderKind;
        vec![
            CloudProviderKind::GoogleDrive.display_name().to_string(),
            CloudProviderKind::Dropbox.display_name().to_string(),
            CloudProviderKind::OneDrive.display_name().to_string(),
            CloudProviderKind::Box.display_name().to_string(),
        ]
    }
    #[cfg(not(feature = "cloud"))]
    {
        Vec::new()
    }
}

/// Collects a [`DiagnosticsReport`] from the provided volume list and motion preset.
#[must_use]
pub fn collect_diagnostics(volumes: &[DiskInfo], motion_pref: MotionPreset) -> DiagnosticsReport {
    DiagnosticsReport {
        app_name: "Troy Disk Auditor",
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        node_size_bytes: std::mem::size_of::<Node>(),
        motion_controller_size_bytes: std::mem::size_of::<MotionController>(),
        detected_motion_preset: format!("{motion_pref:?}"),
        cloud_feature_enabled: cfg!(feature = "cloud"),
        cloud_providers: cloud_provider_names(),
        volumes_count: volumes.len(),
    }
}

/// Formats a [`DiagnosticsReport`] as pretty JSON or readable text.
///
/// # Errors
///
/// Returns an error if JSON serialization fails.
pub fn format_diagnostics(report: &DiagnosticsReport, json: bool) -> Result<String, String> {
    if json {
        return serde_json::to_string_pretty(report).map_err(|e| e.to_string());
    }

    let providers = if report.cloud_providers.is_empty() {
        "none".to_string()
    } else {
        report.cloud_providers.join(", ")
    };

    Ok(format!(
        "{} v{}\n\
         OS: {} ({})\n\
         Node size: {} bytes\n\
         MotionController size: {} bytes\n\
         Motion preset: {}\n\
         Cloud feature: {} ({})\n\
         Volumes detected: {}",
        report.app_name,
        report.version,
        report.os,
        report.arch,
        report.node_size_bytes,
        report.motion_controller_size_bytes,
        report.detected_motion_preset,
        report.cloud_feature_enabled,
        providers,
        report.volumes_count
    ))
}

/// Summarizes a completed [`ScanResult`] into a serializable [`HeadlessScanSummary`].
#[must_use]
pub fn summarize_scan_result(result: &ScanResult) -> HeadlessScanSummary {
    let root = result.tree.node(NodeId::ROOT);
    let allocated_bytes = root.map_or(0, |n| n.allocated_bytes);
    let logical_bytes = root.map_or(0, |n| n.logical_bytes);

    let mut top_entries: Vec<(String, u64)> = result
        .tree
        .children(NodeId::ROOT)
        .filter_map(|id| {
            let node = result.tree.node(id)?;
            Some((result.tree.name(id).to_string(), node.allocated_bytes))
        })
        .collect();
    top_entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_entries.truncate(10);

    HeadlessScanSummary {
        root_path: result.tree.root_path.display().to_string(),
        allocated_bytes,
        logical_bytes,
        file_count: result.scanned_files,
        dir_count: result.scanned_dirs,
        hidden_space_bytes: result.tree.hidden_space.total(),
        top_entries,
    }
}

/// Formats a [`HeadlessScanSummary`] as pretty JSON or readable text.
///
/// # Errors
///
/// Returns an error if JSON serialization fails.
pub fn format_headless_scan(summary: &HeadlessScanSummary, json: bool) -> Result<String, String> {
    if json {
        return serde_json::to_string_pretty(summary).map_err(|e| e.to_string());
    }

    Ok(format!(
        "Scan: {}\nAllocated: {} bytes\nLogical: {} bytes\nFiles: {}\nDirs: {}\nHidden: {} bytes",
        summary.root_path,
        summary.allocated_bytes,
        summary.logical_bytes,
        summary.file_count,
        summary.dir_count,
        summary.hidden_space_bytes
    ))
}

/// Runs a synchronous headless scan using the provided filesystem backend and probe.
///
/// # Errors
///
/// Returns a descriptive error string when the scan fails or is cancelled.
pub fn run_headless_scan_with_probe(
    path: &Path,
    backend: &dyn FsBackend,
    probe: &dyn DeviceProbe,
    opts: &ScanOptions,
) -> Result<HeadlessScanSummary, String> {
    let cancel = CancellationToken::new();
    let result = scan(path, backend, probe, opts, &cancel, None).map_err(|e| e.to_string())?;
    Ok(summarize_scan_result(&result))
}

/// Runs a synchronous headless scan using the provided backend and OS device probe.
///
/// # Errors
///
/// Returns a descriptive error string when the scan fails or is cancelled.
pub fn run_headless_scan(
    path: &Path,
    backend: &dyn FsBackend,
    opts: &ScanOptions,
) -> Result<HeadlessScanSummary, String> {
    let probe = OsDeviceProbe;
    run_headless_scan_with_probe(path, backend, &probe, opts)
}

/// Default native window title including the application version.
pub const WINDOW_TITLE: &str = concat!("Troy Disk Auditor v", env!("CARGO_PKG_VERSION"));

/// Builds default native window options for the desktop application.
#[must_use]
pub fn build_native_options() -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(WINDOW_TITLE)
            .with_icon(troy_ui::theme::window_icon())
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([960.0, 640.0]),
        ..eframe::NativeOptions::default()
    }
}

/// Creates real OS-backed [`UiServices`].
#[must_use]
pub fn build_os_services() -> UiServices {
    UiServices {
        policy: Arc::new(OsSystemPathsPolicy::current()),
        deletion: DeletionService::new(),
        trash: Arc::new(OsTrashProvider),
        volumes: Box::new(OsVolumeMonitor),
        file_manager: Box::new(OsFileManagerBridge),
        preview: Box::new(OsPreviewProvider),
        motion_prefs: Box::new(OsMotionPreferencesProvider),
    }
}

struct PendingHddScan {
    session_id: u64,
    path: PathBuf,
    opts: ScanOptions,
    cancel: CancellationToken,
}

/// Full desktop application runtime connecting [`TroyUiApp`] with background scan workers.
pub struct AppRuntime {
    pub ui: TroyUiApp,
    requests: Receiver<(PathBuf, String, bool)>,
    scan_tx: Sender<ScanWorkerMessage>,
    scan_rx: Receiver<ScanWorkerMessage>,
    active_tokens: HashMap<u64, CancellationToken>,
    active_hdd_disks: HashMap<String, u64>,
    session_hdd_disk: HashMap<u64, String>,
    hdd_wait_queues: HashMap<String, VecDeque<PendingHddScan>>,
    owner_cancel: Option<(u64, Arc<AtomicBool>)>,
    last_frame_instant: std::time::Instant,
}

impl AppRuntime {
    /// Constructs a runtime wired to real OS services and background `OsFsBackend` scanning.
    #[must_use]
    pub fn new(config: &AppConfig) -> Self {
        let mut runtime = Self::from_services(build_os_services(), config);
        if !config.theme_explicit {
            if let Some(saved_theme) = crate::preferences::load_theme_preference() {
                runtime.ui.state.theme_mode = saved_theme;
            }
        }
        runtime.ui.on_theme_change = Some(Box::new(|mode| {
            thread::spawn(move || {
                let _ = crate::preferences::save_theme_preference(mode);
            });
        }));
        if let Some(saved_dir) = crate::preferences::load_backup_dir_preference() {
            // Keep UNC network backup paths without blocking startup on a synchronous SMB stat.
            if troy_platform::extract_unc_share_root(&saved_dir).is_some() || saved_dir.is_dir() {
                runtime.ui.last_backup_dir = Some(saved_dir);
            } else {
                thread::spawn(|| {
                    let _ = crate::preferences::save_backup_dir_preference(None);
                });
            }
        }
        runtime.ui.on_backup_dir_change = Some(Box::new(|dir| {
            let owned = dir.map(Path::to_path_buf);
            thread::spawn(move || {
                let _ = crate::preferences::save_backup_dir_preference(owned.as_deref());
            });
        }));
        runtime.ui.task_queue_pos = crate::preferences::load_task_queue_pos_preference();
        runtime.ui.on_task_queue_pos_change = Some(Box::new(|pos| {
            thread::spawn(move || {
                let _ = crate::preferences::save_task_queue_pos_preference(pos);
            });
        }));
        runtime.ui.pick_folder = Some(Box::new(|| {
            rfd::FileDialog::new()
                .set_title("Select folder to scan (local or network)")
                .pick_folder()
        }));
        runtime.ui.connect_network_folder = Some(Arc::new(|path, user, pass| {
            troy_platform::connect_network_folder(path, user, pass)
        }));
        runtime.ui.pick_save_xlsx = Some(Box::new(|default_name| {
            rfd::FileDialog::new()
                .add_filter("Excel Workbook", &["xlsx"])
                .set_file_name(default_name)
                .save_file()
        }));
        if let Some(path) = &config.scan_path {
            let label = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let raw = path.to_string_lossy();
                    if raw.is_empty() {
                        "Volume".to_string()
                    } else {
                        raw.into_owned()
                    }
                });
            runtime.start_os_scan(path.clone(), label, config.admin, false);
        }
        runtime
    }

    /// Constructs a runtime using injected [`UiServices`] (ideal for unit tests).
    #[must_use]
    pub fn from_services(services: UiServices, config: &AppConfig) -> Self {
        let mut ui = match config.motion {
            Some(preset) => TroyUiApp::with_preset(services, preset),
            None => TroyUiApp::new(services),
        };
        ui.state.theme_mode = config.theme;
        ui.state.size_unit = config.size_unit;

        let (scan_tx, scan_rx) = unbounded();
        // Route UI requests through start_os_scan so the scan screen, worker and
        // cancel button all use the same session ID from the first frame.
        let (request_tx, requests) = unbounded();
        ui.on_scan_request = Some(Box::new(move |path, label, is_admin, _is_hdd| {
            let _ = request_tx.send((path, label, is_admin));
        }));

        Self {
            ui,
            requests,
            scan_tx,
            scan_rx,
            active_tokens: HashMap::new(),
            active_hdd_disks: HashMap::new(),
            session_hdd_disk: HashMap::new(),
            hdd_wait_queues: HashMap::new(),
            owner_cancel: None,
            last_frame_instant: std::time::Instant::now(),
        }
    }

    /// Starts a background scan using `OsFsBackend` and `OsDeviceProbe`.
    ///
    /// Multiple SSD/NVMe scans execute concurrently; multiple scans targeting the
    /// same physical rotational HDD are queued strictly FIFO to avoid seek thrashing.
    pub fn start_os_scan(
        &mut self,
        path: PathBuf,
        label: String,
        is_admin: bool,
        is_hdd_queued: bool,
    ) -> u64 {
        self.stop_owner_indexing();
        let probe = OsDeviceProbe;
        let hdd_disk_id = if ScanScheduler::is_sequential_media(probe.probe_media_type(&path)) {
            Some(probe.physical_disk_id(&path))
        } else {
            None
        };
        let queued_behind_hdd = hdd_disk_id
            .as_ref()
            .is_some_and(|disk| self.active_hdd_disks.contains_key(disk));

        let session_id = self.ui.state.start_scan(
            path.clone(),
            label,
            is_admin,
            0.0,
            is_hdd_queued || queued_behind_hdd,
        );
        let cancel = CancellationToken::new();
        self.active_tokens.insert(session_id, cancel.clone());
        // Only a volume root can be compared with whole-drive usage.
        let volume = self.ui.state.volumes.iter().find(|v| v.mount_path == path);
        let opts = ScanOptions {
            source_kind: volume.map_or(troy_model::SourceKind::Folder, |v| v.source_kind),
            include_hidden_space: volume.is_some(),
            request_id: session_id,
            is_admin,
            ..ScanOptions::default()
        };

        if let Some(disk_id) = hdd_disk_id {
            self.session_hdd_disk.insert(session_id, disk_id.clone());
            if queued_behind_hdd {
                self.hdd_wait_queues
                    .entry(disk_id)
                    .or_default()
                    .push_back(PendingHddScan {
                        session_id,
                        path,
                        opts,
                        cancel,
                    });
                return session_id;
            }
            self.active_hdd_disks.insert(disk_id, session_id);
        }

        spawn_os_scan_thread(session_id, path, opts, cancel, self.scan_tx.clone());
        session_id
    }

    fn release_hdd_slot(&mut self, session_id: u64) {
        let Some(disk_id) = self.session_hdd_disk.remove(&session_id) else {
            return;
        };
        if self.active_hdd_disks.get(&disk_id) == Some(&session_id) {
            self.active_hdd_disks.remove(&disk_id);
            while let Some(next) = self
                .hdd_wait_queues
                .get_mut(&disk_id)
                .and_then(VecDeque::pop_front)
            {
                if next.cancel.is_cancelled() {
                    self.session_hdd_disk.remove(&next.session_id);
                    continue;
                }
                if let Some(session) = self
                    .ui
                    .state
                    .active_scans
                    .iter_mut()
                    .find(|s| s.id == next.session_id)
                {
                    session.is_hdd_queued = false;
                }
                self.active_hdd_disks.insert(disk_id, next.session_id);
                spawn_os_scan_thread(
                    next.session_id,
                    next.path,
                    next.opts,
                    next.cancel,
                    self.scan_tx.clone(),
                );
                return;
            }
            self.hdd_wait_queues.remove(&disk_id);
        } else if let Some(queue) = self.hdd_wait_queues.get_mut(&disk_id) {
            queue.retain(|p| p.session_id != session_id);
            if queue.is_empty() {
                self.hdd_wait_queues.remove(&disk_id);
            }
        }
    }

    /// Returns a clone of the worker message sender (for tests and custom providers).
    #[must_use]
    pub fn scan_sender(&self) -> Sender<ScanWorkerMessage> {
        self.scan_tx.clone()
    }

    /// Cancels all active background scan tokens.
    pub fn cancel_all_scans(&mut self) {
        for (_, token) in self.active_tokens.drain() {
            token.cancel();
        }
        self.active_hdd_disks.clear();
        self.session_hdd_disk.clear();
        self.hdd_wait_queues.clear();
    }

    /// Drains all pending scan worker messages and updates [`AppState`](troy_state::AppState).
    pub fn poll_scan_events(&mut self) -> usize {
        let mut count = 0;
        while let Ok(msg) = self.scan_rx.try_recv() {
            count += 1;
            match msg {
                ScanWorkerMessage::PathWarning(message) => {
                    self.ui
                        .state
                        .set_toast(troy_state::ToastMessage::error(message));
                }
                ScanWorkerMessage::Event(ev) => {
                    let finished_id = match &ev {
                        ScanStreamEvent::Completed { request_id, .. }
                        | ScanStreamEvent::Error { request_id, .. }
                        | ScanStreamEvent::Cancelled { request_id } => Some(*request_id),
                        ScanStreamEvent::Started { .. }
                        | ScanStreamEvent::Progress { .. }
                        | ScanStreamEvent::AccessDenied { .. }
                        | ScanStreamEvent::BatchNodes { .. } => None,
                    };
                    self.ui.state.on_scan_event(ev);
                    if let Some(id) = finished_id {
                        self.active_tokens.remove(&id);
                        self.release_hdd_slot(id);
                    }
                }
                ScanWorkerMessage::Completed { session_id, tree } => {
                    let was_cancelled = self
                        .active_tokens
                        .remove(&session_id)
                        .is_some_and(|t| t.is_cancelled());
                    self.release_hdd_slot(session_id);
                    if !was_cancelled {
                        self.stop_owner_indexing();
                        let media = OsDeviceProbe.probe_media_type(&tree.root_path);
                        self.ui.state.complete_scan_with_tree(session_id, tree);
                        // Defer per-file remote security descriptor queries over Network/Cloud shares.
                        self.ui.state.owner_indexing =
                            troy_platform::should_auto_index_owners(media);
                    }
                }
                ScanWorkerMessage::OwnersIndexed {
                    tree_revision,
                    owners,
                    node_owners,
                } => {
                    if self
                        .owner_cancel
                        .as_ref()
                        .is_some_and(|(rev, _)| *rev == tree_revision)
                    {
                        self.owner_cancel = None;
                        if self.ui.state.tree_revision == tree_revision {
                            self.ui.state.install_tree_owners(owners, node_owners);
                        }
                    }
                }
            }
        }
        self.sync_owner_indexing();
        count
    }

    fn stop_owner_indexing(&mut self) {
        if let Some((_, cancel)) = self.owner_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
    }

    // Owner lookup opens individual files. Give directory enumeration priority,
    // and only index the final visible tree after concurrent scans settle.
    fn sync_owner_indexing(&mut self) {
        if !self.ui.state.owner_indexing || !self.ui.state.active_scans.is_empty() {
            self.stop_owner_indexing();
            return;
        }
        if self.owner_cancel.is_some() {
            return;
        }
        let Some(tree) = self.ui.state.tree.clone() else {
            return;
        };
        let tree_revision = self.ui.state.tree_revision;
        let cancel = Arc::new(AtomicBool::new(false));
        self.owner_cancel = Some((tree_revision, Arc::clone(&cancel)));
        let tx = self.scan_tx.clone();
        thread::spawn(move || {
            if let Some((owners, node_owners)) = troy_platform::index_tree_owners(&tree, &cancel) {
                let _ = tx.send(ScanWorkerMessage::OwnersIndexed {
                    tree_revision,
                    owners,
                    node_owners,
                });
            }
        });
    }

    /// Applies a [`RepaintSchedule`] to an `egui::Context`.
    pub fn apply_schedule(ctx: &egui::Context, schedule: RepaintSchedule) {
        match schedule {
            RepaintSchedule::None => {}
            RepaintSchedule::AfterMs(ms) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(ms));
            }
            RepaintSchedule::Immediate => {
                ctx.request_repaint();
            }
        }
    }
    /// Advances one UI frame, draining worker events and applying the repaint schedule.
    pub fn render_tick(&mut self, ui: &mut egui::Ui) {
        let now = std::time::Instant::now();
        let dt = now
            .duration_since(self.last_frame_instant)
            .as_secs_f32()
            .clamp(0.0, 0.1);
        self.last_frame_instant = now;

        let _ = self.poll_scan_events();
        let schedule = self.ui.render_ui(ui, dt);
        if self.ui.state.tree.is_none() {
            self.stop_owner_indexing();
        }
        let cancelled_ids: Vec<u64> = self
            .active_tokens
            .iter()
            .filter(|(id, _)| !self.ui.state.active_scans.iter().any(|s| s.id == **id))
            .map(|(id, _)| *id)
            .collect();
        for id in cancelled_ids {
            if let Some(token) = self.active_tokens.remove(&id) {
                token.cancel();
            }
            self.release_hdd_slot(id);
        }
        while let Ok((path, label, admin)) = self.requests.try_recv() {
            self.start_os_scan(path, label, admin, false);
            ui.ctx().request_repaint();
        }
        Self::apply_schedule(ui.ctx(), schedule);
    }
}

fn spawn_os_scan_thread(
    session_id: u64,
    path: PathBuf,
    opts: ScanOptions,
    cancel: CancellationToken,
    tx: Sender<ScanWorkerMessage>,
) {
    thread::spawn(move || {
        let (ev_tx, ev_rx) = unbounded();
        let forward_tx = tx.clone();
        let forwarder = thread::spawn(move || {
            for ev in ev_rx {
                // Started is already reflected in the UI. Keep the sweep alive until
                // the actual tree arrives, even if individual paths cannot be read.
                let message = match ev {
                    ScanStreamEvent::Error { message, .. } => {
                        ScanWorkerMessage::PathWarning(message)
                    }
                    ScanStreamEvent::Progress { .. }
                    | ScanStreamEvent::AccessDenied { .. }
                    | ScanStreamEvent::Cancelled { .. } => ScanWorkerMessage::Event(ev),
                    _ => continue,
                };
                let _ = forward_tx.send(message);
            }
        });

        let backend = OsFsBackend;
        let probe = OsDeviceProbe;
        let result = scan(&path, &backend, &probe, &opts, &cancel, Some(&ev_tx));
        drop(ev_tx);
        let _ = forwarder.join();

        let message = match result {
            Ok(res) => ScanWorkerMessage::Completed {
                session_id,
                tree: res.tree,
            },
            Err(_) if cancel.is_cancelled() => return,
            Err(err) => ScanWorkerMessage::Event(ScanStreamEvent::Error {
                request_id: session_id,
                kind: troy_model::ScanErrorKind::Io,
                message: err.to_string(),
            }),
        };
        let _ = tx.send(message);
    });
}

impl eframe::App for AppRuntime {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render_tick(ui);
    }
}

/// Executes a parsed [`CliAction`], writing CLI output to `out` and invoking
/// `run_gui_fn` when GUI mode is requested.
///
/// # Errors
///
/// Returns a descriptive error string on I/O, scan, serialization, or GUI failure.
pub fn execute_action<W, F>(action: CliAction, out: &mut W, run_gui_fn: F) -> Result<(), String>
where
    W: Write,
    F: FnOnce(AppConfig) -> Result<(), String>,
{
    match action {
        CliAction::Version => writeln!(out, "{}", version_text()).map_err(|e| e.to_string()),
        CliAction::Help => writeln!(out, "{}", usage_text()).map_err(|e| e.to_string()),
        CliAction::Diagnostics { json } => {
            let monitor = OsVolumeMonitor;
            let volumes = monitor.list_volumes();
            let motion = OsMotionPreferencesProvider.detect_preset();
            let report = collect_diagnostics(&volumes, motion);
            let rendered = format_diagnostics(&report, json)?;
            writeln!(out, "{rendered}").map_err(|e| e.to_string())
        }
        CliAction::RunHeadlessScan { path, admin, json } => {
            let opts = ScanOptions {
                is_admin: admin,
                include_hidden_space: false,
                ..ScanOptions::default()
            };
            let backend = OsFsBackend;
            let summary = run_headless_scan(&path, &backend, &opts)?;
            let rendered = format_headless_scan(&summary, json)?;
            writeln!(out, "{rendered}").map_err(|e| e.to_string())
        }
        CliAction::RunGui(cfg) => run_gui_fn(cfg),
    }
}


