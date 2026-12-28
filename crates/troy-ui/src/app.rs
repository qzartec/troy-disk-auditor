use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use egui::{Context, InputState, Key};
use troy_model::{CollectorEntry, DiskInfo, MotionPreset, NodeFlags, NodeId, RichError, ThemeMode};
use troy_platform::{
    export_collector_to_xlsx, BackupSourceItem, DeleteMode, DeletionService, FileManagerBridge,
    JanitorRecoveryReport, MotionPreferencesProvider, PreviewProvider, RestoreRequest,
    RestoreSource, SystemPathsPolicy, TaskQueueManager, TrashProvider, VolumeMonitor,
};
use troy_state::{
    map_shortcut, AppState, KeyCode, Modifiers, RepaintSchedule, ShortcutAction, ShortcutEffect,
    ToastMessage,
};

use crate::backup_ui::{
    show_backup_dialog_with_host, show_cancel_all_confirm_dialog_with_strings,
    show_task_queue_overlay_with_context, BackupDialogOutcome, BackupDialogState,
    CancelAllConfirmOutcome, OwnerFilterAction, TaskOverlayContext, TaskQueueAction,
};
use crate::chrome::{
    show_failure_history_with_strings, show_notice_banner_with_strings,
    show_quick_preview_with_host, show_recovery_banner_with_strings,
    show_shutdown_confirm_dialog_with_strings, show_shutdown_progress_dialog_with_strings,
    show_toast_and_error_with_strings, show_toolbar_with_config, ChromeAction, ShutdownChoice,
    ShutdownConfirmState, ShutdownMode,
};
use crate::collector::{
    show_collector_with_options, show_delete_confirm_dialog_with_options, CollectorAction,
    CollectorOptions, DeleteConfirmOutcome,
};
use crate::host::{rich_error_message, RemoteDestinationSelection, TroyUiHostConfig};
use crate::overview::{
    overview_with_options, show_network_folder_dialog_with_options, NetworkFolderConnectFn,
    NetworkFolderDialogOutcome, NetworkFolderDialogState, OverviewAction, OverviewOptions,
};
use crate::restore_ui::{
    show_restore_dialog_with_strings, RestoreDialogOutcome, RestoreDialogState,
};
use crate::scanning::{show_scanning_with_config, ScanningAction};
use crate::sidebar::{show_sidebar_with_policy_and_strings, SidebarAction};
use crate::sunburst_view::{SunburstAction, SunburstRenderer};
use crate::theme::{apply_theme, resolve_palette};

pub struct UiServices {
    pub policy: Arc<dyn SystemPathsPolicy>,
    pub deletion: DeletionService,
    pub trash: Arc<dyn TrashProvider>,
    pub volumes: Box<dyn VolumeMonitor>,
    pub file_manager: Box<dyn FileManagerBridge>,
    pub preview: Box<dyn PreviewProvider>,
    pub motion_prefs: Box<dyn MotionPreferencesProvider>,
}

pub type ScanRequestCallback = Box<dyn FnMut(PathBuf, String, bool, bool)>;
pub type PickSaveXlsxCallback = Box<dyn FnMut(&str) -> Option<PathBuf>>;
pub type BackupDirChangeCallback = Box<dyn FnMut(Option<&Path>)>;
pub type TaskQueuePosChangeCallback = Box<dyn FnMut(Option<[f32; 2]>)>;
pub type TableColWidthsChangeCallback = Box<dyn FnMut([Option<f32>; 6])>;
pub type StopAndShowPartialCallback = Box<dyn FnMut(u64)>;
pub type RemoteBackupConfirmCallback = Box<
    dyn FnMut(troy_platform::BackupRequest, RemoteDestinationSelection) -> Result<u64, RichError>,
>;
pub type SubtreeRescanCallback = Box<dyn FnMut(u64, NodeId, PathBuf, bool)>;
pub type RestoreRequestCallback = Box<dyn FnMut(RestoreRequest) -> Result<u64, RichError>>;
pub type RetryFailedItemsCallback = Box<dyn FnMut(String, Vec<PathBuf>) -> Result<u64, RichError>>;
pub type OpenLogsDirCallback = Box<dyn FnMut()>;
pub type ShutdownChoiceCallback = Box<dyn FnMut(ShutdownChoice)>;
pub type ScanCancelledCallback = Box<dyn FnMut(u64)>;

const VOLUME_REFRESH_MIN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

struct SharedVolumeMonitor(Arc<dyn VolumeMonitor>);

impl VolumeMonitor for SharedVolumeMonitor {
    fn list_volumes(&self) -> Vec<DiskInfo> {
        self.0.list_volumes()
    }
}

pub struct TroyUiApp {
    pub state: AppState,
    pub services: UiServices,
    pub sunburst: SunburstRenderer,
    pub host_config: TroyUiHostConfig,
    pub last_schedule: RepaintSchedule,
    pub delete_mode: DeleteMode,
    pub system_dark: bool,
    pub on_scan_request: Option<ScanRequestCallback>,
    pub on_navigate_parent: Option<Box<dyn FnMut()>>,
    pub on_navigate_root: Option<Box<dyn FnMut()>>,
    pub on_stop_and_show_partial: Option<StopAndShowPartialCallback>,
    pub on_request_index_owners: Option<Box<dyn FnMut()>>,
    pub on_remote_backup_confirm: Option<RemoteBackupConfirmCallback>,
    pub on_subtree_rescan_request: Option<SubtreeRescanCallback>,
    pub on_restore_request: Option<RestoreRequestCallback>,
    pub on_retry_failed_items: Option<RetryFailedItemsCallback>,
    pub on_open_logs_dir: Option<OpenLogsDirCallback>,
    pub on_shutdown_choice: Option<ShutdownChoiceCallback>,
    pub on_scan_cancelled: Option<ScanCancelledCallback>,
    pub pick_folder: Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    pub connect_network_folder: Option<NetworkFolderConnectFn>,
    pub pick_save_xlsx: Option<PickSaveXlsxCallback>,
    pub on_theme_change: Option<Box<dyn FnMut(ThemeMode)>>,
    pub last_backup_dir: Option<PathBuf>,
    pub on_backup_dir_change: Option<BackupDirChangeCallback>,
    pub task_queue_pos: Option<[f32; 2]>,
    pub on_task_queue_pos_change: Option<TaskQueuePosChangeCallback>,
    pub on_table_col_widths_change: Option<TableColWidthsChangeCallback>,
    pub backup_dialog: Option<BackupDialogState>,
    pub network_folder_dialog: Option<NetworkFolderDialogState>,
    pub last_network_folder: Option<String>,
    pub confirm_delete_dialog: bool,
    pub confirm_cancel_all_paused: Option<Vec<u64>>,
    pub task_queue: Option<TaskQueueManager>,
    pub task_queue_expanded: bool,
    pub restore_dialog: Option<RestoreDialogState>,
    pub shutdown_confirm: Option<ShutdownConfirmState>,
    pub shutdown_mode: ShutdownMode,
    pub crash_recovery_report: Option<JanitorRecoveryReport>,
    pub startup_notice: Option<String>,
    overview_progress: f32,
    shared_volumes: Arc<dyn VolumeMonitor>,
    volume_rx: Option<Receiver<Vec<DiskInfo>>>,
    last_volume_refresh: Option<std::time::Instant>,
    shutdown_close_sent: bool,
}

impl TroyUiApp {
    #[must_use]
    pub fn new(mut services: UiServices) -> Self {
        let preset = services.motion_prefs.detect_preset();
        let mut state = AppState::new(preset);
        state.refresh_volumes(services.volumes.as_ref());
        let placeholder: Box<dyn VolumeMonitor> =
            Box::new(troy_platform::MockVolumeMonitor::new(Vec::new()));
        let shared_volumes: Arc<dyn VolumeMonitor> =
            Arc::from(std::mem::replace(&mut services.volumes, placeholder));
        services.volumes = Box::new(SharedVolumeMonitor(Arc::clone(&shared_volumes)));
        Self {
            state,
            services,
            sunburst: SunburstRenderer::new(),
            host_config: TroyUiHostConfig::default(),
            last_schedule: RepaintSchedule::None,
            delete_mode: DeleteMode::Permanent,
            system_dark: true,
            on_scan_request: None,
            on_navigate_parent: None,
            on_navigate_root: None,
            on_stop_and_show_partial: None,
            on_request_index_owners: None,
            on_remote_backup_confirm: None,
            on_subtree_rescan_request: None,
            on_restore_request: None,
            on_retry_failed_items: None,
            on_open_logs_dir: None,
            on_shutdown_choice: None,
            on_scan_cancelled: None,
            pick_folder: None,
            connect_network_folder: None,
            pick_save_xlsx: None,
            on_theme_change: None,
            last_backup_dir: None,
            on_backup_dir_change: None,
            task_queue_pos: None,
            on_task_queue_pos_change: None,
            on_table_col_widths_change: None,
            backup_dialog: None,
            network_folder_dialog: None,
            last_network_folder: None,
            confirm_delete_dialog: false,
            confirm_cancel_all_paused: None,
            task_queue: None,
            task_queue_expanded: true,
            restore_dialog: None,
            shutdown_confirm: None,
            shutdown_mode: ShutdownMode::Running,
            crash_recovery_report: None,
            startup_notice: None,
            overview_progress: 0.0,
            shared_volumes,
            volume_rx: None,
            last_volume_refresh: None,
            shutdown_close_sent: false,
        }
    }

    pub fn set_crash_recovery_report(&mut self, report: JanitorRecoveryReport) {
        let notable = report.has_recovered_items()
            || !report.failed_cleanups.is_empty()
            || !report.resumable_wal_backups.is_empty();
        self.crash_recovery_report = notable.then_some(report);
    }

    pub fn set_startup_notice(&mut self, notice: String) {
        self.startup_notice = (!notice.trim().is_empty()).then_some(notice);
    }

    pub fn open_restore_dialog(&mut self, source: Option<RestoreSource>) {
        let dialog = match source {
            Some(src) => RestoreDialogState::with_source(&src),
            None => RestoreDialogState::new(),
        };
        self.restore_dialog = Some(dialog);
    }

    #[must_use]
    pub fn has_pending_mutations(&self) -> bool {
        self.task_queue
            .as_ref()
            .is_some_and(TaskQueueManager::has_active_or_cleaning_up_tasks)
            || self.state.collector.is_countdown_active()
    }

    fn pending_task_count(&self) -> usize {
        let tasks = self.task_queue.as_ref().map_or(0, |mgr| {
            mgr.snapshot()
                .tasks
                .iter()
                .filter(|t| t.status.is_active_or_queued())
                .count()
        });
        tasks + usize::from(self.state.collector.is_countdown_active())
    }

    pub fn request_shutdown_confirm(&mut self) {
        if self.shutdown_mode != ShutdownMode::Running {
            return;
        }
        self.shutdown_confirm = Some(ShutdownConfirmState {
            active_tasks: self.pending_task_count(),
            countdown_active: self.state.collector.is_countdown_active(),
        });
    }

    #[must_use]
    pub fn is_modal_active(&self) -> bool {
        self.backup_dialog.is_some()
            || self.network_folder_dialog.is_some()
            || self.confirm_delete_dialog
            || self.confirm_cancel_all_paused.is_some()
            || self.restore_dialog.is_some()
            || self.shutdown_confirm.is_some()
            || self.shutdown_mode != ShutdownMode::Running
    }

    fn refresh_volumes_in_background(&mut self) {
        if self.volume_rx.is_some() {
            return;
        }
        if self
            .last_volume_refresh
            .is_some_and(|t| t.elapsed() < VOLUME_REFRESH_MIN_INTERVAL)
        {
            return;
        }
        self.last_volume_refresh = Some(std::time::Instant::now());
        let monitor = Arc::clone(&self.shared_volumes);
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("troy-volume-refresh".to_string())
            .spawn(move || {
                let _ = tx.send(monitor.list_volumes());
            });
        if spawned.is_ok() {
            self.volume_rx = Some(rx);
        }
    }

    fn poll_volume_refresh(&mut self) -> bool {
        let Some(rx) = &self.volume_rx else {
            return false;
        };
        match rx.try_recv() {
            Ok(volumes) => {
                self.state.volumes = volumes;
                self.volume_rx = None;
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.volume_rx = None;
                false
            }
        }
    }

    fn lock_collector_for_task(&mut self, task_id: u64) {
        match self.state.tree.as_ref() {
            Some(tree) => self
                .state
                .collector
                .lock_entries_for_task_in_tree(task_id, tree),
            None => self.state.collector.lock_entries_for_task(task_id),
        }
    }

    fn collector_entries_for_sources(&self, sources: &[BackupSourceItem]) -> Vec<CollectorEntry> {
        sources
            .iter()
            .map(|src| {
                self.state
                    .collector
                    .entries()
                    .iter()
                    .find(|e| e.path == src.path)
                    .cloned()
                    .unwrap_or_else(|| CollectorEntry {
                        node_id: None,
                        path: src.path.clone(),
                        name: src.name.clone(),
                        allocated_bytes: src.allocated_bytes,
                        logical_bytes: src.allocated_bytes,
                        is_dir: src.is_dir,
                        flags: if src.is_dir {
                            NodeFlags::DIR
                        } else {
                            NodeFlags::FILE
                        },
                        created_unix_secs: None,
                        modified_unix_secs: None,
                    })
            })
            .collect()
    }

    pub fn ensure_task_queue(&mut self) -> &TaskQueueManager {
        self.task_queue.get_or_insert_with(TaskQueueManager::new)
    }

    fn ensure_task_queue_with_ctx(&mut self, ctx: &Context) -> &TaskQueueManager {
        self.task_queue.get_or_insert_with(|| {
            let mgr = TaskQueueManager::new();
            let wake_ctx = ctx.clone();
            mgr.set_repaint_callback(Arc::new(move || {
                wake_ctx.request_repaint();
            }));
            mgr
        })
    }

    #[must_use]
    pub fn with_preset(services: UiServices, preset: MotionPreset) -> Self {
        let mut app = Self::new(services);
        app.state.clock.set_preset(preset);
        app
    }

    pub fn render_ui(&mut self, ui: &mut egui::Ui, dt_sec: f32) -> RepaintSchedule {
        let ctx = ui.ctx().clone();
        let strings_arc = Arc::clone(&self.host_config.strings);
        let strings = strings_arc.as_ref();
        let scans_before: Vec<u64> = self.state.active_scans.iter().map(|s| s.id).collect();
        let tick = self.state.tick_with_outcome(dt_sec);
        let mut schedule = tick.schedule;
        if self.poll_volume_refresh() {
            schedule = schedule.merge(RepaintSchedule::Immediate);
        } else if self.volume_rx.is_some() {
            schedule = schedule.merge(RepaintSchedule::AfterMs(66));
        }

        if tick.delete_countdown_fired && !self.state.collector.is_empty() {
            let items = self.state.collector.staged_paths_with_sizes();
            let mode = self.delete_mode;
            let policy = Arc::clone(&self.services.policy);
            let trash = Arc::clone(&self.services.trash);
            let task_id = self
                .ensure_task_queue_with_ctx(&ctx)
                .enqueue_delete(items, mode, policy, trash);
            self.lock_collector_for_task(task_id);
            self.state.clock.motion.set_rolling_bytes(0.0);
            self.task_queue_expanded = true;
            schedule = schedule.merge(RepaintSchedule::Immediate);
        }

        let completed_deletes = self
            .task_queue
            .as_ref()
            .map(TaskQueueManager::poll_completed_deletes)
            .unwrap_or_default();
        if !completed_deletes.is_empty() {
            for report in completed_deletes {
                self.state.apply_delete_report(&report);
            }
            self.refresh_volumes_in_background();
            self.state
                .clock
                .motion
                .set_rolling_bytes(self.state.collector.summary().total_allocated_bytes as f64);
            schedule = schedule.merge(RepaintSchedule::Immediate);
        }

        let modal_active = self.is_modal_active();
        if !ctx.egui_wants_keyboard_input() && !modal_active {
            let shortcuts = ctx.input(extract_shortcuts);
            for action in shortcuts {
                if self.state.collector.is_countdown_active()
                    && action != ShortcutAction::CancelAction
                {
                    continue;
                }
                self.handle_shortcut(action);
            }
        }
        if !modal_active
            && !self.state.collector.is_countdown_active()
            && self.state.tree.is_some()
        {
            let (mouse_back, mouse_forward) = ctx.input(|i| {
                (
                    i.pointer.button_pressed(egui::PointerButton::Extra1),
                    i.pointer.button_pressed(egui::PointerButton::Extra2),
                )
            });
            if mouse_back {
                if !self.state.go_back() {
                    let _ = self.state.step_up();
                }
            } else if mouse_forward && !self.state.go_forward() {
                let target_dir = self.state.selected_node.filter(|&id| {
                    self.state
                        .tree
                        .as_ref()
                        .and_then(|t| t.node(id))
                        .is_some_and(|n| n.flags.is_dir() && !n.flags.is_removed())
                });
                if let Some(dir_id) = target_dir {
                    self.state.drill_down(dir_id, None);
                }
            }
        }

        if let Some(theme) = ctx.system_theme() {
            self.system_dark = theme == egui::Theme::Dark;
        }
        let is_admin = self.state.tree.as_ref().is_some_and(|t| t.is_admin);
        let palette = self.host_config.theme_override.unwrap_or_else(|| {
            resolve_palette(self.state.theme_mode, is_admin, self.system_dark)
        });
        apply_theme(&ctx, &palette);
        ui.set_style(ctx.global_style());
        let preset = self.state.clock.preset();
        ui.style_mut().animation_time = match preset {
            MotionPreset::FullMotion => 0.16,
            MotionPreset::Eco => 0.09,
            MotionPreset::Reduced => 0.0,
        };
        let in_map = self.state.tree.is_some() && self.state.active_scans.is_empty();
        let overview = self.state.tree.is_none() && self.state.active_scans.is_empty();
        let duration = match preset {
            MotionPreset::FullMotion => 0.84,
            MotionPreset::Eco => 0.35,
            MotionPreset::Reduced => 0.0,
        };
        if overview {
            if self.overview_progress == 0.0 {
                self.refresh_volumes_in_background();
            }
            self.overview_progress = if duration > 0. {
                (self.overview_progress + dt_sec.clamp(0., 0.05) / duration).min(1.)
            } else {
                1.
            };
            if self.overview_progress < 1. {
                schedule = schedule.merge(RepaintSchedule::Immediate);
            }
        } else {
            self.overview_progress = 0.0;
        }
        let intro = self.overview_progress;
        let surface = crate::theme::to_color32(palette.surface);
        let panel_frame = egui::Frame::NONE
            .fill(surface)
            .inner_margin(egui::Margin::symmetric(20, 10));

        let can_retry_failed = self.on_retry_failed_items.is_some()
            || self
                .state
                .latest_failure_report()
                .is_some_and(|r| r.operation == "delete");
        let mut chrome_actions = Vec::new();
        let mut owner_actions = Vec::new();
        let mut overview_actions = Vec::new();
        let mut scanning_actions = Vec::new();
        let mut sunburst_actions = Vec::new();
        let mut sidebar_actions = Vec::new();
        let mut collector_actions = Vec::new();
        let mut task_actions = Vec::new();

        egui::Panel::top("troy_toolbar")
            .show_separator_line(false)
            .frame(panel_frame)
            .show(ui, |ui| {
                if modal_active {
                    ui.disable();
                }
                chrome_actions.extend(show_toolbar_with_config(
                    ui,
                    &self.state,
                    &palette,
                    &self.host_config,
                ));
            });

        let collector_opts = CollectorOptions {
            streamer_mode: self.host_config.streamer_mode,
            delete_mode: self.delete_mode,
        };
        let overview_opts = OverviewOptions {
            strings,
            streamer_mode: self.host_config.streamer_mode,
        };
        if in_map {
            egui::Panel::bottom("troy_collector")
                .show_separator_line(false)
                .frame(panel_frame)
                .show(ui, |ui| {
                    if modal_active {
                        ui.disable();
                    }
                    collector_actions.extend(show_collector_with_options(
                        ui,
                        &self.state,
                        &palette,
                        strings,
                        &collector_opts,
                    ));
                });

            egui::Panel::right("troy_sidebar")
                .resizable(true)
                .max_size((ui.available_width() * 0.52).max(280.))
                .frame(egui::Frame::NONE.fill(surface).inner_margin(14))
                .default_size(355.0)
                .min_size(280.0)
                .show(ui, |ui| {
                    if modal_active {
                        ui.disable();
                    }
                    sidebar_actions.extend(show_sidebar_with_policy_and_strings(
                        ui,
                        &self.state,
                        &palette,
                        Some(self.services.policy.as_ref()),
                        strings,
                        self.host_config.streamer_mode,
                    ));
                });
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(crate::theme::to_color32(palette.canvas))
                    .inner_margin(if in_map { 10 } else { 24 }),
            )
            .show(ui, |ui| {
                if modal_active {
                    ui.disable();
                }
                chrome_actions.extend(show_toast_and_error_with_strings(
                    ui,
                    &self.state,
                    &palette,
                    strings,
                ));
                let can_open_logs = self.on_open_logs_dir.is_some();
                if let Some(report) = &self.crash_recovery_report {
                    chrome_actions.extend(show_recovery_banner_with_strings(
                        ui,
                        &palette,
                        strings,
                        report,
                        can_open_logs,
                    ));
                }
                if let Some(notice) = &self.startup_notice {
                    chrome_actions.extend(show_notice_banner_with_strings(
                        ui, &palette, strings, notice,
                    ));
                }
                chrome_actions.extend(show_failure_history_with_strings(
                    ui,
                    &self.state,
                    &palette,
                    strings,
                    self.host_config.streamer_mode,
                    can_retry_failed,
                    can_open_logs,
                ));

                if in_map {
                    self.sunburst.streamer_mode = self.host_config.streamer_mode;
                    sunburst_actions.extend(self.sunburst.show_with_policy_and_strings(
                        ui,
                        &self.state,
                        &palette,
                        Some(self.services.policy.as_ref()),
                        Some(&mut owner_actions),
                        self.host_config.strings.as_ref(),
                    ));
                    if self.sunburst.take_table_col_widths_dirty() {
                        if let Some(cb) = &mut self.on_table_col_widths_change {
                            cb(self.sunburst.table_col_widths());
                        }
                    }
                } else if !self.state.active_scans.is_empty() {
                    scanning_actions.extend(show_scanning_with_config(
                        ui,
                        &self.state,
                        &palette,
                        &self.host_config,
                    ));
                } else if self.host_config.embedded_mode {
                    ui.vertical_centered(|ui| {
                        ui.add_space((ui.available_height() * 0.35).max(24.0));
                        ui.label(
                            egui::RichText::new(
                                self.host_config.strings.embedded_idle_hint().as_ref(),
                            )
                            .color(crate::theme::to_color32(palette.text_secondary)),
                        );
                    });
                } else {
                    overview_actions.extend(overview_with_options(
                        ui,
                        &self.state,
                        &palette,
                        intro,
                        &overview_opts,
                    ));
                }
            });

        if let Some(ref mgr) = self.task_queue {
            let snap = mgr.snapshot();
            let mut returned_count = 0usize;
            for task in &snap.tasks {
                if matches!(
                    task.status,
                    troy_platform::TaskStatus::Cancelled | troy_platform::TaskStatus::Failed(_)
                ) {
                    returned_count += self
                        .state
                        .collector
                        .cancel_in_flight_task(task.id, self.state.tree.as_ref());
                }
            }
            let active_ids: Vec<u64> = snap
                .tasks
                .iter()
                .filter(|t| !t.status.is_terminal())
                .map(|t| t.id)
                .collect();
            self.state.collector.retain_in_flight_tasks(&active_ids);
            if let Some(tree) = &self.state.tree {
                if !self.state.collector.in_flight_batches().is_empty() {
                    self.state.collector.sync_in_flight_ancestors(tree);
                }
            }
            if returned_count > 0 {
                self.state
                    .clock
                    .motion
                    .set_rolling_bytes(self.state.collector.summary().total_allocated_bytes as f64);
                schedule = schedule.merge(RepaintSchedule::Immediate);
            }
            if snap.has_any() {
                let mut skipped_map = HashMap::new();
                for task in &snap.tasks {
                    if task.skipped_files > 0 {
                        let records = mgr.task_skipped_items(task.id);
                        if !records.is_empty() {
                            skipped_map.insert(task.id, records);
                        }
                    }
                }
                let overlay_ctx = TaskOverlayContext {
                    streamer_mode: self.host_config.streamer_mode,
                    skipped_items: (!skipped_map.is_empty()).then_some(&skipped_map),
                };
                let mut pos_changed = false;
                task_actions.extend(show_task_queue_overlay_with_context(
                    &ctx,
                    &snap,
                    self.state.size_unit,
                    &palette,
                    &mut self.task_queue_pos,
                    &mut pos_changed,
                    strings,
                    &overlay_ctx,
                ));
                if pos_changed {
                    if let Some(cb) = &mut self.on_task_queue_pos_change {
                        cb(self.task_queue_pos);
                    }
                }
                if snap.has_running() {
                    schedule = schedule.merge(RepaintSchedule::AfterMs(66));
                }
            }
        }

        if modal_active {
            owner_actions.clear();
            overview_actions.clear();
            scanning_actions.clear();
            sunburst_actions.clear();
            sidebar_actions.clear();
            collector_actions.clear();
            task_actions.clear();
            paint_modal_scrim(&ctx, &palette);
        }

        chrome_actions.extend(show_quick_preview_with_host(
            &ctx,
            &self.state,
            &palette,
            strings,
            self.host_config.streamer_mode,
        ));

        if let Some(mut dialog) = self.backup_dialog.take() {
            if let Some(ref mgr) = self.task_queue {
                dialog.set_active_tasks(&mgr.snapshot());
            }
            let res = show_backup_dialog_with_host(
                &ctx,
                &mut dialog,
                self.state.size_unit,
                &palette,
                &mut self.pick_folder,
                self.connect_network_folder.as_ref(),
                &self.host_config,
            );
            if dialog.prefilled_dir_missing {
                dialog.prefilled_dir_missing = false;
                self.last_backup_dir = None;
                if let Some(cb) = &mut self.on_backup_dir_change {
                    cb(None);
                }
            }
            match res {
                BackupDialogOutcome::KeepOpen => {
                    if dialog.is_authenticating() {
                        schedule = schedule.merge(RepaintSchedule::AfterMs(66));
                    }
                    self.backup_dialog = Some(dialog);
                }
                BackupDialogOutcome::Cancelled => {}
                BackupDialogOutcome::Confirmed(req) => {
                    let backup_opts = dialog.to_options();
                    let dest_dir = req.destination_dir.clone();
                    let sources = req.sources.clone();
                    if !dest_dir.as_os_str().is_empty() {
                        self.last_backup_dir = Some(dest_dir.clone());
                        if let Some(cb) = &mut self.on_backup_dir_change {
                            cb(Some(&dest_dir));
                        }
                    }
                    let task_id = self
                        .ensure_task_queue_with_ctx(&ctx)
                        .enqueue_backup_with_options(req, backup_opts);
                    let entries = self.collector_entries_for_sources(&sources);
                    self.state.collector.lock_specific_paths_for_task(
                        task_id,
                        self.state.tree.as_ref(),
                        entries,
                    );
                    self.state.clock.motion.set_rolling_bytes(
                        self.state.collector.summary().total_allocated_bytes as f64,
                    );
                    self.task_queue_expanded = true;
                    let msg = strings.toast_backup_queued().into_owned();
                    self.state.set_toast(ToastMessage::info(msg));
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
                BackupDialogOutcome::ConfirmedRemote {
                    request,
                    destination,
                } => {
                    let sources = request.sources.clone();
                    let outcome = match self.on_remote_backup_confirm.as_mut() {
                        Some(cb) => {
                            cb(request, destination).map_err(|err| rich_error_message(&err))
                        }
                        None => Err(strings.remote_backup_unavailable().into_owned()),
                    };
                    match outcome {
                        Ok(task_id) => {
                            let entries = self.collector_entries_for_sources(&sources);
                            self.state.collector.lock_specific_paths_for_task(
                                task_id,
                                self.state.tree.as_ref(),
                                entries,
                            );
                            self.task_queue_expanded = true;
                            let msg = strings.toast_backup_queued().into_owned();
                            self.state.set_toast(ToastMessage::info(msg));
                        }
                        Err(detail) => {
                            dialog.confirming = false;
                            let msg = if self.on_remote_backup_confirm.is_some() {
                                strings.remote_backup_failed(&detail)
                            } else {
                                detail
                            };
                            self.state.set_toast(ToastMessage::error(msg));
                            self.backup_dialog = Some(dialog);
                        }
                    }
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
            }
        }

        if let Some(mut dialog) = self.network_folder_dialog.take() {
            match show_network_folder_dialog_with_options(
                &ctx,
                &mut dialog,
                &palette,
                &mut self.pick_folder,
                self.connect_network_folder.as_ref(),
                &overview_opts,
            ) {
                NetworkFolderDialogOutcome::KeepOpen => {
                    if dialog.is_connecting() {
                        schedule = schedule.merge(RepaintSchedule::AfterMs(66));
                    }
                    self.network_folder_dialog = Some(dialog);
                }
                NetworkFolderDialogOutcome::Cancelled => {
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
                NetworkFolderDialogOutcome::Confirmed(path) => {
                    self.last_network_folder = Some(path.to_string_lossy().into_owned());
                    overview_actions.push(OverviewAction::DropPaths(vec![path]));
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
            }
        }

        if self.confirm_delete_dialog {
            if !in_map
                || self.state.collector.is_empty()
                || self.state.collector.is_countdown_active()
            {
                self.confirm_delete_dialog = false;
            } else {
                match show_delete_confirm_dialog_with_options(
                    &ctx,
                    &self.state,
                    &palette,
                    strings,
                    &collector_opts,
                ) {
                    DeleteConfirmOutcome::KeepOpen => {}
                    DeleteConfirmOutcome::Cancelled => {
                        self.confirm_delete_dialog = false;
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                    DeleteConfirmOutcome::Confirmed => {
                        self.confirm_delete_dialog = false;
                        self.state.collector.start_delete_countdown();
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                }
            }
        }

        if let Some(mut dialog) = self.restore_dialog.take() {
            let outcome = show_restore_dialog_with_strings(
                &ctx,
                &mut dialog,
                &palette,
                &mut self.pick_folder,
                strings,
                self.state.size_unit,
                self.host_config.streamer_mode,
            );
            match outcome {
                RestoreDialogOutcome::KeepOpen => {
                    if dialog.is_running() {
                        schedule = schedule.merge(RepaintSchedule::AfterMs(66));
                    }
                    self.restore_dialog = Some(dialog);
                }
                RestoreDialogOutcome::Cancelled => {
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
                RestoreDialogOutcome::Confirmed(req) => {
                    let result = match self.on_restore_request.as_mut() {
                        Some(cb) => cb(*req).map_err(|err| {
                            strings.restore_failed(&rich_error_message(&err))
                        }),
                        None => Err(strings.restore_unavailable().into_owned()),
                    };
                    match result {
                        Ok(task_id) => {
                            self.task_queue_expanded = true;
                            self.state
                                .set_toast(ToastMessage::info(strings.restore_queued(task_id)));
                        }
                        Err(msg) => {
                            dialog.error = Some(msg);
                            self.restore_dialog = Some(dialog);
                        }
                    }
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
            }
        }

        if self.shutdown_mode != ShutdownMode::Running {
            if self.has_pending_mutations() {
                show_shutdown_progress_dialog_with_strings(
                    &ctx,
                    self.shutdown_mode,
                    self.pending_task_count(),
                    &palette,
                    strings,
                );
                schedule = schedule.merge(RepaintSchedule::AfterMs(66));
            } else if !self.shutdown_close_sent {
                self.shutdown_close_sent = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                schedule = schedule.merge(RepaintSchedule::Immediate);
            }
        } else if let Some(confirm) = self.shutdown_confirm {
            if let Some(choice) =
                show_shutdown_confirm_dialog_with_strings(&ctx, &confirm, &palette, strings)
            {
                self.shutdown_confirm = None;
                match choice {
                    ShutdownChoice::DrainAndClose => {
                        self.shutdown_mode = ShutdownMode::DrainAndClose;
                    }
                    ShutdownChoice::CancelAndRollback => {
                        self.shutdown_mode = ShutdownMode::CancelAndRollback;
                        self.state.collector.cancel_delete();
                        if let Some(mgr) = &self.task_queue {
                            mgr.cancel_all_active();
                        }
                    }
                    ShutdownChoice::Stay => {}
                }
                if let Some(cb) = &mut self.on_shutdown_choice {
                    cb(choice);
                }
                schedule = schedule.merge(RepaintSchedule::Immediate);
            }
        }

        if let Some(paused_ids) = self.confirm_cancel_all_paused.take() {
            let has_uncancelled = self
                .task_queue
                .as_ref()
                .is_some_and(TaskQueueManager::has_uncancelled_active_tasks);
            let active_count = if has_uncancelled {
                self.task_queue
                    .as_ref()
                    .map(|m| {
                        m.snapshot()
                            .tasks
                            .iter()
                            .filter(|t| t.status.is_active_or_queued())
                            .count()
                    })
                    .unwrap_or(0)
            } else {
                0
            };
            if active_count > 0 {
                match show_cancel_all_confirm_dialog_with_strings(
                    &ctx,
                    active_count,
                    &palette,
                    strings,
                ) {
                    CancelAllConfirmOutcome::KeepOpen => {
                        self.confirm_cancel_all_paused = Some(paused_ids);
                    }
                    CancelAllConfirmOutcome::ContinueTasks => {
                        if let Some(ref mgr) = self.task_queue {
                            mgr.resume_tasks(&paused_ids);
                        }
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                    CancelAllConfirmOutcome::ConfirmCancelAll => {
                        if let Some(ref mgr) = self.task_queue {
                            mgr.cancel_all_active();
                        }
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                }
            }
        }

        if !(chrome_actions.is_empty()
            && owner_actions.is_empty()
            && overview_actions.is_empty()
            && scanning_actions.is_empty()
            && sunburst_actions.is_empty()
            && sidebar_actions.is_empty()
            && collector_actions.is_empty()
            && task_actions.is_empty())
        {
            schedule = schedule.merge(RepaintSchedule::Immediate);
        }
        if self.state.collector.is_countdown_active() {
            chrome_actions.retain(|a| {
                !matches!(
                    a,
                    ChromeAction::RescanCurrent | ChromeAction::ReturnToOverview
                )
            });
            sidebar_actions.clear();
            sunburst_actions.clear();
        }
        self.apply_chrome_actions(chrome_actions);
        self.apply_owner_actions(owner_actions);
        self.apply_overview_actions(overview_actions);
        self.apply_scanning_actions(scanning_actions);
        self.apply_sunburst_actions(sunburst_actions);
        self.apply_sidebar_actions(sidebar_actions);
        self.apply_collector_actions(collector_actions);
        self.apply_task_queue_actions(task_actions);

        if let Some(cb) = &mut self.on_scan_cancelled {
            for id in scans_before {
                if !self.state.active_scans.iter().any(|s| s.id == id) {
                    cb(id);
                }
            }
        }

        self.last_schedule = schedule;
        schedule
    }

    pub fn render_frame(
        &mut self,
        ctx: &Context,
        raw_input: egui::RawInput,
        dt_sec: f32,
    ) -> (egui::FullOutput, RepaintSchedule) {
        let mut schedule = RepaintSchedule::None;
        let output = ctx.run_ui(raw_input, |ui| {
            schedule = self.render_ui(ui, dt_sec);
        });
        (output, schedule)
    }

    fn handle_shortcut(&mut self, action: ShortcutAction) {
        if action == ShortcutAction::TriggerDelete {
            if self.state.active_scans.is_empty()
                && self.state.tree.is_some()
                && !self.state.collector.is_empty()
                && !self.state.collector.is_countdown_active()
            {
                self.confirm_delete_dialog = true;
            }
            return;
        }
        let effect = self.state.apply_shortcut(action);
        match effect {
            ShortcutEffect::NeedsQuickPreview => {
                if let Some(id) = self.state.selected_node {
                    let _ = self
                        .state
                        .open_quick_preview(id, self.services.preview.as_ref());
                }
            }
            ShortcutEffect::NeedsReveal => {
                if let (Some(tree), Some(id)) = (&self.state.tree, self.state.selected_node) {
                    let path = tree.full_path(id);
                    if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                        self.state.set_toast(ToastMessage::error(err));
                    }
                }
            }
            ShortcutEffect::NeedsStageSelected => {
                if let Some(id) = self.state.selected_node {
                    let _ =
                        self.state
                            .stage_node_to_collector(id, self.services.policy.as_ref(), None);
                }
            }
            ShortcutEffect::NeedsRescanCurrent => {
                if self.state.tree.is_some() {
                    self.request_rescan_node(self.state.current_root);
                } else {
                    self.request_embedded_rescan();
                }
            }
            ShortcutEffect::NeedsRescanAll => {
                if self.state.tree.is_some() {
                    self.request_rescan_node(NodeId::ROOT);
                } else {
                    self.request_embedded_rescan();
                }
            }
            ShortcutEffect::None | ShortcutEffect::Handled => {}
        }
    }

    fn request_embedded_rescan(&mut self) {
        if self.host_config.embedded_mode {
            if let Some(cb) = &mut self.on_scan_request {
                cb(PathBuf::new(), String::new(), false, false);
            }
        }
    }

    fn request_rescan_node(&mut self, id: NodeId) {
        let Some(tree) = &self.state.tree else {
            return;
        };
        if self.state.collector.is_countdown_active()
            || self.state.collector.is_blocked_by_in_flight(tree, id)
        {
            let msg = self.host_config.strings.rescan_busy_in_task().into_owned();
            self.state.set_toast(ToastMessage::error(msg));
            return;
        }
        let path = tree.full_path(id);
        let label = tree.name(id).to_string();
        let is_admin = tree.is_admin;
        let generation_id = tree.generation_id();
        if id == NodeId::ROOT {
            if let Some(cb) = &mut self.on_scan_request {
                cb(path, label, is_admin, false);
            }
            return;
        }
        if let Some(cb) = &mut self.on_subtree_rescan_request {
            cb(generation_id, id, path, is_admin);
        } else {
            self.state.queue_subtree_rescan(path);
        }
    }

    fn retry_failed_items(&mut self) {
        let strings = Arc::clone(&self.host_config.strings);
        let Some(report) = self.state.latest_failure_report().cloned() else {
            return;
        };
        let paths: Vec<PathBuf> = report.failed_items.iter().map(|i| i.path.clone()).collect();
        if paths.is_empty() {
            return;
        }
        if let Some(cb) = self.on_retry_failed_items.as_mut() {
            let count = paths.len();
            match cb(report.operation.clone(), paths) {
                Ok(_) => {
                    self.state.clear_failure_history();
                    self.state
                        .set_toast(ToastMessage::info(strings.retry_failed_queued(count)));
                }
                Err(err) => {
                    self.state
                        .set_toast(ToastMessage::error(rich_error_message(&err)));
                }
            }
            return;
        }
        if report.operation != "delete" {
            let msg = strings.retry_failed_unavailable().into_owned();
            self.state.set_toast(ToastMessage::error(msg));
            return;
        }
        let items = self.state.retry_failed_items();
        if items.is_empty() {
            let msg = strings.retry_failed_unavailable().into_owned();
            self.state.set_toast(ToastMessage::error(msg));
            return;
        }
        let count = items.len();
        let mode = self.delete_mode;
        let policy = Arc::clone(&self.services.policy);
        let trash = Arc::clone(&self.services.trash);
        let task_id = self
            .ensure_task_queue()
            .enqueue_delete(items, mode, policy, trash);
        self.lock_collector_for_task(task_id);
        self.state.clear_failure_history();
        self.task_queue_expanded = true;
        self.state
            .set_toast(ToastMessage::info(strings.retry_failed_queued(count)));
    }

    fn apply_chrome_actions(&mut self, actions: Vec<ChromeAction>) {
        for act in actions {
            match act {
                ChromeAction::ReturnToOverview => {
                    if !self.host_config.embedded_mode {
                        self.state.return_to_overview();
                    }
                }
                ChromeAction::StepUp => {
                    self.state.step_up();
                }
                ChromeAction::NavigateParent => {
                    if let Some(cb) = &mut self.on_navigate_parent {
                        cb();
                    }
                }
                ChromeAction::NavigateRoot => {
                    if let Some(cb) = &mut self.on_navigate_root {
                        cb();
                    }
                }
                ChromeAction::GoBack => {
                    self.state.go_back();
                }
                ChromeAction::GoForward => {
                    self.state.go_forward();
                }
                ChromeAction::JumpBreadcrumb(id) => {
                    self.state.jump_to_breadcrumb(id);
                }
                ChromeAction::RescanCurrent => self.handle_shortcut(ShortcutAction::RescanCurrent),
                ChromeAction::SetTheme(mode) => {
                    self.state.theme_mode = mode;
                    if let Some(cb) = &mut self.on_theme_change {
                        cb(mode);
                    }
                }
                ChromeAction::SetSizeUnit(unit) => self.state.size_unit = unit,
                ChromeAction::SetMotionPreset(preset) => self.state.clock.set_preset(preset),
                ChromeAction::CloseQuickPreview => self.state.close_quick_preview(),
                ChromeAction::RevealPath(path) => {
                    if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                        self.state.set_toast(ToastMessage::error(err));
                    }
                }
                ChromeAction::DismissError => self.state.clear_error(),
                ChromeAction::DismissErrorToast => self.state.dismiss_error_toast(),
                ChromeAction::RetryFailedItems => self.retry_failed_items(),
                ChromeAction::OpenLogsDir => {
                    if let Some(cb) = &mut self.on_open_logs_dir {
                        cb();
                    }
                }
                ChromeAction::DismissFailureHistory => self.state.clear_failure_history(),
                ChromeAction::DismissRecoveryBanner => self.crash_recovery_report = None,
                ChromeAction::DismissStartupNotice => self.startup_notice = None,
            }
        }
    }

    fn apply_overview_actions(&mut self, actions: Vec<OverviewAction>) {
        for act in actions {
            match act {
                OverviewAction::ScanVolume {
                    path,
                    label,
                    is_admin,
                    is_hdd,
                } => {
                    if let Some(cb) = &mut self.on_scan_request {
                        cb(path, label, is_admin, is_hdd);
                    } else {
                        self.state.start_scan(path, label, is_admin, 0.0, is_hdd);
                    }
                }
                OverviewAction::QuickRescan {
                    path,
                    label,
                    is_admin,
                } => {
                    if let Some(cb) = &mut self.on_scan_request {
                        cb(path, label, is_admin, false);
                    } else {
                        self.state.start_scan(path, label, is_admin, 0.0, false);
                    }
                }
                OverviewAction::ScanFolder => {
                    if let Some(pick) = &mut self.pick_folder {
                        if let Some(path) = pick() {
                            self.apply_overview_actions(vec![OverviewAction::DropPaths(vec![
                                path,
                            ])]);
                        }
                    } else {
                        self.network_folder_dialog = Some(NetworkFolderDialogState::with_path(
                            self.last_network_folder.clone().unwrap_or_default(),
                        ));
                    }
                }
                OverviewAction::OpenNetworkFolderDialog => {
                    self.network_folder_dialog = Some(NetworkFolderDialogState::with_path(
                        self.last_network_folder.clone().unwrap_or_default(),
                    ));
                }
                OverviewAction::OpenRestoreDialog => {
                    self.open_restore_dialog(None);
                }
                OverviewAction::RevealPath(path) => {
                    if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                        self.state.set_toast(ToastMessage::error(err));
                    }
                }
                OverviewAction::UnstarFolder(path) => {
                    self.state.unstar_folder(&path);
                }
                OverviewAction::DropPaths(paths) => {
                    for p in paths {
                        let label = p
                            .file_name()
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                let raw = p.to_string_lossy();
                                if raw.is_empty() {
                                    "Folder".to_string()
                                } else {
                                    raw.into_owned()
                                }
                            });
                        if let Some(cb) = &mut self.on_scan_request {
                            cb(p, label, false, false);
                        } else {
                            self.state.start_scan(p, label, false, 0.0, false);
                        }
                    }
                }
            }
        }
    }

    fn apply_scanning_actions(&mut self, actions: Vec<ScanningAction>) {
        for act in actions {
            match act {
                ScanningAction::Cancel(id) => {
                    self.state.cancel_scan(id);
                }
                ScanningAction::StopAndShowPartial(id) => {
                    if let Some(cb) = &mut self.on_stop_and_show_partial {
                        cb(id);
                    } else {
                        self.state.cancel_scan(id);
                    }
                }
            }
        }
    }

    fn set_marks(&mut self, ids: Vec<troy_model::NodeId>, marked: bool) {
        if self.state.collector.is_countdown_active() {
            return;
        }
        let Some(tree) = &self.state.tree else { return };
        let mut changed = false;
        for id in ids {
            if marked {
                if !self.state.collector.contains_node(id) {
                    changed |= self
                        .state
                        .collector
                        .stage(tree, id, self.services.policy.as_ref())
                        .is_ok();
                }
            } else {
                changed |= self.state.collector.unstage(id);
            }
        }
        if changed {
            self.state.clock.motion.trigger_pill_bounce();
            self.state
                .clock
                .motion
                .set_rolling_bytes(self.state.collector.summary().total_allocated_bytes as f64);
        }
    }

    fn apply_sunburst_actions(&mut self, actions: Vec<SunburstAction>) {
        for act in actions {
            match act {
                SunburstAction::SetMarks(ids, mark) => self.set_marks(ids, mark),
                SunburstAction::Hover(id) => self.state.hover_node(id),
                SunburstAction::Select(id) => self.state.select_node(Some(id)),
                SunburstAction::DrillDown { node_id, from_arc } => {
                    self.state.drill_down(node_id, Some(from_arc));
                }
                SunburstAction::StepUp => {
                    self.state.step_up();
                }
                SunburstAction::ExpandSmallerObjects => self.state.expand_smaller_objects(),
                SunburstAction::StageToCollector {
                    node_id,
                    arc_points,
                } => {
                    let _ = self.state.stage_node_to_collector(
                        node_id,
                        self.services.policy.as_ref(),
                        Some(arc_points),
                    );
                }
                SunburstAction::ContextMenu { node_id, .. } => {
                    self.state.select_node(Some(node_id));
                }
                SunburstAction::QuickPreview(id) => {
                    let _ = self
                        .state
                        .open_quick_preview(id, self.services.preview.as_ref());
                }
                SunburstAction::RevealInFileManager(id) => {
                    if let Some(tree) = &self.state.tree {
                        let path = tree.full_path(id);
                        if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                            self.state.set_toast(ToastMessage::error(err));
                        }
                    }
                }
                SunburstAction::RescanFolder(id) => self.request_rescan_node(id),
            }
        }
    }

    fn apply_sidebar_actions(&mut self, actions: Vec<SidebarAction>) {
        for act in actions {
            match act {
                SidebarAction::SetMarks(ids, mark) => self.set_marks(ids, mark),
                SidebarAction::Hover(id) => self.state.hover_node(id),
                SidebarAction::Select(id) => self.state.select_node(id),
                SidebarAction::DrillDown(id) => {
                    let arc = self
                        .sunburst
                        .layout_cache
                        .cached_layout()
                        .and_then(|layout| {
                            layout
                                .sectors
                                .iter()
                                .find(|s| s.node_id == Some(id))
                                .map(|s| {
                                    (s.start_angle, s.end_angle, s.inner_radius, s.outer_radius)
                                })
                        });
                    self.state.drill_down(id, arc);
                }
                SidebarAction::ExpandSmallerObjects => self.state.expand_smaller_objects(),
                SidebarAction::CloseSmallerObjects => self.state.close_smaller_objects(),
                SidebarAction::Unstage(id) => {
                    if self.state.collector.unstage(id) {
                        self.state.clock.motion.trigger_pill_bounce();
                        self.state.clock.motion.set_rolling_bytes(
                            self.state.collector.summary().total_allocated_bytes as f64,
                        );
                    }
                }
                SidebarAction::StageToCollector(id) => {
                    let _ =
                        self.state
                            .stage_node_to_collector(id, self.services.policy.as_ref(), None);
                }
                SidebarAction::QuickPreview(id) => {
                    let _ = self
                        .state
                        .open_quick_preview(id, self.services.preview.as_ref());
                }
                SidebarAction::RevealInFileManager(id) => {
                    if let Some(tree) = &self.state.tree {
                        let path = tree.full_path(id);
                        if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                            self.state.set_toast(ToastMessage::error(err));
                        }
                    }
                }
                SidebarAction::RescanFolder(id) => self.request_rescan_node(id),
            }
        }
    }

    fn apply_owner_actions(&mut self, actions: Vec<OwnerFilterAction>) {
        for act in actions {
            match act {
                OwnerFilterAction::ToggleOwner(idx) => self.state.toggle_owner(idx),
                OwnerFilterAction::SelectAll => self.state.select_all_owners(),
                OwnerFilterAction::ClearAll => self.state.clear_all_owners(),
                OwnerFilterAction::RequestIndexOwners => {
                    if let Some(cb) = &mut self.on_request_index_owners {
                        cb();
                    }
                }
            }
        }
    }

    fn apply_task_queue_actions(&mut self, actions: Vec<TaskQueueAction>) {
        let Some(ref mgr) = self.task_queue else {
            return;
        };
        let mut open_restore: Option<Option<RestoreSource>> = None;
        for act in actions {
            match act {
                TaskQueueAction::Pause(id) => mgr.pause_task(id),
                TaskQueueAction::Resume(id) => mgr.resume_task(id),
                TaskQueueAction::Retry(id) => mgr.retry_task(id),
                TaskQueueAction::SkipFile(id) => mgr.skip_failed_file(id),
                TaskQueueAction::Cancel(id) => mgr.cancel_task(id),
                TaskQueueAction::RequestCancelAll => {
                    let paused_ids = mgr.pause_all_active();
                    match &mut self.confirm_cancel_all_paused {
                        Some(existing) => {
                            for id in paused_ids {
                                if !existing.contains(&id) {
                                    existing.push(id);
                                }
                            }
                        }
                        None => self.confirm_cancel_all_paused = Some(paused_ids),
                    }
                }
                TaskQueueAction::Dismiss(id) => mgr.dismiss_task(id),
                TaskQueueAction::DismissCompleted => mgr.dismiss_completed(),
                TaskQueueAction::RestoreFromTask(id) => {
                    let source = mgr.snapshot().tasks.into_iter().find(|t| t.id == id).and_then(
                        |t| match t.kind {
                            troy_platform::TaskKindSummary::BackupCopy { target_path } => {
                                Some(RestoreSource::CopyDirectory(target_path))
                            }
                            troy_platform::TaskKindSummary::BackupZip { target_path, .. } => {
                                Some(RestoreSource::ZipArchive(target_path))
                            }
                            troy_platform::TaskKindSummary::Delete { .. } => None,
                        },
                    );
                    open_restore = Some(source);
                }
            }
        }
        if let Some(source) = open_restore {
            self.open_restore_dialog(source);
        }
    }

    fn apply_collector_actions(&mut self, actions: Vec<CollectorAction>) {
        for act in actions {
            match act {
                CollectorAction::ToggleExpanded => self.state.collector.toggle_expanded(),
                CollectorAction::Unstage(id) => {
                    if self.state.collector.unstage(id) {
                        self.state.clock.motion.set_rolling_bytes(
                            self.state.collector.summary().total_allocated_bytes as f64,
                        );
                    }
                }
                CollectorAction::UnstagePath(path) => {
                    if self.state.collector.unstage_path(&path) {
                        self.state.clock.motion.set_rolling_bytes(
                            self.state.collector.summary().total_allocated_bytes as f64,
                        );
                    }
                }
                CollectorAction::RetryFailedItems => {
                    if self.state.latest_failure_report().is_some() {
                        self.retry_failed_items();
                    } else {
                        let items = self.state.retry_failed_items();
                        if !items.is_empty() {
                            let count = items.len();
                            let mode = self.delete_mode;
                            let policy = Arc::clone(&self.services.policy);
                            let trash = Arc::clone(&self.services.trash);
                            let task_id = self
                                .ensure_task_queue()
                                .enqueue_delete(items, mode, policy, trash);
                            self.lock_collector_for_task(task_id);
                            self.task_queue_expanded = true;
                            let msg = self.host_config.strings.retry_failed_queued(count);
                            self.state.set_toast(ToastMessage::info(msg));
                        }
                    }
                }
                CollectorAction::QuickPreview(id) => {
                    let _ = self
                        .state
                        .open_quick_preview(id, self.services.preview.as_ref());
                }
                CollectorAction::Clear => {
                    self.confirm_delete_dialog = false;
                    self.state.collector.clear();
                    self.state.clock.motion.set_rolling_bytes(0.0);
                }
                CollectorAction::StartDelete => {
                    if !self.state.collector.is_empty()
                        && !self.state.collector.is_countdown_active()
                    {
                        self.confirm_delete_dialog = true;
                    }
                }
                CollectorAction::CancelDelete => {
                    self.confirm_delete_dialog = false;
                    if self.state.collector.cancel_delete() {
                        let msg = self
                            .host_config
                            .strings
                            .toast_deletion_cancelled()
                            .into_owned();
                        self.state.set_toast(ToastMessage::info(msg));
                    }
                }
                CollectorAction::SetSearchQuery(q) => {
                    self.state.collector.search_query = q;
                }
                CollectorAction::ToggleSort(col) => {
                    self.state.collector.toggle_sort(col);
                }
                CollectorAction::ExportXlsx => {
                    let entries: Vec<_> = self
                        .state
                        .collector
                        .filtered_sorted_entries()
                        .into_iter()
                        .cloned()
                        .collect();
                    if entries.is_empty() {
                        let msg = self
                            .host_config
                            .strings
                            .toast_no_items_export()
                            .into_owned();
                        self.state.set_toast(ToastMessage::info(msg));
                        continue;
                    }
                    let default_name = "troy_collector_export.xlsx";
                    let out_path = self
                        .pick_save_xlsx
                        .as_mut()
                        .and_then(|pick| pick(default_name));
                    if let Some(path) = out_path {
                        match export_collector_to_xlsx(&entries, self.state.size_unit, &path) {
                            Ok(()) => {
                                let msg = self.host_config.strings.toast_exported_items(
                                    entries.len(),
                                    &path.display().to_string(),
                                );
                                self.state.set_toast(ToastMessage::info(msg));
                            }
                            Err(err) => {
                                self.state.set_toast(ToastMessage::error(err));
                            }
                        }
                    }
                }
                CollectorAction::OpenBackupDialog => {
                    if !self.state.collector.is_empty() {
                        let sources: Vec<BackupSourceItem> = self
                            .state
                            .collector
                            .entries()
                            .iter()
                            .map(BackupSourceItem::from)
                            .collect();
                        let mut dialog = BackupDialogState::from_sources(sources);
                        if let Some(ref dir) = self.last_backup_dir {
                            dialog.destination_dir = dir.to_string_lossy().into_owned();
                            dialog.prefilled_from_saved = true;
                        }
                        self.backup_dialog = Some(dialog);
                    }
                }
            }
        }
    }
}

fn paint_modal_scrim(ctx: &Context, palette: &troy_model::ThemePalette) {
    let rect = ctx.content_rect();
    let area = egui::Area::new(egui::Id::unique("troy_modal_scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .interactable(false);
    let layer = area.layer();
    let shade = crate::theme::scale_alpha(crate::theme::to_color32(palette.canvas), 0.55);
    area.show(ctx, |ui| {
        ui.painter().rect_filled(rect, 0.0, shade);
    });
    ctx.memory_mut(|m| m.set_modal_layer(layer));
}

impl eframe::App for TroyUiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dt = ctx.input(|i| i.stable_dt.clamp(0.0, 0.1));
        let schedule = self.render_ui(ui, dt);
        match schedule {
            RepaintSchedule::None => {}
            RepaintSchedule::AfterMs(ms) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(ms));
            }
            RepaintSchedule::Immediate => ctx.request_repaint(),
        }
    }
}

#[must_use]
pub fn extract_shortcuts(input: &InputState) -> Vec<ShortcutAction> {
    let mut out = Vec::new();
    for event in &input.events {
        if let egui::Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
            ..
        } = event
        {
            if let Some(code) = map_egui_key(*key) {
                let mods = Modifiers {
                    ctrl: modifiers.ctrl || modifiers.command,
                    alt: modifiers.alt,
                    shift: modifiers.shift,
                };
                if let Some(action) = map_shortcut(mods, code) {
                    out.push(action);
                }
            }
        }
    }
    out
}

#[must_use]
pub const fn map_egui_key(key: Key) -> Option<KeyCode> {
    match key {
        Key::Enter => Some(KeyCode::Enter),
        Key::Backspace => Some(KeyCode::Backspace),
        Key::Escape => Some(KeyCode::Escape),
        Key::Space => Some(KeyCode::Space),
        Key::Delete => Some(KeyCode::Delete),
        Key::ArrowUp => Some(KeyCode::Up),
        Key::ArrowDown => Some(KeyCode::Down),
        Key::ArrowLeft => Some(KeyCode::Left),
        Key::ArrowRight => Some(KeyCode::Right),
        Key::PageUp => Some(KeyCode::PageUp),
        Key::PageDown => Some(KeyCode::PageDown),
        Key::Home => Some(KeyCode::Home),
        Key::End => Some(KeyCode::End),
        Key::F5 => Some(KeyCode::F5),
        Key::D => Some(KeyCode::Char('d')),
        Key::R => Some(KeyCode::Char('r')),
        Key::H => Some(KeyCode::Char('h')),
        Key::O => Some(KeyCode::Char('o')),
        _ => None,
    }
}


