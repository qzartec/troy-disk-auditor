use std::borrow::Cow;

use troy_model::{FileCategory, MotionPreset, SizeUnit, ThemeMode};
use troy_platform::ZipCompressionLevel;

pub trait TroyStrings: Send + Sync {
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

    fn rescan_busy_in_task(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cannot rescan: this folder is used by an active backup or deletion")
    }
    fn remote_backup_unavailable(&self) -> Cow<'static, str> {
        Cow::Borrowed("Remote backup is not available: no transfer backend is connected")
    }
    fn remote_backup_failed(&self, err: &str) -> String {
        format!("Remote backup could not be queued: {err}")
    }

    fn restore_dialog_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore Backup")
    }
    fn restore_open_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore Backup…")
    }
    fn restore_step_configure(&self) -> Cow<'static, str> {
        Cow::Borrowed("Step 1 of 2 — Source and destination")
    }
    fn restore_step_review(&self) -> Cow<'static, str> {
        Cow::Borrowed("Step 2 of 2 — Review pre-flight report")
    }
    fn restore_source_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Backup (ZIP archive or backup folder)")
    }
    fn restore_source_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("Path to a .zip archive or a backup folder")
    }
    fn restore_dest_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore into folder")
    }
    fn restore_policy_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("If a file already exists")
    }
    fn restore_policy_skip_existing(&self) -> Cow<'static, str> {
        Cow::Borrowed("Skip existing files (safe default)")
    }
    fn restore_policy_new_subfolder(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore into a new subfolder")
    }
    fn restore_policy_keep_both(&self) -> Cow<'static, str> {
        Cow::Borrowed("Keep both (rename restored copy)")
    }
    fn restore_policy_overwrite(&self) -> Cow<'static, str> {
        Cow::Borrowed("Overwrite transactionally (keeps .prev_bak until success)")
    }
    fn restore_overwrite_warning(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "Existing files will be replaced. Each original is kept as .prev_bak and rolled back automatically if anything fails.",
        )
    }
    fn restore_overwrite_ack(&self) -> Cow<'static, str> {
        Cow::Borrowed("I understand that existing files will be replaced")
    }
    fn restore_subfolder_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Subfolder name")
    }
    fn restore_verify_checksums(&self) -> Cow<'static, str> {
        Cow::Borrowed("Verify checksums before restoring")
    }
    fn restore_read_back_verify(&self) -> Cow<'static, str> {
        Cow::Borrowed("Re-read restored files to verify")
    }
    fn restore_metadata_option(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore timestamps and permissions")
    }
    fn restore_preflight_running(&self) -> Cow<'static, str> {
        Cow::Borrowed("Checking the backup…")
    }
    fn restore_preflight_failed(&self, err: &str) -> String {
        format!("Pre-flight check failed: {err}")
    }
    fn restore_report_summary(&self, files: u64, dirs: u64, links: u64, size: &str) -> String {
        format!("{files} file(s), {dirs} folder(s), {links} link(s) — {size}")
    }
    fn restore_report_destination(&self, dest: &str) -> String {
        format!("Destination: {dest}")
    }
    fn restore_report_space(&self, available: &str) -> String {
        format!("Free space: {available}")
    }
    fn restore_report_space_unknown(&self) -> Cow<'static, str> {
        Cow::Borrowed("Free space: unknown")
    }
    fn restore_report_verified(&self) -> Cow<'static, str> {
        Cow::Borrowed("Checksums verified")
    }
    fn restore_report_unverified(&self) -> Cow<'static, str> {
        Cow::Borrowed("No checksum manifest found; integrity is not verified")
    }
    fn restore_conflicts_header(&self, count: usize) -> String {
        format!("{count} existing file(s) conflict")
    }
    fn restore_conflicts_more(&self, count: usize) -> String {
        format!("… and {count} more")
    }
    fn restore_no_conflicts(&self) -> Cow<'static, str> {
        Cow::Borrowed("No conflicting files")
    }
    fn restore_threats_header(&self, count: usize) -> String {
        format!("{count} security problem(s) found — restore is blocked")
    }
    fn restore_start_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore")
    }
    fn restore_source_missing(&self) -> Cow<'static, str> {
        Cow::Borrowed("Choose the backup to restore")
    }
    fn restore_dest_missing(&self) -> Cow<'static, str> {
        Cow::Borrowed("Choose the destination folder")
    }
    fn restore_subfolder_invalid(&self) -> Cow<'static, str> {
        Cow::Borrowed("Enter a valid subfolder name")
    }
    fn restore_unavailable(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore is not available: no restore backend is connected")
    }
    fn restore_failed(&self, err: &str) -> String {
        format!("Restore could not be started: {err}")
    }
    fn restore_queued(&self, task_id: u64) -> String {
        format!("Restore started (task #{task_id})")
    }

    fn shutdown_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Operations are still running")
    }
    fn shutdown_body(&self, count: usize) -> String {
        format!("{count} operation(s) are still in progress. Closing now could leave files half-written.")
    }
    fn shutdown_countdown_note(&self) -> Cow<'static, str> {
        Cow::Borrowed("A deletion countdown is active.")
    }
    fn shutdown_drain_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Wait for completion and exit")
    }
    fn shutdown_rollback_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cancel safely, roll back and exit")
    }
    fn shutdown_stay_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Return to work")
    }
    fn shutdown_waiting(&self, count: usize) -> String {
        format!("Finishing {count} operation(s) before exit…")
    }
    fn shutdown_rolling_back(&self, count: usize) -> String {
        format!("Rolling back {count} operation(s) before exit…")
    }

    fn failure_report_title(&self, operation: &str, failed: usize) -> String {
        format!("{operation}: {failed} item(s) failed")
    }
    fn failure_report_succeeded(&self, succeeded: usize) -> String {
        format!("{succeeded} item(s) succeeded")
    }
    fn failure_more_items(&self, count: usize) -> String {
        format!("… and {count} more")
    }
    fn retry_failed_items_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Retry Failed Items")
    }
    fn open_logs_dir_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Open logs folder")
    }
    fn retry_failed_unavailable(&self) -> Cow<'static, str> {
        Cow::Borrowed("Retry is not available for this operation")
    }
    fn retry_failed_queued(&self, count: usize) -> String {
        format!("Retrying {count} item(s)")
    }
    fn recovery_banner_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Recovered after an unexpected exit")
    }
    fn recovery_banner_summary(
        &self,
        restored: usize,
        removed: usize,
        resumable: usize,
        failed: usize,
    ) -> String {
        format!(
            "{restored} file(s) restored, {removed} temporary file(s) removed, {resumable} resumable backup(s), {failed} cleanup problem(s)"
        )
    }
    fn status_reconnecting(&self, attempt: u8, max_attempts: u8) -> String {
        format!("Reconnecting ({attempt}/{max_attempts})")
    }
    fn status_failed(&self) -> Cow<'static, str> {
        Cow::Borrowed("Failed")
    }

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
    fn legend_file_types(&self) -> Cow<'static, str> {
        Cow::Borrowed("File types")
    }
    fn legend_category_label(&self, category: FileCategory) -> Cow<'static, str> {
        self.file_category_label(category)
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
    fn view_mode_diagram(&self) -> Cow<'static, str> {
        Cow::Borrowed("Diagram")
    }
    fn view_mode_table(&self) -> Cow<'static, str> {
        Cow::Borrowed("Table")
    }
    fn table_search_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("Search by name…")
    }
    fn table_col_name(&self) -> Cow<'static, str> {
        Cow::Borrowed("Name")
    }
    fn table_col_type(&self) -> Cow<'static, str> {
        Cow::Borrowed("Type")
    }
    fn table_col_size(&self) -> Cow<'static, str> {
        Cow::Borrowed("Size")
    }
    fn table_col_created(&self) -> Cow<'static, str> {
        Cow::Borrowed("Date Created")
    }
    fn table_col_modified(&self) -> Cow<'static, str> {
        Cow::Borrowed("Date Modified")
    }
    fn table_col_owner(&self) -> Cow<'static, str> {
        Cow::Borrowed("Owner")
    }
    fn table_type_folder(&self) -> Cow<'static, str> {
        Cow::Borrowed("Folder")
    }
    fn table_deeper_levels_hint(&self, count: usize) -> String {
        format!("…  ({count} more inside — click to open)")
    }
    fn table_no_matches(&self) -> Cow<'static, str> {
        Cow::Borrowed("No matching files or folders")
    }
    fn table_selected_count(&self, count: usize) -> String {
        format!("{count} selected")
    }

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
        Cow::Borrowed("Expand collector")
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
    fn confirm_clear_collector_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Clear Collector")
    }
    fn confirm_clear_collector_prompt(&self, count: usize) -> String {
        let word = if count == 1 { "item" } else { "items" };
        format!("Are you sure you want to clear {count} {word} from the Collector?")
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
    fn done_close_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("DONE. Close")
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

    fn toast_backup_queued(&self) -> Cow<'static, str> {
        Cow::Borrowed("Backup queued in background")
    }
    fn toast_deletion_cancelled(&self) -> Cow<'static, str> {
        Cow::Borrowed("Deletion cancelled")
    }
    fn toast_no_items_export(&self) -> Cow<'static, str> {
        Cow::Borrowed("No items to export")
    }
    fn ov_path_empty_error(&self) -> Cow<'static, str> {
        Cow::Borrowed("Enter a folder or network share path, or click Browse…")
    }
    fn ov_device_path_error(&self) -> Cow<'static, str> {
        Cow::Borrowed("Device namespace paths cannot be scanned directly.")
    }
    fn ov_invalid_path_error(&self) -> Cow<'static, str> {
        Cow::Borrowed("This path is not valid. Enter a drive, folder, or network share path.")
    }
    fn ov_unc_incomplete_error(&self) -> Cow<'static, str> {
        Cow::Borrowed(r"Include both server and share name (for example: \\server\share).")
    }
    fn ov_network_dialog_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Scan Local or Network Folder")
    }
    fn ov_network_dialog_prompt(&self) -> Cow<'static, str> {
        Cow::Borrowed("Enter a local folder, mapped drive, or UNC network share:")
    }
    fn ov_network_path_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed(r"\\server\share\folder or D:\Data")
    }
    fn ov_browse_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Browse…")
    }
    fn ov_browse_hover(&self) -> Cow<'static, str> {
        Cow::Borrowed("Open system folder picker (supports local and network folders)")
    }
    fn ov_credentials_checkbox(&self) -> Cow<'static, str> {
        Cow::Borrowed("Requires username & password")
    }
    fn ov_username_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Username:")
    }
    fn ov_username_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed(r"DOMAIN\user or username")
    }
    fn ov_password_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Password:")
    }
    fn ov_password_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("Password")
    }
    fn ov_show_password(&self) -> Cow<'static, str> {
        Cow::Borrowed("Show")
    }
    fn ov_hide_password(&self) -> Cow<'static, str> {
        Cow::Borrowed("Hide")
    }
    fn ov_connecting_status(&self) -> Cow<'static, str> {
        Cow::Borrowed("Connecting to folder / authenticating…")
    }
    fn ov_auth_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "If a network share requires authentication, username and password fields open automatically.",
        )
    }
    fn ov_cancel_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cancel")
    }
    fn ov_connecting_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Connecting…")
    }
    fn ov_connect_and_scan_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Connect & Scan")
    }
    fn ov_scan_folder_confirm_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Scan Folder")
    }
    fn ov_username_required_error(&self) -> Cow<'static, str> {
        Cow::Borrowed("Enter a username (or uncheck 'Requires username & password').")
    }
    fn ov_connect_start_failed(&self, detail: &str) -> String {
        format!("Could not start the network connection: {detail}")
    }
    fn ov_storage_overview_title(&self) -> Cow<'static, str> {
        Cow::Borrowed("Storage overview")
    }
    fn ov_scan_folder_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("+ Scan Folder…")
    }
    fn ov_scan_folder_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Choose any local or network folder to scan")
    }
    fn ov_network_path_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Network Path…")
    }
    fn ov_network_path_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed(r"Scan a UNC network share (\\server\share) or custom path")
    }
    fn ov_restore_backup_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore backup...")
    }
    fn ov_restore_backup_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore files from a previous Troy backup")
    }
    fn ov_local_storage_heading(&self) -> Cow<'static, str> {
        Cow::Borrowed("Local storage")
    }
    fn ov_capacity_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Capacity")
    }
    fn ov_used_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Used")
    }
    fn ov_free_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Free")
    }
    fn ov_drop_release_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("Release to scan")
    }
    fn ov_drop_click_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("Click to choose or drop a folder")
    }
    fn ov_drop_scope_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed(r"Local or network (\\server\share)")
    }
    fn ov_drop_a11y_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Choose folder")
    }
    fn ov_no_drives_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("No mounted drives. Choose a folder to scan.")
    }
    fn ov_starred_heading(&self) -> Cow<'static, str> {
        Cow::Borrowed("Starred folders")
    }
    fn ov_cloud_heading(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cloud drives")
    }
    fn ov_removable_drive_name(&self) -> Cow<'static, str> {
        Cow::Borrowed("Removable drive")
    }
    fn ov_local_drive_name(&self) -> Cow<'static, str> {
        Cow::Borrowed("Local drive")
    }
    fn ov_system_badge(&self) -> Cow<'static, str> {
        Cow::Borrowed("System")
    }
    fn ov_media_network(&self) -> Cow<'static, str> {
        Cow::Borrowed("Network")
    }
    fn ov_media_cloud(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cloud")
    }
    fn ov_free_of(&self, free: &str, total: &str) -> String {
        format!("{free} free of {total}")
    }
    fn ov_used_of(&self, used: &str, total: &str) -> String {
        format!("{used} used of {total}")
    }
    fn ov_purgeable_caption(&self, size: &str) -> String {
        format!("{size} purgeable")
    }
    fn ov_capacity_not_reported(&self) -> Cow<'static, str> {
        Cow::Borrowed("Capacity not reported")
    }
    fn ov_scan_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Scan")
    }
    fn ov_drive_options_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Drive options")
    }
    fn ov_scan_as_admin(&self) -> Cow<'static, str> {
        Cow::Borrowed("Scan as Administrator")
    }
    fn ov_quick_rescan(&self) -> Cow<'static, str> {
        Cow::Borrowed("Quick Rescan")
    }
    fn ov_reveal_in_file_manager(&self) -> Cow<'static, str> {
        Cow::Borrowed("Reveal in File Manager")
    }
    fn ov_unpin_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Unpin")
    }
    fn ov_folder_fallback_name(&self) -> Cow<'static, str> {
        Cow::Borrowed("Folder")
    }
    fn bk_owner_index_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("Owners are not indexed yet for this location.")
    }
    fn bk_err_no_items(&self) -> Cow<'static, str> {
        Cow::Borrowed("No items staged for backup.")
    }
    fn bk_err_select_saved_connection(&self) -> Cow<'static, str> {
        Cow::Borrowed("Select a saved destination connection.")
    }
    fn bk_err_enter_remote_password(&self) -> Cow<'static, str> {
        Cow::Borrowed("Enter password / passphrase for this connection.")
    }
    fn bk_err_enter_target_name(&self) -> Cow<'static, str> {
        Cow::Borrowed("Please enter a target name.")
    }
    fn bk_err_invalid_target_name(&self) -> Cow<'static, str> {
        Cow::Borrowed("Target name contains invalid characters (< > : \" / \\ | ? *).")
    }
    fn bk_err_self_recursion(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "Destination cannot be inside one of the folders being backed up (would cause infinite recursion).",
        )
    }
    fn bk_err_device_path_blocked(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "Windows device paths (\\\\.\\, \\\\?\\GLOBALROOT, raw pipes/devices) cannot be used as backup destinations.",
        )
    }
    fn bk_err_active_task_conflict(&self) -> Cow<'static, str> {
        Cow::Borrowed("Another active backup task is already writing to this destination path.")
    }
    fn bk_err_oauth_pending(&self) -> Cow<'static, str> {
        Cow::Borrowed("Complete browser sign-in before continuing.")
    }
    fn bk_thread_spawn_failed(&self, err: &str) -> String {
        format!("Failed to start background worker thread: {err}")
    }
    fn bk_oauth_heading(&self) -> Cow<'static, str> {
        Cow::Borrowed("Browser sign-in in progress")
    }
    fn bk_reopen_browser_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Re-open Browser")
    }
    fn bk_space_ok(&self, avail: &str, after: &str) -> String {
        format!("OK: Available space: {avail}  (enough - ~{after} remaining after backup)")
    }
    fn bk_space_short(&self, avail: &str, need: &str, deficit: &str) -> String {
        format!("Warning: Available space: {avail}  (need {need}, short by {deficit})")
    }
    fn bk_space_checking(&self) -> Cow<'static, str> {
        Cow::Borrowed("Checking destination free space…")
    }
    fn bk_space_auth_required(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "Authentication required — enter username & password above and click Connect.",
        )
    }
    fn bk_space_unc_unknown(&self) -> Cow<'static, str> {
        Cow::Borrowed("Network share connected (free space not reported by server).")
    }
    fn bk_space_remote_error(&self, err: &str) -> String {
        format!("Warning: Could not query remote free space: {err}")
    }
    fn bk_space_remote_unknown(&self) -> Cow<'static, str> {
        Cow::Borrowed("Remote free space not reported by server.")
    }
    fn bk_space_unreadable(&self) -> Cow<'static, str> {
        Cow::Borrowed("Warning: Cannot read free space for this directory.")
    }
    fn bk_warning_banner(&self, warn: &str) -> String {
        format!("Warning: {warn}")
    }
    fn bk_read_back_verify_checkbox(&self) -> Cow<'static, str> {
        Cow::Borrowed("Full verification after write")
    }
    fn bk_read_back_verify_locked_note(&self) -> Cow<'static, str> {
        Cow::Borrowed("Required when deleting original files after backup.")
    }
    fn bk_hydrate_placeholders_checkbox(&self) -> Cow<'static, str> {
        Cow::Borrowed("Hydrate cloud placeholders (OneDrive / Cloud Filter)")
    }
    fn bk_hydrate_placeholders_warning(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "Cloud-only files will be downloaded from the cloud during backup, which may consume local disk space and bandwidth.",
        )
    }
    fn bk_keep_generations_checkbox(&self) -> Cow<'static, str> {
        Cow::Borrowed("Keep previous backup generations")
    }
    fn bk_keep_generations_count_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Generations:")
    }
    fn bk_name_collisions_heading(&self, count: usize) -> String {
        format!(
            "Name collisions detected ({count}): identical names from different folders will be renamed automatically"
        )
    }
    fn bk_collision_source_col(&self) -> Cow<'static, str> {
        Cow::Borrowed("Source")
    }
    fn bk_collision_stored_col(&self) -> Cow<'static, str> {
        Cow::Borrowed("Stored as")
    }
    fn bk_target_label(&self, path: &str) -> String {
        format!("Target: {path}")
    }
    fn bk_confirm_items(&self, count: usize, total_size: &str) -> String {
        format!("Items: {count} ({total_size})")
    }
    fn bk_confirm_mode(&self, mode: &str) -> String {
        format!("Mode: {mode}")
    }
    fn bk_confirm_destination(&self, dest: &str) -> String {
        format!("Destination: {dest}")
    }
    fn bk_confirm_free_space(&self, avail: &str) -> String {
        format!("Free space on drive: {avail}")
    }
    fn bk_confirm_delete_list_heading(&self, count: usize) -> String {
        format!("Paths to be permanently deleted after verified backup ({count}):")
    }
    fn bk_confirm_async_note(&self) -> Cow<'static, str> {
        Cow::Borrowed(
            "Backup runs asynchronously in the background. Source files are never modified, and you can continue browsing or queue more tasks.",
        )
    }
    fn bk_task_pause_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Pause")
    }
    fn bk_task_resume_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Resume")
    }
    fn bk_task_retry_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Retry")
    }
    fn bk_task_skip_file_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Skip File")
    }
    fn bk_task_cancel_job_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cancel Job")
    }
    fn bk_task_restore_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Restore...")
    }
    fn bk_task_copy_report_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Copy diagnostic report")
    }
    fn bk_task_copied_badge(&self) -> Cow<'static, str> {
        Cow::Borrowed("Copied")
    }
    fn bk_task_failed_badge(&self) -> Cow<'static, str> {
        Cow::Borrowed("FAILED")
    }
    fn bk_task_cancelled_badge(&self) -> Cow<'static, str> {
        Cow::Borrowed("CANCELLED")
    }
    fn bk_task_done_skipped_badge(&self, skipped: usize) -> String {
        format!("DONE ({skipped} skipped)")
    }
    fn bk_task_reconnecting_badge(
        &self,
        attempt: u8,
        max_attempts: u8,
        elapsed_secs: u64,
    ) -> String {
        format!("Reconnecting ({attempt}/{max_attempts}) · {elapsed_secs}s")
    }
    fn bk_task_skipped_toggle(&self, count: usize) -> String {
        format!("Skipped items ({count})")
    }
    fn bk_task_integrity_originals_ok(&self) -> Cow<'static, str> {
        Cow::Borrowed("Originals intact")
    }
    fn bk_task_integrity_originals_modified(&self) -> Cow<'static, str> {
        Cow::Borrowed("Originals check required")
    }
    fn bk_task_integrity_prev_ok(&self) -> Cow<'static, str> {
        Cow::Borrowed("Previous backup intact")
    }
    fn bk_task_integrity_prev_modified(&self) -> Cow<'static, str> {
        Cow::Borrowed("Previous backup modified")
    }
    fn bk_task_cleanup_clean(&self) -> Cow<'static, str> {
        Cow::Borrowed("Cleanup: clean")
    }
    fn bk_task_cleanup_restored(&self, count: u64) -> String {
        format!("Cleanup: restored {count} staged item(s)")
    }
    fn bk_task_cleanup_leftovers(&self, count: usize) -> String {
        format!("Cleanup: {count} leftover path(s)")
    }
    fn bk_task_path_label(&self, path: &str) -> String {
        format!("Path: {path}")
    }
    fn bk_task_fix_label(&self, remediation: &str) -> String {
        format!("How to fix: {remediation}")
    }
    fn bk_task_queued_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Queued")
    }
    fn bk_task_total_summary(
        &self,
        done: &str,
        total: &str,
        pct: f32,
        speed: &str,
        eta: &str,
    ) -> String {
        format!("Total: {done} / {total} ({pct:.1}%){speed}  ·  ETA: {eta}")
    }
    fn bk_task_ram_read_prefix(&self, bytes: &str) -> String {
        format!("RAM Read: {bytes}  ->  ")
    }
    fn bk_task_file_progress_prefix(&self, done: &str, total: &str) -> String {
        format!("File: {done} / {total}  ·  ")
    }
    fn bk_task_written_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Written")
    }
    fn bk_task_overall_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Overall")
    }
    fn bk_task_files_suffix(&self, done: usize, total: usize) -> String {
        format!("({done}/{total} files)")
    }
    fn cl_failed_items_summary(&self, count: usize) -> String {
        let word = if count == 1 { "item" } else { "items" };
        format!("{count} {word} could not be deleted")
    }
    fn cl_retry_failed_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Retry Failed Items")
    }
    fn cl_retry_failed_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Keep only the items that failed and delete them again")
    }
    fn cl_copy_report_button(&self) -> Cow<'static, str> {
        Cow::Borrowed("Copy failure report")
    }
    fn cl_copy_report_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Copy a diagnostic report for the failed items to the clipboard")
    }
    fn cl_failure_badge_label(&self) -> Cow<'static, str> {
        Cow::Borrowed("Failed")
    }
    fn cl_failure_badge_tooltip(&self, message: &str, details: &str) -> String {
        if details.is_empty() {
            message.to_string()
        } else {
            format!("{message}\n{details}")
        }
    }
    fn cl_failure_badge_copy_hint(&self) -> Cow<'static, str> {
        Cow::Borrowed("Click to copy the diagnostic report")
    }
    fn cl_duplicate_names_warning(&self, count: usize, examples: &str) -> String {
        format!(
            "{count} file name(s) appear in more than one folder ({examples}). They may be renamed in a backup."
        )
    }
    fn cl_remove_item_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Remove from the list")
    }
    fn cl_clear_search_tooltip(&self) -> Cow<'static, str> {
        Cow::Borrowed("Clear search")
    }
    fn cl_deleting_trash_hint(&self, size: &str) -> String {
        format!("{size} will be moved to the Recycle Bin / Trash  ·  Esc to cancel")
    }
    fn sb_go_up_one_level(&self) -> Cow<'static, str> {
        Cow::Borrowed("Go up one level")
    }
    fn sb_busy_countdown(&self) -> Cow<'static, str> {
        Cow::Borrowed("Delete countdown active — cancel first")
    }
    fn sb_sweep_badge(&self, mark: bool, count: usize, size: &str) -> String {
        let verb = if mark { "Mark" } else { "Unmark" };
        format!("{verb} {count}  ·  {size}")
    }
    fn sb_legend_group_count(&self, is_folder: bool, count: u64) -> String {
        let unit = if is_folder {
            if count == 1 {
                "folder"
            } else {
                "folders"
            }
        } else if count == 1 {
            "file"
        } else {
            "files"
        };
        format!("{} {unit}", troy_model::format_count(count))
    }
    fn toast_exported_items(&self, count: usize, path: &str) -> String {
        format!("Exported {count} item(s) to {path}")
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultEnglishStrings;

impl TroyStrings for DefaultEnglishStrings {}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiLanguage {
    #[default]
    En,
    Ru,
    De,
    Es,
    Fr,
    Zh,
}

impl UiLanguage {
    pub const ALL: [Self; 6] = [Self::En, Self::Ru, Self::De, Self::Es, Self::Fr, Self::Zh];

    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
            Self::De => "de",
            Self::Es => "es",
            Self::Fr => "fr",
            Self::Zh => "zh",
        }
    }

    #[must_use]
    pub fn from_code(code: &str) -> Self {
        let prefix = code
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match prefix.as_str() {
            "ru" => Self::Ru,
            "de" => Self::De,
            "es" => Self::Es,
            "fr" => Self::Fr,
            "zh" => Self::Zh,
            _ => Self::En,
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::En => 0,
            Self::Ru => 1,
            Self::De => 2,
            Self::Es => 3,
            Self::Fr => 4,
            Self::Zh => 5,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LocalizedStrings {
    language: UiLanguage,
}

impl LocalizedStrings {
    #[must_use]
    pub const fn new(language: UiLanguage) -> Self {
        Self { language }
    }

    #[must_use]
    pub fn from_code(code: &str) -> Self {
        Self::new(UiLanguage::from_code(code))
    }

    #[must_use]
    pub const fn language(self) -> UiLanguage {
        self.language
    }

    #[inline]
    fn pick(&self, table: [&'static str; 6]) -> Cow<'static, str> {
        Cow::Borrowed(table[self.language.index()])
    }
}

impl TroyStrings for LocalizedStrings {
    fn readout_badge_folder(&self) -> Cow<'static, str> {
        self.pick(["FOLDER", "ПАПКА", "ORDNER", "CARPETA", "DOSSIER", "文件夹"])
    }
    fn legend_file_types(&self) -> Cow<'static, str> {
        self.pick([
            "File types",
            "Типы файлов",
            "Dateitypen",
            "Tipos de archivo",
            "Types de fichiers",
            "文件类型",
        ])
    }
    fn legend_folders(&self) -> Cow<'static, str> {
        self.pick([
            "Folders",
            "Папки",
            "Ordner",
            "Carpetas",
            "Dossiers",
            "文件夹",
        ])
    }
    fn legend_files(&self) -> Cow<'static, str> {
        self.pick(["Files", "Файлы", "Dateien", "Archivos", "Fichiers", "文件"])
    }
    fn legend_category_label(&self, category: FileCategory) -> Cow<'static, str> {
        self.pick(match category {
            FileCategory::Video => ["Video", "Видео", "Videos", "Vídeos", "Vidéos", "视频"],
            FileCategory::Image => [
                "Image",
                "Изображения",
                "Bilder",
                "Imágenes",
                "Images",
                "图片",
            ],
            FileCategory::Audio => ["Audio", "Аудио", "Audio", "Audio", "Audio", "音频"],
            FileCategory::Archive => [
                "Archives / images",
                "Архивы и образы",
                "Archive / Abbilder",
                "Archivos e imágenes de disco",
                "Archives et images disque",
                "压缩包与磁盘映像",
            ],
            FileCategory::Document => [
                "Documents",
                "Документы",
                "Dokumente",
                "Documentos",
                "Documents",
                "文档",
            ],
            FileCategory::Code => [
                "Code / config",
                "Код и настройки",
                "Code / Konfiguration",
                "Código y ajustes",
                "Code et configuration",
                "代码与配置",
            ],
            FileCategory::Application => [
                "Apps / libraries",
                "Программы и библиотеки",
                "Programme / Bibliotheken",
                "Programas y bibliotecas",
                "Applications et bibliothèques",
                "程序与库",
            ],
            FileCategory::Other => [
                "Other files",
                "Прочие",
                "Sonstige",
                "Otros",
                "Autres",
                "其他文件",
            ],
        })
    }
    fn sb_legend_group_count(&self, is_folder: bool, count: u64) -> String {
        let n = troy_model::format_count(count);
        match self.language {
            UiLanguage::En => DefaultEnglishStrings.sb_legend_group_count(is_folder, count),
            UiLanguage::Ru => {
                let forms = if is_folder {
                    ["папка", "папки", "папок"]
                } else {
                    ["файл", "файла", "файлов"]
                };
                let index = match (count % 100, count % 10) {
                    (11..=14, _) => 2,
                    (_, 1) => 0,
                    (_, 2..=4) => 1,
                    _ => 2,
                };
                format!("{n} {}", forms[index])
            }
            UiLanguage::De => match (is_folder, count) {
                (true, _) => format!("{n} Ordner"),
                (false, 1) => format!("{n} Datei"),
                _ => format!("{n} Dateien"),
            },
            UiLanguage::Es => match (is_folder, count) {
                (true, 1) => format!("{n} carpeta"),
                (true, _) => format!("{n} carpetas"),
                (false, 1) => format!("{n} archivo"),
                _ => format!("{n} archivos"),
            },
            UiLanguage::Fr => match (is_folder, count) {
                (true, 0..=1) => format!("{n} dossier"),
                (true, _) => format!("{n} dossiers"),
                (false, 0..=1) => format!("{n} fichier"),
                _ => format!("{n} fichiers"),
            },
            UiLanguage::Zh if is_folder => format!("{n} 个文件夹"),
            UiLanguage::Zh => format!("{n} 个文件"),
        }
    }
    fn overview_button(&self) -> Cow<'static, str> {
        self.pick(["‹ Overview", "‹ Обзор", "‹ Übersicht", "‹ Resumen", "‹ Aperçu", "‹ 概览"])
    }
    fn back_button(&self) -> Cow<'static, str> {
        self.pick(["Back", "Назад", "Zurück", "Atrás", "Retour", "返回"])
    }
    fn rescan_button(&self) -> Cow<'static, str> {
        self.pick([
            "Rescan",
            "Пересканировать",
            "Neu scannen",
            "Reescanear",
            "Réanalyser",
            "重新扫描",
        ])
    }
    fn dismiss_button(&self) -> Cow<'static, str> {
        self.pick(["Dismiss", "Закрыть", "Schließen", "Descartar", "Fermer", "关闭"])
    }
    fn cancel_button(&self) -> Cow<'static, str> {
        self.pick(["Cancel", "Отмена", "Abbrechen", "Cancelar", "Annuler", "取消"])
    }
    fn continue_button(&self) -> Cow<'static, str> {
        self.pick([
            "Continue →",
            "Продолжить →",
            "Weiter →",
            "Continuar →",
            "Continuer →",
            "继续 →",
        ])
    }
    fn back_step_button(&self) -> Cow<'static, str> {
        self.pick(["← Back", "← Назад", "← Zurück", "← Atrás", "← Retour", "← 返回"])
    }
    fn browse_button(&self) -> Cow<'static, str> {
        self.pick(["Browse…", "Обзор…", "Durchsuchen…", "Examinar…", "Parcourir…", "浏览…"])
    }
    fn rescan_busy_in_task(&self) -> Cow<'static, str> {
        self.pick([
            "Cannot rescan: this folder is used by an active backup or deletion",
            "Невозможно пересканировать: папка занята активным бэкапом или удалением",
            "Neu scannen nicht möglich: Ordner wird von Sicherung oder Löschung verwendet",
            "No se puede reescanear: la carpeta está ocupada por una copia o eliminación activa",
            "Réanalyse impossible : ce dossier est utilisé par une sauvegarde ou suppression active",
            "无法重新扫描：此文件夹正被活动备份或删除任务使用",
        ])
    }
    fn remote_backup_unavailable(&self) -> Cow<'static, str> {
        self.pick([
            "Remote backup is not available: no transfer backend is connected",
            "Удалённый бэкап недоступен: бэкенд передачи не подключён",
            "Remote-Sicherung nicht verfügbar: kein Übertragungs-Backend verbunden",
            "Copia remota no disponible: no hay backend de transferencia conectado",
            "Sauvegarde distante indisponible : aucun moteur de transfert connecté",
            "远程备份不可用：未连接传输后端",
        ])
    }
    fn remote_backup_failed(&self, err: &str) -> String {
        let prefix = self.pick([
            "Remote backup could not be queued",
            "Не удалось поставить удалённый бэкап в очередь",
            "Remote-Sicherung konnte nicht eingereiht werden",
            "No se pudo encolar la copia remota",
            "Impossible de mettre la sauvegarde distante en file",
            "无法将远程备份加入队列",
        ]);
        format!("{prefix}: {err}")
    }
    fn restore_dialog_title(&self) -> Cow<'static, str> {
        self.pick([
            "Restore Backup",
            "Восстановление бэкапа",
            "Sicherung wiederherstellen",
            "Restaurar copia de seguridad",
            "Restaurer la sauvegarde",
            "恢复备份",
        ])
    }
    fn restore_open_button(&self) -> Cow<'static, str> {
        self.pick([
            "Restore Backup…",
            "Восстановить бэкап…",
            "Sicherung wiederherstellen…",
            "Restaurar copia…",
            "Restaurer une sauvegarde…",
            "恢复备份…",
        ])
    }
    fn restore_step_configure(&self) -> Cow<'static, str> {
        self.pick([
            "Step 1 of 2 — Source and destination",
            "Шаг 1 из 2 — Источник и папка назначения",
            "Schritt 1 von 2 — Quelle und Ziel",
            "Paso 1 de 2 — Origen y destino",
            "Étape 1 sur 2 — Source et destination",
            "第 1 步（共 2 步）— 源与目标",
        ])
    }
    fn restore_step_review(&self) -> Cow<'static, str> {
        self.pick([
            "Step 2 of 2 — Review pre-flight report",
            "Шаг 2 из 2 — Проверка отчёта перед восстановлением",
            "Schritt 2 von 2 — Vorabprüfung kontrollieren",
            "Paso 2 de 2 — Revisar informe previo",
            "Étape 2 sur 2 — Vérifier le rapport préalable",
            "第 2 步（共 2 步）— 检查预检报告",
        ])
    }
    fn restore_source_label(&self) -> Cow<'static, str> {
        self.pick([
            "Backup (ZIP archive or backup folder)",
            "Бэкап (ZIP-архив или папка копии)",
            "Sicherung (ZIP-Archiv oder Sicherungsordner)",
            "Copia (archivo ZIP o carpeta de respaldo)",
            "Sauvegarde (archive ZIP ou dossier de copie)",
            "备份（ZIP 压缩包或备份文件夹）",
        ])
    }
    fn restore_source_hint(&self) -> Cow<'static, str> {
        self.pick([
            "Path to a .zip archive or a backup folder",
            "Путь к архиву .zip или папке бэкапа",
            "Pfad zu einem .zip-Archiv oder Sicherungsordner",
            "Ruta a un archivo .zip o carpeta de copia",
            "Chemin vers une archive .zip ou un dossier de sauvegarde",
            ".zip 压缩包或备份文件夹的路径",
        ])
    }
    fn restore_dest_label(&self) -> Cow<'static, str> {
        self.pick([
            "Restore into folder",
            "Восстановить в папку",
            "In Ordner wiederherstellen",
            "Restaurar en carpeta",
            "Restaurer dans le dossier",
            "恢复到文件夹",
        ])
    }
    fn restore_policy_label(&self) -> Cow<'static, str> {
        self.pick([
            "If a file already exists",
            "Если файл уже существует",
            "Wenn eine Datei bereits existiert",
            "Si un archivo ya existe",
            "Si un fichier existe déjà",
            "如果文件已存在",
        ])
    }
    fn restore_policy_skip_existing(&self) -> Cow<'static, str> {
        self.pick([
            "Skip existing files (safe default)",
            "Пропускать существующие файлы (безопасно по умолчанию)",
            "Vorhandene Dateien überspringen (sicherer Standard)",
            "Omitir archivos existentes (opción segura por defecto)",
            "Ignorer les fichiers existants (par défaut, sûr)",
            "跳过现有文件（安全默认）",
        ])
    }
    fn restore_policy_new_subfolder(&self) -> Cow<'static, str> {
        self.pick([
            "Restore into a new subfolder",
            "Восстановить в новую подпапку",
            "In neuen Unterordner wiederherstellen",
            "Restaurar en una subcarpeta nueva",
            "Restaurer dans un nouveau sous-dossier",
            "恢复到新子文件夹",
        ])
    }
    fn restore_policy_keep_both(&self) -> Cow<'static, str> {
        self.pick([
            "Keep both (rename restored copy)",
            "Сохранить оба (переименовать восстановленную копию)",
            "Beide behalten (wiederhergestellte Kopie umbenennen)",
            "Conservar ambos (renombrar copia restaurada)",
            "Conserver les deux (renommer la copie restaurée)",
            "保留两者（重命名恢复的副本）",
        ])
    }
    fn restore_policy_overwrite(&self) -> Cow<'static, str> {
        self.pick([
            "Overwrite transactionally (keeps .prev_bak until success)",
            "Транзакционная перезапись (хранит .prev_bak до успеха)",
            "Transaktional überschreiben (behält .prev_bak bis zum Erfolg)",
            "Sobrescribir de forma transaccional (conserva .prev_bak hasta completar)",
            "Écraser de manière transactionnelle (conserve .prev_bak jusqu'au succès)",
            "事务性覆盖（成功前保留 .prev_bak）",
        ])
    }
    fn restore_overwrite_warning(&self) -> Cow<'static, str> {
        self.pick([
            "Existing files will be replaced. Each original is kept as .prev_bak and rolled back automatically if anything fails.",
            "Существующие файлы будут заменены. Каждый оригинал сохраняется как .prev_bak и автоматически откатывается при ошибке.",
            "Vorhandene Dateien werden ersetzt. Jedes Original bleibt als .prev_bak erhalten und wird bei Fehlern automatisch zurückgesetzt.",
            "Se reemplazarán los archivos existentes. Cada original se guarda como .prev_bak y se revierte automáticamente si algo falla.",
            "Les fichiers existants seront remplacés. Chaque original est gardé en .prev_bak et restauré automatiquement en cas d'échec.",
            "现有文件将被替换。每个原文件都会保留为 .prev_bak，若出错将自动回滚。",
        ])
    }
    fn restore_overwrite_ack(&self) -> Cow<'static, str> {
        self.pick([
            "I understand that existing files will be replaced",
            "Я понимаю, что существующие файлы будут заменены",
            "Ich verstehe, dass vorhandene Dateien ersetzt werden",
            "Entiendo que se reemplazarán los archivos existentes",
            "Je comprends que les fichiers existants seront remplacés",
            "我了解现有文件将被替换",
        ])
    }
    fn restore_subfolder_label(&self) -> Cow<'static, str> {
        self.pick([
            "Subfolder name",
            "Имя подпапки",
            "Unterordnername",
            "Nombre de subcarpeta",
            "Nom du sous-dossier",
            "子文件夹名称",
        ])
    }
    fn restore_verify_checksums(&self) -> Cow<'static, str> {
        self.pick([
            "Verify checksums before restoring",
            "Проверить контрольные суммы перед восстановлением",
            "Prüfsummen vor Wiederherstellung prüfen",
            "Verificar sumas de comprobación antes de restaurar",
            "Vérifier les sommes de contrôle avant la restauration",
            "恢复前校验校验和",
        ])
    }
    fn restore_read_back_verify(&self) -> Cow<'static, str> {
        self.pick([
            "Re-read restored files to verify",
            "Перечитать восстановленные файлы для проверки",
            "Wiederhergestellte Dateien zur Prüfung erneut lesen",
            "Volver a leer los archivos restaurados para verificar",
            "Relire les fichiers restaurés pour vérification",
            "重新读取恢复的文件以验证",
        ])
    }
    fn restore_metadata_option(&self) -> Cow<'static, str> {
        self.pick([
            "Restore timestamps and permissions",
            "Восстановить даты изменения и права доступа",
            "Zeitstempel und Berechtigungen wiederherstellen",
            "Restaurar marcas de tiempo y permisos",
            "Restaurer les horodatages et permissions",
            "恢复时间戳和权限",
        ])
    }
    fn restore_preflight_running(&self) -> Cow<'static, str> {
        self.pick([
            "Checking the backup…",
            "Проверка бэкапа…",
            "Sicherung wird geprüft…",
            "Comprobando la copia de seguridad…",
            "Vérification de la sauvegarde…",
            "正在检查备份…",
        ])
    }
    fn restore_start_button(&self) -> Cow<'static, str> {
        self.pick(["Restore", "Восстановить", "Wiederherstellen", "Restaurar", "Restaurer", "恢复"])
    }
    fn restore_source_missing(&self) -> Cow<'static, str> {
        self.pick([
            "Choose the backup to restore",
            "Выберите бэкап для восстановления",
            "Wählen Sie die wiederherzustellende Sicherung",
            "Seleccione la copia que desea restaurar",
            "Choisissez la sauvegarde à restaurer",
            "请选择要恢复的备份",
        ])
    }
    fn restore_dest_missing(&self) -> Cow<'static, str> {
        self.pick([
            "Choose the destination folder",
            "Выберите папку назначения",
            "Wählen Sie den Zielordner",
            "Seleccione la carpeta de destino",
            "Choisissez le dossier de destination",
            "请选择目标文件夹",
        ])
    }
    fn restore_subfolder_invalid(&self) -> Cow<'static, str> {
        self.pick([
            "Enter a valid subfolder name",
            "Введите корректное имя подпапки",
            "Geben Sie einen gültigen Unterordnernamen ein",
            "Introduzca un nombre de subcarpeta válido",
            "Saisissez un nom de sous-dossier valide",
            "请输入有效的子文件夹名称",
        ])
    }
    fn restore_unavailable(&self) -> Cow<'static, str> {
        self.pick([
            "Restore is not available: no restore backend is connected",
            "Восстановление недоступно: бэкенд восстановления не подключён",
            "Wiederherstellung nicht verfügbar: kein Backend verbunden",
            "Restauración no disponible: no hay backend conectado",
            "Restauration indisponible : aucun moteur connecté",
            "恢复不可用：未连接恢复后端",
        ])
    }
    fn restore_report_verified(&self) -> Cow<'static, str> {
        self.pick([
            "Checksums verified",
            "Контрольные суммы подтверждены",
            "Prüfsummen bestätigt",
            "Sumas de comprobación verificadas",
            "Sommes de contrôle vérifiées",
            "校验和已验证",
        ])
    }
    fn restore_report_unverified(&self) -> Cow<'static, str> {
        self.pick([
            "No checksum manifest found; integrity is not verified",
            "Манифест контрольных сумм не найден; целостность не проверена",
            "Kein Prüfsummen-Manifest gefunden; Integrität nicht geprüft",
            "No se encontró manifiesto de sumas; integridad sin verificar",
            "Aucun manifeste de sommes trouvé ; intégrité non vérifiée",
            "未找到校验清单；完整性未验证",
        ])
    }
    fn restore_no_conflicts(&self) -> Cow<'static, str> {
        self.pick([
            "No conflicting files",
            "Конфликтующих файлов нет",
            "Keine Dateikonflikte",
            "Sin archivos en conflicto",
            "Aucun fichier en conflit",
            "无冲突文件",
        ])
    }
    fn shutdown_title(&self) -> Cow<'static, str> {
        self.pick([
            "Operations are still running",
            "Операции ещё выполняются",
            "Vorgänge laufen noch",
            "Hay operaciones en curso",
            "Des opérations sont encore en cours",
            "操作仍在运行",
        ])
    }
    fn shutdown_body(&self, count: usize) -> String {
        match self.language {
            UiLanguage::En => format!("{count} operation(s) are still in progress. Closing now could leave files half-written."),
            UiLanguage::Ru => format!("Активных операций: {count}. Принудительное закрытие может повредить записываемые файлы."),
            UiLanguage::De => format!("{count} Vorgang/Vorgänge laufen noch. Sofortiges Schließen kann Dateien unvollständig hinterlassen."),
            UiLanguage::Es => format!("Hay {count} operación(es) en curso. Cerrar ahora puede dejar archivos a medio escribir."),
            UiLanguage::Fr => format!("{count} opération(s) encore en cours. Fermer maintenant risque de laisser des fichiers incomplets."),
            UiLanguage::Zh => format!("仍有 {count} 项操作正在进行。立即关闭可能导致文件写入不完整。"),
        }
    }
    fn shutdown_countdown_note(&self) -> Cow<'static, str> {
        self.pick([
            "A deletion countdown is active.",
            "Активен обратный отсчёт удаления.",
            "Ein Lösch-Countdown ist aktiv.",
            "Hay una cuenta atrás de eliminación activa.",
            "Un compte à rebours de suppression est actif.",
            "删除倒计时正在进行中。",
        ])
    }
    fn shutdown_drain_button(&self) -> Cow<'static, str> {
        self.pick([
            "Wait for completion and exit",
            "Дождаться завершения и выйти",
            "Auf Abschluss warten und beenden",
            "Esperar a que termine y salir",
            "Attendre la fin et quitter",
            "等待完成并退出",
        ])
    }
    fn shutdown_rollback_button(&self) -> Cow<'static, str> {
        self.pick([
            "Cancel safely, roll back and exit",
            "Безопасно прервать, откатить и выйти",
            "Sicher abbrechen, zurücksetzen und beenden",
            "Cancelar con seguridad, revertir y salir",
            "Annuler sûrement, annuler les changements et quitter",
            "安全取消、回滚并退出",
        ])
    }
    fn shutdown_stay_button(&self) -> Cow<'static, str> {
        self.pick([
            "Return to work",
            "Вернуться к работе",
            "Weiterarbeiten",
            "Volver al trabajo",
            "Revenir au travail",
            "返回工作",
        ])
    }
    fn shutdown_waiting(&self, count: usize) -> String {
        match self.language {
            UiLanguage::En => format!("Finishing {count} operation(s) before exit…"),
            UiLanguage::Ru => format!("Завершение операций ({count}) перед выходом…"),
            UiLanguage::De => format!("Beende {count} Vorgang/Vorgänge vor dem Schließen…"),
            UiLanguage::Es => format!("Finalizando {count} operación(es) antes de salir…"),
            UiLanguage::Fr => format!("Finalisation de {count} opération(s) avant de quitter…"),
            UiLanguage::Zh => format!("退出前正在完成 {count} 项操作…"),
        }
    }
    fn shutdown_rolling_back(&self, count: usize) -> String {
        match self.language {
            UiLanguage::En => format!("Rolling back {count} operation(s) before exit…"),
            UiLanguage::Ru => format!("Откат операций ({count}) перед выходом…"),
            UiLanguage::De => format!("Setze {count} Vorgang/Vorgänge vor dem Schließen zurück…"),
            UiLanguage::Es => format!("Revirtiendo {count} operación(es) antes de salir…"),
            UiLanguage::Fr => format!("Annulation de {count} opération(s) avant de quitter…"),
            UiLanguage::Zh => format!("退出前正在回滚 {count} 项操作…"),
        }
    }
    fn retry_failed_items_button(&self) -> Cow<'static, str> {
        self.pick([
            "Retry Failed Items",
            "Повторить проблемные файлы",
            "Fehlgeschlagene wiederholen",
            "Reintentar elementos fallidos",
            "Réessayer les éléments en échec",
            "重试失败项",
        ])
    }
    fn open_logs_dir_button(&self) -> Cow<'static, str> {
        self.pick([
            "Open logs folder",
            "Открыть папку логов",
            "Protokollordner öffnen",
            "Abrir carpeta de registros",
            "Ouvrir le dossier des journaux",
            "打开日志文件夹",
        ])
    }
    fn retry_failed_unavailable(&self) -> Cow<'static, str> {
        self.pick([
            "Retry is not available for this operation",
            "Повтор недоступен для этой операции",
            "Wiederholung für diesen Vorgang nicht verfügbar",
            "El reintento no está disponible para esta operación",
            "La nouvelle tentative n'est pas disponible pour cette opération",
            "此操作不支持重试",
        ])
    }
    fn recovery_banner_title(&self) -> Cow<'static, str> {
        self.pick([
            "Recovered after an unexpected exit",
            "Восстановлено после аварийного завершения",
            "Nach unerwartetem Beenden wiederhergestellt",
            "Recuperado tras un cierre inesperado",
            "Récupéré après un arrêt inattendu",
            "已在异常退出后恢复",
        ])
    }
    fn status_reconnecting(&self, attempt: u8, max_attempts: u8) -> String {
        let label = self.pick([
            "Reconnecting",
            "Переподключение",
            "Verbindung wird wiederhergestellt",
            "Reconectando",
            "Reconnexion",
            "正在重连",
        ]);
        format!("{label} ({attempt}/{max_attempts})")
    }
    fn status_failed(&self) -> Cow<'static, str> {
        self.pick(["Failed", "Ошибка", "Fehlgeschlagen", "Fallido", "Échec", "失败"])
    }
    fn expand_button(&self) -> Cow<'static, str> {
        self.pick([
            "Expand collector",
            "Развернуть коллектор",
            "Sammler erweitern",
            "Expandir colector",
            "Développer le collecteur",
            "展开收集器",
        ])
    }
    fn confirm_clear_collector_title(&self) -> Cow<'static, str> {
        self.pick([
            "Clear Collector",
            "Очистить коллектор",
            "Sammler leeren",
            "Vaciar colector",
            "Vider le collecteur",
            "清空收集器",
        ])
    }
    fn confirm_clear_collector_prompt(&self, count: usize) -> String {
        match self.language {
            UiLanguage::En => {
                let word = if count == 1 { "item" } else { "items" };
                format!("Are you sure you want to clear {count} {word} from the Collector?")
            }
            UiLanguage::Ru => {
                format!("Вы точно хотите очистить коллектор ({count} эл.)?")
            }
            UiLanguage::De => {
                format!("Möchten Sie den Sammler wirklich leeren ({count} Elemente)?")
            }
            UiLanguage::Es => {
                format!("¿Seguro que desea vaciar el colector ({count} elementos)?")
            }
            UiLanguage::Fr => {
                format!("Voulez-vous vraiment vider le collecteur ({count} éléments) ?")
            }
            UiLanguage::Zh => format!("确定要清空收集器中的 {count} 项吗？"),
        }
    }
    fn view_mode_diagram(&self) -> Cow<'static, str> {
        self.pick([
            "Diagram",
            "Диаграмма",
            "Diagramm",
            "Diagrama",
            "Diagramme",
            "图表",
        ])
    }
    fn view_mode_table(&self) -> Cow<'static, str> {
        self.pick(["Table", "Таблица", "Tabelle", "Tabla", "Tableau", "表格"])
    }
    fn table_search_hint(&self) -> Cow<'static, str> {
        self.pick([
            "Search by name…",
            "Поиск по имени…",
            "Nach Namen suchen…",
            "Buscar por nombre…",
            "Rechercher par nom…",
            "按名称搜索…",
        ])
    }
    fn table_col_name(&self) -> Cow<'static, str> {
        self.pick(["Name", "Имя", "Name", "Nombre", "Nom", "名称"])
    }
    fn table_col_type(&self) -> Cow<'static, str> {
        self.pick(["Type", "Тип", "Typ", "Tipo", "Type", "类型"])
    }
    fn table_col_size(&self) -> Cow<'static, str> {
        self.pick(["Size", "Размер", "Größe", "Tamaño", "Taille", "大小"])
    }
    fn table_col_created(&self) -> Cow<'static, str> {
        self.pick([
            "Date Created",
            "Дата создания",
            "Erstellt",
            "Fecha de creación",
            "Date de création",
            "创建日期",
        ])
    }
    fn table_col_modified(&self) -> Cow<'static, str> {
        self.pick([
            "Date Modified",
            "Дата изменения",
            "Geändert",
            "Fecha de modificación",
            "Date de modification",
            "修改日期",
        ])
    }
    fn table_col_owner(&self) -> Cow<'static, str> {
        self.pick([
            "Owner",
            "Владелец",
            "Eigentümer",
            "Propietario",
            "Propriétaire",
            "所有者",
        ])
    }
    fn table_type_folder(&self) -> Cow<'static, str> {
        self.pick(["Folder", "Папка", "Ordner", "Carpeta", "Dossier", "文件夹"])
    }
    fn table_deeper_levels_hint(&self, count: usize) -> String {
        match self.language {
            UiLanguage::En => format!("…  ({count} more inside — click to open)"),
            UiLanguage::Ru => format!("…  (внутри ещё {count} — нажмите для открытия)"),
            UiLanguage::De => format!("…  ({count} weitere — zum Öffnen klicken)"),
            UiLanguage::Es => format!("…  ({count} más dentro — clic para abrir)"),
            UiLanguage::Fr => format!("…  ({count} éléments — cliquer pour ouvrir)"),
            UiLanguage::Zh => format!("…  (内部还有 {count} 项 — 点击打开)"),
        }
    }
    fn table_no_matches(&self) -> Cow<'static, str> {
        self.pick([
            "No matching files or folders",
            "Совпадений не найдено",
            "Keine passenden Dateien oder Ordner",
            "No hay coincidencias",
            "Aucun résultat",
            "没有匹配项",
        ])
    }
    fn table_selected_count(&self, count: usize) -> String {
        match self.language {
            UiLanguage::En => format!("{count} selected"),
            UiLanguage::Ru => format!("Выбрано: {count}"),
            UiLanguage::De => format!("{count} ausgewählt"),
            UiLanguage::Es => format!("{count} seleccionados"),
            UiLanguage::Fr => format!("{count} sélectionnés"),
            UiLanguage::Zh => format!("已选择 {count} 项"),
        }
    }
}


