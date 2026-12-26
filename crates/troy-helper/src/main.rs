pub mod cli;
pub mod protocol;
pub mod runner;

use std::io;
use std::process::ExitCode;

use troy_scanner::OsFsBackend;

use crate::cli::{parse_args_os, HelperCommand, HELP_TEXT, VERSION_TEXT};
use crate::runner::{run_ipc_loop, spawn_parent_watchdog};

#[cfg(windows)]
mod win_pipe {
    use std::io::{self, Read, Write};
    use std::sync::Arc;

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
        GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
    use windows_sys::Win32::System::Threading::CreateEventW;
    use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};

    pub struct OwnedHandle(HANDLE);

    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub struct OverlappedPipeEnd {
        handle: Arc<OwnedHandle>,
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn create_manual_reset_event() -> io::Result<OwnedHandle> {
        let ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if ev.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedHandle(ev))
    }

    fn finish_overlapped(
        handle: HANDLE,
        immediate_ok: i32,
        overlapped: &OVERLAPPED,
        mut transferred: u32,
        eof_on_broken_pipe: bool,
    ) -> io::Result<usize> {
        if immediate_ok != 0 {
            return Ok(transferred as usize);
        }
        let err = unsafe { GetLastError() };
        if eof_on_broken_pipe && err == ERROR_BROKEN_PIPE {
            return Ok(0);
        }
        if err != ERROR_IO_PENDING {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        let wait_ok = unsafe { GetOverlappedResult(handle, overlapped, &mut transferred, 1) };
        if wait_ok != 0 {
            return Ok(transferred as usize);
        }
        let wait_err = unsafe { GetLastError() };
        if eof_on_broken_pipe && wait_err == ERROR_BROKEN_PIPE {
            return Ok(0);
        }
        Err(io::Error::from_raw_os_error(wait_err as i32))
    }

    pub fn connect_named_pipe(
        pipe_name: &str,
    ) -> Result<(OverlappedPipeEnd, OverlappedPipeEnd), String> {
        let wide = to_wide_null(pipe_name);
        for _ in 0..20 {
            let raw = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    std::ptr::null_mut(),
                )
            };
            if raw != INVALID_HANDLE_VALUE {
                let handle = Arc::new(OwnedHandle(raw));
                return Ok((
                    OverlappedPipeEnd {
                        handle: Arc::clone(&handle),
                    },
                    OverlappedPipeEnd { handle },
                ));
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_BUSY {
                let _ = unsafe { WaitNamedPipeW(wide.as_ptr(), 500) };
                continue;
            }
            return Err(format!(
                "failed to open named pipe '{pipe_name}': {}",
                io::Error::from_raw_os_error(err as i32)
            ));
        }
        Err(format!("timed out waiting for named pipe '{pipe_name}'"))
    }

    impl Read for OverlappedPipeEnd {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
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
            finish_overlapped(self.handle.0, ok, &overlapped, transferred, true)
        }
    }

    impl Write for OverlappedPipeEnd {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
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
            finish_overlapped(self.handle.0, ok, &overlapped, transferred, false)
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
}

fn install_watchdog_if_requested(parent_pid: Option<u32>) -> Result<(), String> {
    if let Some(pid) = parent_pid {
        spawn_parent_watchdog(pid, || {
            std::process::exit(1);
        })?;
    }
    Ok(())
}

fn run_command(command: HelperCommand) -> ExitCode {
    match command {
        HelperCommand::Version => {
            println!("{VERSION_TEXT}");
            ExitCode::SUCCESS
        }
        HelperCommand::Help => {
            print!("{HELP_TEXT}");
            ExitCode::SUCCESS
        }
        HelperCommand::StdioIpc { parent_pid } => {
            if let Err(err) = install_watchdog_if_requested(parent_pid) {
                eprintln!("watchdog error: {err}");
                return ExitCode::FAILURE;
            }
            let mut reader = io::stdin();
            let mut writer = io::stdout();
            let backend = OsFsBackend;
            match run_ipc_loop(&mut reader, &mut writer, &backend) {
                Ok(_) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("ipc error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        HelperCommand::NamedPipeIpc {
            pipe_name,
            sddl: _,
            parent_pid,
        } => {
            #[cfg(windows)]
            {
                if let Err(err) = install_watchdog_if_requested(parent_pid) {
                    eprintln!("watchdog error: {err}");
                    return ExitCode::FAILURE;
                }
                let (mut reader, mut writer) = match win_pipe::connect_named_pipe(&pipe_name) {
                    Ok(pair) => pair,
                    Err(err) => {
                        eprintln!("pipe error: {err}");
                        return ExitCode::FAILURE;
                    }
                };
                let backend = OsFsBackend;
                match run_ipc_loop(&mut reader, &mut writer, &backend) {
                    Ok(_) => ExitCode::SUCCESS,
                    Err(err) => {
                        eprintln!("ipc error: {err}");
                        ExitCode::FAILURE
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (pipe_name, parent_pid);
                eprintln!("error: --pipe is only supported on Windows platforms");
                ExitCode::FAILURE
            }
        }
        HelperCommand::UnixSocketIpc {
            socket_path,
            parent_pid,
        } => {
            #[cfg(unix)]
            {
                use std::os::unix::net::UnixStream;

                if let Err(err) = install_watchdog_if_requested(parent_pid) {
                    eprintln!("watchdog error: {err}");
                    return ExitCode::FAILURE;
                }
                let mut reader = match UnixStream::connect(&socket_path) {
                    Ok(stream) => stream,
                    Err(err) => {
                        eprintln!(
                            "socket error: failed to connect to '{}': {err}",
                            socket_path.display()
                        );
                        return ExitCode::FAILURE;
                    }
                };
                let mut writer = match reader.try_clone() {
                    Ok(stream) => stream,
                    Err(err) => {
                        eprintln!("socket error: failed to clone stream: {err}");
                        return ExitCode::FAILURE;
                    }
                };
                let backend = OsFsBackend;
                match run_ipc_loop(&mut reader, &mut writer, &backend) {
                    Ok(_) => ExitCode::SUCCESS,
                    Err(err) => {
                        eprintln!("ipc error: {err}");
                        ExitCode::FAILURE
                    }
                }
            }
            #[cfg(not(unix))]
            {
                let _ = (socket_path, parent_pid);
                eprintln!("error: --socket is only supported on Unix platforms");
                ExitCode::FAILURE
            }
        }
    }
}

fn main() -> ExitCode {
    let command = match parse_args_os(std::env::args_os().skip(1)) {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    run_command(command)
}


