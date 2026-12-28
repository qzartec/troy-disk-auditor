use std::any::Any;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{ErrorKind, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};

use crossbeam_channel::{unbounded, Receiver, Sender};
use egui::ViewportBuilder;
use serde::Serialize;
use troy_model::diagnostics::{ErrorSubsystem, FailureSide, OperationStage};
use troy_model::{
    DiskInfo, DriveMediaType, HelperRequest, MotionPreset, Node, NodeFlags, NodeId, RichError,
    RichErrorCode, ScanErrorKind, ScanStreamEvent, ScanTree, SizeUnit, SourceKind,
};
use troy_platform::ipc::ElevatedPrivilegeHelper;
use troy_platform::{
    CrashRecoveryJanitor, DeletionService, DiagnosticsLogWriter, InstanceLockGuard,
    JanitorRecoveryReport, MotionPreferencesProvider, NetworkConnectResult, OsFileManagerBridge,
    OsMotionPreferencesProvider, OsPreviewProvider, OsSystemPathsPolicy, OsTrashProvider,
    OsVolumeMonitor, PrivilegeHelper, RestoreRequest, RestoreSummary, SmbSessionRegistry,
    TaskQueueManager, VolumeMonitor,
};
use troy_scanner::{
    scan, CancellationToken, DeviceProbe, FsBackend, OsDeviceProbe, OsFsBackend, ScanError,
    ScanOptions, ScanResult, ScanScheduler,
};
use troy_state::RepaintSchedule;
use troy_sunburst::MotionController;
use troy_ui::{ShutdownChoice, TroyUiApp, UiServices};

use crate::cli::{exit_code, usage_text, version_text, AppConfig, CliAction, CliFailure};
use crate::preferences::{PreferencesRecoveryWarning, PreferencesStore};

pub const APP_ID: &str = "troy-disk-auditor";
pub const WINDOW_TITLE: &str = concat!("Troy Disk Auditor v", env!("TROY_RELEASE_VERSION"));

const RESTORE_TASK_ID_BASE: u64 = 1_000_000_000;
const MAX_LOGGED_PATH_WARNINGS_PER_SESSION: u64 = 200;
const BACKGROUND_POLL_MS: u64 = 100;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessOutcome {
    pub summary: HeadlessScanSummary,
    pub is_partial: bool,
}

pub enum ScanWorkerMessage {
    Event(ScanStreamEvent),
    PathWarning(String),
    Notice(String),
    Prepared {
        session_id: u64,
        media: DriveMediaType,
        hdd_disk_id: Option<String>,
        connect_warning: Option<String>,
    },
    Diagnostics {
        session_id: u64,
        diagnostics: Vec<RichError>,
    },
    Completed {
        session_id: u64,
        tree: ScanTree,
    },
    Failed {
        session_id: u64,
        kind: ScanErrorKind,
        message: String,
        rich: Box<RichError>,
    },
    WorkerPanicked {
        session_id: u64,
        message: String,
    },
    HddSlotReleased {
        session_id: u64,
    },
    Terminated {
        session_id: u64,
    },
    OwnersIndexed {
        tree_revision: u64,
        owners: Vec<String>,
        node_owners: Vec<u16>,
    },
    OwnersIndexingFinished {
        tree_revision: u64,
        installed: bool,
        panicked: bool,
    },
    SubtreeRescanned {
        generation_id: u64,
        node_id: NodeId,
        tree: Box<ScanTree>,
    },
    RestoreFinished {
        task_id: u64,
        result: Result<RestoreSummary, Box<RichError>>,
    },
    JanitorReport(Result<JanitorRecoveryReport, String>),
}

enum RuntimeCommand {
    IndexOwners,
    StopAndShowPartial(u64),
    SubtreeRescan {
        generation_id: u64,
        node_id: NodeId,
        path: PathBuf,
        is_admin: bool,
    },
    OpenLogsDir,
    Restore {
        task_id: u64,
        request: Box<RestoreRequest>,
    },
    Shutdown(ShutdownChoice),
}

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

#[must_use]
pub fn collect_diagnostics(volumes: &[DiskInfo], motion_pref: MotionPreset) -> DiagnosticsReport {
    DiagnosticsReport {
        app_name: "Troy Disk Auditor",
        version: crate::cli::release_version().to_string(),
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

#[must_use]
pub fn summarize_tree(tree: &ScanTree, scanned_files: u64, scanned_dirs: u64) -> HeadlessScanSummary {
    let root = tree.node(NodeId::ROOT);
    let allocated_bytes = root.map_or(0, |n| n.allocated_bytes);
    let logical_bytes = root.map_or(0, |n| n.logical_bytes);

    let mut top_entries: Vec<(String, u64)> = tree
        .children(NodeId::ROOT)
        .filter_map(|id| {
            let node = tree.node(id)?;
            Some((tree.name(id).to_string(), node.allocated_bytes))
        })
        .collect();
    top_entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_entries.truncate(10);

    HeadlessScanSummary {
        root_path: tree.root_path.display().to_string(),
        allocated_bytes,
        logical_bytes,
        file_count: scanned_files,
        dir_count: scanned_dirs,
        hidden_space_bytes: tree.hidden_space.total(),
        top_entries,
    }
}

#[must_use]
pub fn summarize_scan_result(result: &ScanResult) -> HeadlessScanSummary {
    summarize_tree(&result.tree, result.scanned_files, result.scanned_dirs)
}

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

#[must_use]
pub fn scan_error_kind(err: &ScanError) -> ScanErrorKind {
    match err {
        ScanError::AccessDenied { .. } => ScanErrorKind::AccessDenied,
        ScanError::NotFound { .. } => ScanErrorKind::NotFound,
        ScanError::Io { .. } => ScanErrorKind::Io,
        ScanError::DeviceDisconnected { .. } => ScanErrorKind::DeviceDisconnected,
        ScanError::CapacityExceeded => ScanErrorKind::CapacityCapReached,
        ScanError::Cancelled => ScanErrorKind::Cancelled,
        ScanError::InvalidNode(_) | ScanError::InvalidPath { .. } => ScanErrorKind::InvalidPath,
    }
}

#[must_use]
pub fn exit_code_for_kind(kind: ScanErrorKind) -> u8 {
    u8::try_from(kind.to_rich_code().cli_exit_code()).unwrap_or(exit_code::GENERAL)
}

#[must_use]
pub fn exit_code_for_scan_error(err: &ScanError) -> u8 {
    exit_code_for_kind(scan_error_kind(err))
}

fn scan_error_path(err: &ScanError) -> Option<PathBuf> {
    match err {
        ScanError::AccessDenied { path }
        | ScanError::NotFound { path }
        | ScanError::InvalidPath { path }
        | ScanError::Io { path, .. }
        | ScanError::DeviceDisconnected { path, .. } => Some(path.clone()),
        ScanError::CapacityExceeded | ScanError::Cancelled | ScanError::InvalidNode(_) => None,
    }
}

#[must_use]
pub fn rich_error_for_scan_failure(
    kind: ScanErrorKind,
    message: &str,
    path: Option<PathBuf>,
) -> RichError {
    let mut rich = RichError::new(
        kind.to_rich_code(),
        ErrorSubsystem::ScannerEngine,
        OperationStage::SourceDiscoveryWalk,
        FailureSide::Source,
        "err.scan_failed.summary",
        "err.scan_failed.remediation",
    )
    .with_technical_detail(message.to_string());
    if let Some(path) = path {
        rich = rich.with_path(path);
    }
    rich
}

#[must_use]
pub fn rich_error_for_worker_panic(message: &str) -> RichError {
    RichError::new(
        RichErrorCode::WorkerThreadPanicked,
        ErrorSubsystem::AppRuntime,
        OperationStage::SourceDiscoveryWalk,
        FailureSide::InternalWorker,
        "err.worker_panicked.summary",
        "err.worker_panicked.remediation",
    )
    .with_technical_detail(message.to_string())
}

fn scan_failure_to_cli(err: &ScanError) -> CliFailure {
    CliFailure::new(exit_code_for_scan_error(err), err.to_string())
}

fn interrupted_failure() -> CliFailure {
    CliFailure::new(exit_code::INTERRUPTED, "interrupted")
}

fn paths_match_ignore_case(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

pub fn normalize_scan_target(path: &Path) -> Result<PathBuf, String> {
    let Some(raw) = path.to_str() else {
        return Ok(path.to_path_buf());
    };
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err("Enter a folder or network share path.".to_string());
    }
    if troy_model::path_norm::is_blocked_windows_device_path(trimmed) {
        return Err("Device namespace paths cannot be scanned directly.".to_string());
    }

    #[cfg(windows)]
    let mut normalized = trimmed.replace('/', "\\");
    #[cfg(not(windows))]
    let mut normalized = trimmed.to_string();

    let is_plain_unc = normalized.starts_with("\\\\")
        && !normalized.starts_with("\\\\?\\")
        && !normalized.starts_with("\\\\.\\");
    if is_plain_unc {
        let mut parts = normalized
            .trim_start_matches('\\')
            .split('\\')
            .filter(|s| !s.is_empty());
        if parts.next().is_none() || parts.next().is_none() {
            return Err(
                "Include both server and share name (for example: \\\\server\\share).".to_string(),
            );
        }
    }

    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_lowercase() {
        let upper = normalized[..1].to_ascii_uppercase();
        normalized.replace_range(..1, &upper);
    }
    Ok(PathBuf::from(normalized))
}

#[must_use]
pub fn headless_scan_options(path: &Path, admin: bool, volumes: &[DiskInfo]) -> ScanOptions {
    let volume = volumes
        .iter()
        .find(|v| paths_match_ignore_case(&v.mount_path, path));
    ScanOptions {
        is_admin: admin,
        source_kind: volume.map_or(SourceKind::Folder, |v| v.source_kind),
        include_hidden_space: volume.is_some(),
        ..ScanOptions::default()
    }
}

pub fn run_headless_scan_with_probe(
    path: &Path,
    backend: &dyn FsBackend,
    probe: &dyn DeviceProbe,
    opts: &ScanOptions,
    cancel: &CancellationToken,
) -> Result<HeadlessOutcome, CliFailure> {
    match scan(path, backend, probe, opts, cancel, None) {
        Ok(_) if cancel.is_cancelled() => Err(interrupted_failure()),
        Ok(result) => Ok(HeadlessOutcome {
            summary: summarize_scan_result(&result),
            is_partial: result.is_partial,
        }),
        Err(err) => Err(scan_failure_to_cli(&err)),
    }
}

pub fn run_headless_scan(
    path: &Path,
    backend: &dyn FsBackend,
    opts: &ScanOptions,
    cancel: &CancellationToken,
) -> Result<HeadlessOutcome, CliFailure> {
    let probe = OsDeviceProbe;
    run_headless_scan_with_probe(path, backend, &probe, opts, cancel)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperScanFailure {
    pub kind: ScanErrorKind,
    pub message: String,
}

pub struct HelperScanOutcome {
    pub tree: ScanTree,
    pub files: u64,
    pub dirs: u64,
}

struct HelperTreeBuilder {
    tree: ScanTree,
    files: u64,
    dirs: u64,
    completed: bool,
    failure: Option<HelperScanFailure>,
}

impl HelperTreeBuilder {
    fn new(root: &Path, source_kind: SourceKind) -> Self {
        let mut tree = ScanTree::new(root, source_kind);
        tree.is_admin = true;
        Self {
            tree,
            files: 0,
            dirs: 0,
            completed: false,
            failure: None,
        }
    }

    fn apply(&mut self, event: &ScanStreamEvent) {
        match event {
            ScanStreamEvent::BatchNodes { nodes, .. } => {
                for item in nodes {
                    if self
                        .tree
                        .add_child(
                            NodeId(item.parent_index),
                            &item.name,
                            item.flags,
                            item.allocated_bytes,
                            item.logical_bytes,
                        )
                        .is_err()
                        && self.failure.is_none()
                    {
                        self.failure = Some(HelperScanFailure {
                            kind: ScanErrorKind::Protocol,
                            message: "privileged helper sent an inconsistent node batch"
                                .to_string(),
                        });
                    }
                }
            }
            ScanStreamEvent::Completed {
                total_files,
                total_dirs,
                total_allocated_bytes,
                volume_used_bytes,
                volume_total_bytes,
                hidden_space,
                ..
            } => {
                self.completed = true;
                self.files = *total_files;
                self.dirs = *total_dirs;
                self.tree.volume_used_bytes = *volume_used_bytes;
                self.tree.volume_total_bytes = *volume_total_bytes;
                self.tree.hidden_space = *hidden_space;
                self.tree.scanned_unique_bytes = *total_allocated_bytes;
            }
            ScanStreamEvent::Error { kind, message, .. } => {
                self.failure = Some(HelperScanFailure {
                    kind: *kind,
                    message: message.clone(),
                });
            }
            ScanStreamEvent::Started { .. }
            | ScanStreamEvent::Progress { .. }
            | ScanStreamEvent::AccessDenied { .. }
            | ScanStreamEvent::Cancelled { .. } => {}
        }
    }

    fn finish(mut self, cancelled: bool) -> Result<HelperScanOutcome, HelperScanFailure> {
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        if cancelled {
            return Err(HelperScanFailure {
                kind: ScanErrorKind::Cancelled,
                message: "scan cancelled".to_string(),
            });
        }
        if !self.completed {
            return Err(HelperScanFailure {
                kind: ScanErrorKind::HelperDisconnected,
                message: "privileged helper ended the stream without completing the scan"
                    .to_string(),
            });
        }
        self.tree.recompute_aggregates();
        let hidden_total = self.tree.hidden_space.total();
        let has_hidden_node = self.tree.children(NodeId::ROOT).any(|id| {
            self.tree
                .node(id)
                .is_some_and(|n| n.flags.is_hidden_space())
        });
        if hidden_total > 0 && !has_hidden_node {
            let _ = self.tree.add_child(
                NodeId::ROOT,
                "(hidden space)",
                NodeFlags::HIDDEN_SPACE,
                hidden_total,
                hidden_total,
            );
            self.tree.recompute_aggregates();
        }
        Ok(HelperScanOutcome {
            tree: self.tree,
            files: self.files,
            dirs: self.dirs,
        })
    }
}

#[must_use]
pub fn classify_helper_error(message: &str) -> ScanErrorKind {
    let lower = message.to_ascii_lowercase();
    if lower.contains("1223")
        || lower.contains("cancel")
        || lower.contains("elevat")
        || lower.contains("denied")
        || lower.contains("pkexec")
        || lower.contains("not authorized")
    {
        ScanErrorKind::PermissionRequired
    } else if lower.contains("timed out") || lower.contains("timeout") {
        ScanErrorKind::Timeout
    } else {
        ScanErrorKind::HelperDisconnected
    }
}

pub fn scan_via_privilege_helper(
    helper: &dyn PrivilegeHelper,
    path: &Path,
    source_kind: SourceKind,
    request_id: u64,
    cancel: &CancellationToken,
    mut forward: impl FnMut(&ScanStreamEvent),
) -> Result<HelperScanOutcome, HelperScanFailure> {
    let (tx, rx) = unbounded::<ScanStreamEvent>();
    let request = HelperRequest::ScanPath {
        request_id,
        path: path.to_path_buf(),
        follow_volume_boundary: false,
    };
    let mut builder = HelperTreeBuilder::new(path, source_kind);
    let call = thread::scope(|scope| {
        let task_cancel = cancel.clone();
        let handle = scope.spawn(move || helper.scan_privileged(request, tx, task_cancel));
        for event in rx {
            builder.apply(&event);
            forward(&event);
        }
        handle.join()
    });
    match call {
        Ok(Ok(())) => builder.finish(cancel.is_cancelled()),
        Ok(Err(message)) => {
            if cancel.is_cancelled() {
                return Err(HelperScanFailure {
                    kind: ScanErrorKind::Cancelled,
                    message: "scan cancelled".to_string(),
                });
            }
            let kind = builder
                .failure
                .as_ref()
                .map_or_else(|| classify_helper_error(&message), |f| f.kind);
            Err(HelperScanFailure { kind, message })
        }
        Err(payload) => Err(HelperScanFailure {
            kind: ScanErrorKind::HelperDisconnected,
            message: format!(
                "privileged helper worker panicked: {}",
                panic_message(&*payload)
            ),
        }),
    }
}

#[must_use]
pub fn locate_helper_exe() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "troy-disk-helper.exe"
    } else {
        "troy-disk-helper"
    };
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    #[cfg(unix)]
    {
        let system = PathBuf::from(troy_platform::LINUX_HELPER_PATH);
        if system.is_file() {
            return Some(system);
        }
    }
    None
}

#[cfg(windows)]
#[must_use]
pub fn is_current_process_elevated() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

#[cfg(unix)]
#[must_use]
pub fn is_current_process_elevated() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[derive(Clone, Default)]
pub struct ActionEnvironment {
    pub elevated: bool,
    pub helper: Option<Arc<dyn PrivilegeHelper>>,
}

impl ActionEnvironment {
    #[must_use]
    pub fn os() -> Self {
        Self {
            elevated: is_current_process_elevated(),
            helper: None,
        }
    }
}

fn resolve_helper(explicit: Option<&Arc<dyn PrivilegeHelper>>) -> Option<Arc<dyn PrivilegeHelper>> {
    explicit.cloned().or_else(|| {
        locate_helper_exe()
            .map(|exe| Arc::new(ElevatedPrivilegeHelper::new(exe)) as Arc<dyn PrivilegeHelper>)
    })
}

fn run_headless_scan_elevated(
    path: &Path,
    helper: &dyn PrivilegeHelper,
    source_kind: SourceKind,
    cancel: &CancellationToken,
) -> Result<HeadlessOutcome, CliFailure> {
    match scan_via_privilege_helper(helper, path, source_kind, 1, cancel, |_| {}) {
        Ok(_) if cancel.is_cancelled() => Err(interrupted_failure()),
        Ok(outcome) => Ok(HeadlessOutcome {
            summary: summarize_tree(&outcome.tree, outcome.files, outcome.dirs),
            is_partial: false,
        }),
        Err(failure) => Err(CliFailure::new(
            exit_code_for_kind(failure.kind),
            failure.message,
        )),
    }
}

fn write_line<W: Write>(out: &mut W, text: &str) -> Result<(), CliFailure> {
    match writeln!(out, "{text}").and_then(|()| out.flush()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(CliFailure::general(err.to_string())),
    }
}

fn emit_headless_outcome<W: Write>(
    outcome: &HeadlessOutcome,
    json: bool,
    out: &mut W,
) -> Result<(), CliFailure> {
    let rendered = format_headless_scan(&outcome.summary, json).map_err(CliFailure::general)?;
    write_line(out, &rendered)?;
    if outcome.is_partial {
        return Err(CliFailure::new(
            exit_code::PARTIAL,
            "scan finished with partial results",
        ));
    }
    Ok(())
}

pub fn execute_action_with<W, F>(
    action: CliAction,
    out: &mut W,
    cancel: &CancellationToken,
    run_gui_fn: F,
    env: &ActionEnvironment,
) -> Result<(), CliFailure>
where
    W: Write,
    F: FnOnce(AppConfig) -> Result<(), String>,
{
    match action {
        CliAction::Version => write_line(out, &version_text()),
        CliAction::Help => write_line(out, usage_text()),
        CliAction::Diagnostics { json } => {
            let monitor = OsVolumeMonitor;
            let volumes = monitor.list_volumes();
            let motion = OsMotionPreferencesProvider.detect_preset();
            let report = collect_diagnostics(&volumes, motion);
            let rendered = format_diagnostics(&report, json).map_err(CliFailure::general)?;
            write_line(out, &rendered)
        }
        CliAction::RunHeadlessScan { path, admin, json } => {
            let path = normalize_scan_target(&path)
                .map_err(|message| CliFailure::new(exit_code::PATH_NOT_FOUND, message))?;
            let volumes = OsVolumeMonitor.list_volumes();
            let opts = headless_scan_options(&path, admin, &volumes);
            let outcome = if admin && !env.elevated {
                let helper = resolve_helper(env.helper.as_ref()).ok_or_else(|| {
                    CliFailure::new(
                        exit_code::PERMISSION_DENIED,
                        "the privileged helper executable (troy-disk-helper) was not found",
                    )
                })?;
                run_headless_scan_elevated(&path, helper.as_ref(), opts.source_kind, cancel)?
            } else {
                run_headless_scan(&path, &OsFsBackend, &opts, cancel)?
            };
            emit_headless_outcome(&outcome, json, out)
        }
        CliAction::RunGui(cfg) => run_gui_fn(cfg).map_err(CliFailure::general),
    }
}

pub fn execute_action<W, F>(
    action: CliAction,
    out: &mut W,
    cancel: &CancellationToken,
    run_gui_fn: F,
) -> Result<(), CliFailure>
where
    W: Write,
    F: FnOnce(AppConfig) -> Result<(), String>,
{
    let env = if matches!(action, CliAction::RunHeadlessScan { admin: true, .. }) {
        ActionEnvironment::os()
    } else {
        ActionEnvironment::default()
    };
    execute_action_with(action, out, cancel, run_gui_fn, &env)
}

#[must_use]
pub fn build_native_options() -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id(APP_ID)
            .with_title(WINDOW_TITLE)
            .with_icon(troy_ui::theme::window_icon())
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([960.0, 640.0]),
        ..eframe::NativeOptions::default()
    }
}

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

#[must_use]
pub fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

pub trait ScanEnvironment: Send + Sync {
    fn backend(&self) -> &dyn FsBackend;
    fn probe(&self) -> &dyn DeviceProbe;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct OsScanEnvironment;

impl ScanEnvironment for OsScanEnvironment {
    fn backend(&self) -> &dyn FsBackend {
        &OsFsBackend
    }

    fn probe(&self) -> &dyn DeviceProbe {
        &OsDeviceProbe
    }
}

struct WorkerCompletionGuard {
    session_id: u64,
    tx: Sender<ScanWorkerMessage>,
    finished: bool,
}

impl WorkerCompletionGuard {
    fn new(session_id: u64, tx: Sender<ScanWorkerMessage>) -> Self {
        Self {
            session_id,
            tx,
            finished: false,
        }
    }

    fn mark_finished(&mut self) {
        self.finished = true;
    }
}

impl Drop for WorkerCompletionGuard {
    fn drop(&mut self) {
        if !self.finished {
            let message = if thread::panicking() {
                "scan worker unwound before reporting a result"
            } else {
                "scan worker exited without reporting a result"
            };
            let _ = self.tx.send(ScanWorkerMessage::WorkerPanicked {
                session_id: self.session_id,
                message: message.to_string(),
            });
        }
        let _ = self.tx.send(ScanWorkerMessage::Terminated {
            session_id: self.session_id,
        });
    }
}

struct HddSlotLeaseGuard {
    session_id: u64,
    tx: Option<Sender<ScanWorkerMessage>>,
}

impl HddSlotLeaseGuard {
    fn new(session_id: u64, hdd_disk_id: Option<&String>, tx: &Sender<ScanWorkerMessage>) -> Self {
        Self {
            session_id,
            tx: hdd_disk_id.map(|_| tx.clone()),
        }
    }
}

impl Drop for HddSlotLeaseGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(ScanWorkerMessage::HddSlotReleased {
                session_id: self.session_id,
            });
        }
    }
}

struct OwnerIndexingGuard {
    tree_revision: u64,
    tx: Sender<ScanWorkerMessage>,
    installed: bool,
    panicked: bool,
}

impl Drop for OwnerIndexingGuard {
    fn drop(&mut self) {
        let _ = self.tx.send(ScanWorkerMessage::OwnersIndexingFinished {
            tree_revision: self.tree_revision,
            installed: self.installed,
            panicked: self.panicked || thread::panicking(),
        });
    }
}

#[derive(Clone)]
struct ScanJobSpec {
    session_id: u64,
    path: PathBuf,
    opts: ScanOptions,
    cancel: CancellationToken,
    use_helper: bool,
}

enum HelperMode {
    Direct,
    Elevated(Option<Arc<dyn PrivilegeHelper>>),
}

struct ScanJob {
    spec: ScanJobSpec,
    hdd_disk_id: Option<String>,
    tx: Sender<ScanWorkerMessage>,
    env: Arc<dyn ScanEnvironment>,
    mode: HelperMode,
}

fn forward_scan_events(
    ev_rx: Receiver<ScanStreamEvent>,
    forward_tx: Sender<ScanWorkerMessage>,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        for ev in ev_rx {
            let message = match ev {
                ScanStreamEvent::Error { message, .. } => ScanWorkerMessage::PathWarning(message),
                ScanStreamEvent::Progress { .. }
                | ScanStreamEvent::AccessDenied { .. }
                | ScanStreamEvent::Cancelled { .. } => ScanWorkerMessage::Event(ev),
                _ => continue,
            };
            let _ = forward_tx.send(message);
        }
    }))
    .is_ok()
}

fn failed_message(
    session_id: u64,
    kind: ScanErrorKind,
    message: String,
    path: Option<PathBuf>,
) -> ScanWorkerMessage {
    let rich = rich_error_for_scan_failure(kind, &message, path);
    ScanWorkerMessage::Failed {
        session_id,
        kind,
        message,
        rich: Box::new(rich),
    }
}

fn execute_direct_scan(job: &ScanJob) -> Option<ScanWorkerMessage> {
    let spec = &job.spec;
    let (ev_tx, ev_rx) = unbounded();
    let forward_tx = job.tx.clone();
    let panic_tx = job.tx.clone();
    let forwarder = thread::Builder::new()
        .name("troy-scan-events".to_string())
        .spawn(move || {
            if !forward_scan_events(ev_rx, forward_tx) {
                let _ = panic_tx.send(ScanWorkerMessage::PathWarning(
                    "scan progress forwarder stopped unexpectedly; progress updates may be incomplete"
                        .to_string(),
                ));
            }
        });
    let events = forwarder.is_ok().then_some(&ev_tx);
    let result = scan(
        &spec.path,
        job.env.backend(),
        job.env.probe(),
        &spec.opts,
        &spec.cancel,
        events,
    );
    drop(ev_tx);
    if let Ok(handle) = forwarder {
        if handle.join().is_err() {
            let _ = job.tx.send(ScanWorkerMessage::PathWarning(
                "scan progress forwarder panicked; progress updates may be incomplete".to_string(),
            ));
        }
    }

    match result {
        Ok(res) => {
            if !res.diagnostics.is_empty() {
                let _ = job.tx.send(ScanWorkerMessage::Diagnostics {
                    session_id: spec.session_id,
                    diagnostics: res.diagnostics,
                });
            }
            Some(ScanWorkerMessage::Completed {
                session_id: spec.session_id,
                tree: res.tree,
            })
        }
        Err(_) if spec.cancel.is_cancelled() => None,
        Err(err) => Some(failed_message(
            spec.session_id,
            scan_error_kind(&err),
            err.to_string(),
            scan_error_path(&err),
        )),
    }
}

fn execute_elevated_scan(
    job: &ScanJob,
    helper: Option<&Arc<dyn PrivilegeHelper>>,
) -> Option<ScanWorkerMessage> {
    let spec = &job.spec;
    let Some(helper) = helper else {
        return Some(failed_message(
            spec.session_id,
            ScanErrorKind::PermissionRequired,
            "the privileged helper executable (troy-disk-helper) was not found".to_string(),
            Some(spec.path.clone()),
        ));
    };
    let tx = job.tx.clone();
    let outcome = scan_via_privilege_helper(
        helper.as_ref(),
        &spec.path,
        spec.opts.source_kind,
        spec.session_id,
        &spec.cancel,
        |event| match event {
            ScanStreamEvent::Started { .. }
            | ScanStreamEvent::Progress { .. }
            | ScanStreamEvent::AccessDenied { .. } => {
                let _ = tx.send(ScanWorkerMessage::Event(event.clone()));
            }
            _ => {}
        },
    );
    match outcome {
        Ok(outcome) => Some(ScanWorkerMessage::Completed {
            session_id: spec.session_id,
            tree: outcome.tree,
        }),
        Err(failure) if failure.kind == ScanErrorKind::Cancelled || spec.cancel.is_cancelled() => {
            let _ = job.tx.send(ScanWorkerMessage::Event(ScanStreamEvent::Cancelled {
                request_id: spec.session_id,
            }));
            None
        }
        Err(failure) => Some(failed_message(
            spec.session_id,
            failure.kind,
            failure.message,
            Some(spec.path.clone()),
        )),
    }
}

fn run_scan_job(job: &ScanJob) {
    let _lease = HddSlotLeaseGuard::new(job.spec.session_id, job.hdd_disk_id.as_ref(), &job.tx);
    let mut completion = WorkerCompletionGuard::new(job.spec.session_id, job.tx.clone());
    let outcome = catch_unwind(AssertUnwindSafe(|| match &job.mode {
        HelperMode::Direct => execute_direct_scan(job),
        HelperMode::Elevated(helper) => execute_elevated_scan(job, helper.as_ref()),
    }));
    match outcome {
        Ok(Some(message)) => {
            let _ = job.tx.send(message);
        }
        Ok(None) => {}
        Err(payload) => {
            let _ = job.tx.send(ScanWorkerMessage::WorkerPanicked {
                session_id: job.spec.session_id,
                message: panic_message(&*payload),
            });
        }
    }
    completion.mark_finished();
}

fn spawn_scan_worker(job: ScanJob) {
    let tx = job.tx.clone();
    let session_id = job.spec.session_id;
    let hdd = job.hdd_disk_id.is_some();
    let name = format!("troy-scan-{session_id}");
    let spawned = thread::Builder::new()
        .name(name)
        .spawn(move || run_scan_job(&job));
    if let Err(err) = spawned {
        let _ = tx.send(failed_message(
            session_id,
            ScanErrorKind::Io,
            format!("failed to start scan worker thread: {err}"),
            None,
        ));
        if hdd {
            let _ = tx.send(ScanWorkerMessage::HddSlotReleased { session_id });
        }
        let _ = tx.send(ScanWorkerMessage::Terminated { session_id });
    }
}

fn spawn_prepare_thread(
    session_id: u64,
    path: PathBuf,
    env: Arc<dyn ScanEnvironment>,
    smb: Arc<SmbSessionRegistry>,
    tx: Sender<ScanWorkerMessage>,
) {
    let fallback_tx = tx.clone();
    let spawned = thread::Builder::new()
        .name(format!("troy-scan-prepare-{session_id}"))
        .spawn(move || {
            let prepared = catch_unwind(AssertUnwindSafe(|| {
                let connect_warning =
                    troy_platform::extract_unc_share_root(&path).and_then(|root| {
                        match troy_platform::connect_network_folder(&path, None, None) {
                            NetworkConnectResult::Ready => {
                                smb.register_session(&root, None);
                                None
                            }
                            NetworkConnectResult::AuthRequired(message)
                            | NetworkConnectResult::Failed(message) => Some(message),
                        }
                    });
                let media = env.probe().probe_media_type(&path);
                let hdd_disk_id = ScanScheduler::is_sequential_media(media)
                    .then(|| env.probe().physical_disk_id(&path));
                (media, hdd_disk_id, connect_warning)
            }));
            let (media, hdd_disk_id, connect_warning) =
                prepared.unwrap_or((DriveMediaType::Unknown, None, None));
            let _ = tx.send(ScanWorkerMessage::Prepared {
                session_id,
                media,
                hdd_disk_id,
                connect_warning,
            });
        });
    if spawned.is_err() {
        let _ = fallback_tx.send(ScanWorkerMessage::Prepared {
            session_id,
            media: DriveMediaType::Unknown,
            hdd_disk_id: None,
            connect_warning: None,
        });
    }
}

fn spawn_owner_indexing(
    tree: ScanTree,
    tree_revision: u64,
    cancel: Arc<AtomicBool>,
    tx: Sender<ScanWorkerMessage>,
) {
    let fallback_tx = tx.clone();
    let spawned = thread::Builder::new()
        .name("troy-owner-index".to_string())
        .spawn(move || {
            let mut guard = OwnerIndexingGuard {
                tree_revision,
                tx: tx.clone(),
                installed: false,
                panicked: false,
            };
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                troy_platform::index_tree_owners(&tree, &cancel)
            }));
            match outcome {
                Ok(Some((owners, node_owners))) => {
                    guard.installed = true;
                    let _ = tx.send(ScanWorkerMessage::OwnersIndexed {
                        tree_revision,
                        owners,
                        node_owners,
                    });
                }
                Ok(None) => {}
                Err(_) => guard.panicked = true,
            }
        });
    if spawned.is_err() {
        let _ = fallback_tx.send(ScanWorkerMessage::OwnersIndexingFinished {
            tree_revision,
            installed: false,
            panicked: true,
        });
    }
}

fn spawn_subtree_rescan(
    generation_id: u64,
    node_id: NodeId,
    path: PathBuf,
    opts: ScanOptions,
    cancel: CancellationToken,
    env: Arc<dyn ScanEnvironment>,
    tx: Sender<ScanWorkerMessage>,
) {
    let fallback_tx = tx.clone();
    let spawned = thread::Builder::new()
        .name("troy-subtree-rescan".to_string())
        .spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                scan(&path, env.backend(), env.probe(), &opts, &cancel, None)
            }));
            let message = match outcome {
                Ok(Ok(result)) => ScanWorkerMessage::SubtreeRescanned {
                    generation_id,
                    node_id,
                    tree: Box::new(result.tree),
                },
                Ok(Err(ScanError::Cancelled)) => return,
                Ok(Err(err)) => ScanWorkerMessage::Notice(format!("Folder rescan failed: {err}")),
                Err(payload) => ScanWorkerMessage::Notice(format!(
                    "Folder rescan worker panicked: {}",
                    panic_message(&*payload)
                )),
            };
            let _ = tx.send(message);
        });
    if let Err(err) = spawned {
        let _ = fallback_tx.send(ScanWorkerMessage::Notice(format!(
            "Could not start folder rescan: {err}"
        )));
    }
}

fn run_restore_job(
    task_id: u64,
    request: &RestoreRequest,
    cancel: &AtomicBool,
    tx: &Sender<ScanWorkerMessage>,
) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        troy_platform::execute_restore(request, cancel, |_| {})
    }));
    let result = match outcome {
        Ok(result) => result,
        Err(payload) => Err(Box::new(rich_error_for_worker_panic(&panic_message(
            &*payload,
        )))),
    };
    let _ = tx.send(ScanWorkerMessage::RestoreFinished { task_id, result });
}

fn run_dialog_isolated<T: Send + 'static>(
    dialog: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    thread::Builder::new()
        .name("troy-file-dialog".to_string())
        .spawn(dialog)
        .ok()
        .and_then(|handle| handle.join().ok())
        .flatten()
}

fn pick_folder_dialog() -> Option<PathBuf> {
    run_dialog_isolated(|| {
        rfd::FileDialog::new()
            .set_title("Select folder to scan (local or network)")
            .pick_folder()
    })
}

fn pick_save_xlsx_dialog(default_name: &str) -> Option<PathBuf> {
    let name = default_name.to_string();
    run_dialog_isolated(move || {
        rfd::FileDialog::new()
            .add_filter("Excel Workbook", &["xlsx"])
            .set_file_name(name)
            .save_file()
    })
}

fn scan_label_for_path(path: &Path) -> String {
    path.file_name()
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
        })
}

pub struct RuntimeParts {
    pub env: Arc<dyn ScanEnvironment>,
    pub prefs: Arc<PreferencesStore>,
    pub startup_warning: Option<PreferencesRecoveryWarning>,
    pub state_dir: Option<PathBuf>,
    pub run_janitor: bool,
    pub process_elevated: bool,
    pub privilege_helper: Option<Arc<dyn PrivilegeHelper>>,
}

impl RuntimeParts {
    #[must_use]
    pub fn detached() -> Self {
        let (prefs, startup_warning) = PreferencesStore::open_optional(None);
        Self {
            env: Arc::new(OsScanEnvironment),
            prefs,
            startup_warning,
            state_dir: None,
            run_janitor: false,
            process_elevated: is_current_process_elevated(),
            privilege_helper: None,
        }
    }

    #[must_use]
    pub fn os() -> Self {
        let (prefs, startup_warning) = PreferencesStore::open_default();
        Self {
            env: Arc::new(OsScanEnvironment),
            prefs,
            startup_warning,
            state_dir: crate::preferences::app_state_dir(),
            run_janitor: true,
            process_elevated: is_current_process_elevated(),
            privilege_helper: None,
        }
    }
}

pub struct AppRuntime {
    pub ui: TroyUiApp,
    requests: Receiver<(PathBuf, String, bool)>,
    commands_rx: Receiver<RuntimeCommand>,
    scan_tx: Sender<ScanWorkerMessage>,
    scan_rx: Receiver<ScanWorkerMessage>,
    env: Arc<dyn ScanEnvironment>,
    prefs: Arc<PreferencesStore>,
    diagnostics: Option<Arc<DiagnosticsLogWriter>>,
    smb: Arc<SmbSessionRegistry>,
    privilege_helper: Option<Arc<dyn PrivilegeHelper>>,
    process_elevated: bool,
    soft_node_cap: Option<usize>,
    active_tokens: HashMap<u64, CancellationToken>,
    pending_prepare: HashMap<u64, ScanJobSpec>,
    active_hdd_disks: HashMap<String, u64>,
    session_hdd_disk: HashMap<u64, String>,
    hdd_wait_queues: HashMap<String, VecDeque<ScanJobSpec>>,
    session_media: HashMap<u64, DriveMediaType>,
    cancelled_sessions: HashSet<u64>,
    finished_sessions: HashSet<u64>,
    path_warning_counts: HashMap<u64, u64>,
    owner_cancel: Option<(u64, Arc<AtomicBool>)>,
    rescan_tokens: HashMap<(u64, u32), CancellationToken>,
    restore_cancels: Vec<Arc<AtomicBool>>,
    restore_handles: Vec<JoinHandle<()>>,
    last_size_unit: SizeUnit,
    last_frame_instant: std::time::Instant,
    instance_lock: Option<InstanceLockGuard>,
    repaint_hooked: bool,
    shutdown_started: bool,
    startup_warning: Option<PreferencesRecoveryWarning>,
}

impl AppRuntime {
    #[must_use]
    pub fn new(config: &AppConfig) -> Self {
        Self::from_parts(build_os_services(), config, RuntimeParts::os())
    }

    #[must_use]
    pub fn from_services(services: UiServices, config: &AppConfig) -> Self {
        Self::from_parts(services, config, RuntimeParts::detached())
    }

    #[must_use]
    pub fn from_parts(services: UiServices, config: &AppConfig, parts: RuntimeParts) -> Self {
        let snapshot = parts.prefs.snapshot();
        let mut ui = match config.motion.or(snapshot.motion_preset) {
            Some(preset) => TroyUiApp::with_preset(services, preset),
            None => TroyUiApp::new(services),
        };
        ui.state.theme_mode = if config.theme_explicit {
            config.theme
        } else {
            snapshot.theme.unwrap_or(config.theme)
        };
        ui.state.size_unit = if config.size_unit_explicit {
            config.size_unit
        } else {
            snapshot.size_unit.unwrap_or(config.size_unit)
        };
        ui.last_backup_dir = snapshot.last_backup_dir.clone();
        ui.task_queue_pos = snapshot.task_queue_pos;
        if let Some(widths) = snapshot.table_col_widths {
            ui.sunburst.set_table_col_widths(widths);
        }

        let (scan_tx, scan_rx) = unbounded();
        let (request_tx, requests) = unbounded();
        let (commands_tx, commands_rx) = unbounded();
        let smb = Arc::new(SmbSessionRegistry::new());
        let next_restore_id = Arc::new(AtomicU64::new(RESTORE_TASK_ID_BASE));

        ui.on_scan_request = Some(Box::new(move |path, label, is_admin, _is_hdd| {
            let _ = request_tx.send((path, label, is_admin));
        }));
        let theme_prefs = Arc::clone(&parts.prefs);
        ui.on_theme_change = Some(Box::new(move |mode| theme_prefs.set_theme(mode)));
        let dir_prefs = Arc::clone(&parts.prefs);
        ui.on_backup_dir_change = Some(Box::new(move |dir| {
            if let Some(dir) = dir {
                dir_prefs.set_last_backup_dir(Some(dir));
            }
        }));
        let pos_prefs = Arc::clone(&parts.prefs);
        ui.on_task_queue_pos_change = Some(Box::new(move |pos| pos_prefs.set_task_queue_pos(pos)));
        let col_prefs = Arc::clone(&parts.prefs);
        ui.on_table_col_widths_change =
            Some(Box::new(move |widths| col_prefs.set_table_col_widths(widths)));
        ui.pick_folder = Some(Box::new(pick_folder_dialog));
        ui.pick_save_xlsx = Some(Box::new(pick_save_xlsx_dialog));
        let connect_smb = Arc::clone(&smb);
        ui.connect_network_folder = Some(Arc::new(move |path, user, pass| {
            let result = troy_platform::connect_network_folder(path, user, pass);
            if result == NetworkConnectResult::Ready {
                if let Some(root) = troy_platform::extract_unc_share_root(path) {
                    connect_smb.register_session(&root, user);
                }
            }
            result
        }));

        let index_tx = commands_tx.clone();
        ui.on_request_index_owners = Some(Box::new(move || {
            let _ = index_tx.send(RuntimeCommand::IndexOwners);
        }));
        let partial_tx = commands_tx.clone();
        ui.on_stop_and_show_partial = Some(Box::new(move |session_id| {
            let _ = partial_tx.send(RuntimeCommand::StopAndShowPartial(session_id));
        }));
        let rescan_tx = commands_tx.clone();
        ui.on_subtree_rescan_request =
            Some(Box::new(move |generation_id, node_id, path, is_admin| {
                let _ = rescan_tx.send(RuntimeCommand::SubtreeRescan {
                    generation_id,
                    node_id,
                    path,
                    is_admin,
                });
            }));
        let logs_tx = commands_tx.clone();
        ui.on_open_logs_dir = Some(Box::new(move || {
            let _ = logs_tx.send(RuntimeCommand::OpenLogsDir);
        }));
        let restore_tx = commands_tx.clone();
        let restore_ids = Arc::clone(&next_restore_id);
        #[allow(clippy::result_large_err)]
        let restore_cb = move |request: RestoreRequest| -> Result<u64, RichError> {
            let task_id = restore_ids.fetch_add(1, Ordering::Relaxed);
            restore_tx
                .send(RuntimeCommand::Restore {
                    task_id,
                    request: Box::new(request),
                })
                .map(|()| task_id)
                .map_err(|_| rich_error_for_worker_panic("runtime command channel is closed"))
        };
        ui.on_restore_request = Some(Box::new(restore_cb));
        let shutdown_tx = commands_tx;
        ui.on_shutdown_choice = Some(Box::new(move |choice| {
            let _ = shutdown_tx.send(RuntimeCommand::Shutdown(choice));
        }));
        #[allow(clippy::result_large_err)]
        let remote_cb =
            |_request: troy_platform::BackupRequest,
             destination: troy_ui::RemoteDestinationSelection|
             -> Result<u64, RichError> {
                Err(RichError::new(
                    RichErrorCode::CloudApiRejected,
                    ErrorSubsystem::CloudTransport,
                    OperationStage::PreflightValidation,
                    FailureSide::Destination,
                    "err.remote_backup_unavailable.summary",
                    "err.remote_backup_unavailable.remediation",
                )
                .with_technical_detail(format!(
                    "no transport is connected for remote destination protocol '{}'",
                    destination.protocol
                )))
            };
        ui.on_remote_backup_confirm = Some(Box::new(remote_cb));

        let diagnostics = parts
            .state_dir
            .clone()
            .map(|dir| Arc::new(DiagnosticsLogWriter::new(dir)));

        let mut runtime = Self {
            last_size_unit: ui.state.size_unit,
            ui,
            requests,
            commands_rx,
            scan_tx,
            scan_rx,
            env: parts.env,
            prefs: parts.prefs,
            diagnostics,
            smb,
            privilege_helper: parts.privilege_helper,
            process_elevated: parts.process_elevated,
            soft_node_cap: snapshot.soft_node_cap,
            active_tokens: HashMap::new(),
            pending_prepare: HashMap::new(),
            active_hdd_disks: HashMap::new(),
            session_hdd_disk: HashMap::new(),
            hdd_wait_queues: HashMap::new(),
            session_media: HashMap::new(),
            cancelled_sessions: HashSet::new(),
            finished_sessions: HashSet::new(),
            path_warning_counts: HashMap::new(),
            owner_cancel: None,
            rescan_tokens: HashMap::new(),
            restore_cancels: Vec::new(),
            restore_handles: Vec::new(),
            last_frame_instant: std::time::Instant::now(),
            instance_lock: None,
            repaint_hooked: false,
            shutdown_started: false,
            startup_warning: parts.startup_warning,
        };

        if let Some(warning) = runtime.startup_warning.clone() {
            runtime.ui.set_startup_notice(warning.message.clone());
            runtime.log_raw(&serde_json::json!({
                "event": "preferences_recovery",
                "code": format!("{:?}", RichErrorCode::PreferencesCorruptRecovered),
                "restored_from_backup": warning.restored_from_backup,
                "message": warning.message,
            }));
        }

        if parts.run_janitor {
            if let Some(dir) = parts.state_dir {
                runtime.start_janitor(dir);
            }
        }

        if let Some(path) = &config.scan_path {
            let label = scan_label_for_path(path);
            runtime.start_os_scan(path.clone(), label, config.admin, false);
        }
        runtime
    }

    #[must_use]
    pub fn startup_warning(&self) -> Option<&PreferencesRecoveryWarning> {
        self.startup_warning.as_ref()
    }

    #[must_use]
    pub fn preferences(&self) -> &Arc<PreferencesStore> {
        &self.prefs
    }

    #[must_use]
    pub fn with_scan_environment(mut self, env: Arc<dyn ScanEnvironment>) -> Self {
        self.env = env;
        self
    }

    #[must_use]
    pub fn with_privilege_helper(
        mut self,
        helper: Arc<dyn PrivilegeHelper>,
        process_elevated: bool,
    ) -> Self {
        self.privilege_helper = Some(helper);
        self.process_elevated = process_elevated;
        self
    }

    fn start_janitor(&mut self, dir: PathBuf) {
        let janitor = CrashRecoveryJanitor::new(dir);
        self.instance_lock = janitor.acquire_instance_lock().ok();
        let queue = TaskQueueManager::new();
        queue.set_janitor(janitor.clone());
        self.ui.task_queue = Some(queue);
        let tx = self.scan_tx.clone();
        let fallback_tx = self.scan_tx.clone();
        let spawned = thread::Builder::new()
            .name("troy-janitor".to_string())
            .spawn(move || {
                let report = catch_unwind(AssertUnwindSafe(|| janitor.run_startup_sweep()))
                    .map_err(|payload| panic_message(&*payload))
                    .and_then(|r| r.map_err(|e| e.to_string()));
                let _ = tx.send(ScanWorkerMessage::JanitorReport(report));
            });
        if let Err(err) = spawned {
            let _ = fallback_tx.send(ScanWorkerMessage::JanitorReport(Err(err.to_string())));
        }
    }

    fn log_raw(&self, value: &serde_json::Value) {
        if let Some(writer) = &self.diagnostics {
            let _ = writer.append_raw_line(&value.to_string());
        }
    }

    fn log_incident(&self, rich: &RichError) {
        if let Some(writer) = &self.diagnostics {
            let _ = writer.append_rich_error(rich, self.ui.host_config.streamer_mode);
        }
    }

    fn notify_error(&mut self, message: impl Into<String>) {
        self.ui
            .state
            .set_toast(troy_state::ToastMessage::error(message.into()));
    }

    pub fn start_os_scan(
        &mut self,
        path: PathBuf,
        label: String,
        is_admin: bool,
        is_hdd_queued: bool,
    ) -> u64 {
        let path = match normalize_scan_target(&path) {
            Ok(normalized) => normalized,
            Err(message) => {
                self.notify_error(message);
                return 0;
            }
        };
        self.stop_owner_indexing();
        let confirmed_admin = is_admin && self.process_elevated;
        let session_id = self.ui.state.start_scan(
            path.clone(),
            label,
            confirmed_admin,
            0.0,
            is_hdd_queued,
        );
        if self.active_tokens.contains_key(&session_id) {
            return session_id;
        }
        let cancel = CancellationToken::new();
        self.active_tokens.insert(session_id, cancel.clone());
        let volume = self
            .ui
            .state
            .volumes
            .iter()
            .find(|v| paths_match_ignore_case(&v.mount_path, &path));
        let opts = ScanOptions {
            source_kind: volume.map_or(SourceKind::Folder, |v| v.source_kind),
            include_hidden_space: volume.is_some(),
            request_id: session_id,
            is_admin: confirmed_admin,
            soft_node_cap: self.soft_node_cap,
            ..ScanOptions::default()
        };
        let spec = ScanJobSpec {
            session_id,
            path: path.clone(),
            opts,
            cancel,
            use_helper: is_admin && !self.process_elevated,
        };
        self.pending_prepare.insert(session_id, spec);
        spawn_prepare_thread(
            session_id,
            path,
            Arc::clone(&self.env),
            Arc::clone(&self.smb),
            self.scan_tx.clone(),
        );
        session_id
    }

    fn launch_scan(&mut self, spec: ScanJobSpec, hdd_disk_id: Option<String>) {
        let mode = if spec.use_helper {
            HelperMode::Elevated(
                self.privilege_helper
                    .clone()
                    .or_else(|| resolve_helper(None)),
            )
        } else {
            HelperMode::Direct
        };
        spawn_scan_worker(ScanJob {
            spec,
            hdd_disk_id,
            tx: self.scan_tx.clone(),
            env: Arc::clone(&self.env),
            mode,
        });
    }

    fn on_prepared(
        &mut self,
        session_id: u64,
        media: DriveMediaType,
        hdd_disk_id: Option<String>,
        connect_warning: Option<String>,
    ) {
        if let Some(message) = connect_warning {
            self.notify_error(message);
        }
        let Some(spec) = self.pending_prepare.remove(&session_id) else {
            return;
        };
        if self.cancelled_sessions.contains(&session_id) || spec.cancel.is_cancelled() {
            self.finalize_session(session_id);
            return;
        }
        self.session_media.insert(session_id, media);
        let Some(disk_id) = hdd_disk_id else {
            self.launch_scan(spec, None);
            return;
        };
        self.session_hdd_disk.insert(session_id, disk_id.clone());
        if self.active_hdd_disks.contains_key(&disk_id) {
            if let Some(session) = self
                .ui
                .state
                .active_scans
                .iter_mut()
                .find(|s| s.id == session_id)
            {
                session.is_hdd_queued = true;
            }
            self.hdd_wait_queues
                .entry(disk_id)
                .or_default()
                .push_back(spec);
            return;
        }
        self.active_hdd_disks.insert(disk_id.clone(), session_id);
        self.launch_scan(spec, Some(disk_id));
    }

    fn finalize_session(&mut self, session_id: u64) {
        self.active_tokens.remove(&session_id);
        self.cancelled_sessions.remove(&session_id);
        self.finished_sessions.remove(&session_id);
        self.session_media.remove(&session_id);
        self.path_warning_counts.remove(&session_id);
    }

    fn remove_from_hdd_queue(&mut self, session_id: u64) -> bool {
        let Some(disk_id) = self.session_hdd_disk.get(&session_id).cloned() else {
            return false;
        };
        if self.active_hdd_disks.get(&disk_id) == Some(&session_id) {
            return false;
        }
        let mut removed = false;
        if let Some(queue) = self.hdd_wait_queues.get_mut(&disk_id) {
            let before = queue.len();
            queue.retain(|p| p.session_id != session_id);
            removed = queue.len() != before;
            if queue.is_empty() {
                self.hdd_wait_queues.remove(&disk_id);
            }
        }
        if removed {
            self.session_hdd_disk.remove(&session_id);
        }
        removed
    }

    fn release_hdd_slot(&mut self, session_id: u64) {
        let Some(disk_id) = self.session_hdd_disk.remove(&session_id) else {
            return;
        };
        if self.active_hdd_disks.get(&disk_id) != Some(&session_id) {
            return;
        }
        self.active_hdd_disks.remove(&disk_id);
        while let Some(next) = self
            .hdd_wait_queues
            .get_mut(&disk_id)
            .and_then(VecDeque::pop_front)
        {
            if next.cancel.is_cancelled() || self.cancelled_sessions.contains(&next.session_id) {
                self.session_hdd_disk.remove(&next.session_id);
                self.finalize_session(next.session_id);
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
            self.active_hdd_disks.insert(disk_id.clone(), next.session_id);
            self.launch_scan(next, Some(disk_id));
            return;
        }
        self.hdd_wait_queues.remove(&disk_id);
    }

    #[must_use]
    pub fn scan_sender(&self) -> Sender<ScanWorkerMessage> {
        self.scan_tx.clone()
    }

    pub fn cancel_session(&mut self, session_id: u64) {
        if let Some(token) = self.active_tokens.get(&session_id) {
            token.cancel();
        }
        self.cancelled_sessions.insert(session_id);
        let never_started = self.pending_prepare.remove(&session_id).is_some()
            || self.remove_from_hdd_queue(session_id);
        if never_started {
            self.finalize_session(session_id);
        }
    }

    pub fn cancel_all_scans(&mut self) {
        let ids: Vec<u64> = self.active_tokens.keys().copied().collect();
        for id in ids {
            self.cancel_session(id);
        }
        for token in self.rescan_tokens.values() {
            token.cancel();
        }
        self.rescan_tokens.clear();
    }

    fn handle_scan_event(&mut self, ev: ScanStreamEvent) {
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
            if self.active_tokens.contains_key(&id) {
                self.finished_sessions.insert(id);
            }
        }
    }

    fn handle_failure(
        &mut self,
        session_id: u64,
        kind: ScanErrorKind,
        message: String,
        rich: RichError,
    ) {
        self.log_incident(&rich);
        self.handle_scan_event(ScanStreamEvent::Error {
            request_id: session_id,
            kind,
            message,
        });
        self.ui.state.last_rich_error = Some(rich);
    }

    fn handle_path_warning(&mut self, message: String) {
        let session = self.active_tokens.keys().copied().min().unwrap_or(0);
        let count = self.path_warning_counts.entry(session).or_insert(0);
        *count += 1;
        let total = *count;
        if total <= MAX_LOGGED_PATH_WARNINGS_PER_SESSION {
            self.log_raw(&serde_json::json!({
                "event": "scan_path_warning",
                "session_id": session,
                "sequence": total,
                "message": message,
            }));
        }
        let text = if total == 1 {
            message
        } else {
            format!("{total} folders could not be read; latest: {message}")
        };
        self.ui
            .state
            .set_toast(troy_state::ToastMessage::error(text));
    }

    fn handle_completed(&mut self, session_id: u64, tree: ScanTree) {
        self.finished_sessions.insert(session_id);
        let was_cancelled = self.cancelled_sessions.contains(&session_id)
            || self
                .active_tokens
                .get(&session_id)
                .is_some_and(CancellationToken::is_cancelled);
        if was_cancelled {
            return;
        }
        self.stop_owner_indexing();
        let media = self
            .session_media
            .get(&session_id)
            .copied()
            .unwrap_or(DriveMediaType::Unknown);
        self.ui.state.complete_scan_with_tree(session_id, tree);
        self.ui.state.owner_indexing = troy_platform::should_auto_index_owners(media);
    }

    fn handle_message(&mut self, msg: ScanWorkerMessage) {
        match msg {
            ScanWorkerMessage::PathWarning(message) => self.handle_path_warning(message),
            ScanWorkerMessage::Notice(message) => self.notify_error(message),
            ScanWorkerMessage::Event(ev) => self.handle_scan_event(ev),
            ScanWorkerMessage::Prepared {
                session_id,
                media,
                hdd_disk_id,
                connect_warning,
            } => self.on_prepared(session_id, media, hdd_disk_id, connect_warning),
            ScanWorkerMessage::Diagnostics { diagnostics, .. } => {
                for rich in &diagnostics {
                    self.log_incident(rich);
                }
            }
            ScanWorkerMessage::Completed { session_id, tree } => {
                self.handle_completed(session_id, tree);
            }
            ScanWorkerMessage::Failed {
                session_id,
                kind,
                message,
                rich,
            } => self.handle_failure(session_id, kind, message, *rich),
            ScanWorkerMessage::WorkerPanicked {
                session_id,
                message,
            } => {
                let rich = rich_error_for_worker_panic(&message);
                self.handle_failure(
                    session_id,
                    ScanErrorKind::Io,
                    format!("scan worker thread panicked: {message}"),
                    rich,
                );
            }
            ScanWorkerMessage::HddSlotReleased { session_id } => self.release_hdd_slot(session_id),
            ScanWorkerMessage::Terminated { session_id } => self.finalize_session(session_id),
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
            ScanWorkerMessage::OwnersIndexingFinished {
                tree_revision,
                installed,
                panicked,
            } => self.on_owner_indexing_finished(tree_revision, installed, panicked),
            ScanWorkerMessage::SubtreeRescanned {
                generation_id,
                node_id,
                tree,
            } => {
                self.rescan_tokens.remove(&(generation_id, node_id.0));
                if !self
                    .ui
                    .state
                    .apply_subtree_rescan_from_tree(generation_id, node_id, &tree)
                {
                    self.notify_error(
                        "Folder rescan result was discarded because the tree changed",
                    );
                }
            }
            ScanWorkerMessage::RestoreFinished { task_id, result } => {
                self.on_restore_finished(task_id, result);
            }
            ScanWorkerMessage::JanitorReport(report) => self.on_janitor_report(report),
        }
    }

    fn on_owner_indexing_finished(&mut self, tree_revision: u64, installed: bool, panicked: bool) {
        let matches_current = self
            .owner_cancel
            .as_ref()
            .is_some_and(|(rev, _)| *rev == tree_revision);
        if !matches_current {
            return;
        }
        self.owner_cancel = None;
        if !installed && self.ui.state.tree_revision == tree_revision {
            self.ui.state.owner_indexing = false;
            if panicked {
                let rich = rich_error_for_worker_panic("owner indexing worker panicked");
                self.log_incident(&rich);
                self.notify_error("Owner indexing stopped unexpectedly");
            }
        }
    }

    fn on_restore_finished(
        &mut self,
        task_id: u64,
        result: Result<RestoreSummary, Box<RichError>>,
    ) {
        match result {
            Ok(summary) => {
                self.ui
                    .state
                    .set_toast(troy_state::ToastMessage::info(format!(
                        "Restored {} file(s) to {}",
                        summary.restored_files,
                        summary.effective_destination.display()
                    )));
            }
            Err(rich) => {
                let rich = *rich;
                self.log_incident(&rich);
                self.ui.state.record_failure_report(
                    "restore",
                    0,
                    0,
                    Vec::new(),
                    Some(rich.clone()),
                );
                self.notify_error(format!(
                    "Restore #{task_id} failed: {}",
                    rich.technical_detail
                ));
            }
        }
    }

    fn on_janitor_report(&mut self, report: Result<JanitorRecoveryReport, String>) {
        match report {
            Ok(report) => {
                self.log_raw(&serde_json::json!({
                    "event": "janitor_recovery",
                    "restored_from_staging": report.restored_from_staging.len(),
                    "restored_prev_bak": report.restored_prev_bak.len(),
                    "removed_temp_files": report.removed_temp_files.len(),
                    "removed_stale_locks": report.removed_stale_locks.len(),
                    "resumable_wal_backups": report.resumable_wal_backups.len(),
                    "reclaimed_bytes": report.reclaimed_bytes,
                    "failed_cleanups": report.failed_cleanups.len(),
                    "active_other_instances": report.active_other_instances,
                }));
                if report.has_recovered_items() {
                    self.ui.set_crash_recovery_report(report);
                }
            }
            Err(message) => {
                self.log_raw(&serde_json::json!({
                    "event": "janitor_failed",
                    "message": message,
                }));
            }
        }
    }

    pub fn poll_scan_events(&mut self) -> usize {
        let mut count = 0;
        while let Ok(msg) = self.scan_rx.try_recv() {
            count += 1;
            self.handle_message(msg);
        }
        self.drain_commands();
        self.sync_owner_indexing();
        count
    }

    fn drain_commands(&mut self) {
        while let Ok(command) = self.commands_rx.try_recv() {
            match command {
                RuntimeCommand::IndexOwners => {
                    if self.ui.state.tree.is_some() && self.ui.state.active_scans.is_empty() {
                        self.ui.state.owner_indexing = true;
                    }
                }
                RuntimeCommand::StopAndShowPartial(session_id) => {
                    if let Some(token) = self.active_tokens.get(&session_id) {
                        token.stop_and_show_partial();
                    }
                }
                RuntimeCommand::SubtreeRescan {
                    generation_id,
                    node_id,
                    path,
                    is_admin,
                } => self.start_subtree_rescan(generation_id, node_id, path, is_admin),
                RuntimeCommand::OpenLogsDir => self.open_logs_dir(),
                RuntimeCommand::Restore { task_id, request } => {
                    self.start_restore(task_id, *request);
                }
                RuntimeCommand::Shutdown(choice) => self.on_shutdown_choice(choice),
            }
        }
    }

    fn start_subtree_rescan(
        &mut self,
        generation_id: u64,
        node_id: NodeId,
        path: PathBuf,
        is_admin: bool,
    ) {
        let key = (generation_id, node_id.0);
        if let Some(previous) = self.rescan_tokens.remove(&key) {
            previous.cancel();
        }
        let cancel = CancellationToken::new();
        self.rescan_tokens.insert(key, cancel.clone());
        let opts = ScanOptions {
            source_kind: SourceKind::Folder,
            include_hidden_space: false,
            is_admin: is_admin && self.process_elevated,
            soft_node_cap: self.soft_node_cap,
            ..ScanOptions::default()
        };
        spawn_subtree_rescan(
            generation_id,
            node_id,
            path,
            opts,
            cancel,
            Arc::clone(&self.env),
            self.scan_tx.clone(),
        );
    }

    fn open_logs_dir(&mut self) {
        let Some(writer) = &self.diagnostics else {
            return;
        };
        let active = writer.active_log_path();
        let target = if active.exists() {
            active
        } else {
            active
                .parent()
                .map_or_else(|| active.clone(), Path::to_path_buf)
        };
        if let Err(err) = self.ui.services.file_manager.reveal_in_file_manager(&target) {
            self.notify_error(format!("Could not open the logs folder: {err}"));
        }
    }

    fn start_restore(&mut self, task_id: u64, request: RestoreRequest) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.restore_cancels.push(Arc::clone(&cancel));
        let tx = self.scan_tx.clone();
        let spawned = thread::Builder::new()
            .name(format!("troy-restore-{task_id}"))
            .spawn(move || run_restore_job(task_id, &request, &cancel, &tx));
        match spawned {
            Ok(handle) => {
                self.restore_handles.retain(|h| !h.is_finished());
                self.restore_handles.push(handle);
            }
            Err(err) => {
                let rich = rich_error_for_worker_panic(&format!(
                    "failed to start restore worker thread: {err}"
                ));
                self.on_restore_finished(task_id, Err(Box::new(rich)));
            }
        }
    }

    fn on_shutdown_choice(&mut self, choice: ShutdownChoice) {
        if choice == ShutdownChoice::CancelAndRollback {
            self.cancel_background_work();
        }
    }

    fn cancel_background_work(&mut self) {
        self.cancel_all_scans();
        self.stop_owner_indexing();
        for cancel in &self.restore_cancels {
            cancel.store(true, Ordering::Release);
        }
    }

    pub fn shutdown_services(&mut self) {
        if self.shutdown_started {
            return;
        }
        self.shutdown_started = true;
        self.cancel_background_work();
        for handle in self.restore_handles.drain(..) {
            let _ = handle.join();
        }
        if let Some(queue) = self.ui.task_queue.take() {
            queue.shutdown_gracefully();
        }
        self.smb.disconnect_all();
        let _ = self.prefs.flush();
        self.instance_lock = None;
    }

    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if self.ui.has_pending_mutations() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ui.request_shutdown_confirm();
        } else {
            self.cancel_background_work();
        }
    }

    fn stop_owner_indexing(&mut self) {
        if let Some((_, cancel)) = self.owner_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
    }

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
        spawn_owner_indexing(tree, tree_revision, cancel, self.scan_tx.clone());
    }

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

    fn background_busy(&self) -> bool {
        !self.active_tokens.is_empty()
            || !self.pending_prepare.is_empty()
            || self.owner_cancel.is_some()
            || !self.rescan_tokens.is_empty()
            || self.restore_handles.iter().any(|h| !h.is_finished())
    }

    fn persist_size_unit_changes(&mut self) {
        if self.ui.state.size_unit != self.last_size_unit {
            self.last_size_unit = self.ui.state.size_unit;
            self.prefs.set_size_unit(self.last_size_unit);
        }
        if let Some(err) = self.prefs.take_write_error() {
            self.notify_error(format!("Could not save settings: {err}"));
        }
    }

    fn cancel_orphaned_sessions(&mut self) {
        let orphans: Vec<u64> = self
            .active_tokens
            .keys()
            .filter(|id| {
                !self.finished_sessions.contains(id)
                    && !self.cancelled_sessions.contains(id)
                    && !self.ui.state.active_scans.iter().any(|s| s.id == **id)
            })
            .copied()
            .collect();
        for id in orphans {
            self.cancel_session(id);
        }
    }

    pub fn render_tick(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self.repaint_hooked {
            self.repaint_hooked = true;
            if let Some(queue) = &self.ui.task_queue {
                let wake_ctx = ctx.clone();
                queue.set_repaint_callback(Arc::new(move || wake_ctx.request_repaint()));
            }
        }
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
        self.cancel_orphaned_sessions();
        while let Ok((path, label, admin)) = self.requests.try_recv() {
            self.start_os_scan(path, label, admin, false);
            ctx.request_repaint();
        }
        self.drain_commands();
        self.persist_size_unit_changes();
        self.handle_close_request(&ctx);
        if self.background_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(BACKGROUND_POLL_MS));
        }
        Self::apply_schedule(&ctx, schedule);
    }
}

impl Drop for AppRuntime {
    fn drop(&mut self) {
        self.shutdown_services();
    }
}

impl eframe::App for AppRuntime {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render_tick(ui);
    }

    #[cfg(feature = "glow")]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_services();
    }

    #[cfg(not(feature = "glow"))]
    fn on_exit(&mut self) {
        self.shutdown_services();
    }
}


