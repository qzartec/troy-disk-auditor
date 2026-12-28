use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use troy_model::{MotionPreset, SizeUnit, ThemeMode};
use troy_platform::{AtomicCommitOptions, AtomicFileTransaction};

pub const PREFERENCES_SCHEMA_VERSION: u32 = 1;
pub const PREFERENCES_FILENAME: &str = "preferences.json";
pub const SAVE_DEBOUNCE: Duration = Duration::from_millis(250);
const WRITE_FAILURE_BACKOFF: Duration = Duration::from_secs(2);

const fn default_schema_version() -> u32 {
    PREFERENCES_SCHEMA_VERSION
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct UserPreferences {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theme: Option<ThemeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_backup_dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task_queue_pos: Option<[i32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size_unit: Option<SizeUnit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion_preset: Option<MotionPreset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    soft_node_cap: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    table_col_widths: Option<[Option<u16>; 6]>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

impl Default for UserPreferences {
    fn default() -> Self {
        Self {
            schema_version: PREFERENCES_SCHEMA_VERSION,
            theme: None,
            last_backup_dir: None,
            task_queue_pos: None,
            size_unit: None,
            motion_preset: None,
            soft_node_cap: None,
            table_col_widths: None,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PreferencesSnapshot {
    pub theme: Option<ThemeMode>,
    pub last_backup_dir: Option<PathBuf>,
    pub task_queue_pos: Option<[f32; 2]>,
    pub size_unit: Option<SizeUnit>,
    pub motion_preset: Option<MotionPreset>,
    pub soft_node_cap: Option<usize>,
    pub table_col_widths: Option<[Option<f32>; 6]>,
}

impl PreferencesSnapshot {
    fn from_prefs(prefs: &UserPreferences) -> Self {
        Self {
            theme: prefs.theme,
            last_backup_dir: prefs.last_backup_dir.clone(),
            task_queue_pos: prefs.task_queue_pos.map(|[x, y]| [x as f32, y as f32]),
            size_unit: prefs.size_unit,
            motion_preset: prefs.motion_preset,
            soft_node_cap: prefs
                .soft_node_cap
                .and_then(|cap| usize::try_from(cap).ok())
                .filter(|cap| *cap > 0),
            table_col_widths: prefs
                .table_col_widths
                .map(|arr| arr.map(|w| w.map(f32::from))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreferencesRecoveryWarning {
    pub message: String,
    pub quarantined_path: Option<PathBuf>,
    pub restored_from_backup: bool,
}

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
                        .join(PREFERENCES_FILENAME),
                );
            }
        }
        std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join(".config")
                    .join("troy-disk-auditor")
                    .join(PREFERENCES_FILENAME)
            })
    }

    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            let base = PathBuf::from(xdg);
            if base.is_absolute() {
                return Some(base.join("troy-disk-auditor").join(PREFERENCES_FILENAME));
            }
        }
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join(".config")
                    .join("troy-disk-auditor")
                    .join(PREFERENCES_FILENAME)
            })
    }
}

#[must_use]
pub fn app_state_dir() -> Option<PathBuf> {
    user_preferences_path().and_then(|p| p.parent().map(Path::to_path_buf))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map_or_else(|| PREFERENCES_FILENAME.into(), std::ffi::OsStr::to_os_string);
    name.push(suffix);
    path.with_file_name(name)
}

fn backup_path(path: &Path) -> PathBuf {
    sibling_with_suffix(path, ".bak")
}

fn unix_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

enum ReadOutcome {
    Missing,
    Valid(Box<UserPreferences>),
    Corrupt(String),
    Unreadable(io::Error),
}

fn read_preferences(path: &Path) -> ReadOutcome {
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<UserPreferences>(&bytes) {
            Ok(prefs) => ReadOutcome::Valid(Box::new(prefs)),
            Err(err) => ReadOutcome::Corrupt(err.to_string()),
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => ReadOutcome::Missing,
        Err(err) => ReadOutcome::Unreadable(err),
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tx = AtomicFileTransaction::create(path)?;
    tx.write_all(bytes)?;
    tx.commit(AtomicCommitOptions::default())?;
    Ok(())
}

fn quarantine_corrupt(path: &Path) -> io::Result<PathBuf> {
    let ts = unix_ts();
    let mut attempt = 0u32;
    loop {
        let suffix = if attempt == 0 {
            format!(".corrupt.{ts}")
        } else {
            format!(".corrupt.{ts}.{attempt}")
        };
        let target = sibling_with_suffix(path, &suffix);
        if !target.exists() {
            fs::rename(path, &target)?;
            return Ok(target);
        }
        attempt += 1;
        if attempt > 1000 {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "no free quarantine file name",
            ));
        }
    }
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn recover_corrupt(
    path: &Path,
    parse_error: &str,
) -> (UserPreferences, PreferencesRecoveryWarning) {
    let quarantined = quarantine_corrupt(path);
    let quarantined_path = quarantined.as_ref().ok().cloned();
    let quarantine_note = match &quarantined {
        Ok(target) => format!("moved to {}", file_label(target)),
        Err(err) => format!("could not be moved aside ({err})"),
    };

    let bak = backup_path(path);
    if let ReadOutcome::Valid(prefs) = read_preferences(&bak) {
        let prefs = *prefs;
        let restored_bytes = serde_json::to_vec_pretty(&prefs).map(|mut b| {
            b.push(b'\n');
            b
        });
        let write_note = match restored_bytes {
            Ok(bytes) => match atomic_write(path, &bytes) {
                Ok(()) => String::new(),
                Err(err) => format!(" (rewriting failed: {err})"),
            },
            Err(err) => format!(" (rewriting failed: {err})"),
        };
        let warning = PreferencesRecoveryWarning {
            message: format!(
                "{PREFERENCES_FILENAME} was corrupt ({parse_error}) and {quarantine_note}; settings were restored from {}{write_note}",
                file_label(&bak)
            ),
            quarantined_path,
            restored_from_backup: true,
        };
        return (prefs, warning);
    }

    let warning = PreferencesRecoveryWarning {
        message: format!(
            "{PREFERENCES_FILENAME} was corrupt ({parse_error}) and {quarantine_note}; no valid backup was found, defaults are in use"
        ),
        quarantined_path,
        restored_from_backup: false,
    };
    (UserPreferences::default(), warning)
}

fn load_at_startup(path: &Path) -> LoadedStartup {
    match read_preferences(path) {
        ReadOutcome::Missing => LoadedStartup {
            prefs: UserPreferences::default(),
            warning: None,
            read_failed: false,
        },
        ReadOutcome::Valid(prefs) => LoadedStartup {
            prefs: *prefs,
            warning: None,
            read_failed: false,
        },
        ReadOutcome::Corrupt(parse_error) => {
            let (prefs, warning) = recover_corrupt(path, &parse_error);
            LoadedStartup {
                prefs,
                warning: Some(warning),
                read_failed: false,
            }
        }
        ReadOutcome::Unreadable(err) => LoadedStartup {
            prefs: UserPreferences::default(),
            warning: Some(PreferencesRecoveryWarning {
                message: format!(
                    "{PREFERENCES_FILENAME} could not be read ({err}); defaults are in use and the file will not be overwritten"
                ),
                quarantined_path: None,
                restored_from_backup: false,
            }),
            read_failed: true,
        },
    }
}

struct LoadedStartup {
    prefs: UserPreferences,
    warning: Option<PreferencesRecoveryWarning>,
    read_failed: bool,
}

fn write_preferences(path: &Path, prefs: &UserPreferences) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    if let Ok(existing) = fs::read(path) {
        if serde_json::from_slice::<UserPreferences>(&existing).is_ok() {
            let _ = atomic_write(&backup_path(path), &existing);
        }
    }
    let mut json = serde_json::to_vec_pretty(prefs)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    json.push(b'\n');
    atomic_write(path, &json)
}

struct State {
    prefs: UserPreferences,
    dirty: bool,
    closed: bool,
}

struct Shared {
    path: Option<PathBuf>,
    read_failed: bool,
    state: Mutex<State>,
    wake: Condvar,
    write_lock: Mutex<()>,
    last_error: Mutex<Option<String>>,
}

impl Shared {
    fn persist(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let _write_guard = lock(&self.write_lock);
        let prefs = {
            let mut state = lock(&self.state);
            if !state.dirty {
                return Ok(());
            }
            state.dirty = false;
            state.prefs.clone()
        };
        let result = if self.read_failed {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "preferences file was unreadable at startup and is not overwritten",
            ))
        } else {
            write_preferences(path, &prefs)
        };
        if let Err(err) = &result {
            *lock(&self.last_error) = Some(err.to_string());
            lock(&self.state).dirty = true;
        }
        result
    }

    fn run_writer(&self) {
        loop {
            let mut state = lock(&self.state);
            while !state.dirty && !state.closed {
                state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            if state.closed {
                return;
            }
            let (state, _) = self
                .wake
                .wait_timeout_while(state, SAVE_DEBOUNCE, |s| !s.closed)
                .unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return;
            }
            drop(state);
            if self.persist().is_err() {
                let state = lock(&self.state);
                let _ = self
                    .wake
                    .wait_timeout_while(state, WRITE_FAILURE_BACKOFF, |s| !s.closed)
                    .unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

pub struct PreferencesStore {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
    has_worker: bool,
}

impl PreferencesStore {
    #[must_use]
    pub fn open_default() -> (Arc<Self>, Option<PreferencesRecoveryWarning>) {
        Self::open_optional(user_preferences_path())
    }

    #[must_use]
    pub fn open_at(path: PathBuf) -> (Arc<Self>, Option<PreferencesRecoveryWarning>) {
        Self::open_optional(Some(path))
    }

    #[must_use]
    pub fn open_optional(path: Option<PathBuf>) -> (Arc<Self>, Option<PreferencesRecoveryWarning>) {
        let loaded = path.as_deref().map_or(
            LoadedStartup {
                prefs: UserPreferences::default(),
                warning: None,
                read_failed: false,
            },
            load_at_startup,
        );
        let shared = Arc::new(Shared {
            path,
            read_failed: loaded.read_failed,
            state: Mutex::new(State {
                prefs: loaded.prefs,
                dirty: false,
                closed: false,
            }),
            wake: Condvar::new(),
            write_lock: Mutex::new(()),
            last_error: Mutex::new(None),
        });
        let worker_shared = Arc::clone(&shared);
        let worker = if shared.path.is_some() {
            thread::Builder::new()
                .name("troy-prefs-writer".to_string())
                .spawn(move || worker_shared.run_writer())
                .ok()
        } else {
            None
        };
        let store = Arc::new(Self {
            shared,
            has_worker: worker.is_some(),
            worker: Mutex::new(worker),
        });
        (store, loaded.warning)
    }

    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.shared.path.as_deref()
    }

    #[must_use]
    pub fn snapshot(&self) -> PreferencesSnapshot {
        PreferencesSnapshot::from_prefs(&lock(&self.shared.state).prefs)
    }

    fn update(&self, mutate: impl FnOnce(&mut UserPreferences)) {
        {
            let mut state = lock(&self.shared.state);
            if state.closed {
                return;
            }
            mutate(&mut state.prefs);
            state.dirty = true;
            self.shared.wake.notify_all();
        }
        if !self.has_worker {
            let _ = self.shared.persist();
        }
    }

    pub fn set_theme(&self, mode: ThemeMode) {
        self.update(|p| p.theme = Some(mode));
    }

    pub fn set_last_backup_dir(&self, dir: Option<&Path>) {
        let owned = dir.map(Path::to_path_buf);
        self.update(|p| p.last_backup_dir = owned);
    }

    pub fn set_task_queue_pos(&self, pos: Option<[f32; 2]>) {
        let rounded = match pos {
            Some([x, y]) if x.is_finite() && y.is_finite() => {
                Some(Some([x.round() as i32, y.round() as i32]))
            }
            Some(_) => None,
            None => Some(None),
        };
        if let Some(value) = rounded {
            self.update(|p| p.task_queue_pos = value);
        }
    }

    pub fn set_table_col_widths(&self, widths: [Option<f32>; 6]) {
        let converted: [Option<u16>; 6] = widths.map(|w| {
            w.filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| v.round().clamp(40.0, 2000.0) as u16)
        });
        let value = if converted.iter().any(Option::is_some) {
            Some(converted)
        } else {
            None
        };
        self.update(|p| p.table_col_widths = value);
    }

    pub fn set_size_unit(&self, unit: SizeUnit) {
        self.update(|p| p.size_unit = Some(unit));
    }

    pub fn set_motion_preset(&self, preset: MotionPreset) {
        self.update(|p| p.motion_preset = Some(preset));
    }

    pub fn flush(&self) -> io::Result<()> {
        self.shared.persist()
    }

    #[must_use]
    pub fn take_write_error(&self) -> Option<String> {
        lock(&self.shared.last_error).take()
    }
}

impl Drop for PreferencesStore {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.shared.state);
            state.closed = true;
            self.shared.wake.notify_all();
        }
        let handle = lock(&self.worker).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        let _ = self.shared.persist();
    }
}


