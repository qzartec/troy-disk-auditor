pub mod app;
pub mod backup_ui;
pub mod chrome;
pub mod collector;
pub mod host;
mod map_key;
pub mod overview;
pub mod restore_ui;
pub mod scanning;
mod selection;
pub mod sidebar;
pub mod strings;
pub mod sunburst_view;
pub mod table_view;
pub mod theme;
mod widgets;

pub use app::{
    extract_shortcuts, map_egui_key, OpenLogsDirCallback, RemoteBackupConfirmCallback,
    RestoreRequestCallback, RetryFailedItemsCallback, ScanCancelledCallback, ScanRequestCallback,
    ShutdownChoiceCallback, StopAndShowPartialCallback, SubtreeRescanCallback, TroyUiApp,
    UiServices,
};
pub use backup_ui::{
    format_eta, show_backup_dialog, show_backup_dialog_with_host, show_cancel_all_confirm_dialog,
    show_cancel_all_confirm_dialog_with_strings, show_owner_filter_bar,
    show_owner_filter_bar_with_options, show_owner_filter_bar_with_strings,
    show_task_queue_overlay, show_task_queue_overlay_positioned_with_strings,
    show_task_queue_overlay_with_context, BackupDialogOutcome, BackupDialogState,
    CancelAllConfirmOutcome, OwnerFilterAction, TaskOverlayContext, TaskQueueAction,
};
pub use chrome::{
    release_version, show_failure_history_with_strings, show_notice_banner_with_strings,
    show_quick_preview, show_quick_preview_with_host, show_quick_preview_with_strings,
    show_recovery_banner_with_strings, show_shutdown_confirm_dialog_with_strings,
    show_shutdown_progress_dialog_with_strings, show_toast_and_error,
    show_toast_and_error_with_strings, show_toolbar, show_toolbar_with_config, ChromeAction,
    ShutdownChoice, ShutdownConfirmState, ShutdownMode,
};
pub use collector::{
    show_collector, show_collector_with_options, show_collector_with_strings,
    show_delete_confirm_dialog, show_delete_confirm_dialog_with_options,
    show_delete_confirm_dialog_with_strings, CollectorAction, CollectorOptions,
    DeleteConfirmOutcome,
};
pub use host::{
    mask_path_for_streamer, rich_error_message, DestinationPickerProvider, HostSourceInfo, RemoteBrowseOutcome,
    RemoteDestinationSelection, RemoteDirEntry, SavedDestinationProfile, TroyUiHostConfig,
};
pub use overview::{
    normalize_scan_folder_path, normalize_scan_folder_path_with_strings, overview_with_options,
    show_network_folder_dialog, show_network_folder_dialog_with_options, show_overview,
    NetworkFolderConnectFn, NetworkFolderDialogOutcome, NetworkFolderDialogState,
    NetworkFolderRollbackFn, OverviewAction, OverviewOptions,
};
pub use restore_ui::{
    default_preflight_fn, is_valid_subfolder_name, is_zip_path, show_restore_dialog_with_strings,
    PreflightState, RestoreDialogOutcome, RestoreDialogState, RestorePreflightFn, RestoreStep,
};
pub use scanning::{show_scanning, show_scanning_with_config, ScanningAction};
pub use sidebar::{show_sidebar, SidebarAction};
pub use strings::{DefaultEnglishStrings, LocalizedStrings, TroyStrings, UiLanguage};
pub use sunburst_view::{SunburstAction, SunburstRenderer};
pub use table_view::{MapViewMode, TableRow, TableSortColumn, TableViewState};
pub use theme::{
    apply_theme, gauge_color, paint_ambient_glow, paint_card_frame, resolve_palette, scale_alpha,
    theme_hash, to_color32,
};

#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-ui"
}
