#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Thin entry point for the Troy Disk Auditor desktop application (`troy-disk-auditor`).

use std::io;
use std::process::ExitCode;

use troy_app::cli::parse_args;
use troy_app::runtime::{build_native_options, execute_action, AppRuntime};

#[cfg(all(windows, not(debug_assertions)))]
fn attach_parent_console_if_needed() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const FILE_TYPE_UNKNOWN: u32 = 0;

    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> *mut core::ffi::c_void;
        fn GetFileType(h_file: *mut core::ffi::c_void) -> u32;
    }

    // SAFETY: Standard Win32 kernel32 console/handle queries. We only attach to
    // the parent console when stdout is not already redirected to a pipe/file.
    unsafe {
        let h_out = GetStdHandle(STD_OUTPUT_HANDLE);
        if h_out.is_null() || h_out == (-1isize) as *mut core::ffi::c_void
            || GetFileType(h_out) == FILE_TYPE_UNKNOWN
        {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn main() -> ExitCode {
    let parsed = parse_args(std::env::args().skip(1));
    #[cfg(all(windows, not(debug_assertions)))]
    if !matches!(parsed, Ok(troy_app::cli::CliAction::RunGui(_))) {
        attach_parent_console_if_needed();
    }

    let result = parsed.and_then(|action| {
        let mut stdout = io::stdout();
        execute_action(action, &mut stdout, |config| {
            let options = build_native_options();
            eframe::run_native(
                troy_app::runtime::WINDOW_TITLE,
                options,
                Box::new(move |cc| {
                    troy_ui::theme::install_fonts(&cc.egui_ctx);
                    Ok(Box::new(AppRuntime::new(&config)))
                }),
            )
            .map_err(|e| e.to_string())
        })
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
