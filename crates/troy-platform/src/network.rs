//! Network folder (SMB/UNC) reachability check and credential authentication helper.
//!
//! On Windows, authenticates against password-protected UNC shares (`\\server\share`)
//! by dynamically loading the built-in `mpr.dll` (`WNetAddConnection2W`), keeping the
//! static PE import table restricted to core system DLLs and wiping password buffers
//! immediately after the call completes.

use std::path::Path;

/// Outcome of probing or authenticating a local or UNC network folder before scanning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkConnectResult {
    /// Target directory exists and is accessible for scanning.
    Ready,
    /// Remote share requires username/password authentication (or rejected provided credentials).
    AuthRequired(String),
    /// Target path is unreachable, missing, or not a directory.
    Failed(String),
}

/// Extracts the UNC share root (`\\server\share`) from any UNC path (`\\server\share\sub`,
/// `//server/share/sub`, or `\\?\UNC\server\share\sub`). Returns `None` for local paths.
#[must_use]
pub fn extract_unc_share_root(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy().replace('/', "\\");
    let tail = if let Some(rest) = raw.strip_prefix("\\\\?\\") {
        if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case("unc\\") {
            &rest[4..]
        } else {
            return None;
        }
    } else if raw.starts_with("\\\\.\\") {
        return None;
    } else {
        raw.strip_prefix("\\\\")?
    };

    let mut parts = tail.split('\\').filter(|s| !s.is_empty());
    let server = parts.next()?;
    let share = parts.next()?;
    Some(format!("\\\\{server}\\{share}"))
}

/// Returns `true` when a Win32 error code indicates missing, expired, or invalid SMB credentials.
#[must_use]
pub const fn is_auth_required_os_error(code: u32) -> bool {
    matches!(
        code,
        5       // ERROR_ACCESS_DENIED
        | 86    // ERROR_INVALID_PASSWORD
        | 1244  // ERROR_NOT_AUTHENTICATED
        | 1272  // Unauthenticated guest access blocked by policy (Windows 11 SMB)
        | 1311  // ERROR_NO_LOGON_SERVERS
        | 1312  // ERROR_NO_SUCH_LOGON_SESSION
        | 1326  // ERROR_LOGON_FAILURE
        | 1327  // ERROR_ACCOUNT_RESTRICTION
        | 1330  // ERROR_PASSWORD_EXPIRED
        | 1331  // ERROR_ACCOUNT_DISABLED
        | 1385  // ERROR_LOGON_TYPE_NOT_GRANTED
        | 1909  // ERROR_ACCOUNT_LOCKED_OUT
        | 2202  // ERROR_BAD_USERNAME
    )
}

/// Formats a user-facing message for a Win32 network connection error code.
#[must_use]
pub fn format_network_connect_error(share: &str, code: u32) -> String {
    match code {
        5 | 1244 | 1272 => format!(
            "Authentication required for {share} (OS error {code}). Enter username and password to connect."
        ),
        86 | 1326 | 2202 => format!(
            "Invalid username or password for {share} (OS error {code}). Check your credentials and try again."
        ),
        1219 => "Windows already has an active connection to this server with different credentials (OS error 1219). Leave username blank to reuse the current session, or disconnect the existing share first.".to_string(),
        53 | 67 | 1231 => format!(
            "Network share {share} could not be reached (OS error {code}). Check the server name, share name, and network/VPN connection."
        ),
        121 => format!(
            "Connection to {share} timed out (OS error 121). Check network/VPN connectivity and retry."
        ),
        _ => format!("Unable to connect to {share} (OS error {code})."),
    }
}

/// Verifies that `path` is an accessible directory, optionally establishing an SMB session
/// for UNC paths using `username` and `password` before checking directory access.
#[must_use]
pub fn connect_network_folder(
    path: &Path,
    username: Option<&str>,
    password: Option<&str>,
) -> NetworkConnectResult {
    let user = username.map(str::trim).filter(|s| !s.is_empty());
    let pass = password.filter(|_| user.is_some());

    #[cfg(windows)]
    {
        connect_network_folder_win32(path, user, pass)
    }

    #[cfg(not(windows))]
    {
        let _ = (user, pass);
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_dir() => NetworkConnectResult::Ready,
            Ok(_) => NetworkConnectResult::Failed(format!(
                "Path is not a folder: {}",
                path.display()
            )),
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                NetworkConnectResult::AuthRequired(format!(
                    "Permission denied accessing {}: {err}",
                    path.display()
                ))
            }
            Err(err) => NetworkConnectResult::Failed(format!(
                "Cannot access {}: {err}",
                path.display()
            )),
        }
    }
}

#[cfg(windows)]
fn connect_network_folder_win32(
    path: &Path,
    username: Option<&str>,
    password: Option<&str>,
) -> NetworkConnectResult {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
    };

    const RESOURCETYPE_DISK: u32 = 0x0000_0001;
    const NO_ERROR: u32 = 0;
    const ERROR_ALREADY_ASSIGNED: u32 = 85;
    const ERROR_DEVICE_ALREADY_REMEMBERED: u32 = 1202;

    #[repr(C)]
    struct NetResourceW {
        dw_scope: u32,
        dw_type: u32,
        dw_display_type: u32,
        dw_usage: u32,
        lp_local_name: *mut u16,
        lp_remote_name: *mut u16,
        lp_comment: *mut u16,
        lp_provider: *mut u16,
    }

    type WNetAddConnection2WFn = unsafe extern "system" fn(
        lp_net_resource: *const NetResourceW,
        lp_password: *const u16,
        lp_user_name: *const u16,
        dw_flags: u32,
    ) -> u32;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
    }

    let to_wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let share_root = extract_unc_share_root(path);

    if let (Some(share), Some(user)) = (&share_root, username) {
        let mut remote_w = to_wide(share);
        let mut user_w = to_wide(user);
        let mut pass_w = to_wide(password.unwrap_or(""));

        let dll_w = to_wide("mpr.dll");
        let code = unsafe {
            let module = LoadLibraryW(dll_w.as_ptr());
            if module.is_null() {
                GetLastError()
            } else {
                let sym = b"WNetAddConnection2W\0";
                let proc = GetProcAddress(module, sym.as_ptr());
                let res = if proc.is_null() {
                    GetLastError()
                } else {
                    let func: WNetAddConnection2WFn = std::mem::transmute(proc);
                    let nr = NetResourceW {
                        dw_scope: 0,
                        dw_type: RESOURCETYPE_DISK,
                        dw_display_type: 0,
                        dw_usage: 0,
                        lp_local_name: ptr::null_mut(),
                        lp_remote_name: remote_w.as_mut_ptr(),
                        lp_comment: ptr::null_mut(),
                        lp_provider: ptr::null_mut(),
                    };
                    func(&nr, pass_w.as_ptr(), user_w.as_ptr(), 0)
                };
                FreeLibrary(module);
                res
            }
        };

        // Wipe temporary credential buffers from memory immediately.
        for unit in &mut pass_w {
            unsafe { ptr::write_volatile(unit, 0) };
        }
        for unit in &mut user_w {
            unsafe { ptr::write_volatile(unit, 0) };
        }

        if code != NO_ERROR
            && code != ERROR_ALREADY_ASSIGNED
            && code != ERROR_DEVICE_ALREADY_REMEMBERED
        {
            let msg = format_network_connect_error(share, code);
            if is_auth_required_os_error(code) {
                return NetworkConnectResult::AuthRequired(msg);
            }
            return NetworkConnectResult::Failed(msg);
        }
    }

    let target_w: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let attrs = unsafe { GetFileAttributesW(target_w.as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        let code = unsafe { GetLastError() };
        let label = share_root
            .as_deref()
            .map(str::to_owned)
            .unwrap_or_else(|| path.display().to_string());
        let msg = format_network_connect_error(&label, code);
        if share_root.is_some() && is_auth_required_os_error(code) {
            return NetworkConnectResult::AuthRequired(msg);
        }
        return NetworkConnectResult::Failed(msg);
    }

    if (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0 {
        return NetworkConnectResult::Failed(format!(
            "Path is not a folder: {}",
            path.display()
        ));
    }

    NetworkConnectResult::Ready
}


