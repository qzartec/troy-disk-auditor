use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use troy_model::path_norm::{classify_windows_path_bytes, WindowsPathKind};
use troy_model::CollectorRejectReason;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetOs {
    Windows,
    Linux,
}

impl TargetOs {
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

pub fn check_protected_path(
    path: &Path,
    os: TargetOs,
    user_home: Option<&Path>,
) -> Result<(), CollectorRejectReason> {
    let raw = path.to_string_lossy();
    let is_protected = match os {
        TargetOs::Windows => is_protected_windows(&raw, user_home),
        TargetOs::Linux => is_protected_linux(&raw, user_home),
    };
    if is_protected {
        Err(CollectorRejectReason::ProtectedSystemPath)
    } else {
        Ok(())
    }
}

fn is_protected_windows(raw: &str, user_home: Option<&Path>) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }

    match classify_windows_path_bytes(trimmed) {
        WindowsPathKind::BlockedDeviceNamespace { .. }
        | WindowsPathKind::MalformedExtendedEmpty => return true,
        _ => {}
    }

    let norm = normalize_windows_path(trimmed);
    if norm.is_empty() {
        return true;
    }

    if is_windows_drive_root(&norm) {
        return true;
    }

    let after_drive = if norm.len() >= 2 && norm.as_bytes()[1] == b':' {
        &norm[2..]
    } else {
        norm.as_str()
    };

    const EXACT_PROTECTED: &[&str] = &[
        "\\users",
        "\\pagefile.sys",
        "\\hiberfil.sys",
        "\\swapfile.sys",
        "\\bootmgr",
    ];
    if EXACT_PROTECTED.contains(&after_drive) {
        return true;
    }

    const PREFIX_PROTECTED: &[&str] = &[
        "\\windows",
        "\\program files",
        "\\program files (x86)",
        "\\programdata",
        "\\system volume information",
        "\\recovery",
        "\\$recycle.bin",
    ];
    for prefix in PREFIX_PROTECTED {
        if matches_path_or_descendant(after_drive, prefix, '\\') {
            return true;
        }
    }

    if let Some(home) = user_home {
        let home_norm = normalize_windows_path(&home.to_string_lossy());
        if !home_norm.is_empty() && norm == home_norm {
            return true;
        }
    }

    false
}

fn is_protected_linux(raw: &str, user_home: Option<&Path>) -> bool {
    let norm = normalize_linux_path(raw);
    if norm.is_empty() || norm == "/" {
        return true;
    }

    const EXACT_PROTECTED: &[&str] = &["/var", "/var/lib", "/home", "/opt", "/tmp"];
    if EXACT_PROTECTED.contains(&norm.as_str()) {
        return true;
    }

    const PREFIX_PROTECTED: &[&str] = &[
        "/boot",
        "/boot/efi",
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/etc",
        "/run",
        "/dev",
        "/proc",
        "/sys",
        "/root",
    ];
    for prefix in PREFIX_PROTECTED {
        if matches_path_or_descendant(&norm, prefix, '/') {
            return true;
        }
    }

    if let Some(home) = user_home {
        let home_norm = normalize_linux_path(&home.to_string_lossy());
        if !home_norm.is_empty() && norm == home_norm {
            return true;
        }
    }

    false
}

fn matches_path_or_descendant(path: &str, prefix: &str, sep: char) -> bool {
    if path == prefix {
        return true;
    }
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with(sep))
}

fn is_windows_drive_root(norm: &str) -> bool {
    let bytes = norm.as_bytes();
    (bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || (bytes.len() == 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\')
}

#[must_use]
pub fn normalize_windows_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let (body, is_unc) = match classify_windows_path_bytes(trimmed) {
        WindowsPathKind::ExtendedUnc {
            server_and_share_tail,
        }
        | WindowsPathKind::StandardUnc {
            server_and_share_tail,
        } => (server_and_share_tail.replace('/', "\\"), true),
        WindowsPathKind::ExtendedDrive { path_tail, .. } => (path_tail.replace('/', "\\"), false),
        WindowsPathKind::ExtendedVolumeGuid { guid_and_tail } => {
            (guid_and_tail.replace('/', "\\"), false)
        }
        WindowsPathKind::StandardLocalOrRelative { raw } => (raw.replace('/', "\\"), false),
        WindowsPathKind::BlockedDeviceNamespace { .. }
        | WindowsPathKind::MalformedExtendedEmpty => return String::new(),
    };

    let lowered = body.to_lowercase();
    if lowered.is_empty() {
        return String::new();
    }

    let (drive, rest) = if !is_unc
        && lowered.len() >= 2
        && lowered.as_bytes()[0].is_ascii_alphabetic()
        && lowered.as_bytes()[1] == b':'
    {
        (&lowered[..2], &lowered[2..])
    } else {
        ("", lowered.as_str())
    };

    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split('\\') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            let _ = stack.pop();
            continue;
        }
        let cleaned = seg.trim_end_matches([' ', '.']);
        if cleaned.is_empty() {
            continue;
        }
        stack.push(cleaned);
    }

    if !drive.is_empty() {
        if stack.is_empty() {
            format!("{drive}\\")
        } else {
            format!("{drive}\\{}", stack.join("\\"))
        }
    } else if is_unc {
        if stack.is_empty() {
            "\\\\".to_string()
        } else {
            format!("\\\\{}", stack.join("\\"))
        }
    } else if stack.is_empty() {
        if lowered.starts_with('\\') {
            "\\".to_string()
        } else {
            String::new()
        }
    } else {
        format!("\\{}", stack.join("\\"))
    }
}

#[must_use]
pub fn normalize_linux_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut stack: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                let _ = stack.pop();
            }
            other => stack.push(other),
        }
    }

    if stack.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", stack.join("/"))
    }
}

fn canonicalize_or_resolve_parent(path: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }

    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path;
    while let Some(name) = cursor.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            break;
        };
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            let mut resolved = canon_parent;
            for seg in tail.into_iter().rev() {
                resolved.push(seg);
            }
            return Some(resolved);
        }
        cursor = parent;
    }

    if path.is_relative() {
        if let Ok(cwd) = std::env::current_dir() {
            let mut combined = cwd;
            for comp in path.components() {
                match comp {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        combined.pop();
                    }
                    Component::Normal(seg) => combined.push(seg),
                    _ => {}
                }
            }
            return Some(combined);
        }
    }
    None
}

#[cfg(windows)]
fn expand_windows_long_path(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut buf = vec![0u16; 512];
    let len = unsafe { GetLongPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 {
        return None;
    }
    let final_len = if (len as usize) >= buf.len() {
        buf.resize(len as usize + 1, 0);
        unsafe { GetLongPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) }
    } else {
        len
    };
    if final_len == 0 || (final_len as usize) >= buf.len() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(
        &buf[..final_len as usize],
    )))
}

#[cfg(windows)]
fn resolve_user_home_from_env(
    userprofile: Option<std::ffi::OsString>,
    homedrive: Option<std::ffi::OsString>,
    homepath: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    if let Some(p) = userprofile.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    if let (Some(drive), Some(path)) = (homedrive, homepath) {
        if !drive.is_empty() && !path.is_empty() {
            let mut combined = drive;
            combined.push(path);
            return Some(PathBuf::from(combined));
        }
    }
    None
}

#[cfg(windows)]
fn resolve_system_user_home() -> Option<PathBuf> {
    resolve_user_home_from_env(
        std::env::var_os("USERPROFILE"),
        std::env::var_os("HOMEDRIVE"),
        std::env::var_os("HOMEPATH"),
    )
    .or_else(resolve_windows_known_folder_profile)
}

#[cfg(windows)]
fn resolve_windows_known_folder_profile() -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const FOLDERID_PROFILE: Guid = Guid {
        data1: 0x5E6C_858F,
        data2: 0x0E22,
        data3: 0x4760,
        data4: [0x9A, 0xFE, 0xEA, 0x33, 0x17, 0xB6, 0x71, 0x73],
    };

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(
            rfid: *const Guid,
            dw_flags: u32,
            h_token: *mut c_void,
            ppsz_path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(pv: *mut c_void);
    }

    let mut raw_ptr: *mut u16 = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_PROFILE, 0, std::ptr::null_mut(), &mut raw_ptr) };
    if hr < 0 || raw_ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    while unsafe { *raw_ptr.add(len) } != 0 {
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(raw_ptr, len) };
    let path = PathBuf::from(std::ffi::OsString::from_wide(slice));
    unsafe { CoTaskMemFree(raw_ptr.cast()) };
    if path.as_os_str().is_empty() {
        None
    } else {
        Some(path)
    }
}

#[cfg(not(windows))]
fn resolve_system_user_home() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    #[cfg(unix)]
    {
        let uid = rustix::process::geteuid().as_raw();
        if let Ok(passwd) = std::fs::read_to_string("/etc/passwd") {
            let uid_str = uid.to_string();
            for line in passwd.lines() {
                let mut fields = line.split(':');
                let _user = fields.next();
                let _pw = fields.next();
                let f_uid = fields.next();
                let _gid = fields.next();
                let _gecos = fields.next();
                let f_home = fields.next();
                if f_uid == Some(uid_str.as_str()) {
                    if let Some(home) = f_home.filter(|h| !h.is_empty()) {
                        return Some(PathBuf::from(home));
                    }
                }
            }
        }
    }
    None
}

pub trait SystemPathsPolicy: Send + Sync {
    fn check(&self, path: &Path) -> Result<(), CollectorRejectReason>;

    fn is_protected(&self, path: &Path) -> bool {
        self.check(path).is_err()
    }
}

#[derive(Debug, Clone)]
pub struct OsSystemPathsPolicy {
    os: TargetOs,
    user_home: Option<PathBuf>,
}

impl OsSystemPathsPolicy {
    #[must_use]
    pub fn new(os: TargetOs, user_home: Option<PathBuf>) -> Self {
        Self { os, user_home }
    }

    #[must_use]
    pub fn current() -> Self {
        let os = TargetOs::current();
        let user_home = resolve_system_user_home();
        Self { os, user_home }
    }

    #[must_use]
    pub const fn os(&self) -> TargetOs {
        self.os
    }

    #[must_use]
    pub fn user_home(&self) -> Option<&Path> {
        self.user_home.as_deref()
    }
}

impl SystemPathsPolicy for OsSystemPathsPolicy {
    fn check(&self, path: &Path) -> Result<(), CollectorRejectReason> {
        check_protected_path(path, self.os, self.user_home.as_deref())?;

        if self.os == TargetOs::current() {
            #[cfg(windows)]
            if let Some(long_path) = expand_windows_long_path(path) {
                check_protected_path(&long_path, self.os, self.user_home.as_deref())?;
            }

            if let Some(resolved) = canonicalize_or_resolve_parent(path) {
                check_protected_path(&resolved, self.os, self.user_home.as_deref())?;
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct MockSystemPathsPolicy {
    protected: HashSet<PathBuf>,
}

impl MockSystemPathsPolicy {
    #[must_use]
    pub fn new(protected: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            protected: protected.into_iter().collect(),
        }
    }

    #[must_use]
    pub fn allow_all() -> Self {
        Self::default()
    }
}

impl SystemPathsPolicy for MockSystemPathsPolicy {
    fn check(&self, path: &Path) -> Result<(), CollectorRejectReason> {
        if self.protected.contains(path) {
            Err(CollectorRejectReason::ProtectedSystemPath)
        } else {
            Ok(())
        }
    }
}


