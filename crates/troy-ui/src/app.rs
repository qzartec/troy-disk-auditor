//! Root `TroyUiApp`, injectable `UiServices`, keyboard shortcut bridge,
//! and strict Zero-Waste `RepaintSchedule` enforcement.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Context, InputState, Key};
use troy_model::{MotionPreset, ThemeMode};
use troy_platform::{
    export_collector_to_xlsx, BackupSourceItem, DeleteMode, DeletionService, FileManagerBridge,
    MotionPreferencesProvider, PreviewProvider, SystemPathsPolicy, TaskQueueManager, TrashProvider,
    VolumeMonitor,
};
use troy_state::{
    map_shortcut, AppState, KeyCode, Modifiers, RepaintSchedule, ShortcutAction, ShortcutEffect,
    ToastMessage,
};

use crate::backup_ui::{
    show_backup_dialog_with_host, show_cancel_all_confirm_dialog_with_strings,
    show_task_queue_overlay_positioned_with_strings, BackupDialogOutcome, BackupDialogState,
    CancelAllConfirmOutcome, OwnerFilterAction, TaskQueueAction,
};
use crate::chrome::{
    show_quick_preview_with_strings, show_toast_and_error_with_strings, show_toolbar_with_config,
    ChromeAction,
};
use crate::collector::{
    show_collector_with_strings, show_delete_confirm_dialog_with_strings, CollectorAction,
    DeleteConfirmOutcome,
};
use crate::host::{RemoteDestinationSelection, TroyUiHostConfig};
use crate::overview::{
    overview_with_intro, show_network_folder_dialog, NetworkFolderConnectFn,
    NetworkFolderDialogOutcome, NetworkFolderDialogState, OverviewAction,
};
use crate::scanning::{show_scanning_with_config, ScanningAction};
use crate::sidebar::{show_sidebar_with_policy_and_strings, SidebarAction};
use crate::sunburst_view::{SunburstAction, SunburstRenderer};
use crate::theme::{apply_theme, resolve_palette};

/// Injectable platform services powering [`TroyUiApp`] (100% mockable in tests).
pub struct UiServices {
    pub policy: Arc<dyn SystemPathsPolicy>,
    pub deletion: DeletionService,
    pub trash: Arc<dyn TrashProvider>,
    pub volumes: Box<dyn VolumeMonitor>,
    pub file_manager: Box<dyn FileManagerBridge>,
    pub preview: Box<dyn PreviewProvider>,
    pub motion_prefs: Box<dyn MotionPreferencesProvider>,
}

/// Callback hook allowing host apps (`troy-app`) to start real scans on demand.
pub type ScanRequestCallback = Box<dyn FnMut(PathBuf, String, bool, bool)>;
/// Callback hook for picking a save destination for `.xlsx` exports.
pub type PickSaveXlsxCallback = Box<dyn FnMut(&str) -> Option<PathBuf>>;
/// Callback hook invoked when the preferred backup destination directory changes.
pub type BackupDirChangeCallback = Box<dyn FnMut(Option<&Path>)>;
/// Callback hook invoked when the user drags the Task Queue overlay to a new screen position.
pub type TaskQueuePosChangeCallback = Box<dyn FnMut(Option<[f32; 2]>)>;
/// Callback hook invoked in embedded mode when the user clicks "Stop & Show Collected".
pub type StopAndShowPartialCallback = Box<dyn FnMut(u64)>;
/// Callback hook invoked when the user confirms a Backup targeting a host saved connection.
pub type RemoteBackupConfirmCallback =
    Box<dyn FnMut(troy_platform::BackupRequest, RemoteDestinationSelection)>;

/// Top-level Luminous Precision UI application wrapping [`AppState`],
/// [`UiServices`], and the cached [`SunburstRenderer`].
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
    pub pick_folder: Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    pub connect_network_folder: Option<NetworkFolderConnectFn>,
    pub pick_save_xlsx: Option<PickSaveXlsxCallback>,
    pub on_theme_change: Option<Box<dyn FnMut(ThemeMode)>>,
    pub last_backup_dir: Option<PathBuf>,
    pub on_backup_dir_change: Option<BackupDirChangeCallback>,
    pub task_queue_pos: Option<[f32; 2]>,
    pub on_task_queue_pos_change: Option<TaskQueuePosChangeCallback>,
    pub backup_dialog: Option<BackupDialogState>,
    pub network_folder_dialog: Option<NetworkFolderDialogState>,
    pub last_network_folder: Option<String>,
    pub confirm_delete_dialog: bool,
    pub confirm_cancel_all_paused: Option<Vec<u64>>,
    pub task_queue: Option<TaskQueueManager>,
    pub task_queue_expanded: bool,
    overview_progress: f32,
}

impl TroyUiApp {
    /// Creates a new `TroyUiApp`, syncing OS motion preferences and initial volumes.
    #[must_use]
    pub fn new(services: UiServices) -> Self {
        let preset = services.motion_prefs.detect_preset();
        let mut state = AppState::new(preset);
        state.refresh_volumes(services.volumes.as_ref());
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
            pick_folder: None,
            connect_network_folder: None,
            pick_save_xlsx: None,
            on_theme_change: None,
            last_backup_dir: None,
            on_backup_dir_change: None,
            task_queue_pos: None,
            on_task_queue_pos_change: None,
            backup_dialog: None,
            network_folder_dialog: None,
            last_network_folder: None,
            confirm_delete_dialog: false,
            confirm_cancel_all_paused: None,
            task_queue: None,
            task_queue_expanded: true,
            overview_progress: 0.0,
        }
    }

    /// Lazily initializes and returns the asynchronous background [`TaskQueueManager`].
    pub fn ensure_task_queue(&mut self) -> &TaskQueueManager {
        self.task_queue.get_or_insert_with(TaskQueueManager::new)
    }

    /// Lazily initializes [`TaskQueueManager`] and wires direct background repaint wakeup to `ctx`.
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

    /// Creates a new `TroyUiApp` with an explicit motion preset override.
    #[must_use]
    pub fn with_preset(services: UiServices, preset: MotionPreset) -> Self {
        let mut app = Self::new(services);
        app.state.clock.set_preset(preset);
        app
    }

    /// Renders a single frame into `ui`, advancing animations by `dt_sec`,
    /// dispatching UI & keyboard actions, and returning the exact [`RepaintSchedule`].
    pub fn render_ui(&mut self, ui: &mut egui::Ui, dt_sec: f32) -> RepaintSchedule {
        let ctx = ui.ctx().clone();
        let was_countdown = self.state.collector.is_countdown_active();
        let mut schedule = self.state.tick(dt_sec);

        // Enqueue asynchronous transactional deletion if the 10-second Orbital Fuse countdown just hit 0.0.
        if was_countdown
            && !self.state.collector.is_countdown_active()
            && !self.state.collector.delete_cancelled_flash()
            && !self.state.collector.is_empty()
        {
            let items = self.state.collector.staged_paths_with_sizes();
            let mode = self.delete_mode;
            let policy = Arc::clone(&self.services.policy);
            let trash = Arc::clone(&self.services.trash);
            let task_id = self
                .ensure_task_queue_with_ctx(&ctx)
                .enqueue_delete(items, mode, policy, trash);
            self.state.collector.lock_entries_for_task(task_id);
            self.state.clock.motion.set_rolling_bytes(0.0);
            self.task_queue_expanded = true;
            schedule = schedule.merge(RepaintSchedule::Immediate);
        }

        // Apply any completed asynchronous delete batches to the in-memory ScanTree & Collector.
        let completed_deletes = self
            .task_queue
            .as_ref()
            .map(TaskQueueManager::poll_completed_deletes)
            .unwrap_or_default();
        if !completed_deletes.is_empty() {
            for report in completed_deletes {
                self.state.apply_delete_report(&report);
            }
            self.state
                .clock
                .motion
                .set_rolling_bytes(self.state.collector.summary().total_allocated_bytes as f64);
            schedule = schedule.merge(RepaintSchedule::Immediate);
        }

        // Dispatch keyboard shortcuts from egui input state (skip when typing in text fields).
        if !ctx.egui_wants_keyboard_input()
            && self.backup_dialog.is_none()
            && self.network_folder_dialog.is_none()
            && !self.confirm_delete_dialog
            && self.confirm_cancel_all_paused.is_none()
        {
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
                chrome_actions.extend(show_toolbar_with_config(
                    ui,
                    &self.state,
                    &palette,
                    &self.host_config,
                ));
            });

        if in_map {
            egui::Panel::bottom("troy_collector")
                .show_separator_line(false)
                .frame(panel_frame)
                .show(ui, |ui| {
                    collector_actions.extend(show_collector_with_strings(
                        ui,
                        &self.state,
                        &palette,
                        self.host_config.strings.as_ref(),
                    ));
                });

            egui::Panel::right("troy_sidebar")
                .resizable(true)
                .max_size((ui.available_width() * 0.52).max(280.))
                .frame(egui::Frame::NONE.fill(surface).inner_margin(14))
                .default_size(355.0)
                .min_size(280.0)
                .show(ui, |ui| {
                    sidebar_actions.extend(show_sidebar_with_policy_and_strings(
                        ui,
                        &self.state,
                        &palette,
                        Some(self.services.policy.as_ref()),
                        self.host_config.strings.as_ref(),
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
                chrome_actions.extend(show_toast_and_error_with_strings(
                    ui,
                    &self.state,
                    &palette,
                    self.host_config.strings.as_ref(),
                ));

                if in_map {
                    sunburst_actions.extend(self.sunburst.show_with_policy_and_strings(
                        ui,
                        &self.state,
                        &palette,
                        Some(self.services.policy.as_ref()),
                        Some(&mut owner_actions),
                        self.host_config.strings.as_ref(),
                    ));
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
                    overview_actions.extend(overview_with_intro(ui, &self.state, &palette, intro));
                }
            });

        chrome_actions.extend(show_quick_preview_with_strings(
            &ctx,
            &self.state,
            &palette,
            self.host_config.strings.as_ref(),
        ));

        // Backup modal dialog (supports local drives, SMB/UNC, and host saved connections)
        if let Some(mut dialog) = self.backup_dialog.take() {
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
                    let dest_dir = req.destination_dir.clone();
                    if !dest_dir.as_os_str().is_empty() {
                        self.last_backup_dir = Some(dest_dir.clone());
                        if let Some(cb) = &mut self.on_backup_dir_change {
                            cb(Some(&dest_dir));
                        }
                    }
                    let task_id = self.ensure_task_queue_with_ctx(&ctx).enqueue_backup(req);
                    self.state.collector.lock_entries_for_task(task_id);
                    self.state.clock.motion.set_rolling_bytes(0.0);
                    self.task_queue_expanded = true;
                    let msg = self.host_config.strings.toast_backup_queued().into_owned();
                    self.state.set_toast(ToastMessage::info(msg));
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
                BackupDialogOutcome::ConfirmedRemote {
                    request,
                    destination,
                } => {
                    if let Some(cb) = &mut self.on_remote_backup_confirm {
                        cb(request, destination);
                    }
                    self.task_queue_expanded = true;
                    let msg = self.host_config.strings.toast_backup_queued().into_owned();
                    self.state.set_toast(ToastMessage::info(msg));
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
            }
        }

        // Local / Network Folder path modal dialog (with SMB username/password authentication)
        if let Some(mut dialog) = self.network_folder_dialog.take() {
            match show_network_folder_dialog(
                &ctx,
                &mut dialog,
                &palette,
                &mut self.pick_folder,
                self.connect_network_folder.as_ref(),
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

        // Delete confirmation modal dialog
        if self.confirm_delete_dialog {
            if !in_map
                || self.state.collector.is_empty()
                || self.state.collector.is_countdown_active()
            {
                self.confirm_delete_dialog = false;
            } else {
                match show_delete_confirm_dialog_with_strings(
                    &ctx,
                    &self.state,
                    self.delete_mode,
                    &palette,
                    self.host_config.strings.as_ref(),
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

        // Cancel All Tasks confirmation modal dialog (tasks remain paused until user decides)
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
            if active_count == 0 {
                // All tasks already finished or were already cancelled before user responded.
            } else {
                match show_cancel_all_confirm_dialog_with_strings(
                    &ctx,
                    active_count,
                    &palette,
                    self.host_config.strings.as_ref(),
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

        // Bottom-right asynchronous Task Queue progress overlay
        if let Some(ref mgr) = self.task_queue {
            let snap = mgr.snapshot();
            let active_ids: Vec<u64> = snap
                .tasks
                .iter()
                .filter(|t| !t.status.is_terminal())
                .map(|t| t.id)
                .collect();
            self.state.collector.retain_in_flight_tasks(&active_ids);
            if snap.has_any() {
                let mut pos_changed = false;
                task_actions.extend(show_task_queue_overlay_positioned_with_strings(
                    &ctx,
                    &snap,
                    self.state.size_unit,
                    &palette,
                    &mut self.task_queue_pos,
                    &mut pos_changed,
                    self.host_config.strings.as_ref(),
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

        self.last_schedule = schedule;
        schedule
    }

    /// Runs a complete headless frame on `ctx` with `raw_input` and returns both
    /// the [`egui::FullOutput`] and the [`RepaintSchedule`].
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
            if !self.state.collector.is_empty() && !self.state.collector.is_countdown_active() {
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
                if let Some(tree) = &self.state.tree {
                    let path = tree.full_path(self.state.current_root);
                    let label = tree.name(self.state.current_root).to_string();
                    let is_admin = tree.is_admin;
                    if let Some(cb) = &mut self.on_scan_request {
                        cb(path, label, is_admin, false);
                    }
                } else if self.host_config.embedded_mode {
                    if let Some(cb) = &mut self.on_scan_request {
                        cb(PathBuf::new(), String::new(), false, false);
                    }
                }
            }
            ShortcutEffect::NeedsRescanAll => {
                if let Some(tree) = &self.state.tree {
                    let path = tree.full_path(troy_model::NodeId::ROOT);
                    let label = tree.name(troy_model::NodeId::ROOT).to_string();
                    let is_admin = tree.is_admin;
                    if let Some(cb) = &mut self.on_scan_request {
                        cb(path, label, is_admin, false);
                    }
                } else if self.host_config.embedded_mode {
                    if let Some(cb) = &mut self.on_scan_request {
                        cb(PathBuf::new(), String::new(), false, false);
                    }
                }
            }
            ShortcutEffect::None | ShortcutEffect::Handled => {}
        }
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
                SunburstAction::RescanFolder(id) => {
                    if let Some(tree) = &self.state.tree {
                        let path = tree.full_path(id);
                        let label = tree.name(id).to_string();
                        let is_admin = tree.is_admin;
                        if let Some(cb) = &mut self.on_scan_request {
                            cb(path, label, is_admin, false);
                        }
                    }
                }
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
                SidebarAction::RescanFolder(id) => {
                    if let Some(tree) = &self.state.tree {
                        let path = tree.full_path(id);
                        let label = tree.name(id).to_string();
                        let is_admin = tree.is_admin;
                        if let Some(cb) = &mut self.on_scan_request {
                            cb(path, label, is_admin, false);
                        }
                    }
                }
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
        for act in actions {
            match act {
                TaskQueueAction::Pause(id) => mgr.pause_task(id),
                TaskQueueAction::Resume(id) => mgr.resume_task(id),
                TaskQueueAction::Retry(id) => mgr.retry_task(id),
                TaskQueueAction::SkipFile(id) => mgr.skip_failed_file(id),
                TaskQueueAction::Cancel(id) => mgr.cancel_task(id),
                TaskQueueAction::RequestCancelAll => {
                    let paused_ids = mgr.pause_all_active();
                    self.confirm_cancel_all_paused = Some(paused_ids);
                }
                TaskQueueAction::Dismiss(id) => mgr.dismiss_task(id),
                TaskQueueAction::DismissCompleted => mgr.dismiss_completed(),
            }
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

/// Extracts semantic [`ShortcutAction`]s from pressed key events in [`egui::InputState`].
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

/// Maps an [`egui::Key`] to a platform-independent [`troy_state::KeyCode`].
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


