//! Persistent user preferences stored outside the application directory so
//! settings survive deleting or moving the program folder on Windows and Linux.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use troy_model::ThemeMode;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct UserPreferences {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme: Option<ThemeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_backup_dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task_queue_pos: Option<[i32; 2]>,
}

/// Returns the OS-standard per-user preferences file path outside the program directory:
/// - Windows: `%APPDATA%\Qzartec\TroyDiskAuditor\preferences.json`
///   (fallback `%LOCALAPPDATA%\Qzartec\TroyDiskAuditor\preferences.json`, then `%USERPROFILE%\.config\troy-disk-auditor\preferences.json`)
/// - Linux / Unix: `$XDG_CONFIG_HOME/troy-disk-auditor/preferences.json`
///   (fallback `$HOME/.config/troy-disk-auditor/preferences.json`)
#[must_use]
pub fn user_preferences_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for var in ["APPDATA", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                return Some(
                    PathBuf::from(base)
                        .join("Qzartec")
                        .join("TroyDiskAuditor")
                        .join("preferences.json"),
                );
            }
        }
        std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join(".config")
                    .join("troy-disk-auditor")
                    .join("preferences.json")
            })
    }

    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            let base = PathBuf::from(xdg);
            if base.is_absolute() {
                return Some(base.join("troy-disk-auditor").join("preferences.json"));
            }
        }
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join(".config")
                    .join("troy-disk-auditor")
                    .join("preferences.json")
            })
    }
}

/// Loads the saved theme preference from the OS-standard per-user location.
#[must_use]
pub fn load_theme_preference() -> Option<ThemeMode> {
    let path = user_preferences_path()?;
    load_theme_from_path(&path)
}

/// Loads the saved theme preference from an explicit file path.
#[must_use]
pub fn load_theme_from_path(path: &Path) -> Option<ThemeMode> {
    let raw = fs::read_to_string(path).ok()?;
    let prefs: UserPreferences = serde_json::from_str(&raw).ok()?;
    prefs.theme
}

/// Loads the last used backup destination directory from the OS-standard per-user location.
#[must_use]
pub fn load_backup_dir_preference() -> Option<PathBuf> {
    let path = user_preferences_path()?;
    load_backup_dir_from_path(&path)
}

/// Loads the last used backup destination directory from an explicit file path.
#[must_use]
pub fn load_backup_dir_from_path(path: &Path) -> Option<PathBuf> {
    let raw = fs::read_to_string(path).ok()?;
    let prefs: UserPreferences = serde_json::from_str(&raw).ok()?;
    prefs.last_backup_dir
}

/// Saves or clears the last used backup destination directory in the OS-standard per-user location.
///
/// # Errors
///
/// Returns an I/O error if the config directory cannot be created or written.
pub fn save_backup_dir_preference(dir: Option<&Path>) -> io::Result<()> {
    let Some(path) = user_preferences_path() else {
        return Ok(());
    };
    save_backup_dir_to_path(&path, dir)
}

/// Atomically writes or clears `last_backup_dir` in `path`.
///
/// # Errors
///
/// Returns an I/O error if parent directories or the preferences file cannot be written.
pub fn save_backup_dir_to_path(path: &Path, dir: Option<&Path>) -> io::Result<()> {
    update_preferences_at_path(path, |prefs| {
        prefs.last_backup_dir = dir.map(Path::to_path_buf);
    })
}

/// Loads the last saved Task Queue overlay position from the OS-standard per-user location.
#[must_use]
pub fn load_task_queue_pos_preference() -> Option<[f32; 2]> {
    let path = user_preferences_path()?;
    load_task_queue_pos_from_path(&path)
}

/// Loads the last saved Task Queue overlay position from an explicit file path.
#[must_use]
pub fn load_task_queue_pos_from_path(path: &Path) -> Option<[f32; 2]> {
    let raw = fs::read_to_string(path).ok()?;
    let prefs: UserPreferences = serde_json::from_str(&raw).ok()?;
    prefs.task_queue_pos.map(|[x, y]| [x as f32, y as f32])
}

/// Saves or clears the Task Queue overlay position in the OS-standard per-user location.
///
/// # Errors
///
/// Returns an I/O error if the config directory cannot be created or written.
pub fn save_task_queue_pos_preference(pos: Option<[f32; 2]>) -> io::Result<()> {
    let Some(path) = user_preferences_path() else {
        return Ok(());
    };
    save_task_queue_pos_to_path(&path, pos)
}

/// Atomically writes or clears `task_queue_pos` in `path`.
///
/// # Errors
///
/// Returns an I/O error if parent directories or the preferences file cannot be written.
pub fn save_task_queue_pos_to_path(path: &Path, pos: Option<[f32; 2]>) -> io::Result<()> {
    update_preferences_at_path(path, |prefs| {
        prefs.task_queue_pos = pos.map(|[x, y]| [x.round() as i32, y.round() as i32]);
    })
}

/// Saves the selected theme preference to the OS-standard per-user location.
///
/// # Errors
///
/// Returns an I/O error if the config directory cannot be created or written.
pub fn save_theme_preference(mode: ThemeMode) -> io::Result<()> {
    let Some(path) = user_preferences_path() else {
        return Ok(());
    };
    save_theme_to_path(&path, mode)
}

/// Atomically writes the selected theme preference to `path`.
///
/// # Errors
///
/// Returns an I/O error if parent directories or the preferences file cannot be written.
pub fn save_theme_to_path(path: &Path, mode: ThemeMode) -> io::Result<()> {
    update_preferences_at_path(path, |prefs| {
        prefs.theme = Some(mode);
    })
}

fn update_preferences_at_path(
    path: &Path,
    mutate: impl FnOnce(&mut UserPreferences),
) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut prefs = fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<UserPreferences>(&raw).ok())
        .unwrap_or_default();
    mutate(&mut prefs);

    let json = serde_json::to_string_pretty(&prefs)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let tmp_name = format!(
        ".preferences.{}.tmp",
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, format!("{json}\n"))?;
    if let Err(_rename_err) = fs::rename(&tmp_path, path) {
        // On Windows `fs::rename` fails if the destination already exists.
        let _ = fs::remove_file(path);
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    }
    Ok(())
}


