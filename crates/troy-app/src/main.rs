#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::io;
use std::process::ExitCode;

use troy_app::cli::{exit_code, parse_args_os, CliAction};
use troy_app::runtime::{build_native_options, execute_action, AppRuntime};
use troy_app::signals;
use troy_scanner::CancellationToken;

#[cfg(all(windows, not(debug_assertions)))]
mod win_release {
    use std::ffi::c_void;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{
        GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileType, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_UNKNOWN,
        OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
        STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
    };

    fn is_usable(handle: HANDLE) -> bool {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return false;
        }
        unsafe { GetFileType(handle) != FILE_TYPE_UNKNOWN }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn rebind_to_console(std_handle: u32) {
        let name = wide("CONOUT$");
        unsafe {
            let console: HANDLE = CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut::<c_void>(),
            );
            if console != INVALID_HANDLE_VALUE && !console.is_null() {
                SetStdHandle(std_handle, console);
            }
        }
    }

    pub fn attach_parent_console_if_needed() {
        let (out_ok, err_ok) = unsafe {
            (
                is_usable(GetStdHandle(STD_OUTPUT_HANDLE)),
                is_usable(GetStdHandle(STD_ERROR_HANDLE)),
            )
        };
        if out_ok && err_ok {
            return;
        }
        let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        if attached == 0 {
            return;
        }
        if !out_ok {
            rebind_to_console(STD_OUTPUT_HANDLE);
        }
        if !err_ok {
            rebind_to_console(STD_ERROR_HANDLE);
        }
    }

    pub fn show_startup_error(message: &str, log_path: Option<&Path>) {
        let mut text = format!("Troy Disk Auditor failed to start.\n\n{message}");
        if let Some(path) = log_path {
            text.push_str(&format!("\n\nDetails were saved to:\n{}", path.display()));
        }
        let body = wide(&text);
        let title = wide("Troy Disk Auditor");
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                body.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
            );
        }
    }
}

fn report_startup_failure_in(dir: Option<&std::path::Path>, message: &str) -> Option<std::path::PathBuf> {
    let log_path = dir.and_then(|d| troy_platform::write_startup_error_log(d, message).ok());
    if let Some(path) = &log_path {
        eprintln!("startup error details saved to {}", path.display());
    }
    #[cfg(all(windows, not(debug_assertions)))]
    win_release::show_startup_error(message, log_path.as_deref());
    log_path
}

fn report_startup_failure(message: &str) {
    let dir = troy_app::preferences::app_state_dir();
    let _ = report_startup_failure_in(dir.as_deref(), message);
}

fn run_gui(config: troy_app::cli::AppConfig) -> Result<(), String> {
    let options = build_native_options();
    let result = eframe::run_native(
        troy_app::runtime::WINDOW_TITLE,
        options,
        Box::new(move |cc| {
            troy_ui::theme::install_fonts(&cc.egui_ctx);
            Ok(Box::new(AppRuntime::new(&config)))
        }),
    )
    .map_err(|e| e.to_string());
    if let Err(message) = &result {
        report_startup_failure(message);
    }
    result
}

fn run_with_args(
    args: Vec<std::ffi::OsString>,
    out: &mut dyn io::Write,
    run_gui_fn: fn(troy_app::cli::AppConfig) -> Result<(), String>,
) -> ExitCode {
    let parsed = parse_args_os(args);

    #[cfg(all(windows, not(debug_assertions)))]
    if !matches!(parsed, Ok(CliAction::RunGui(_))) {
        win_release::attach_parent_console_if_needed();
    }

    let action = match parsed {
        Ok(action) => action,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!("Try 'troy-disk-auditor --help' for usage.");
            return ExitCode::from(exit_code::USAGE);
        }
    };

    let cancel = CancellationToken::new();
    let watcher = if matches!(action, CliAction::RunGui(_)) {
        None
    } else {
        match signals::install(cancel.clone()) {
            Ok(watcher) => Some(watcher),
            Err(err) => {
                eprintln!("warning: could not install interrupt handler: {err}");
                None
            }
        }
    };

    let result = execute_action(action, &mut { out }, &cancel, run_gui_fn);
    drop(watcher);

    match result {
        Ok(()) => ExitCode::from(exit_code::SUCCESS),
        Err(failure) => {
            if failure.code != exit_code::INTERRUPTED {
                eprintln!("error: {failure}");
            }
            ExitCode::from(failure.code)
        }
    }
}

fn main() -> ExitCode {
    let mut stdout = io::stdout();
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    run_with_args(args, &mut stdout, run_gui)
}


