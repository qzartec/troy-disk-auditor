use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Align, Align2, Color32, Context, CornerRadius, Layout, RichText, ScrollArea, Stroke, Vec2, Window};
use troy_model::{format_size, SizeUnit, ThemePalette};
use troy_platform::{
    RestoreConflictPolicy, RestorePreflightReport, RestoreRequest, RestoreSource,
};

use crate::host::{mask_path_for_streamer, rich_error_message};
use crate::strings::TroyStrings;
use crate::theme::to_color32;

const MAX_LISTED_CONFLICTS: usize = 12;
const MAX_LISTED_THREATS: usize = 8;
const MAX_SUBFOLDER_NAME_CHARS: usize = 200;

pub type RestorePreflightFn =
    Arc<dyn Fn(&RestoreRequest) -> Result<RestorePreflightReport, String> + Send + Sync>;

#[must_use]
pub fn default_preflight_fn() -> RestorePreflightFn {
    Arc::new(|req| {
        troy_platform::preflight_restore(req).map_err(|err| rich_error_message(&err))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RestoreStep {
    #[default]
    Configure,
    Review,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RestoreDialogOutcome {
    KeepOpen,
    Cancelled,
    Confirmed(Box<RestoreRequest>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PreflightState {
    Idle,
    Running,
    Ready(Box<RestorePreflightReport>),
    Failed(String),
}

#[derive(Debug)]
struct PreflightSlot {
    generation: u64,
    result: Option<Result<RestorePreflightReport, String>>,
}

pub struct RestoreDialogState {
    pub source_path: String,
    pub destination_dir: String,
    pub conflict_policy: RestoreConflictPolicy,
    pub subfolder_name: String,
    pub verify_checksums: bool,
    pub read_back_verify: bool,
    pub restore_metadata: bool,
    pub overwrite_acknowledged: bool,
    pub step: RestoreStep,
    pub error: Option<String>,
    preflight: PreflightState,
    preflight_fn: RestorePreflightFn,
    slot: Arc<Mutex<PreflightSlot>>,
    generation: u64,
}

impl std::fmt::Debug for RestoreDialogState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestoreDialogState")
            .field("source_path", &self.source_path)
            .field("destination_dir", &self.destination_dir)
            .field("conflict_policy", &self.conflict_policy)
            .field("step", &self.step)
            .field("preflight", &self.preflight)
            .finish_non_exhaustive()
    }
}

impl Default for RestoreDialogState {
    fn default() -> Self {
        Self::new()
    }
}

impl RestoreDialogState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            source_path: String::new(),
            destination_dir: String::new(),
            conflict_policy: RestoreConflictPolicy::SkipExisting,
            subfolder_name: "Restored".to_string(),
            verify_checksums: true,
            read_back_verify: false,
            restore_metadata: true,
            overwrite_acknowledged: false,
            step: RestoreStep::Configure,
            error: None,
            preflight: PreflightState::Idle,
            preflight_fn: default_preflight_fn(),
            slot: Arc::new(Mutex::new(PreflightSlot {
                generation: 0,
                result: None,
            })),
            generation: 0,
        }
    }

    #[must_use]
    pub fn with_source(source: &RestoreSource) -> Self {
        let mut state = Self::new();
        state.set_source(source);
        state
    }

    pub fn set_source(&mut self, source: &RestoreSource) {
        let path = match source {
            RestoreSource::ZipArchive(p) | RestoreSource::CopyDirectory(p) => p,
        };
        self.source_path = path.to_string_lossy().into_owned();
        self.refresh_default_subfolder();
    }

    pub fn set_preflight_fn(&mut self, preflight_fn: RestorePreflightFn) {
        self.preflight_fn = preflight_fn;
    }

    fn refresh_default_subfolder(&mut self) {
        let path = Path::new(self.source_path.trim());
        let stem = if is_zip_path(path) {
            path.file_stem()
        } else {
            path.file_name()
        };
        if let Some(name) = stem.map(|s| s.to_string_lossy().into_owned()) {
            let candidate = format!("{name}_restored");
            if is_valid_subfolder_name(&candidate) {
                self.subfolder_name = candidate;
            }
        }
    }

    #[must_use]
    pub fn source(&self) -> Option<RestoreSource> {
        let trimmed = self.source_path.trim();
        if trimmed.is_empty() {
            return None;
        }
        let path = PathBuf::from(trimmed);
        Some(if is_zip_path(&path) {
            RestoreSource::ZipArchive(path)
        } else {
            RestoreSource::CopyDirectory(path)
        })
    }

    #[must_use]
    pub fn build_request(&self) -> Option<RestoreRequest> {
        let source = self.source()?;
        let dest = self.destination_dir.trim();
        if dest.is_empty() {
            return None;
        }
        let mut req = RestoreRequest::new(source, PathBuf::from(dest));
        req.conflict_policy = self.conflict_policy;
        req.subfolder_name = (self.conflict_policy == RestoreConflictPolicy::RestoreToNewSubfolder)
            .then(|| self.subfolder_name.trim().to_string());
        req.verify_checksums = self.verify_checksums;
        req.read_back_verify = self.read_back_verify;
        req.restore_metadata = self.restore_metadata;
        Some(req)
    }

    #[must_use]
    pub fn configure_error(&self, strings: &dyn TroyStrings) -> Option<String> {
        if self.source().is_none() {
            return Some(strings.restore_source_missing().into_owned());
        }
        if self.destination_dir.trim().is_empty() {
            return Some(strings.restore_dest_missing().into_owned());
        }
        if self.conflict_policy == RestoreConflictPolicy::RestoreToNewSubfolder
            && !is_valid_subfolder_name(self.subfolder_name.trim())
        {
            return Some(strings.restore_subfolder_invalid().into_owned());
        }
        None
    }

    pub fn start_preflight(&mut self, strings: &dyn TroyStrings) -> bool {
        if let Some(msg) = self.configure_error(strings) {
            self.error = Some(msg);
            return false;
        }
        let Some(req) = self.build_request() else {
            return false;
        };
        self.error = None;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        if let Ok(mut slot) = self.slot.lock() {
            slot.generation = generation;
            slot.result = None;
        }
        let slot = Arc::clone(&self.slot);
        let runner = Arc::clone(&self.preflight_fn);
        let spawned = std::thread::Builder::new()
            .name("troy-restore-preflight".to_string())
            .spawn(move || {
                let result = runner(&req);
                if let Ok(mut guard) = slot.lock() {
                    if guard.generation == generation {
                        guard.result = Some(result);
                    }
                }
            });
        match spawned {
            Ok(_) => {
                self.preflight = PreflightState::Running;
                self.step = RestoreStep::Review;
                true
            }
            Err(err) => {
                self.preflight = PreflightState::Failed(strings.restore_preflight_failed(&err.to_string()));
                self.step = RestoreStep::Review;
                true
            }
        }
    }

    pub fn poll_preflight(&mut self, strings: &dyn TroyStrings) -> bool {
        if self.preflight != PreflightState::Running {
            return false;
        }
        let taken = match self.slot.lock() {
            Ok(mut slot) if slot.generation == self.generation => slot.result.take(),
            Ok(_) => None,
            Err(poisoned) => {
                let mut slot = poisoned.into_inner();
                slot.result.take()
            }
        };
        match taken {
            Some(Ok(report)) => {
                self.preflight = PreflightState::Ready(Box::new(report));
                true
            }
            Some(Err(err)) => {
                self.preflight = PreflightState::Failed(strings.restore_preflight_failed(&err));
                true
            }
            None => false,
        }
    }

    pub fn back_to_configure(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.step = RestoreStep::Configure;
        self.preflight = PreflightState::Idle;
        self.overwrite_acknowledged = false;
    }

    #[must_use]
    pub fn preflight_state(&self) -> &PreflightState {
        &self.preflight
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        self.preflight == PreflightState::Running
    }

    #[must_use]
    pub fn report(&self) -> Option<&RestorePreflightReport> {
        match &self.preflight {
            PreflightState::Ready(report) => Some(report),
            _ => None,
        }
    }

    #[must_use]
    pub fn can_restore(&self) -> bool {
        let Some(report) = self.report() else {
            return false;
        };
        if !report.is_safe() {
            return false;
        }
        if let Some(avail) = report.available_space_bytes {
            if avail < report.total_uncompressed_bytes {
                return false;
            }
        }
        self.conflict_policy != RestoreConflictPolicy::TransactionalOverwrite
            || self.overwrite_acknowledged
    }
}

#[must_use]
pub fn is_zip_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

#[must_use]
pub fn is_valid_subfolder_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.chars().count() <= MAX_SUBFOLDER_NAME_CHARS
        && name != "."
        && name != ".."
        && !name.ends_with('.')
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

fn masked(raw: &str, streamer_mode: bool, strings: &dyn TroyStrings) -> String {
    if streamer_mode {
        mask_path_for_streamer(raw, strings.streamer_hidden_label().as_ref())
    } else {
        raw.to_string()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_restore_dialog_with_strings(
    ctx: &Context,
    dialog: &mut RestoreDialogState,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    strings: &dyn TroyStrings,
    size_unit: SizeUnit,
    streamer_mode: bool,
) -> RestoreDialogOutcome {
    if dialog.poll_preflight(strings) || dialog.is_running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(66));
    }
    let escape = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    if escape {
        if dialog.step == RestoreStep::Review {
            dialog.back_to_configure();
        } else {
            return RestoreDialogOutcome::Cancelled;
        }
    }

    let mut outcome = RestoreDialogOutcome::KeepOpen;
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let critical = to_color32(palette.critical);
    let warning = to_color32(palette.warning);
    let accent = to_color32(palette.accent_primary);

    let vp = ctx.input(|i| i.viewport_rect());
    let max_w = 560.0_f32.min((vp.width() - 24.0).max(300.0));
    let max_h = (vp.height() - 24.0).max(220.0);

    Window::new(strings.restore_dialog_title().as_ref())
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_size([max_w, 360.0_f32.min(max_h)])
        .max_width(max_w)
        .max_height(max_h)
        .frame(
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            let step_label = match dialog.step {
                RestoreStep::Configure => strings.restore_step_configure(),
                RestoreStep::Review => strings.restore_step_review(),
            };
            ui.label(RichText::new(step_label.as_ref()).small().color(muted));
            ui.add_space(8.0);
            let body_h = (max_h - 120.0).max(80.0);
            ScrollArea::vertical()
                .id_salt("restore_dialog_body")
                .max_height(body_h)
                .auto_shrink([false, true])
                .show(ui, |ui| match dialog.step {
                    RestoreStep::Configure => {
                        show_configure_step(ui, dialog, pick_folder, strings, streamer_mode, warning);
                    }
                    RestoreStep::Review => {
                        show_review_step(
                            ui, dialog, strings, size_unit, streamer_mode, primary, muted, critical, warning,
                        );
                    }
                });
            if let Some(err) = &dialog.error {
                ui.add_space(6.0);
                ui.label(RichText::new(err).small().color(critical));
            }
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(strings.cancel_button().as_ref()).min_size(Vec2::new(88.0, 32.0)))
                    .clicked()
                {
                    outcome = RestoreDialogOutcome::Cancelled;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| match dialog.step {
                    RestoreStep::Configure => {
                        let btn = egui::Button::new(
                            RichText::new(strings.continue_button().as_ref())
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(accent)
                        .min_size(Vec2::new(112.0, 32.0));
                        if ui.add(btn).clicked() {
                            dialog.start_preflight(strings);
                        }
                    }
                    RestoreStep::Review => {
                        let enabled = dialog.can_restore();
                        let btn = egui::Button::new(
                            RichText::new(strings.restore_start_button().as_ref())
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(accent)
                        .min_size(Vec2::new(112.0, 32.0));
                        if ui.add_enabled(enabled, btn).clicked() {
                            if let Some(req) = dialog.build_request() {
                                outcome = RestoreDialogOutcome::Confirmed(Box::new(req));
                            }
                        }
                        if ui
                            .add(
                                egui::Button::new(strings.back_step_button().as_ref())
                                    .min_size(Vec2::new(88.0, 32.0)),
                            )
                            .clicked()
                        {
                            dialog.back_to_configure();
                        }
                    }
                });
            });
        });
    outcome
}

fn show_configure_step(
    ui: &mut egui::Ui,
    dialog: &mut RestoreDialogState,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    strings: &dyn TroyStrings,
    streamer_mode: bool,
    warning: Color32,
) {
    ui.label(strings.restore_source_label().as_ref());
    let mut source_changed = false;
    ui.horizontal(|ui| {
        let edit = egui::TextEdit::singleline(&mut dialog.source_path)
            .hint_text(strings.restore_source_hint().as_ref())
            .password(streamer_mode)
            .desired_width((ui.available_width() - 96.0).max(120.0));
        source_changed |= ui.add(edit).changed();
        if ui.button(strings.browse_button().as_ref()).clicked() {
            if let Some(picked) = pick_folder.as_mut().and_then(|pick| pick()) {
                dialog.source_path = picked.to_string_lossy().into_owned();
                source_changed = true;
            }
        }
    });
    if source_changed {
        dialog.refresh_default_subfolder();
    }
    ui.add_space(8.0);
    ui.label(strings.restore_dest_label().as_ref());
    ui.horizontal(|ui| {
        let edit = egui::TextEdit::singleline(&mut dialog.destination_dir)
            .hint_text(strings.dest_folder_hint().as_ref())
            .password(streamer_mode)
            .desired_width((ui.available_width() - 96.0).max(120.0));
        ui.add(edit);
        if ui.button(strings.browse_button().as_ref()).clicked() {
            if let Some(picked) = pick_folder.as_mut().and_then(|pick| pick()) {
                dialog.destination_dir = picked.to_string_lossy().into_owned();
            }
        }
    });
    ui.add_space(10.0);
    ui.label(strings.restore_policy_label().as_ref());
    let policies = [
        (
            RestoreConflictPolicy::SkipExisting,
            strings.restore_policy_skip_existing(),
        ),
        (
            RestoreConflictPolicy::RestoreToNewSubfolder,
            strings.restore_policy_new_subfolder(),
        ),
        (
            RestoreConflictPolicy::KeepBothRenamed,
            strings.restore_policy_keep_both(),
        ),
        (
            RestoreConflictPolicy::TransactionalOverwrite,
            strings.restore_policy_overwrite(),
        ),
    ];
    for (policy, label) in policies {
        if ui
            .radio_value(&mut dialog.conflict_policy, policy, label.as_ref())
            .changed()
        {
            dialog.overwrite_acknowledged = false;
        }
    }
    if dialog.conflict_policy == RestoreConflictPolicy::RestoreToNewSubfolder {
        ui.horizontal(|ui| {
            ui.label(strings.restore_subfolder_label().as_ref());
            ui.add(egui::TextEdit::singleline(&mut dialog.subfolder_name).desired_width(220.0));
        });
    }
    if dialog.conflict_policy == RestoreConflictPolicy::TransactionalOverwrite {
        ui.label(
            RichText::new(strings.restore_overwrite_warning().as_ref())
                .small()
                .color(warning),
        );
    }
    ui.add_space(8.0);
    ui.checkbox(&mut dialog.verify_checksums, strings.restore_verify_checksums().as_ref());
    ui.checkbox(&mut dialog.read_back_verify, strings.restore_read_back_verify().as_ref());
    ui.checkbox(&mut dialog.restore_metadata, strings.restore_metadata_option().as_ref());
}

#[allow(clippy::too_many_arguments)]
fn show_review_step(
    ui: &mut egui::Ui,
    dialog: &mut RestoreDialogState,
    strings: &dyn TroyStrings,
    size_unit: SizeUnit,
    streamer_mode: bool,
    primary: Color32,
    muted: Color32,
    critical: Color32,
    warning: Color32,
) {
    match dialog.preflight_state().clone() {
        PreflightState::Idle => {}
        PreflightState::Running => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(strings.restore_preflight_running().as_ref());
            });
        }
        PreflightState::Failed(err) => {
            ui.label(RichText::new(err).color(critical));
        }
        PreflightState::Ready(report) => {
            let dest = masked(&report.effective_destination.to_string_lossy(), streamer_mode, strings);
            ui.label(RichText::new(strings.restore_report_destination(&dest)).strong().color(primary));
            ui.label(strings.restore_report_summary(
                report.file_count,
                report.dir_count,
                report.symlink_count,
                &format_size(report.total_uncompressed_bytes, size_unit),
            ));
            match report.available_space_bytes {
                Some(avail) => {
                    let color = if avail < report.total_uncompressed_bytes { critical } else { muted };
                    ui.label(
                        RichText::new(strings.restore_report_space(&format_size(avail, size_unit)))
                            .color(color),
                    );
                }
                None => {
                    ui.label(RichText::new(strings.restore_report_space_unknown().as_ref()).color(muted));
                }
            }
            if report.checksums_verified {
                ui.label(RichText::new(strings.restore_report_verified().as_ref()).small().color(muted));
            } else {
                ui.label(RichText::new(strings.restore_report_unverified().as_ref()).small().color(warning));
            }
            ui.add_space(8.0);
            if !report.threats.is_empty() {
                ui.label(
                    RichText::new(strings.restore_threats_header(report.threats.len()))
                        .strong()
                        .color(critical),
                );
                for threat in report.threats.iter().take(MAX_LISTED_THREATS) {
                    let entry = masked(&threat.entry_path, streamer_mode, strings);
                    ui.label(
                        RichText::new(format!("{:?} — {entry}", threat.kind))
                            .small()
                            .color(critical),
                    );
                }
                if report.threats.len() > MAX_LISTED_THREATS {
                    ui.label(
                        RichText::new(strings.restore_conflicts_more(report.threats.len() - MAX_LISTED_THREATS))
                            .small()
                            .color(muted),
                    );
                }
                ui.add_space(6.0);
            }
            if report.conflicting_files.is_empty() {
                ui.label(RichText::new(strings.restore_no_conflicts().as_ref()).small().color(muted));
            } else {
                ui.label(
                    RichText::new(strings.restore_conflicts_header(report.conflicting_files.len()))
                        .strong()
                        .color(warning),
                );
                for path in report.conflicting_files.iter().take(MAX_LISTED_CONFLICTS) {
                    let shown = masked(&path.to_string_lossy(), streamer_mode, strings);
                    ui.label(RichText::new(shown).small().monospace().color(muted));
                }
                if report.conflicting_files.len() > MAX_LISTED_CONFLICTS {
                    ui.label(
                        RichText::new(
                            strings.restore_conflicts_more(report.conflicting_files.len() - MAX_LISTED_CONFLICTS),
                        )
                        .small()
                        .color(muted),
                    );
                }
            }
            if dialog.conflict_policy == RestoreConflictPolicy::TransactionalOverwrite {
                ui.add_space(8.0);
                ui.label(RichText::new(strings.restore_overwrite_warning().as_ref()).small().color(warning));
                ui.checkbox(&mut dialog.overwrite_acknowledged, strings.restore_overwrite_ack().as_ref());
            }
        }
    }
}


