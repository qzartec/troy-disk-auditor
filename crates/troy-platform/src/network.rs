use std::collections::HashMap;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{compiler_fence, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use troy_model::path_norm::extract_unc_share_root_safe;

pub const SMB_TCP_PORT: u16 = 445;
pub const DEFAULT_SMB_PRE_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkConnectResult {
    Ready,
    AuthRequired(String),
    Failed(String),
}

pub struct ZeroizingWideVec {
    buf: Vec<u16>,
}

impl ZeroizingWideVec {
    #[must_use]
    pub fn from_str_nul(s: &str) -> Self {
        let exact_units = s.encode_utf16().count() + 1;
        let mut buf = Vec::with_capacity(exact_units);
        buf.extend(s.encode_utf16());
        buf.push(0);
        Self { buf }
    }

    #[must_use]
    pub fn as_ptr(&self) -> *const u16 {
        self.buf.as_ptr()
    }

    #[must_use]
    pub fn as_mut_ptr(&mut self) -> *mut u16 {
        self.buf.as_mut_ptr()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

impl Drop for ZeroizingWideVec {
    fn drop(&mut self) {
        for slot in &mut self.buf {
            unsafe { ptr::write_volatile(slot, 0) };
        }
        compiler_fence(Ordering::SeqCst);
    }
}

#[must_use]
pub fn extract_unc_share_root(path: &Path) -> Option<String> {
    extract_unc_share_root_safe(&path.to_string_lossy())
}

#[must_use]
pub fn extract_unc_host(share_root: &str) -> Option<String> {
    let stripped = share_root.strip_prefix("\\\\")?;
    let host = stripped.split('\\').next()?.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

pub fn probe_smb_tcp_port_445(host: &str, timeout: Duration) -> Result<(), String> {
    probe_tcp_port(host, SMB_TCP_PORT, timeout)
}

fn probe_tcp_port(host: &str, port: u16, timeout: Duration) -> Result<(), String> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for {host}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("no socket addresses resolved for {host}"));
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                drop(stream);
                return Ok(());
            }
            Err(e) => last_err = Some(e),
        }
    }
    let detail = last_err
        .map(|e| e.to_string())
        .unwrap_or_else(|| "connection timed out".to_string());
    Err(format!("SMB host {host}:{port} unreachable: {detail}"))
}

#[must_use]
pub const fn is_auth_required_os_error(code: u32) -> bool {
    matches!(
        code,
        5
        | 86
        | 1244
        | 1272
        | 1311
        | 1312
        | 1326
        | 1327
        | 1330
        | 1331
        | 1385
        | 1909
        | 2202
    )
}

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

#[derive(Debug, Clone)]
struct RegisteredSession {
    share_root: String,
    username: Option<String>,
}

#[derive(Debug, Default)]
pub struct SmbSessionRegistry {
    sessions: Mutex<HashMap<String, RegisteredSession>>,
}

impl SmbSessionRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_session(&self, share_root: &str, username: Option<&str>) {
        let key = share_root.to_ascii_lowercase();
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            key,
            RegisteredSession {
                share_root: share_root.to_string(),
                username: username.map(str::to_owned),
            },
        );
    }

    #[must_use]
    pub fn active_shares(&self) -> Vec<String> {
        let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        guard.values().map(|s| s.share_root.clone()).collect()
    }

    pub fn disconnect_share(&self, share_root: &str) -> Result<(), String> {
        let key = share_root.to_ascii_lowercase();
        let removed = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(&key)
        };
        let target = removed
            .map(|s| s.share_root)
            .unwrap_or_else(|| share_root.to_string());
        cancel_smb_connection(&target)
    }

    pub fn reconnect_share(&self, share_root: &str, password: Option<&str>) -> NetworkConnectResult {
        if let Some(host) = extract_unc_host(share_root) {
            if let Err(msg) = probe_smb_tcp_port_445(&host, DEFAULT_SMB_PRE_PROBE_TIMEOUT) {
                return NetworkConnectResult::Failed(msg);
            }
        }
        let username = {
            let guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .get(&share_root.to_ascii_lowercase())
                .and_then(|s| s.username.clone())
        };
        let _ = cancel_smb_connection(share_root);
        let res = connect_network_folder(Path::new(share_root), username.as_deref(), password);
        if res == NetworkConnectResult::Ready {
            self.register_session(share_root, username.as_deref());
        }
        res
    }

    pub fn disconnect_all(&self) {
        let shares: Vec<String> = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain().map(|(_, s)| s.share_root).collect()
        };
        for share in shares {
            let _ = cancel_smb_connection(&share);
        }
    }
}

impl Drop for SmbSessionRegistry {
    fn drop(&mut self) {
        self.disconnect_all();
    }
}

fn cancel_smb_connection(share_root: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        cancel_smb_connection_win32(share_root)
    }
    #[cfg(not(windows))]
    {
        let _ = share_root;
        Ok(())
    }
}

#[must_use]
pub fn connect_network_folder(
    path: &Path,
    username: Option<&str>,
    password: Option<&str>,
) -> NetworkConnectResult {
    let user = username.map(str::trim).filter(|s| !s.is_empty());
    let pass = password.filter(|p| !p.is_empty());

    #[cfg(windows)]
    {
        connect_network_folder_win32(path, user, pass)
    }

    #[cfg(not(windows))]
    {
        let _ = (user, pass);
        let raw = path.to_string_lossy();
        if raw.starts_with("smb://") {
            if let Some(gvfs_hint) = probe_linux_gvfs_smb_mount(&raw) {
                return gvfs_hint;
            }
            return NetworkConnectResult::Failed(format!(
                "SMB URI {raw} is not mounted locally. Mount it via your file manager (GVFS) or mount.cifs first."
            ));
        }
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

#[cfg(not(windows))]
fn probe_linux_gvfs_smb_mount(uri: &str) -> Option<NetworkConnectResult> {
    #[cfg(unix)]
    {
        let uid = rustix::process::geteuid().as_raw();
        let gvfs_dir = std::path::PathBuf::from(format!("/run/user/{uid}/gvfs"));
        let rest = uri.strip_prefix("smb://")?;
        let mut parts = rest.split('/').filter(|s| !s.is_empty());
        let host = parts.next()?;
        let share = parts.next()?;
        let candidate = gvfs_dir.join(format!("smb-share:server={host},share={share}"));
        if candidate.is_dir() {
            return Some(NetworkConnectResult::Ready);
        }
    }
    let _ = uri;
    None
}

#[cfg(windows)]
mod win_mpr {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::OnceLock;

    use super::ZeroizingWideVec;

    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

    #[repr(C)]
    pub struct NetResourceW {
        pub dw_scope: u32,
        pub dw_type: u32,
        pub dw_display_type: u32,
        pub dw_usage: u32,
        pub lp_local_name: *mut u16,
        pub lp_remote_name: *mut u16,
        pub lp_comment: *mut u16,
        pub lp_provider: *mut u16,
    }

    pub type WNetAddConnection2WFn = unsafe extern "system" fn(
        lp_net_resource: *const NetResourceW,
        lp_password: *const u16,
        lp_user_name: *const u16,
        dw_flags: u32,
    ) -> u32;

    pub type WNetCancelConnection2WFn =
        unsafe extern "system" fn(lp_name: *const u16, dw_flags: u32, f_force: i32) -> u32;

    pub struct MprApi {
        pub add_connection: WNetAddConnection2WFn,
        pub cancel_connection: WNetCancelConnection2WFn,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(
            lp_lib_file_name: *const u16,
            h_file: *mut c_void,
            dw_flags: u32,
        ) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
    }

    static MPR_API: OnceLock<Option<MprApi>> = OnceLock::new();

    pub fn load_mpr_api() -> Option<&'static MprApi> {
        MPR_API
            .get_or_init(|| {
                let dll_w = ZeroizingWideVec::from_str_nul("mpr.dll");
                let module = unsafe {
                    LoadLibraryExW(
                        dll_w.as_ptr(),
                        ptr::null_mut(),
                        LOAD_LIBRARY_SEARCH_SYSTEM32,
                    )
                };
                if module.is_null() {
                    return None;
                }
                let add_proc = unsafe { GetProcAddress(module, c"WNetAddConnection2W".as_ptr().cast::<u8>()) };
                let cancel_proc =
                    unsafe { GetProcAddress(module, c"WNetCancelConnection2W".as_ptr().cast::<u8>()) };
                if add_proc.is_null() || cancel_proc.is_null() {
                    return None;
                }
                Some(MprApi {
                    add_connection: unsafe { std::mem::transmute::<*const c_void, WNetAddConnection2WFn>(add_proc) },
                    cancel_connection: unsafe { std::mem::transmute::<*const c_void, WNetCancelConnection2WFn>(cancel_proc) },
                })
            })
            .as_ref()
    }
}

#[cfg(windows)]
fn cancel_smb_connection_win32(share_root: &str) -> Result<(), String> {
    const NO_ERROR: u32 = 0;
    const ERROR_NOT_CONNECTED: u32 = 2250;

    let Some(api) = win_mpr::load_mpr_api() else {
        return Err("unable to load system mpr.dll".to_string());
    };
    let remote_w = ZeroizingWideVec::from_str_nul(share_root);
    let rc = unsafe { (api.cancel_connection)(remote_w.as_ptr(), 0, 1) };
    if rc == NO_ERROR || rc == ERROR_NOT_CONNECTED {
        Ok(())
    } else {
        Err(format!(
            "WNetCancelConnection2W failed for {share_root} (OS error {rc})"
        ))
    }
}

#[cfg(windows)]
fn connect_network_folder_win32(
    path: &Path,
    username: Option<&str>,
    password: Option<&str>,
) -> NetworkConnectResult {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, INVALID_FILE_ATTRIBUTES,
    };

    const RESOURCETYPE_DISK: u32 = 0x0000_0001;
    const NO_ERROR: u32 = 0;
    const ERROR_ALREADY_ASSIGNED: u32 = 85;
    const ERROR_DEVICE_ALREADY_REMEMBERED: u32 = 1202;

    let share_root = extract_unc_share_root(path);

    if let Some(share) = &share_root {
        if let Some(host) = extract_unc_host(share) {
            if let Err(msg) = probe_smb_tcp_port_445(&host, DEFAULT_SMB_PRE_PROBE_TIMEOUT) {
                return NetworkConnectResult::Failed(msg);
            }
        }
    }

    if let Some(share) = &share_root {
        if username.is_some() || password.is_some() {
            let Some(api) = win_mpr::load_mpr_api() else {
                return NetworkConnectResult::Failed("unable to load system mpr.dll".to_string());
            };
            let mut remote_w = ZeroizingWideVec::from_str_nul(share);
            let user_w = username.map(ZeroizingWideVec::from_str_nul);
            let pass_w = password.map(ZeroizingWideVec::from_str_nul);

            let nr = win_mpr::NetResourceW {
                dw_scope: 0,
                dw_type: RESOURCETYPE_DISK,
                dw_display_type: 0,
                dw_usage: 0,
                lp_local_name: ptr::null_mut(),
                lp_remote_name: remote_w.as_mut_ptr(),
                lp_comment: ptr::null_mut(),
                lp_provider: ptr::null_mut(),
            };
            let user_ptr = user_w.as_ref().map_or(ptr::null(), ZeroizingWideVec::as_ptr);
            let pass_ptr = pass_w.as_ref().map_or(ptr::null(), ZeroizingWideVec::as_ptr);
            let code = unsafe { (api.add_connection)(&nr, pass_ptr, user_ptr, 0) };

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


