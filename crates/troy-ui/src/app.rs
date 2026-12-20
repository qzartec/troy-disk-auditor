//! Root `TroyUiApp`, injectable `UiServices`, keyboard shortcut bridge,
//! and strict Zero-Waste `RepaintSchedule` enforcement.

use std::path::PathBuf;

use egui::{Context, InputState, Key};
use troy_model::{MotionPreset, ThemeMode};
use troy_platform::{
    DeleteMode, DeletionService, FileManagerBridge, MotionPreferencesProvider, PreviewProvider,
    SystemPathsPolicy, TrashProvider, VolumeMonitor,
};
use troy_state::{
    map_shortcut, AppState, KeyCode, Modifiers, RepaintSchedule, ShortcutAction, ShortcutEffect,
    ToastMessage,
};

use crate::chrome::{show_quick_preview, show_toast_and_error, show_toolbar, ChromeAction};
use crate::collector::{show_collector, CollectorAction};
use crate::overview::{overview_with_intro, OverviewAction};
use crate::scanning::{show_scanning, ScanningAction};
use crate::sidebar::{show_sidebar_with_policy, SidebarAction};
use crate::sunburst_view::{SunburstAction, SunburstRenderer};
use crate::theme::{apply_theme, resolve_palette};

/// Injectable platform services powering [`TroyUiApp`] (100% mockable in tests).
pub struct UiServices {
    pub policy: Box<dyn SystemPathsPolicy>,
    pub deletion: DeletionService,
    pub trash: Box<dyn TrashProvider>,
    pub volumes: Box<dyn VolumeMonitor>,
    pub file_manager: Box<dyn FileManagerBridge>,
    pub preview: Box<dyn PreviewProvider>,
    pub motion_prefs: Box<dyn MotionPreferencesProvider>,
}

/// Callback hook allowing host apps (`troy-app`) to start real scans on demand.
pub type ScanRequestCallback = Box<dyn FnMut(PathBuf, String, bool, bool)>;

/// Top-level Luminous Precision UI application wrapping [`AppState`],
/// [`UiServices`], and the cached [`SunburstRenderer`].
pub struct TroyUiApp {
    pub state: AppState,
    pub services: UiServices,
    pub sunburst: SunburstRenderer,
    pub last_schedule: RepaintSchedule,
    pub delete_mode: DeleteMode,
    pub system_dark: bool,
    pub on_scan_request: Option<ScanRequestCallback>,
    pub pick_folder: Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    pub on_theme_change: Option<Box<dyn FnMut(ThemeMode)>>,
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
            last_schedule: RepaintSchedule::None,
            delete_mode: DeleteMode::Permanent,
            system_dark: true,
            on_scan_request: None,
            pick_folder: None,
            on_theme_change: None,
            overview_progress: 0.0,
        }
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

        // Execute deletion if the 5-second Orbital Fuse countdown just hit 0.0.
        if was_countdown
            && !self.state.collector.is_countdown_active()
            && !self.state.collector.delete_cancelled_flash()
            && !self.state.collector.is_empty()
        {
            self.state.execute_staged_deletion(
                self.delete_mode,
                self.services.policy.as_ref(),
                self.services.trash.as_ref(),
                &self.services.deletion,
            );
            self.state
                .clock
                .motion
                .set_rolling_bytes(self.state.collector.summary().total_allocated_bytes as f64);
        }

        // Dispatch keyboard shortcuts from egui input state.
        let shortcuts = ctx.input(extract_shortcuts);
        for action in shortcuts {
            if self.state.collector.is_countdown_active() && action != ShortcutAction::CancelAction
            {
                continue;
            }
            self.handle_shortcut(action);
        }

        if let Some(theme) = ctx.system_theme() {
            self.system_dark = theme == egui::Theme::Dark;
        }
        let is_admin = self.state.tree.as_ref().is_some_and(|t| t.is_admin);
        let palette = resolve_palette(self.state.theme_mode, is_admin, self.system_dark);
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
        let mut overview_actions = Vec::new();
        let mut scanning_actions = Vec::new();
        let mut sunburst_actions = Vec::new();
        let mut sidebar_actions = Vec::new();
        let mut collector_actions = Vec::new();

        egui::Panel::top("troy_toolbar")
            .show_separator_line(false)
            .frame(panel_frame)
            .show(ui, |ui| {
                chrome_actions.extend(show_toolbar(ui, &self.state, &palette));
            });

        if in_map {
            egui::Panel::bottom("troy_collector")
                .show_separator_line(false)
                .frame(panel_frame)
                .show(ui, |ui| {
                    collector_actions.extend(show_collector(ui, &self.state, &palette));
                });

            egui::Panel::right("troy_sidebar")
                .resizable(true)
                .max_size((ui.available_width() * 0.52).max(280.))
                .frame(egui::Frame::NONE.fill(surface).inner_margin(14))
                .default_size(355.0)
                .min_size(280.0)
                .show(ui, |ui| {
                    sidebar_actions.extend(show_sidebar_with_policy(
                        ui,
                        &self.state,
                        &palette,
                        Some(self.services.policy.as_ref()),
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
                chrome_actions.extend(show_toast_and_error(ui, &self.state, &palette));

                if in_map {
                    sunburst_actions.extend(self.sunburst.show_with_policy(
                        ui,
                        &self.state,
                        &palette,
                        Some(self.services.policy.as_ref()),
                    ));
                } else if !self.state.active_scans.is_empty() {
                    scanning_actions.extend(show_scanning(ui, &self.state, &palette));
                } else {
                    overview_actions.extend(overview_with_intro(ui, &self.state, &palette, intro));
                }
            });

        chrome_actions.extend(show_quick_preview(&ctx, &self.state, &palette));

        if !(chrome_actions.is_empty()
            && overview_actions.is_empty()
            && scanning_actions.is_empty()
            && sunburst_actions.is_empty()
            && sidebar_actions.is_empty()
            && collector_actions.is_empty())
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
        self.apply_overview_actions(overview_actions);
        self.apply_scanning_actions(scanning_actions);
        self.apply_sunburst_actions(sunburst_actions);
        self.apply_sidebar_actions(sidebar_actions);
        self.apply_collector_actions(collector_actions);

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
                }
            }
            ShortcutEffect::None | ShortcutEffect::Handled => {}
        }
    }

    fn apply_chrome_actions(&mut self, actions: Vec<ChromeAction>) {
        for act in actions {
            match act {
                ChromeAction::ReturnToOverview => self.state.return_to_overview(),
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
                        self.state
                            .set_toast(ToastMessage::info("Drop a folder here to scan it"));
                    }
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
            let ScanningAction::Cancel(id) = act;
            self.state.cancel_scan(id);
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
                    self.state.collector.clear();
                    self.state.clock.motion.set_rolling_bytes(0.0);
                }
                CollectorAction::StartDelete => {
                    self.state.collector.start_delete_countdown();
                }
                CollectorAction::CancelDelete => {
                    if self.state.collector.cancel_delete() {
                        self.state
                            .set_toast(ToastMessage::info("Deletion cancelled"));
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


