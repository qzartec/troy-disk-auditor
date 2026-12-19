//! Minimal read-only privileged scanner helper (`troy-disk-helper`).
//!
//! Intentionally has zero GUI and zero network dependencies.

pub mod cli;
pub mod protocol;
pub mod runner;

use std::io;
use std::process::ExitCode;

use troy_scanner::OsFsBackend;

use crate::cli::{parse_args, HelperCommand, HELP_TEXT, VERSION_TEXT};
use crate::runner::run_ipc_loop;

fn main() -> ExitCode {
    let command = match parse_args(std::env::args().skip(1)) {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    match command {
        HelperCommand::Version => {
            println!("{VERSION_TEXT}");
            ExitCode::SUCCESS
        }
        HelperCommand::Help => {
            print!("{HELP_TEXT}");
            ExitCode::SUCCESS
        }
        HelperCommand::StdioIpc => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            let mut reader = stdin.lock();
            let mut writer = stdout.lock();
            let backend = OsFsBackend;
            match run_ipc_loop(&mut reader, &mut writer, &backend) {
                Ok(_) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("ipc error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
