//! Luminous Precision UI renderer built on `egui` / `eframe` (renderer-agnostic by default).

pub mod app;
pub mod backup_ui;
pub mod chrome;
pub mod collector;
pub mod host;
mod map_key;
pub mod overview;
pub mod scanning;
mod selection;
pub mod sidebar;
pub mod strings;
pub mod sunburst_view;
pub mod theme;
mod widgets;

pub use app::{
    extract_shortcuts, map_egui_key, RemoteBackupConfirmCallback, ScanRequestCallback,
    StopAndShowPartialCallback, TroyUiApp, UiServices,
};
pub use backup_ui::{
    format_eta, show_backup_dialog, show_backup_dialog_with_host, show_cancel_all_confirm_dialog,
    show_cancel_all_confirm_dialog_with_strings, show_owner_filter_bar,
    show_owner_filter_bar_with_strings, show_task_queue_overlay,
    show_task_queue_overlay_positioned_with_strings, BackupDialogOutcome, BackupDialogState,
    CancelAllConfirmOutcome, OwnerFilterAction, TaskQueueAction,
};
pub use chrome::{
    show_quick_preview, show_quick_preview_with_strings, show_toast_and_error,
    show_toast_and_error_with_strings, show_toolbar, show_toolbar_with_config, ChromeAction,
};
pub use collector::{
    show_collector, show_collector_with_strings, show_delete_confirm_dialog,
    show_delete_confirm_dialog_with_strings, CollectorAction, DeleteConfirmOutcome,
};
pub use host::{
    mask_path_for_streamer, DestinationPickerProvider, HostSourceInfo, RemoteBrowseOutcome,
    RemoteDestinationSelection, RemoteDirEntry, SavedDestinationProfile, TroyUiHostConfig,
};
pub use overview::{
    normalize_scan_folder_path, show_network_folder_dialog, show_overview, NetworkFolderConnectFn,
    NetworkFolderDialogOutcome, NetworkFolderDialogState, OverviewAction,
};
pub use scanning::{show_scanning, show_scanning_with_config, ScanningAction};
pub use sidebar::{show_sidebar, SidebarAction};
pub use strings::{DefaultEnglishStrings, TroyStrings};
pub use sunburst_view::{SunburstAction, SunburstRenderer};
pub use theme::{
    apply_theme, gauge_color, paint_ambient_glow, paint_card_frame, resolve_palette, scale_alpha,
    theme_hash, to_color32,
};

/// Returns the crate identifier for workspace bootstrap checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-ui"
}
