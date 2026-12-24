//! Pluggable UI localization contract (`TroyStrings`) with a zero-allocation
//! default English implementation for standalone `troy-app`.
//!
//! External host applications can supply a localized implementation
//! covering all 6 languages (`ru`, `en`, `de`, `es`, `fr`, `zh`) without forking `troy-ui`.

use std::borrow::Cow;

use troy_model::{FileCategory, MotionPreset, SizeUnit, ThemeMode};
use troy_platform::ZipCompressionLevel;

/// Complete localization provider covering every user-facing string, tooltip,
/// dialog title, button, status, and table header in `troy-ui`.
pub trait TroyStrings: Send + Sync {
    // ── Toolbar & Chrome ───────────────────────────────────────────────────
    fn app_brand(&self) -> Cow<'static, str> {
        Cow::Borrowed("QZARTEC")
    }
    fn app_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Troy Disk Auditor")
    }
    fn overview_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("‹ Overview")
    }
    fn overview_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Overview")
    }
    fn back_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Back")
    }
    fn go_up_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Go up one level")
    }
    fn up_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Up")
    }
    fn up_parent_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Go up one directory level")
    }
    fn root_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Root")
    }
    fn root_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Jump to source root")
    }
    fn rescan_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Rescan")
    }
    fn admin_badge(&self) -> Cow<'static, str> {
        Cow::Borrowed("Admin")
    }
    fn partial_badge(&self) -> Cow<'static, str> {
        Cow::Borrowed("Partial")
    }
    fn partial_badge_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Showing partial results collected before stopping")
    }
    fn node_cap_badge(&self) -> Cow<'static, str> {
        Cow::Borrowed("Tail folded")
    }
    fn node_cap_badge_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Soft node cap reached; trailing small files are folded with exact byte totals")
    }
    fn theme_label(&self, mode: ThemeMode) -> Cow<'static, str> {
        match mode {
            ThemeMode::System => Cow::Borrowed("System"),
            ThemeMode::Dark => Cow::Borrowed("Dark"),
            ThemeMode::Light => Cow::Borrowed("Light"),
        }
    }
    fn theme_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Change color theme")
    }
    fn size_unit_label(&self, unit: SizeUnit) -> Cow<'static, str> {
        match unit {
            SizeUnit::Si => Cow::Borrowed("SI"),
            SizeUnit::Iec => Cow::Borrowed("IEC"),
        }
    }
    fn size_unit_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Switch between decimal and binary sizes")
    }
    fn motion_label(&self, preset: MotionPreset) -> Cow<'static, str> {
        match preset {
            MotionPreset::FullMotion => Cow::Borrowed("Full"),
            MotionPreset::Eco => Cow::Borrowed("Eco"),
            MotionPreset::Reduced => Cow::Borrowed("Reduced"),
        }
    }
    fn motion_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Motion preset")
    }
    fn error_banner(&self, err: &str) -> String {
        format!("Error: {err}")
    }
    fn dismiss_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Dismiss")
    }
    fn embedded_idle_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("Select a folder or click Rescan to analyze disk usage.")
    }
    fn streamer_hidden_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("[hidden]")
    }

    // ── Quick Preview ──────────────────────────────────────────────────────
    fn quick_preview_title(&self, title: &str) -> String {
        format!("Quick Preview — {title}")
    }
    fn quick_preview_image_info(&self, format: &str, width: u32, height: u32) -> String {
        format!("Image: {format} • {width} × {height} px")
    }
    fn quick_preview_metadata_only(&self) -> Cow<'static, str> {
        Cow::Borrowed("Binary / folder metadata only (no inline preview)")
    }
    fn reveal_in_file_manager(&self) -> Cow<'static, str> {
        Cow::Borrowed("Reveal in File Manager")
    }
    fn close_esc(&self) -> Cow<'static, str> {
        Cow::Borrowed("Close (Esc)")
    }

    // ── Scanning Screen ────────────────────────────────────────────────────
    fn scanning_status_queued_hdd(&self) -> Cow<'static, str> {
        Cow::Borrowed("Queued (HDD)")
    }
    fn scanning_status_admin(&self) -> Cow<'static, str> {
        Cow::Borrowed("Scanning as administrator")
    }
    fn scanning_status_active(&self) -> Cow<'static, str> {
        Cow::Borrowed("Scanning")
    }
    fn cancel_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cancel")
    }
    fn stop_and_show_collected(&self) -> Cow<'static, str> {
        Cow::Borrowed("Stop & Show")
    }
    fn stop_and_show_collected_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Stop scanning now and inspect all items already gathered")
    }
    fn stat_space_analyzed(&self) -> Cow<'static, str> {
        Cow::Borrowed("Space analyzed")
    }
    fn stat_files_scanned(&self) -> Cow<'static, str> {
        Cow::Borrowed("Files scanned")
    }
    fn stat_scan_speed(&self) -> Cow<'static, str> {
        Cow::Borrowed("Scan speed")
    }

    // ── Sidebar & Map Key ──────────────────────────────────────────────────
    fn folder_fallback(&self) -> Cow<'static, str> {
        Cow::Borrowed("Folder")
    }
    fn collapse_smaller(&self) -> Cow<'static, str> {
        Cow::Borrowed("Collapse")
    }
    fn empty_folder(&self) -> Cow<'static, str> {
        Cow::Borrowed("Empty folder (0 B)")
    }
    fn smaller_items_count(&self, count: usize) -> String {
        format!("Smaller items ({count})")
    }
    fn marker_folder(&self) -> Cow<'static, str> {
        Cow::Borrowed("Folder")
    }
    fn marker_hard_link(&self) -> Cow<'static, str> {
        Cow::Borrowed("Hard link")
    }
    fn marker_additional_hard_link(&self) -> Cow<'static, str> {
        Cow::Borrowed("Additional hard link")
    }
    fn marker_symlink(&self) -> Cow<'static, str> {
        Cow::Borrowed("Symbolic link")
    }
    fn marker_restricted(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restricted")
    }
    fn marker_hidden_space(&self) -> Cow<'static, str> {
        Cow::Borrowed("Hidden space")
    }
    fn marker_smaller_items(&self) -> Cow<'static, str> {
        Cow::Borrowed("Smaller items")
    }
    fn file_category_label(&self, category: FileCategory) -> Cow<'static, str> {
        match category {
            FileCategory::Archive => Cow::Borrowed("Archive / ISO"),
            _ => Cow::Borrowed(category.label()),
        }
    }
    fn legend_folders(&self) -> Cow<'static, str> {
        Cow::Borrowed("Folders")
    }
    fn legend_files(&self) -> Cow<'static, str> {
        Cow::Borrowed("Files")
    }
    fn legend_by_branch(&self) -> Cow<'static, str> {
        Cow::Borrowed("By branch")
    }
    fn legend_by_extension(&self) -> Cow<'static, str> {
        Cow::Borrowed("By extension")
    }
    fn tooltip_busy_in_task(&self) -> Cow<'static, str> {
        Cow::Borrowed("Busy in active task")
    }
    fn tooltip_included_with_parent(&self) -> Cow<'static, str> {
        Cow::Borrowed("Included with a marked parent")
    }
    fn tooltip_remove_from_collector(&self) -> Cow<'static, str> {
        Cow::Borrowed("Remove from Collector")
    }
    fn tooltip_protected_path(&self) -> Cow<'static, str> {
        Cow::Borrowed("Protected path")
    }
    fn tooltip_cannot_add_collector(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cannot add to Collector")
    }
    fn tooltip_mark_for_deletion(&self) -> Cow<'static, str> {
        Cow::Borrowed("Mark for deletion")
    }
    fn ctx_add_to_collector(&self) -> Cow<'static, str> {
        Cow::Borrowed("Add to Collector")
    }
    fn volume_total_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Total")
    }
    fn volume_free_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Free")
    }
    fn volume_used_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Used")
    }
    fn open_folder(&self) -> Cow<'static, str> {
        Cow::Borrowed("Open folder")
    }
    fn select_action(&self) -> Cow<'static, str> {
        Cow::Borrowed("Select")
    }
    fn quick_preview_action(&self) -> Cow<'static, str> {
        Cow::Borrowed("Quick Preview")
    }
    fn rescan_folder_action(&self) -> Cow<'static, str> {
        Cow::Borrowed("Rescan Folder")
    }
    fn reset_zoom_action(&self) -> Cow<'static, str> {
        Cow::Borrowed("Reset Zoom")
    }

    // ── Collector & Delete Confirmation ────────────────────────────────────
    fn collector_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Collector")
    }
    fn collector_empty_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "Mark for deletion  ·  Ctrl + click to toggle  ·  Shift + click for range  ·  Drag to select",
        )
    }
    fn item_count_summary(&self, count: usize, formatted_size: &str) -> String {
        let word = if count == 1 { "item" } else { "items" };
        format!("{count} {word}  ·  {formatted_size}")
    }
    fn delete_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Delete")
    }
    fn backup_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Backup")
    }
    fn backup_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Copy or archive selected items to another folder")
    }
    fn expand_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Expand")
    }
    fn hide_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Hide")
    }
    fn collapse_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Collapse")
    }
    fn clear_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Clear")
    }
    fn export_xlsx_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Export XLSX")
    }
    fn export_xlsx_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Export visible table rows to an Excel .xlsx file")
    }
    fn search_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("Search path or name…")
    }
    fn col_full_path(&self) -> Cow<'static, str> {
        Cow::Borrowed("Full Path")
    }
    fn col_created(&self) -> Cow<'static, str> {
        Cow::Borrowed("Created")
    }
    fn col_modified(&self) -> Cow<'static, str> {
        Cow::Borrowed("Modified")
    }
    fn col_size(&self) -> Cow<'static, str> {
        Cow::Borrowed("Size")
    }
    fn col_actions(&self) -> Cow<'static, str> {
        Cow::Borrowed("Actions")
    }
    fn preview_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Preview")
    }
    fn no_search_matches(&self) -> Cow<'static, str> {
        Cow::Borrowed("No staged items match your search filter.")
    }
    fn deleting_in_secs(&self, rem_secs: f32) -> String {
        format!("Deleting in {rem_secs:.1}s…")
    }
    fn deleting_permanent_hint(&self, size: &str) -> String {
        format!("{size} will be permanently deleted  ·  Esc to cancel")
    }
    fn cancel_countdown_label(&self, rem_secs: f32) -> String {
        format!("Cancel  {rem_secs:.1}s")
    }
    fn confirm_deletion_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Confirm Deletion")
    }
    fn confirm_delete_permanent_prompt(&self) -> Cow<'static, str> {
        Cow::Borrowed("Are you sure you want to permanently delete these items?")
    }
    fn confirm_delete_trash_prompt(&self) -> Cow<'static, str> {
        Cow::Borrowed("Are you sure you want to move these items to Trash?")
    }
    fn confirm_delete_permanent_note(&self) -> Cow<'static, str> {
        Cow::Borrowed("This action cannot be undone. Files will be permanently removed from disk.")
    }
    fn confirm_delete_trash_note(&self) -> Cow<'static, str> {
        Cow::Borrowed("Items will be moved to your system Recycle Bin / Trash.")
    }
    fn confirm_delete_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Confirm Delete")
    }

    // ── Owner Filter ───────────────────────────────────────────────────────
    fn owners_header(&self) -> Cow<'static, str> {
        Cow::Borrowed("Owners")
    }
    fn show_all_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("All")
    }
    fn show_all_owners_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Clear owner filter and show all files")
    }
    fn indexing_owners(&self) -> Cow<'static, str> {
        Cow::Borrowed("Indexing file owners…")
    }
    fn owners_selected_count(&self, count: usize) -> String {
        format!("Showing {count} selected")
    }
    fn owners_all_shown_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("All shown · click to filter")
    }
    fn index_owners_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Index Owners")
    }

    // ── Backup Dialog & Destination Picker ─────────────────────────────────
    fn backup_dialog_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Backup Selected Items")
    }
    fn confirm_backup_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Confirm Backup")
    }
    fn backup_selected_summary(&self, count: usize, total_size: &str) -> String {
        format!("Selected: {count} item(s)  ·  Total size: {total_size}")
    }
    fn dest_tab_local_unc(&self) -> Cow<'static, str> {
        Cow::Borrowed("Local / UNC")
    }
    fn dest_tab_saved_connection(&self) -> Cow<'static, str> {
        Cow::Borrowed("Saved Connection")
    }
    fn dest_folder_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Destination folder (local or \\\\server\\share):")
    }
    fn dest_folder_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed(r"Choose folder or enter \\server\share\backups…")
    }
    fn browse_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Browse...")
    }
    fn browse_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Select local or network destination folder")
    }
    fn saved_connection_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Destination connection:")
    }
    fn no_saved_connections(&self) -> Cow<'static, str> {
        Cow::Borrowed("No saved connections available.")
    }
    fn remote_path_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Remote path / prefix:")
    }
    fn remote_subfolders_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Subfolders:")
    }
    fn remote_inline_password_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Session password / passphrase:")
    }
    fn remote_inline_password_note(&self) -> Cow<'static, str> {
        Cow::Borrowed("Used in memory for this operation only; never saved without consent.")
    }
    fn network_creds_checkbox(&self) -> Cow<'static, str> {
        Cow::Borrowed("Network credentials (username & password)")
    }
    fn username_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Username:")
    }
    fn password_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Password:")
    }
    fn show_password(&self) -> Cow<'static, str> {
        Cow::Borrowed("Show")
    }
    fn hide_password(&self) -> Cow<'static, str> {
        Cow::Borrowed("Hide")
    }
    fn connect_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Connect")
    }
    fn connecting_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Connecting…")
    }
    fn backup_mode_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Backup mode:")
    }
    fn mode_copy_folder(&self) -> Cow<'static, str> {
        Cow::Borrowed("Copy (Folder)")
    }
    fn mode_zip_archive(&self) -> Cow<'static, str> {
        Cow::Borrowed("ZIP Archive")
    }
    fn zip_compression_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("ZIP compression level:")
    }
    fn zip_level_label(&self, level: ZipCompressionLevel) -> Cow<'static, str> {
        match level {
            ZipCompressionLevel::None => Cow::Borrowed("None"),
            ZipCompressionLevel::Weak => Cow::Borrowed("Weak"),
            ZipCompressionLevel::Medium => Cow::Borrowed("Medium"),
            ZipCompressionLevel::Strong => Cow::Borrowed("Strong"),
            ZipCompressionLevel::Maximum => Cow::Borrowed("Maximum"),
        }
    }
    fn archive_filename_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Archive filename (.zip):")
    }
    fn subfolder_name_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Destination subfolder name:")
    }
    fn delete_originals_checkbox(&self) -> Cow<'static, str> {
        Cow::Borrowed("Delete original files after backup")
    }
    fn delete_originals_note(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "Originals will be deleted ONLY after the full backup completes without errors.",
        )
    }
    fn continue_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Continue ->")
    }
    fn back_step_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("<- Back")
    }
    fn confirm_and_move_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Confirm & Move")
    }
    fn confirm_and_start_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Confirm & Start")
    }
    fn review_confirm_heading(&self) -> Cow<'static, str> {
        Cow::Borrowed("Please review and confirm your backup:")
    }
    fn confirm_move_warning(&self) -> Cow<'static, str> {
        Cow::Borrowed("Original files WILL BE DELETED after backup completes!")
    }

    // ── Task Queue & Cancel All Dialog ─────────────────────────────────────
    fn cancel_all_tasks_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cancel All Tasks")
    }
    fn cancel_all_tasks_prompt(&self, count: usize) -> String {
        let word = if count == 1 { "task" } else { "tasks" };
        format!("Are you sure you want to cancel all {count} active {word}?")
    }
    fn cancel_all_tasks_body(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "All running tasks are currently paused. Confirming will cancel every active and queued task, clean up incomplete copies/archives, and restore any staged deletions.",
        )
    }
    fn continue_tasks_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Continue")
    }
    fn cancel_all_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cancel All")
    }
    fn clear_done_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Clear done")
    }
    fn task_done_badge(&self) -> Cow<'static, str> {
        Cow::Borrowed("DONE")
    }
    fn tasks_attention_header(&self, errored: usize) -> String {
        format!("Tasks ({errored} attention needed)")
    }
    fn tasks_active_header(&self, active: usize, queued: usize) -> String {
        format!("Tasks — {active} active, {queued} queued")
    }
    fn tasks_completed_header(&self, total: usize) -> String {
        format!("Tasks — {total} completed")
    }

    // ── Sunburst Hover Readout Bar ─────────────────────────────────────────
    fn readout_badge_folder(&self) -> Cow<'static, str> {
        Cow::Borrowed("FOLDER")
    }
    fn readout_badge_file(&self) -> Cow<'static, str> {
        Cow::Borrowed("FILE")
    }
    fn readout_badge_group(&self) -> Cow<'static, str> {
        Cow::Borrowed("GROUP")
    }
    fn readout_badge_hidden_space(&self) -> Cow<'static, str> {
        Cow::Borrowed("HIDDEN SPACE")
    }
    fn readout_badge_folder_marked(&self) -> Cow<'static, str> {
        Cow::Borrowed("FOLDER · MARKED")
    }
    fn readout_badge_file_marked(&self) -> Cow<'static, str> {
        Cow::Borrowed("FILE · MARKED")
    }
    fn readout_badge_folder_protected(&self) -> Cow<'static, str> {
        Cow::Borrowed("FOLDER · PROTECTED")
    }
    fn readout_badge_file_protected(&self) -> Cow<'static, str> {
        Cow::Borrowed("FILE · PROTECTED")
    }
    fn readout_badge_folder_restricted(&self) -> Cow<'static, str> {
        Cow::Borrowed("FOLDER · RESTRICTED")
    }
    fn readout_badge_file_restricted(&self) -> Cow<'static, str> {
        Cow::Borrowed("FILE · RESTRICTED")
    }
    fn readout_badge_center_prefix(&self, base_badge: &str) -> String {
        format!("CENTER · {base_badge}")
    }
    fn readout_hover_to_inspect(&self, size: &str) -> String {
        format!("{size}  ·  Hover a slice to inspect")
    }
    fn readout_click_to_go_up(&self, size: &str) -> String {
        format!("{size}  ·  Click to go up")
    }
    fn readout_click_to_expand(&self, size: &str, pct: &str) -> String {
        format!("{size}  ·  {pct}  ·  Click to expand")
    }
    fn readout_folder_counts(&self, size: &str, pct: &str, files: u64, dirs: u64) -> String {
        format!("{size}  ·  {pct}  ·  {files} files, {dirs} dirs")
    }
    fn readout_filtered_by_owner(&self, size: &str, pct: &str) -> String {
        format!("{size}  ·  {pct}  ·  filtered by owner")
    }
    fn readout_group_path(&self, path: &str, count: usize) -> String {
        format!("{path} ({count} smaller items)")
    }
    fn readout_hidden_space_desc(&self, name: &str) -> String {
        format!("{name} — Unaccounted space on this volume")
    }
    fn readout_unaccounted_space(&self) -> Cow<'static, str> {
        Cow::Borrowed("Unaccounted volume space")
    }

    // ── Toasts ─────────────────────────────────────────────────────────────
    fn toast_backup_queued(&self) -> Cow<'static, str> {
        Cow::Borrowed("Backup queued in background")
    }
    fn toast_deletion_cancelled(&self) -> Cow<'static, str> {
        Cow::Borrowed("Deletion cancelled")
    }
    fn toast_no_items_export(&self) -> Cow<'static, str> {
        Cow::Borrowed("No items to export")
    }
    fn toast_exported_items(&self, count: usize, path: &str) -> String {
        format!("Exported {count} item(s) to {path}")
    }
}

/// Default built-in English localization used by standalone `troy-app`.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultEnglishStrings;

impl TroyStrings for DefaultEnglishStrings {}


