use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::safety::SystemPathsPolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeleteMode {
    Permanent,
    SystemTrash,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeleteBatchReport {
    pub succeeded: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub total_freed_bytes: u64,
}

pub trait TrashProvider: Send + Sync {
    fn move_to_trash(&self, path: &Path) -> Result<(), String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct OsTrashProvider;

impl TrashProvider for OsTrashProvider {
    fn move_to_trash(&self, path: &Path) -> Result<(), String> {
        os_move_to_trash(path)
    }
}

#[cfg(windows)]
fn os_move_to_trash(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
        SHFILEOPSTRUCTW,
    };

    if !path.exists() {
        return Err(format!("path does not exist: {}", path.display()));
    }

    let wide = encode_double_nul_utf16(path);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: wide.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };

    let rc = unsafe { SHFileOperationW(&mut op) };
    check_sh_file_op_result(rc, op.fAnyOperationsAborted)
}

#[cfg(any(windows, test))]
fn encode_double_nul_utf16(path: &Path) -> Vec<u16> {
    let mut wide: Vec<u16> = {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str().encode_wide().collect()
        }
        #[cfg(not(windows))]
        {
            path.as_os_str().to_string_lossy().encode_utf16().collect()
        }
    };
    const EXT_PREFIX: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    const UNC_PREFIX: [u16; 8] = [
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'\\' as u16,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        b'\\' as u16,
    ];
    if wide.len() >= UNC_PREFIX.len()
        && wide[..4] == EXT_PREFIX
        && wide[4..8]
            .iter()
            .zip(&UNC_PREFIX[4..8])
            .all(|(&a, &b)| a.to_le_bytes()[0].eq_ignore_ascii_case(&(b as u8)) && a < 128)
    {
        let mut unc = vec![b'\\' as u16, b'\\' as u16];
        unc.extend_from_slice(&wide[8..]);
        wide = unc;
    } else if wide.starts_with(&EXT_PREFIX) {
        wide.drain(..4);
    }
    wide.push(0);
    wide.push(0);
    wide
}

#[cfg(any(windows, test))]
fn check_sh_file_op_result(rc: i32, aborted: i32) -> Result<(), String> {
    if rc == 0 && aborted == 0 {
        Ok(())
    } else {
        Err(format!("SHFileOperationW failed with code {rc}"))
    }
}

#[cfg(not(windows))]
fn os_move_to_trash(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("path does not exist: {}", path.display()));
    }
    let trash_dir = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .ok_or_else(|| "unable to locate XDG Trash directory".to_string())?
        .join("Trash/files");
    std::fs::create_dir_all(&trash_dir).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .ok_or_else(|| "path has no file name".to_string())?;
    let mut dest = trash_dir.join(name);
    if dest.exists() {
        let base = name.to_string_lossy();
        for suffix in 2u32..10_000 {
            let candidate = trash_dir.join(format!("{base}.{suffix}"));
            if !candidate.exists() {
                dest = candidate;
                break;
            }
        }
    }
    std::fs::rename(path, dest).map_err(|e| e.to_string())
}

#[derive(Debug, Default)]
pub struct MockTrashProvider {
    trashed: Mutex<Vec<PathBuf>>,
    failures: Mutex<HashMap<PathBuf, String>>,
}

impl MockTrashProvider {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fail_for(&self, path: impl Into<PathBuf>, message: impl Into<String>) {
        if let Ok(mut map) = self.failures.lock() {
            map.insert(path.into(), message.into());
        }
    }

    #[must_use]
    pub fn trashed_paths(&self) -> Vec<PathBuf> {
        self.trashed.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

impl TrashProvider for MockTrashProvider {
    fn move_to_trash(&self, path: &Path) -> Result<(), String> {
        if let Ok(map) = self.failures.lock() {
            if let Some(msg) = map.get(path) {
                return Err(msg.clone());
            }
        }
        if let Ok(mut list) = self.trashed.lock() {
            list.push(path.to_path_buf());
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DeletionService;

impl DeletionService {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[must_use]
    pub fn delete_paths(
        &self,
        items: &[(PathBuf, u64)],
        mode: DeleteMode,
        policy: &dyn SystemPathsPolicy,
        trash: &dyn TrashProvider,
    ) -> DeleteBatchReport {
        let mut report = DeleteBatchReport::default();

        for (path, estimated_bytes) in items {
            if let Err(reason) = policy.check(path) {
                report.failed.push((path.clone(), reason.to_string()));
                continue;
            }
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                if !is_reparse_or_symlink(&meta) {
                    if let Ok(canon) = std::fs::canonicalize(path) {
                        if let Err(reason) = policy.check(&canon) {
                            report.failed.push((path.clone(), reason.to_string()));
                            continue;
                        }
                    }
                }
            }

            let result = match mode {
                DeleteMode::Permanent => remove_permanently(path),
                DeleteMode::SystemTrash => trash.move_to_trash(path),
            };

            match result {
                Ok(()) => {
                    report.succeeded.push(path.clone());
                    report.total_freed_bytes =
                        report.total_freed_bytes.saturating_add(*estimated_bytes);
                }
                Err(msg) => {
                    report.failed.push((path.clone(), msg));
                }
            }
        }

        report
    }
}

pub(crate) fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(crate) fn remove_permanently(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    let is_link = is_reparse_or_symlink(&meta);
    let res = if is_link {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
            if (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0 {
                std::fs::remove_dir(path)
            } else {
                std::fs::remove_file(path)
            }
        }
        #[cfg(not(windows))]
        {
            std::fs::remove_file(path)
        }
    } else if meta.file_type().is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    res.map_err(|e| format!("cannot remove {}: {e}", path.display()))
}


