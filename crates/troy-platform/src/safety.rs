//! Protected system path policies for Windows and Linux (Fedora).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use troy_model::CollectorRejectReason;

/// Target operating system ruleset used by [`check_protected_path`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetOs {
    Windows,
    Linux,
}

impl TargetOs {
    /// Returns the OS ruleset matching the current compilation target.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// Checks whether `path` is a protected operating system path that must never
/// be staged for deletion or deleted.
///
/// # Errors
///
/// Returns [`CollectorRejectReason::ProtectedSystemPath`] if `path` matches a
/// protected root or system directory for the given `os` and `user_home`.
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
    let norm = normalize_windows_path(raw);
    if norm.is_empty() {
        return true;
    }

    // Drive roots like "c:\" or "d:\".
    if is_windows_drive_root(&norm) {
        return true;
    }

    // Strip leading "c:" for relative-to-drive checks when present.
    let after_drive = if norm.len() >= 2 && norm.as_bytes()[1] == b':' {
        &norm[2..]
    } else {
        norm.as_str()
    };

    // Exact-match root entries (e.g. Users root, pagefile.sys, bootmgr).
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

    // Protected trees (the directory itself and everything beneath it).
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

    // User profile root (exact match only; files inside home are allowed).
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

    // Exact root matches (subpaths like /tmp/foo or /var/cache/dnf/a.rpm are allowed).
    const EXACT_PROTECTED: &[&str] = &["/var", "/var/lib", "/home", "/opt", "/tmp"];
    if EXACT_PROTECTED.contains(&norm.as_str()) {
        return true;
    }

    // Protected directory trees (exact match and all descendants).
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

/// Normalizes a Windows path for case-insensitive comparison.
/// Strips `\\?\`, `\\.\`, and `\\?\UNC\` prefixes, replaces `/` with `\`,
/// resolves `.` and `..` segments, and trims Windows-ignored trailing dots/spaces
/// on path components so aliases like `C:\Windows.` cannot bypass protection.
#[must_use]
pub fn normalize_windows_path(raw: &str) -> String {
    let mut s = raw.trim().replace('/', "\\");
    let mut is_unc = false;
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case("unc\\") {
            s = format!("\\\\{}", &rest[4..]);
            is_unc = true;
        } else {
            s = rest.to_string();
        }
    } else if let Some(rest) = s.strip_prefix("\\\\.\\") {
        s = rest.to_string();
    } else if s.starts_with("\\\\") {
        is_unc = true;
    }

    let lowered = s.to_ascii_lowercase();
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
        // Win32 silently strips trailing spaces and dots from path segments.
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

/// Normalizes a POSIX path by resolving `.` and `..` segments and collapsing
/// duplicate slashes.
#[must_use]
pub fn normalize_linux_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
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

/// Policy deciding whether a path may be deleted.
pub trait SystemPathsPolicy: Send + Sync {
    /// Checks `path` and returns `Err(CollectorRejectReason::ProtectedSystemPath)`
    /// if deletion is forbidden.
    ///
    /// # Errors
    ///
    /// Returns [`CollectorRejectReason`] when `path` is protected.
    fn check(&self, path: &Path) -> Result<(), CollectorRejectReason>;

    /// Convenience predicate returning `true` when `path` is protected.
    fn is_protected(&self, path: &Path) -> bool {
        self.check(path).is_err()
    }
}

/// Operating-system backed [`SystemPathsPolicy`].
#[derive(Debug, Clone)]
pub struct OsSystemPathsPolicy {
    os: TargetOs,
    user_home: Option<PathBuf>,
}

impl OsSystemPathsPolicy {
    /// Creates a policy for the specified `os` and optional `user_home`.
    #[must_use]
    pub fn new(os: TargetOs, user_home: Option<PathBuf>) -> Self {
        Self { os, user_home }
    }

    /// Creates a policy for the current OS using `USERPROFILE` or `HOME`.
    #[must_use]
    pub fn current() -> Self {
        let os = TargetOs::current();
        let user_home = match os {
            TargetOs::Windows => std::env::var_os("USERPROFILE").map(PathBuf::from),
            TargetOs::Linux => std::env::var_os("HOME").map(PathBuf::from),
        };
        Self { os, user_home }
    }

    /// Returns the target OS ruleset.
    #[must_use]
    pub const fn os(&self) -> TargetOs {
        self.os
    }

    /// Returns the configured user home directory, if any.
    #[must_use]
    pub fn user_home(&self) -> Option<&Path> {
        self.user_home.as_deref()
    }
}

impl SystemPathsPolicy for OsSystemPathsPolicy {
    fn check(&self, path: &Path) -> Result<(), CollectorRejectReason> {
        check_protected_path(path, self.os, self.user_home.as_deref())
    }
}

/// Deterministic in-memory [`SystemPathsPolicy`] for tests.
#[derive(Debug, Clone, Default)]
pub struct MockSystemPathsPolicy {
    protected: HashSet<PathBuf>,
}

impl MockSystemPathsPolicy {
    /// Creates a mock policy rejecting exactly the paths in `protected`.
    #[must_use]
    pub fn new(protected: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            protected: protected.into_iter().collect(),
        }
    }

    /// Creates a mock policy that allows every path.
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


