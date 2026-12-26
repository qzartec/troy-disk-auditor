use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::Sender;
use serde::de::DeserializeOwned;
use serde::Serialize;
use troy_model::{
    decode_frame_header, encode_frame_header, ErrorSubsystem, FailureSide, HelperRequest,
    OperationStage, RichError, RichErrorCode, ScanStreamEvent, IPC_FRAME_HEADER_LEN,
    IPC_MAX_FRAME_BYTES,
};
use troy_scanner::CancellationToken;

pub const MAX_IPC_FRAME_BYTES: usize = IPC_MAX_FRAME_BYTES;

pub const MAX_REQUEST_FRAME_BYTES: usize = 128 * 1024;

pub const MAX_STDERR_TAIL_BYTES: usize = 8 * 1024;

pub const GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(500);

pub const RECONNECT_BACKOFF_DELAY: Duration = Duration::from_millis(25);

const READ_CHUNK_BYTES: usize = 16 * 1024;

pub const LINUX_HELPER_PATH: &str = "/usr/libexec/troy-disk-helper";

pub const WINDOWS_PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;OW)";

static PIPE_SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcSessionError {
    SpawnFailed(String),
    Protocol(String),
    UnexpectedHelperDisconnect {
        request_id: u64,
        stderr_tail: String,
        exit_code: Option<i32>,
    },
    ChannelClosed,
    ElevationFailed(String),
}

impl std::fmt::Display for IpcSessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SpawnFailed(msg) => write!(f, "failed to spawn helper: {msg}"),
            Self::Protocol(msg) => write!(f, "IPC protocol error: {msg}"),
            Self::UnexpectedHelperDisconnect {
                request_id,
                stderr_tail,
                exit_code,
            } => {
                write!(
                    f,
                    "UnexpectedHelperDisconnect (request_id={request_id}, exit_code={exit_code:?})"
                )?;
                if !stderr_tail.is_empty() {
                    write!(f, ": {stderr_tail}")?;
                }
                Ok(())
            }
            Self::ChannelClosed => write!(f, "IPC event receiver channel closed"),
            Self::ElevationFailed(msg) => write!(f, "elevation failed: {msg}"),
        }
    }
}

impl std::error::Error for IpcSessionError {}

impl IpcSessionError {
    #[must_use]
    pub fn to_rich_error(&self) -> RichError {
        let (code, stage, summary_key, remediation_key) = match self {
            Self::SpawnFailed(_) => (
                RichErrorCode::ElevationRequiredOrCancelled,
                OperationStage::HelperSpawnElevate,
                "err.helper.spawn_failed",
                "rem.helper.check_install",
            ),
            Self::Protocol(_) => (
                RichErrorCode::IpcProtocolFrameViolation,
                OperationStage::HelperIpcFrameIo,
                "err.helper.protocol_error",
                "rem.helper.restart_scan",
            ),
            Self::UnexpectedHelperDisconnect { .. } => (
                RichErrorCode::HelperUnexpectedDisconnect,
                OperationStage::HelperIpcFrameIo,
                "err.helper.unexpected_disconnect",
                "rem.helper.retry_scan",
            ),
            Self::ChannelClosed => (
                RichErrorCode::CancelledByUser,
                OperationStage::HelperIpcFrameIo,
                "err.helper.channel_closed",
                "rem.helper.retry_scan",
            ),
            Self::ElevationFailed(_) => (
                RichErrorCode::ElevationRequiredOrCancelled,
                OperationStage::HelperSpawnElevate,
                "err.helper.elevation_failed",
                "rem.helper.accept_elevation",
            ),
        };
        RichError::new(
            code,
            ErrorSubsystem::HelperIpc,
            stage,
            FailureSide::HelperIpc,
            summary_key,
            remediation_key,
        )
        .with_technical_detail(self.to_string())
    }
}

fn write_all_retry<W: Write>(writer: &mut W, mut buf: &[u8]) -> std::io::Result<()> {
    while !buf.is_empty() {
        match writer.write(buf) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::WriteZero,
                    "failed to write whole buffer",
                ));
            }
            Ok(n) => buf = &buf[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn flush_retry<W: Write>(writer: &mut W) -> std::io::Result<()> {
    loop {
        match writer.flush() {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

pub fn write_frame<T: Serialize, W: Write>(writer: &mut W, msg: &T) -> Result<(), String> {
    let payload = postcard::to_allocvec(msg).map_err(|e| format!("IPC serialize error: {e}"))?;
    let len_bytes = encode_frame_header(payload.len()).map_err(|e| {
        format!(
            "IPC frame too large: {} bytes (max {MAX_IPC_FRAME_BYTES}): {e}",
            payload.len()
        )
    })?;
    write_all_retry(writer, &len_bytes).map_err(|e| format!("IPC write header error: {e}"))?;
    write_all_retry(writer, &payload).map_err(|e| format!("IPC write payload error: {e}"))?;
    flush_retry(writer).map_err(|e| format!("IPC flush error: {e}"))?;
    Ok(())
}

pub fn read_frame_limited<T: DeserializeOwned, R: Read>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<T>, String> {
    let mut header = [0u8; IPC_FRAME_HEADER_LEN];
    let mut read = 0usize;
    while read < header.len() {
        match reader.read(&mut header[read..]) {
            Ok(0) => {
                if read == 0 {
                    return Ok(None);
                }
                return Err("truncated IPC frame header: unexpected EOF".to_string());
            }
            Ok(n) => read += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("IPC read header error: {e}")),
        }
    }

    let len = decode_frame_header(header).map_err(|e| {
        format!("IPC frame exceeds limit (max {MAX_IPC_FRAME_BYTES}): {e}")
    })?;
    if len > max_bytes {
        return Err(format!(
            "IPC frame exceeds limit: {len} bytes (max {max_bytes})"
        ));
    }

    let mut payload = Vec::with_capacity(len.min(READ_CHUNK_BYTES));
    let mut limited = reader.take(len as u64);
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    while payload.len() < len {
        let want = (len - payload.len()).min(chunk.len());
        match limited.read(&mut chunk[..want]) {
            Ok(0) => {
                return Err(format!(
                    "truncated IPC frame payload: expected {len} bytes, got {}",
                    payload.len()
                ));
            }
            Ok(n) => payload.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("truncated IPC frame payload: {e}")),
        }
    }

    let msg = postcard::from_bytes(&payload).map_err(|e| format!("IPC deserialize error: {e}"))?;
    Ok(Some(msg))
}

pub fn read_frame<T: DeserializeOwned, R: Read>(reader: &mut R) -> Result<Option<T>, String> {
    read_frame_limited(reader, MAX_IPC_FRAME_BYTES)
}

#[must_use]
pub fn build_windows_pipe_sddl(user_sid: Option<&str>) -> String {
    if let Some(sid) = user_sid {
        let trimmed = sid.trim();
        if trimmed.starts_with("S-") && trimmed.len() >= 5 {
            return format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{trimmed})");
        }
    }
    WINDOWS_PIPE_SDDL.to_string()
}

#[cfg(windows)]
mod win_platform {
    use std::ffi::c_void;
    use std::io::{self, Read, Write};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::process::Child;
    use std::sync::Arc;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING,
        ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::{
        GetSidIdentifierAuthority, GetSidSubAuthority, GetSidSubAuthorityCount,
        GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
        PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject,
    };
    use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::UI::Shell::SEE_MASK_NOCLOSEPROCESS;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    const JOB_OBJECT_EXTENDED_LIMIT_INFO_CLASS: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    const SDDL_REVISION_1: u32 = 1;

    #[repr(C)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(
            lp_job_attributes: *const SECURITY_ATTRIBUTES,
            lp_name: *const u16,
        ) -> HANDLE;
        fn SetInformationJobObject(
            h_job: HANDLE,
            job_object_information_class: u32,
            lp_job_object_information: *const c_void,
            cb_job_object_information_length: u32,
        ) -> i32;
        fn AssignProcessToJobObject(h_job: HANDLE, h_process: HANDLE) -> i32;
    }

    #[repr(C)]
    struct ShellExecuteInfoW {
        cb_size: u32,
        f_mask: u32,
        hwnd: *mut c_void,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show: i32,
        h_inst_app: *mut c_void,
        lp_id_list: *mut c_void,
        lp_class: *const u16,
        hkey_class: *mut c_void,
        dw_hot_key: u32,
        h_monitor_or_icon: *mut c_void,
        h_process: HANDLE,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(p_exec_info: *mut ShellExecuteInfoW) -> i32;
    }

    pub struct OwnedWinHandle(pub HANDLE);

    unsafe impl Send for OwnedWinHandle {}
    unsafe impl Sync for OwnedWinHandle {}

    impl Drop for OwnedWinHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    struct LocalAllocSd(*mut c_void);

    impl Drop for LocalAllocSd {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    pub struct OwnedJobObject(OwnedWinHandle);

    impl OwnedJobObject {
        pub fn create_kill_on_close() -> Option<Self> {
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() {
                return None;
            }
            let guard = OwnedWinHandle(raw);
            let mut info: JobObjectExtendedLimitInformation = unsafe { std::mem::zeroed() };
            info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = unsafe {
                SetInformationJobObject(
                    guard.0,
                    JOB_OBJECT_EXTENDED_LIMIT_INFO_CLASS,
                    (&raw const info).cast::<c_void>(),
                    std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
                )
            };
            if ok == 0 {
                return None;
            }
            Some(Self(guard))
        }

        pub fn assign_handle(&self, process_handle: HANDLE) -> bool {
            if process_handle.is_null() || process_handle == INVALID_HANDLE_VALUE {
                return false;
            }
            let ok = unsafe { AssignProcessToJobObject(self.0 .0, process_handle) };
            ok != 0
        }

        pub fn assign_child(&self, child: &Child) -> bool {
            let raw = child.as_raw_handle() as HANDLE;
            self.assign_handle(raw)
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn current_user_sid_string() -> Option<String> {
        let mut token: HANDLE = std::ptr::null_mut();
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if opened == 0 || token.is_null() {
            return None;
        }
        let _token_guard = OwnedWinHandle(token);

        let mut needed = 0u32;
        unsafe {
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        }
        if needed == 0 {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast::<c_void>(),
                needed,
                &mut needed,
            )
        };
        if ok == 0 {
            return None;
        }
        let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
        let psid = user.User.Sid;
        if psid.is_null() {
            return None;
        }
        let auth = unsafe { GetSidIdentifierAuthority(psid) };
        let sub_count_ptr = unsafe { GetSidSubAuthorityCount(psid) };
        if auth.is_null() || sub_count_ptr.is_null() {
            return None;
        }
        let auth_val = unsafe { &(*auth).Value };
        let mut authority: u64 = 0;
        for &b in auth_val {
            authority = (authority << 8) | u64::from(b);
        }
        let sub_count = unsafe { *sub_count_ptr };
        let mut sid_str = format!("S-1-{authority}");
        for idx in 0..sub_count {
            let sub_ptr = unsafe { GetSidSubAuthority(psid, u32::from(idx)) };
            if sub_ptr.is_null() {
                return None;
            }
            let sub = unsafe { *sub_ptr };
            sid_str.push('-');
            sid_str.push_str(&sub.to_string());
        }
        Some(sid_str)
    }

    fn create_manual_reset_event() -> io::Result<OwnedWinHandle> {
        let ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if ev.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedWinHandle(ev))
    }

    pub struct OverlappedPipeEnd {
        handle: Arc<OwnedWinHandle>,
    }

    

    impl Read for OverlappedPipeEnd {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let event = create_manual_reset_event()?;
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event.0;
            let to_read = buf.len().min(u32::MAX as usize) as u32;
            let mut transferred = 0u32;

            let ok = unsafe {
                ReadFile(
                    self.handle.0,
                    buf.as_mut_ptr(),
                    to_read,
                    &mut transferred,
                    &mut overlapped,
                )
            };
            if ok != 0 {
                return Ok(transferred as usize);
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE {
                return Ok(0);
            }
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let wait_ok = unsafe {
                GetOverlappedResult(self.handle.0, &overlapped, &mut transferred, 1)
            };
            if wait_ok != 0 {
                return Ok(transferred as usize);
            }
            let wait_err = unsafe { GetLastError() };
            if wait_err == ERROR_BROKEN_PIPE {
                return Ok(0);
            }
            Err(io::Error::from_raw_os_error(wait_err as i32))
        }
    }

    impl Write for OverlappedPipeEnd {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let event = create_manual_reset_event()?;
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event.0;
            let to_write = buf.len().min(u32::MAX as usize) as u32;
            let mut transferred = 0u32;

            let ok = unsafe {
                WriteFile(
                    self.handle.0,
                    buf.as_ptr(),
                    to_write,
                    &mut transferred,
                    &mut overlapped,
                )
            };
            if ok != 0 {
                return Ok(transferred as usize);
            }
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let wait_ok = unsafe {
                GetOverlappedResult(self.handle.0, &overlapped, &mut transferred, 1)
            };
            if wait_ok != 0 {
                return Ok(transferred as usize);
            }
            Err(io::Error::last_os_error())
        }

        fn flush(&mut self) -> io::Result<()> {
            let ok = unsafe { FlushFileBuffers(self.handle.0) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_BROKEN_PIPE {
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
            }
            Ok(())
        }
    }

    pub struct WindowsNamedPipeServer {
        handle: Arc<OwnedWinHandle>,
    }

    impl WindowsNamedPipeServer {
        pub fn create(pipe_name: &str, sddl: &str) -> Result<Self, String> {
            let wide_name = to_wide_null(pipe_name);
            let wide_sddl = to_wide_null(sddl);
            let mut raw_sd: *mut c_void = std::ptr::null_mut();
            let sd_ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide_sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut raw_sd,
                    std::ptr::null_mut(),
                )
            };
            if sd_ok == 0 || raw_sd.is_null() {
                return Err(format!(
                    "invalid SDDL '{sddl}': {}",
                    io::Error::last_os_error()
                ));
            }
            let _sd_guard = LocalAllocSd(raw_sd);

            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: raw_sd,
                bInheritHandle: 0,
            };

            let raw = unsafe {
                CreateNamedPipeW(
                    wide_name.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    65536,
                    65536,
                    0,
                    &sa,
                )
            };
            if raw == INVALID_HANDLE_VALUE {
                return Err(format!(
                    "CreateNamedPipeW failed for '{pipe_name}': {}",
                    io::Error::last_os_error()
                ));
            }
            Ok(Self {
                handle: Arc::new(OwnedWinHandle(raw)),
            })
        }

        pub fn accept(
            self,
            timeout: Duration,
        ) -> Result<(OverlappedPipeEnd, OverlappedPipeEnd), String> {
            let event = create_manual_reset_event()
                .map_err(|e| format!("failed to create connect event: {e}"))?;
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event.0;

            let ok = unsafe { ConnectNamedPipe(self.handle.0, &mut overlapped) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_PIPE_CONNECTED {
                    if err != ERROR_IO_PENDING {
                        return Err(format!(
                            "ConnectNamedPipe failed: {}",
                            io::Error::from_raw_os_error(err as i32)
                        ));
                    }
                    let timeout_ms = timeout.as_millis().min(u32::MAX as u128) as u32;
                    let wait = unsafe { WaitForSingleObject(event.0, timeout_ms) };
                    if wait == WAIT_OBJECT_0 {
                        let mut transferred = 0u32;
                        let res = unsafe {
                            GetOverlappedResult(self.handle.0, &overlapped, &mut transferred, 0)
                        };
                        if res == 0 {
                            return Err(format!(
                                "ConnectNamedPipe overlapped failed: {}",
                                io::Error::last_os_error()
                            ));
                        }
                    } else if wait == WAIT_TIMEOUT {
                        return Err(
                            "timed out waiting for helper to connect to named pipe".to_string()
                        );
                    } else {
                        return Err(format!(
                            "WaitForSingleObject failed on named pipe connect: {}",
                            io::Error::last_os_error()
                        ));
                    }
                }
            }
            Ok((
                OverlappedPipeEnd {
                    handle: Arc::clone(&self.handle),
                },
                OverlappedPipeEnd {
                    handle: self.handle,
                },
            ))
        }

        pub fn disconnect(&self) {
            unsafe {
                DisconnectNamedPipe(self.handle.0);
            }
        }

        
    }

    pub fn quote_windows_arg(arg: &str) -> String {
        if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
            return arg.to_string();
        }
        let mut out = String::from("\"");
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            if ch == '\\' {
                backslashes += 1;
            } else if ch == '"' {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            } else {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\');
        }
        out.push('"');
        out
    }

    pub fn launch_elevated_runas(
        helper_exe: &Path,
        args: &[String],
    ) -> Result<OwnedWinHandle, String> {
        let verb = to_wide_null("runas");
        let file = to_wide_null(&helper_exe.to_string_lossy());
        let params_joined = args
            .iter()
            .map(|a| quote_windows_arg(a))
            .collect::<Vec<_>>()
            .join(" ");
        let params = to_wide_null(&params_joined);

        let mut sei: ShellExecuteInfoW = unsafe { std::mem::zeroed() };
        sei.cb_size = std::mem::size_of::<ShellExecuteInfoW>() as u32;
        sei.f_mask = SEE_MASK_NOCLOSEPROCESS;
        sei.lp_verb = verb.as_ptr();
        sei.lp_file = file.as_ptr();
        sei.lp_parameters = params.as_ptr();
        sei.n_show = SW_HIDE;

        let ok = unsafe { ShellExecuteExW(&mut sei) };
        if ok == 0 {
            return Err(format!(
                "ShellExecuteExW(runas) failed: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(OwnedWinHandle(sei.h_process))
    }
}

#[cfg(windows)]
pub use win_platform::WindowsNamedPipeServer;

#[must_use]
pub fn current_user_sid_string() -> Option<String> {
    #[cfg(windows)]
    {
        win_platform::current_user_sid_string()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationCommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub ipc_endpoint: String,
    pub security_descriptor: Option<String>,
}

impl ElevationCommandSpec {
    #[must_use]
    pub fn windows_pipe_name(session_id: u64) -> String {
        format!(r"\\.\pipe\troy-disk-helper-{session_id}")
    }

    #[must_use]
    pub fn windows_random_pipe_name() -> String {
        let pid = std::process::id();
        let seq = PIPE_SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!(r"\\.\pipe\troy-disk-helper-{pid}-{seq}-{nanos:032x}")
    }

    #[must_use]
    pub fn for_windows(helper_exe: &Path, pipe_name: &str) -> Self {
        Self {
            program: helper_exe.to_string_lossy().into_owned(),
            args: vec![
                "--pipe".to_string(),
                pipe_name.to_string(),
                "--sddl".to_string(),
                WINDOWS_PIPE_SDDL.to_string(),
            ],
            ipc_endpoint: pipe_name.to_string(),
            security_descriptor: Some(WINDOWS_PIPE_SDDL.to_string()),
        }
    }

    #[must_use]
    pub fn for_windows_elevated(
        helper_exe: &Path,
        pipe_name: &str,
        user_sid: Option<&str>,
        parent_pid: u32,
    ) -> Self {
        let sddl = build_windows_pipe_sddl(user_sid);
        Self {
            program: helper_exe.to_string_lossy().into_owned(),
            args: vec![
                "--pipe".to_string(),
                pipe_name.to_string(),
                "--sddl".to_string(),
                sddl.clone(),
                "--parent-pid".to_string(),
                parent_pid.to_string(),
            ],
            ipc_endpoint: pipe_name.to_string(),
            security_descriptor: Some(sddl),
        }
    }

    #[must_use]
    pub fn for_linux(helper_exe: &Path, socket_path: &str) -> Self {
        Self {
            program: "pkexec".to_string(),
            args: vec![
                helper_exe.to_string_lossy().into_owned(),
                "--socket".to_string(),
                socket_path.to_string(),
            ],
            ipc_endpoint: socket_path.to_string(),
            security_descriptor: None,
        }
    }

    #[must_use]
    pub fn for_linux_elevated(
        helper_exe: &Path,
        socket_path: &str,
        parent_pid: u32,
    ) -> Self {
        Self {
            program: "pkexec".to_string(),
            args: vec![
                helper_exe.to_string_lossy().into_owned(),
                "--socket".to_string(),
                socket_path.to_string(),
                "--parent-pid".to_string(),
                parent_pid.to_string(),
            ],
            ipc_endpoint: socket_path.to_string(),
            security_descriptor: None,
        }
    }
}

pub struct ManagedChildGuard {
    child: Option<Child>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    stderr_thread: Option<JoinHandle<()>>,
    grace_timeout: Duration,
    #[cfg(windows)]
    _job: Option<win_platform::OwnedJobObject>,
}

impl ManagedChildGuard {
    pub fn spawn(cmd: &mut Command) -> Result<Self, String> {
        Self::spawn_with_grace(cmd, GRACEFUL_EXIT_TIMEOUT)
    }

    pub fn spawn_with_grace(cmd: &mut Command, grace_timeout: Duration) -> Result<Self, String> {
        cmd.stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn child process: {e}"))?;

        #[cfg(windows)]
        let job = win_platform::OwnedJobObject::create_kill_on_close().inspect(|j| {
            let _ = j.assign_child(&child);
        });

        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        let stderr_thread = child.stderr.take().map(|mut stderr| {
            let tail_ref = Arc::clone(&stderr_tail);
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                loop {
                    match stderr.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Ok(mut guard) = tail_ref.lock() {
                                guard.extend_from_slice(&buf[..n]);
                                if guard.len() > MAX_STDERR_TAIL_BYTES {
                                    let drop_n = guard.len() - MAX_STDERR_TAIL_BYTES;
                                    guard.drain(..drop_n);
                                }
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })
        });

        Ok(Self {
            child: Some(child),
            stderr_tail,
            stderr_thread,
            grace_timeout,
            #[cfg(windows)]
            _job: job,
        })
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.as_mut().and_then(|c| c.stdin.take())
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.as_mut().and_then(|c| c.stdout.take())
    }

    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    pub fn shutdown_and_collect(&mut self) -> (Option<ExitStatus>, String) {
        let mut status = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.stdin.take();
            let deadline = Instant::now() + self.grace_timeout;
            loop {
                match child.try_wait() {
                    Ok(Some(st)) => {
                        status = Some(st);
                        break;
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            status = child.wait().ok();
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        let _ = child.kill();
                        status = child.wait().ok();
                        break;
                    }
                }
            }
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
        let tail = self
            .stderr_tail
            .lock()
            .map(|g| String::from_utf8_lossy(&g).trim().to_string())
            .unwrap_or_default();
        (status, tail)
    }
}

impl Drop for ManagedChildGuard {
    fn drop(&mut self) {
        let _ = self.shutdown_and_collect();
    }
}

pub trait PrivilegeHelper: Send + Sync {
    fn scan_privileged(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub struct MockPrivilegeHelper {
    events: Vec<ScanStreamEvent>,
    error: Option<String>,
}

impl MockPrivilegeHelper {
    #[must_use]
    pub fn with_events(events: Vec<ScanStreamEvent>) -> Self {
        Self {
            events,
            error: None,
        }
    }

    #[must_use]
    pub fn failing(error: impl Into<String>) -> Self {
        Self {
            events: Vec::new(),
            error: Some(error.into()),
        }
    }
}

impl PrivilegeHelper for MockPrivilegeHelper {
    fn scan_privileged(
        &self,
        _req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        if let Some(err) = &self.error {
            return Err(err.clone());
        }
        for ev in &self.events {
            if cancel.is_cancelled() {
                let _ = tx.send(ScanStreamEvent::Cancelled { request_id: 0 });
                return Ok(());
            }
            tx.send(ev.clone())
                .map_err(|e| format!("channel closed: {e}"))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct SubprocessPrivilegeHelper {
    helper_exe: PathBuf,
    auto_reconnect: bool,
}

impl SubprocessPrivilegeHelper {
    #[must_use]
    pub fn new(helper_exe: impl Into<PathBuf>) -> Self {
        Self {
            helper_exe: helper_exe.into(),
            auto_reconnect: true,
        }
    }

    #[must_use]
    pub const fn with_auto_reconnect(mut self, enabled: bool) -> Self {
        self.auto_reconnect = enabled;
        self
    }

    #[must_use]
    pub fn helper_exe(&self) -> &Path {
        &self.helper_exe
    }

    pub fn scan_privileged_rich(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), Box<RichError>> {
        self.run_with_optional_reconnect(req, &tx, &cancel)
            .map_err(|e| Box::new(e.to_rich_error()))
    }

    fn run_single_attempt(
        &self,
        req: &HelperRequest,
        tx: &Sender<ScanStreamEvent>,
        cancel: &CancellationToken,
    ) -> Result<(), IpcSessionError> {
        let mut cmd = Command::new(&self.helper_exe);
        cmd.arg("--stdio-ipc")
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());

        let mut guard = ManagedChildGuard::spawn(&mut cmd).map_err(|e| {
            IpcSessionError::SpawnFailed(format!("{}: {e}", self.helper_exe.display()))
        })?;

        let stdin = guard
            .take_stdin()
            .ok_or_else(|| IpcSessionError::SpawnFailed("helper stdin unavailable".to_string()))?;
        let mut stdout = guard
            .take_stdout()
            .ok_or_else(|| IpcSessionError::SpawnFailed("helper stdout unavailable".to_string()))?;

        let res = drive_ipc_session_duplex(req, &mut stdout, stdin, tx, cancel);
        let (exit_status, stderr_tail) = guard.shutdown_and_collect();
        let exit_code = exit_status.and_then(|s| s.code());

        match res {
            Ok(()) => Ok(()),
            Err(IpcSessionError::UnexpectedHelperDisconnect { request_id, .. }) => {
                Err(IpcSessionError::UnexpectedHelperDisconnect {
                    request_id,
                    stderr_tail,
                    exit_code,
                })
            }
            Err(other) => Err(other),
        }
    }

    fn run_with_optional_reconnect(
        &self,
        req: HelperRequest,
        tx: &Sender<ScanStreamEvent>,
        cancel: &CancellationToken,
    ) -> Result<(), IpcSessionError> {
        let can_retry_request = matches!(
            req,
            HelperRequest::GetVolumeStats { .. } | HelperRequest::ScanPath { .. }
        );
        match self.run_single_attempt(&req, tx, cancel) {
            Ok(()) => Ok(()),
            Err(IpcSessionError::UnexpectedHelperDisconnect { .. })
                if self.auto_reconnect && can_retry_request && !cancel.is_cancelled() =>
            {
                std::thread::sleep(RECONNECT_BACKOFF_DELAY);
                self.run_single_attempt(&req, tx, cancel)
            }
            Err(err) => Err(err),
        }
    }
}

fn request_id_of(req: &HelperRequest) -> u64 {
    match req {
        HelperRequest::ScanPath { request_id, .. }
        | HelperRequest::Cancel { request_id }
        | HelperRequest::GetVolumeStats { request_id, .. } => *request_id,
    }
}

fn is_terminal_event(ev: &ScanStreamEvent) -> bool {
    matches!(
        ev,
        ScanStreamEvent::Completed { .. }
            | ScanStreamEvent::Error { .. }
            | ScanStreamEvent::Cancelled { .. }
    )
}

pub fn drive_ipc_session_duplex<R: Read, W: Write + Send>(
    req: &HelperRequest,
    reader: &mut R,
    writer: W,
    tx: &Sender<ScanStreamEvent>,
    cancel: &CancellationToken,
) -> Result<(), IpcSessionError> {
    let req_id = request_id_of(req);
    let writer_mutex = Mutex::new(writer);
    let session_done = AtomicBool::new(false);
    let cancel_sent = AtomicBool::new(false);

    {
        let mut w = writer_mutex
            .lock()
            .map_err(|_| IpcSessionError::Protocol("writer mutex poisoned".to_string()))?;
        write_frame(&mut *w, req).map_err(IpcSessionError::Protocol)?;
    }

    std::thread::scope(|scope| {
        let writer_ref = &writer_mutex;
        let done_ref = &session_done;
        let sent_ref = &cancel_sent;

        let watcher = scope.spawn(move || {
            while !done_ref.load(Ordering::Acquire) {
                if cancel.is_cancelled() && !sent_ref.swap(true, Ordering::AcqRel) {
                    if let Ok(mut w) = writer_ref.lock() {
                        let _ = write_frame(&mut *w, &HelperRequest::Cancel { request_id: req_id });
                    }
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });

        let mut session_err = None;

        loop {
            match read_frame::<ScanStreamEvent, _>(reader) {
                Ok(Some(ev)) => {
                    let terminal = is_terminal_event(&ev);
                    if tx.send(ev).is_err() {
                        if !sent_ref.swap(true, Ordering::AcqRel) {
                            if let Ok(mut w) = writer_ref.lock() {
                                let _ = write_frame(
                                    &mut *w,
                                    &HelperRequest::Cancel { request_id: req_id },
                                );
                            }
                        }
                        session_err = Some(IpcSessionError::ChannelClosed);
                        break;
                    }
                    if terminal {
                        break;
                    }
                }
                Ok(None) => {
                    session_err = Some(IpcSessionError::UnexpectedHelperDisconnect {
                        request_id: req_id,
                        stderr_tail: String::new(),
                        exit_code: None,
                    });
                    break;
                }
                Err(err) => {
                    session_err = Some(IpcSessionError::Protocol(err));
                    break;
                }
            }
        }

        done_ref.store(true, Ordering::Release);
        let _ = watcher.join();

        if let Some(err) = session_err {
            return Err(err);
        }
        Ok(())
    })
}

pub fn drive_ipc_session<R: Read, W: Write>(
    req: &HelperRequest,
    reader: &mut R,
    writer: &mut W,
    tx: &Sender<ScanStreamEvent>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let req_id = request_id_of(req);
    write_frame(writer, req)?;

    let mut sent_cancel = false;
    let mut saw_terminal = false;
    while let Some(ev) = read_frame::<ScanStreamEvent, _>(reader)? {
        let terminal = is_terminal_event(&ev);
        if tx.send(ev).is_err() {
            if !sent_cancel {
                let _ = write_frame(writer, &HelperRequest::Cancel { request_id: req_id });
            }
            return Err(IpcSessionError::ChannelClosed.to_string());
        }
        if terminal {
            saw_terminal = true;
            break;
        }
        if cancel.is_cancelled() && !sent_cancel {
            sent_cancel = true;
            let _ = write_frame(writer, &HelperRequest::Cancel { request_id: req_id });
        }
    }
    if !saw_terminal {
        return Err(IpcSessionError::UnexpectedHelperDisconnect {
            request_id: req_id,
            stderr_tail: String::new(),
            exit_code: None,
        }
        .to_string());
    }
    Ok(())
}

impl PrivilegeHelper for SubprocessPrivilegeHelper {
    fn scan_privileged(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        self.run_with_optional_reconnect(req, &tx, &cancel)
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct ElevatedPrivilegeHelper {
    helper_exe: PathBuf,
    connect_timeout: Duration,
}

impl ElevatedPrivilegeHelper {
    #[must_use]
    pub fn new(helper_exe: impl Into<PathBuf>) -> Self {
        Self {
            helper_exe: helper_exe.into(),
            connect_timeout: Duration::from_secs(30),
        }
    }

    #[must_use]
    pub const fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    #[must_use]
    pub fn helper_exe(&self) -> &Path {
        &self.helper_exe
    }

    #[cfg(windows)]
    fn run_windows_elevated_with<F>(
        &self,
        req: &HelperRequest,
        tx: &Sender<ScanStreamEvent>,
        cancel: &CancellationToken,
        launcher: F,
    ) -> Result<(), String>
    where
        F: FnOnce(&Path, &[String]) -> Result<win_platform::OwnedWinHandle, String>,
    {
        let pipe_name = ElevationCommandSpec::windows_random_pipe_name();
        let user_sid = current_user_sid_string();
        let spec = ElevationCommandSpec::for_windows_elevated(
            &self.helper_exe,
            &pipe_name,
            user_sid.as_deref(),
            std::process::id(),
        );
        let sddl = spec
            .security_descriptor
            .as_deref()
            .unwrap_or(WINDOWS_PIPE_SDDL);
        let server = win_platform::WindowsNamedPipeServer::create(&pipe_name, sddl)?;
        let proc_handle = launcher(&self.helper_exe, &spec.args)?;
        let _job = win_platform::OwnedJobObject::create_kill_on_close().inspect(|j| {
            let _ = j.assign_handle(proc_handle.0);
        });
        let (mut reader, writer) = server.accept(self.connect_timeout)?;
        drive_ipc_session_duplex(req, &mut reader, writer, tx, cancel)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(unix)]
struct UnixSocketCleanupGuard(PathBuf);

#[cfg(unix)]
impl Drop for UnixSocketCleanupGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl PrivilegeHelper for ElevatedPrivilegeHelper {
    fn scan_privileged(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        #[cfg(windows)]
        {
            self.run_windows_elevated_with(
                &req,
                &tx,
                &cancel,
                win_platform::launch_elevated_runas,
            )
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            use std::os::unix::net::UnixListener;

            let seq = PIPE_SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
            let socket_path = std::env::temp_dir().join(format!(
                "troy-disk-helper-{}-{seq}.sock",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&socket_path);
            let listener = UnixListener::bind(&socket_path)
                .map_err(|e| format!("failed to bind unix socket: {e}"))?;
            let _sock_guard = UnixSocketCleanupGuard(socket_path.clone());
            std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("failed to chmod 0600 unix socket: {e}"))?;
            listener
                .set_nonblocking(true)
                .map_err(|e| format!("failed to set unix socket nonblocking: {e}"))?;

            let spec = ElevationCommandSpec::for_linux_elevated(
                &self.helper_exe,
                &socket_path.to_string_lossy(),
                std::process::id(),
            );
            let mut cmd = Command::new(&spec.program);
            cmd.args(&spec.args);
            let mut child_guard = ManagedChildGuard::spawn(&mut cmd)?;

            let deadline = Instant::now() + self.connect_timeout;
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        if Instant::now() >= deadline {
                            let (_, stderr_tail) = child_guard.shutdown_and_collect();
                            return Err(format!(
                                "timed out waiting for pkexec helper connection: {stderr_tail}"
                            ));
                        }
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    Err(e) => {
                        let (_, stderr_tail) = child_guard.shutdown_and_collect();
                        return Err(format!("unix socket accept failed: {e} ({stderr_tail})"));
                    }
                }
            };
            stream
                .set_nonblocking(false)
                .map_err(|e| format!("failed to set unix stream blocking: {e}"))?;
            let writer = stream
                .try_clone()
                .map_err(|e| format!("failed to clone unix stream: {e}"))?;
            let mut reader = stream;

            let res = drive_ipc_session_duplex(&req, &mut reader, writer, &tx, &cancel);
            let (exit_status, stderr_tail) = child_guard.shutdown_and_collect();
            let exit_code = exit_status.and_then(|s| s.code());
            match res {
                Ok(_) => Ok(()),
                Err(IpcSessionError::UnexpectedHelperDisconnect { request_id, .. }) => {
                    Err(IpcSessionError::UnexpectedHelperDisconnect {
                        request_id,
                        stderr_tail,
                        exit_code,
                    }
                    .to_string())
                }
                Err(err) => Err(err.to_string()),
            }
        }
    }
}


