use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use troy_model::diagnostics::OperationStage;
use troy_model::path_norm::extract_unc_share_root_safe;

use crate::retry_engine::{execute_with_retry, RetryProfile};
use crate::safety::SystemPathsPolicy;

pub const TRASH_UNAVAILABLE_PREFIX: &str = "TrashUnavailableOnVolume";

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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SafeRemoveReport {
    pub removed_files: u64,
    pub removed_dirs: u64,
    pub freed_bytes: u64,
    pub failed: Vec<(PathBuf, String)>,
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

#[must_use]
pub const fn is_recycle_unavailable_hresult(hr: i32) -> bool {
    let code = hr as u32;
    matches!(
        code,
        0x8027_0022
            | 0x8027_0023
            | 0x8027_0024
            | 0x8027_0025
            | 0x8027_0026
            | 0x8007_0011
            | 0x8007_0032
    )
}

#[must_use]
pub fn format_trashinfo_contents(original_path: &str, unix_secs: u64) -> String {
    let encoded = percent_encode_trash_path(original_path);
    let stamp = format_iso8601_utc(unix_secs);
    format!("[Trash Info]\nPath={encoded}\nDeletionDate={stamp}\n")
}

#[must_use]
pub fn percent_encode_trash_path(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

fn format_iso8601_utc(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

fn civil_from_days(days_since_unix_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_unix_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

#[cfg(windows)]
fn com_trash_err(op: &str, hr: i32) -> String {
    format!("{TRASH_UNAVAILABLE_PREFIX}: {op} failed (HRESULT 0x{:08X})", hr as u32)
}

#[cfg(windows)]
fn os_move_to_trash(path: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    if extract_unc_share_root_safe(&path.to_string_lossy()).is_some() {
        return Err(format!(
            "{TRASH_UNAVAILABLE_PREFIX}: Recycle Bin is not supported on UNC network paths ({})",
            path.display()
        ));
    }

    if fs::symlink_metadata(path).is_err() {
        return Err(format!("path does not exist: {}", path.display()));
    }

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const CLSID_FILE_OPERATION: Guid = Guid {
        data1: 0x3AD0_5575,
        data2: 0x8857,
        data3: 0x4850,
        data4: [0x92, 0x77, 0x11, 0xB8, 0x5B, 0xDB, 0x8E, 0x09],
    };
    const IID_IFILE_OPERATION: Guid = Guid {
        data1: 0x947A_AB5F,
        data2: 0x0A5C,
        data3: 0x4C13,
        data4: [0xB4, 0xD6, 0x4B, 0xF7, 0x83, 0x6F, 0xC9, 0xF8],
    };
    const IID_ISHELL_ITEM: Guid = Guid {
        data1: 0x4382_6D1E,
        data2: 0xE718,
        data3: 0x42EE,
        data4: [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE],
    };

    const CLSCTX_ALL: u32 = 0x17;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;
    const FOF_SILENT: u32 = 0x0004;
    const FOF_NOCONFIRMATION: u32 = 0x0010;
    const FOF_ALLOWUNDO: u32 = 0x0040;
    const FOF_NOERRORUI: u32 = 0x0400;
    const FOFX_RECYCLEONDELETE: u32 = 0x0008_0000;

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHCreateItemFromParsingName(
            psz_path: *const u16,
            pbc: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    struct ComInitGuard {
        should_uninit: bool,
    }
    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ComObjectGuard(*mut c_void);
    impl Drop for ComObjectGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let vtbl = *(self.0.cast::<*const usize>());
                    let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                        std::mem::transmute(*vtbl.add(2));
                    let _ = release(self.0);
                }
            }
        }
    }

    let init_hr = unsafe {
        CoInitializeEx(
            ptr::null_mut(),
            COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
        )
    };
    let _com_guard = ComInitGuard {
        should_uninit: init_hr == 0 || init_hr == 1,
    };

    let mut file_op_raw: *mut c_void = ptr::null_mut();
    let hr_create = unsafe {
        CoCreateInstance(
            &CLSID_FILE_OPERATION,
            ptr::null_mut(),
            CLSCTX_ALL,
            &IID_IFILE_OPERATION,
            &mut file_op_raw,
        )
    };
    if hr_create < 0 || file_op_raw.is_null() {
        return Err(com_trash_err("CoCreateInstance(IFileOperation)", hr_create));
    }
    let file_op = ComObjectGuard(file_op_raw);

    let wide_path: Vec<u16> = strip_verbatim_for_shell(path)
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut shell_item_raw: *mut c_void = ptr::null_mut();
    let hr_item = unsafe {
        SHCreateItemFromParsingName(
            wide_path.as_ptr(),
            ptr::null_mut(),
            &IID_ISHELL_ITEM,
            &mut shell_item_raw,
        )
    };
    if hr_item < 0 || shell_item_raw.is_null() {
        return Err(com_trash_err("SHCreateItemFromParsingName", hr_item));
    }
    let shell_item = ComObjectGuard(shell_item_raw);

    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOFX_RECYCLEONDELETE;

    let vtbl = unsafe { *(file_op.0.cast::<*const usize>()) };
    let set_flags: unsafe extern "system" fn(*mut c_void, u32) -> i32 =
        unsafe { std::mem::transmute(*vtbl.add(5)) };
    let delete_item: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32 =
        unsafe { std::mem::transmute(*vtbl.add(18)) };
    let perform_ops: unsafe extern "system" fn(*mut c_void) -> i32 =
        unsafe { std::mem::transmute(*vtbl.add(21)) };
    let get_aborted: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 =
        unsafe { std::mem::transmute(*vtbl.add(22)) };

    let hr_flags = unsafe { set_flags(file_op.0, flags) };
    if hr_flags < 0 {
        return Err(com_trash_err("SetOperationFlags", hr_flags));
    }

    let hr_del = unsafe { delete_item(file_op.0, shell_item.0, ptr::null_mut()) };
    if hr_del < 0 {
        return Err(com_trash_err("DeleteItem", hr_del));
    }

    let hr_perf = unsafe { perform_ops(file_op.0) };
    let mut aborted: i32 = 0;
    let _ = unsafe { get_aborted(file_op.0, &mut aborted) };

    if hr_perf < 0 || aborted != 0 {
        if is_recycle_unavailable_hresult(hr_perf) || aborted != 0 {
            return Err(com_trash_err("PerformOperations(recycle_unavailable)", hr_perf));
        }
        return Err(format!("IFileOperation::PerformOperations failed (HRESULT 0x{:08X})", hr_perf as u32));
    }

    Ok(())
}

#[cfg(any(windows, test))]
fn strip_verbatim_for_shell(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    match troy_model::path_norm::strip_windows_verbatim_prefix(&raw) {
        Ok(stripped) => PathBuf::from(stripped),
        Err(_) => path.to_path_buf(),
    }
}

#[cfg(not(windows))]
fn os_move_to_trash(path: &Path) -> Result<(), String> {
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::unix::fs::MetadataExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    let meta = fs::symlink_metadata(path)
        .map_err(|_| format!("path does not exist: {}", path.display()))?;
    let _ = meta;

    let parent = path.parent().unwrap_or_else(|| Path::new("/"));
    let src_dev = fs::symlink_metadata(parent)
        .map_err(|e| format!("cannot stat parent of {}: {e}", path.display()))?
        .dev();

    let home_trash = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|d| d.join("Trash"));

    let trash_root = select_linux_trash_root(path, src_dev, home_trash.as_deref())?;
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    fs::create_dir_all(&files_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&info_dir).map_err(|e| e.to_string())?;

    let base_name = path
        .file_name()
        .ok_or_else(|| "path has no file name".to_string())?
        .to_string_lossy()
        .into_owned();

    let mut chosen_name = None;
    let mut info_file_opt = None;
    for suffix in 0u32..100_000 {
        let candidate = if suffix == 0 {
            base_name.clone()
        } else {
            format!("{base_name}.{suffix}")
        };
        let info_path = info_dir.join(format!("{candidate}.trashinfo"));
        match OpenOptions::new().write(true).create_new(true).open(&info_path) {
            Ok(f) => {
                chosen_name = Some((candidate, info_path));
                info_file_opt = Some(f);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot create trashinfo: {e}")),
        }
    }

    let (candidate, info_path) =
        chosen_name.ok_or_else(|| "unable to allocate unique trashinfo slot".to_string())?;
    let mut info_file =
        info_file_opt.ok_or_else(|| "trashinfo handle unavailable".to_string())?;

    struct TrashInfoCleanupGuard {
        path: PathBuf,
        committed: bool,
    }
    impl Drop for TrashInfoCleanupGuard {
        fn drop(&mut self) {
            if !self.committed {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
    let mut guard = TrashInfoCleanupGuard {
        path: info_path,
        committed: false,
    };

    let unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let contents = format_trashinfo_contents(&path.to_string_lossy(), unix_secs);
    info_file
        .write_all(contents.as_bytes())
        .and_then(|()| info_file.flush())
        .and_then(|()| info_file.sync_all())
        .map_err(|e| format!("failed to write trashinfo: {e}"))?;
    drop(info_file);

    let dest_file = files_dir.join(&candidate);
    match fs::rename(path, &dest_file) {
        Ok(()) => {
            guard.committed = true;
            Ok(())
        }
        Err(e) => {
            if e.raw_os_error() == Some(18) {
                Err(format!(
                    "{TRASH_UNAVAILABLE_PREFIX}: cross-device rename EXDEV for {}",
                    path.display()
                ))
            } else {
                Err(e.to_string())
            }
        }
    }
}

#[cfg(not(windows))]
fn select_linux_trash_root(
    path: &Path,
    src_dev: u64,
    home_trash: Option<&Path>,
) -> Result<PathBuf, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    if let Some(ht) = home_trash {
        let _ = fs::create_dir_all(ht);
        if let Ok(m) = fs::symlink_metadata(ht) {
            if m.dev() == src_dev {
                return Ok(ht.to_path_buf());
            }
        }
    }

    let uid = rustix::process::geteuid().as_raw();
    let mount_root = find_mount_root_for_path(path).ok_or_else(|| {
        format!(
            "{TRASH_UNAVAILABLE_PREFIX}: cannot determine mount root for {}",
            path.display()
        )
    })?;

    let shared_trash = mount_root.join(".Trash");
    if let Ok(m) = fs::symlink_metadata(&shared_trash) {
        let is_sticky_dir = m.is_dir() && !m.file_type().is_symlink() && (m.mode() & 0o1000) != 0;
        if is_sticky_dir {
            let user_dir = shared_trash.join(uid.to_string());
            if fs::create_dir_all(&user_dir).is_ok() {
                return Ok(user_dir);
            }
        }
    }

    let per_user_trash = mount_root.join(format!(".Trash-{uid}"));
    if fs::create_dir_all(&per_user_trash).is_ok() {
        let _ = fs::set_permissions(&per_user_trash, fs::Permissions::from_mode(0o700));
        if let Ok(m) = fs::symlink_metadata(&per_user_trash) {
            if m.dev() == src_dev {
                return Ok(per_user_trash);
            }
        }
    }

    Err(format!(
        "{TRASH_UNAVAILABLE_PREFIX}: no writable Trash directory on volume {}",
        mount_root.display()
    ))
}

#[cfg(not(windows))]
fn find_mount_root_for_path(path: &Path) -> Option<PathBuf> {
    let contents = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let entries = crate::volumes::parse_mountinfo(&contents);
    let mut best: Option<PathBuf> = None;
    for entry in entries {
        if path.starts_with(&entry.mount_point) {
            let is_longer = best
                .as_ref()
                .is_none_or(|b| entry.mount_point.as_os_str().len() > b.as_os_str().len());
            if is_longer {
                best = Some(entry.mount_point);
            }
        }
    }
    best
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
            if let Ok(meta) = fs::symlink_metadata(path) {
                if !is_reparse_or_symlink(&meta) {
                    if let Ok(canon) = fs::canonicalize(path) {
                        if let Err(reason) = policy.check(&canon) {
                            report.failed.push((path.clone(), reason.to_string()));
                            continue;
                        }
                    }
                }
            }

            match mode {
                DeleteMode::Permanent => {
                    let tree_report = safe_remove_tree(path, policy);
                    if tree_report.failed.is_empty() {
                        report.succeeded.push(path.clone());
                        let freed = if tree_report.freed_bytes > 0 {
                            tree_report.freed_bytes
                        } else {
                            *estimated_bytes
                        };
                        report.total_freed_bytes = report.total_freed_bytes.saturating_add(freed);
                    } else {
                        report.total_freed_bytes = report
                            .total_freed_bytes
                            .saturating_add(tree_report.freed_bytes);
                        let summary = tree_report
                            .failed
                            .first()
                            .map(|(_, msg)| msg.clone())
                            .unwrap_or_else(|| "removal failed".to_string());
                        report.failed.push((path.clone(), summary));
                    }
                }
                DeleteMode::SystemTrash => match trash.move_to_trash(path) {
                    Ok(()) => {
                        report.succeeded.push(path.clone());
                        report.total_freed_bytes =
                            report.total_freed_bytes.saturating_add(*estimated_bytes);
                    }
                    Err(msg) => {
                        report.failed.push((path.clone(), msg));
                    }
                },
            }
        }

        report
    }
}

#[must_use]
pub fn safe_remove_tree(path: &Path, policy: &dyn SystemPathsPolicy) -> SafeRemoveReport {
    let mut report = SafeRemoveReport::default();
    if let Err(reason) = policy.check(path) {
        report.failed.push((path.to_path_buf(), reason.to_string()));
        return report;
    }

    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => {
            report
                .failed
                .push((path.to_path_buf(), format!("cannot stat {}: {e}", path.display())));
            return report;
        }
    };

    if is_reparse_or_symlink(&meta) || !meta.file_type().is_dir() {
        let len = if is_reparse_or_symlink(&meta) {
            0
        } else {
            meta.len()
        };
        match remove_single_entry_with_retry(path, &meta) {
            Ok(()) => {
                report.removed_files += 1;
                report.freed_bytes = report.freed_bytes.saturating_add(len);
            }
            Err(e) => {
                report.failed.push((
                    path.to_path_buf(),
                    format!("cannot remove {}: {e}", path.display()),
                ));
            }
        }
        return report;
    }

    let mut stack: Vec<(PathBuf, bool)> = vec![(path.to_path_buf(), false)];
    while let Some((cur, visited)) = stack.pop() {
        if visited {
            if let Err(e) = remove_dir_with_retry(&cur) {
                report.failed.push((
                    cur.clone(),
                    format!("cannot remove dir {}: {e}", cur.display()),
                ));
            } else {
                report.removed_dirs += 1;
            }
            continue;
        }

        if let Err(reason) = policy.check(&cur) {
            report.failed.push((cur, reason.to_string()));
            continue;
        }

        let entries = match fs::read_dir(&cur) {
            Ok(rd) => rd,
            Err(e) => {
                report.failed.push((cur.clone(), format!("cannot read dir {}: {e}", cur.display())));
                continue;
            }
        };

        stack.push((cur.clone(), true));

        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(e) => {
                    report.failed.push((cur.clone(), format!("cannot read entry in {}: {e}", cur.display())));
                    continue;
                }
            };
            let child_path = entry.path();
            if let Err(reason) = policy.check(&child_path) {
                report.failed.push((child_path, reason.to_string()));
                continue;
            }
            let child_meta = match fs::symlink_metadata(&child_path) {
                Ok(m) => m,
                Err(e) => {
                    report.failed.push((child_path.clone(), format!("cannot stat {}: {e}", child_path.display())));
                    continue;
                }
            };

            if !is_reparse_or_symlink(&child_meta) && child_meta.file_type().is_dir() {
                stack.push((child_path, false));
            } else {
                let len = if is_reparse_or_symlink(&child_meta) { 0 } else { child_meta.len() };
                match remove_single_entry_with_retry(&child_path, &child_meta) {
                    Ok(()) => {
                        report.removed_files += 1;
                        report.freed_bytes = report.freed_bytes.saturating_add(len);
                    }
                    Err(e) => {
                        report.failed.push((child_path.clone(), format!("cannot remove {}: {e}", child_path.display())));
                    }
                }
            }
        }
    }

    report
}

fn clear_readonly_if_needed(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_READONLY, INVALID_FILE_ATTRIBUTES,
        };
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_READONLY) != 0 {
            let cleared = attrs & !FILE_ATTRIBUTE_READONLY;
            let next = if cleared == 0 {
                FILE_ATTRIBUTE_NORMAL
            } else {
                cleared
            };
            let _ = unsafe { SetFileAttributesW(wide.as_ptr(), next) };
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}

fn remove_single_entry_with_retry(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    let cancel = AtomicBool::new(false);
    let is_link = is_reparse_or_symlink(meta);
    let is_dir_link = {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
            is_link && (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0
        }
        #[cfg(not(windows))]
        {
            let _ = is_link;
            false
        }
    };

    clear_readonly_if_needed(path);
    let outcome = execute_with_retry(
        OperationStage::UnlinkPermanent,
        RetryProfile::P2LocalLock,
        &cancel,
        None,
        |_| {
            clear_readonly_if_needed(path);
            if is_dir_link {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            }
        },
    );
    outcome.result
}

fn remove_dir_with_retry(path: &Path) -> io::Result<()> {
    let cancel = AtomicBool::new(false);
    clear_readonly_if_needed(path);
    let outcome = execute_with_retry(
        OperationStage::UnlinkPermanent,
        RetryProfile::P2LocalLock,
        &cancel,
        None,
        |_| {
            clear_readonly_if_needed(path);
            fs::remove_dir(path)
        },
    );
    outcome.result
}

pub(crate) fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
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

pub fn remove_permanently(path: &Path) -> Result<(), String> {
    let allow_all = crate::safety::MockSystemPathsPolicy::allow_all();
    let report = safe_remove_tree(path, &allow_all);
    if let Some((_, err)) = report.failed.into_iter().next() {
        Err(err)
    } else {
        Ok(())
    }
}


