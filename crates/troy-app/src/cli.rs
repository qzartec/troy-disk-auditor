use std::ffi::OsString;
use std::path::PathBuf;

use troy_model::{MotionPreset, SizeUnit, ThemeMode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub scan_path: Option<PathBuf>,
    pub theme: ThemeMode,
    pub theme_explicit: bool,
    pub size_unit: SizeUnit,
    pub size_unit_explicit: bool,
    pub motion: Option<MotionPreset>,
    pub admin: bool,
    pub diagnostics: bool,
    pub json: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            scan_path: None,
            theme: ThemeMode::System,
            theme_explicit: false,
            size_unit: SizeUnit::Si,
            size_unit_explicit: false,
            motion: None,
            admin: false,
            diagnostics: false,
            json: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    RunGui(AppConfig),
    RunHeadlessScan {
        path: PathBuf,
        admin: bool,
        json: bool,
    },
    Diagnostics {
        json: bool,
    },
    Version,
    Help,
}

pub mod exit_code {
    pub const SUCCESS: u8 = 0;
    pub const GENERAL: u8 = 1;
    pub const USAGE: u8 = 2;
    pub const PERMISSION_DENIED: u8 = 3;
    pub const PATH_NOT_FOUND: u8 = 4;
    pub const PARTIAL: u8 = 5;
    pub const DISK_FULL: u8 = 6;
    pub const INTERRUPTED: u8 = 130;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliFailure {
    pub code: u8,
    pub message: String,
}

impl CliFailure {
    #[must_use]
    pub fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn general(message: impl Into<String>) -> Self {
        Self::new(exit_code::GENERAL, message)
    }

    #[must_use]
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(exit_code::USAGE, message)
    }
}

impl std::fmt::Display for CliFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliFailure {}

#[must_use]
pub fn release_version() -> &'static str {
    match option_env!("TROY_RELEASE_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => env!("CARGO_PKG_VERSION"),
    }
}

#[must_use]
pub fn version_text() -> String {
    format!("Troy Disk Auditor {}", release_version())
}

#[must_use]
pub const fn usage_text() -> &'static str {
    "Troy Disk Auditor - Fast cross-platform disk space auditor\n\
\n\
Usage:\n\
  troy-disk-auditor [OPTIONS]\n\
\n\
Options:\n\
  --scan <PATH>                  Scan path (headless with --json, else open in GUI)\n\
  --theme <dark|light|system>    UI color theme (default: system)\n\
  --units <si|iec>               Size display units (default: si)\n\
  --motion <full|eco|reduced>    Override detected motion preset\n\
  --admin                        Request elevated scan mode\n\
  --diagnostics                  Print platform and runtime diagnostics and exit\n\
  --json                         Emit JSON output (requires --scan or --diagnostics)\n\
  -V, --version                  Print version information and exit\n\
  -h, --help                     Print this help message and exit\n\
\n\
A value that starts with '-' can be passed after a lone '--' (for example\n\
'--scan -- --odd-name').\n\
\n\
Exit codes:\n\
    0  success\n\
    1  general runtime or I/O error\n\
    2  invalid arguments or incompatible options\n\
    3  permission denied or elevation declined\n\
    4  target path not found or invalid\n\
    5  partial result (scan degraded or skipped branches)\n\
    6  target volume is out of free space\n\
  130  interrupted by SIGINT (Ctrl+C) or SIGTERM"
}

const SEPARATOR: &str = "--";

fn is_flag_like(value: &str) -> bool {
    value.starts_with("--") || matches!(value, "-V" | "-h")
}

fn next_value(flag: &str, iter: &mut impl Iterator<Item = OsString>) -> Result<OsString, String> {
    let val = iter
        .next()
        .ok_or_else(|| format!("missing value for {flag}"))?;
    let val = match val.to_str() {
        Some(SEPARATOR) => iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?,
        Some(text) if is_flag_like(text) => {
            return Err(format!("missing value for {flag}"));
        }
        _ => val,
    };
    if val.is_empty() {
        return Err(format!("empty value for {flag}"));
    }
    Ok(val)
}

fn next_text_value(
    flag: &str,
    iter: &mut impl Iterator<Item = OsString>,
) -> Result<String, String> {
    let val = next_value(flag, iter)?;
    val.into_string().map_err(|raw| {
        format!(
            "value for {flag} is not valid UTF-8: {}",
            raw.to_string_lossy()
        )
    })
}

fn parse_theme(raw: &str) -> Result<ThemeMode, String> {
    match raw.to_ascii_lowercase().as_str() {
        "dark" => Ok(ThemeMode::Dark),
        "light" => Ok(ThemeMode::Light),
        "system" => Ok(ThemeMode::System),
        _ => Err(format!(
            "invalid --theme value '{raw}': expected dark, light, or system"
        )),
    }
}

fn parse_units(raw: &str) -> Result<SizeUnit, String> {
    match raw.to_ascii_lowercase().as_str() {
        "si" => Ok(SizeUnit::Si),
        "iec" => Ok(SizeUnit::Iec),
        _ => Err(format!(
            "invalid --units value '{raw}': expected si or iec"
        )),
    }
}

fn parse_motion(raw: &str) -> Result<MotionPreset, String> {
    match raw.to_ascii_lowercase().as_str() {
        "full" => Ok(MotionPreset::FullMotion),
        "eco" => Ok(MotionPreset::Eco),
        "reduced" => Ok(MotionPreset::Reduced),
        _ => Err(format!(
            "invalid --motion value '{raw}': expected full, eco, or reduced"
        )),
    }
}

fn priority_action(args: &[OsString]) -> Option<CliAction> {
    for arg in args {
        match arg.to_str() {
            Some(SEPARATOR) => return None,
            Some("--version" | "-V") => return Some(CliAction::Version),
            Some("--help" | "-h") => return Some(CliAction::Help),
            _ => {}
        }
    }
    None
}

pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<CliAction, String> {
    parse_args_os(args.into_iter().map(OsString::from))
}

pub fn parse_args_os<I: IntoIterator<Item = OsString>>(args: I) -> Result<CliAction, String> {
    let args: Vec<OsString> = args.into_iter().collect();
    if let Some(action) = priority_action(&args) {
        return Ok(action);
    }

    let mut cfg = AppConfig::default();
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        let Some(flag) = arg.to_str() else {
            return Err(format!(
                "argument is not valid UTF-8: {}",
                arg.to_string_lossy()
            ));
        };
        match flag {
            "--scan" => {
                let path = next_value("--scan", &mut iter)?;
                cfg.scan_path = Some(PathBuf::from(path));
            }
            "--theme" => {
                let raw = next_text_value("--theme", &mut iter)?;
                cfg.theme = parse_theme(&raw)?;
                cfg.theme_explicit = true;
            }
            "--units" => {
                let raw = next_text_value("--units", &mut iter)?;
                cfg.size_unit = parse_units(&raw)?;
                cfg.size_unit_explicit = true;
            }
            "--motion" => {
                let raw = next_text_value("--motion", &mut iter)?;
                cfg.motion = Some(parse_motion(&raw)?);
            }
            "--admin" => cfg.admin = true,
            "--diagnostics" => cfg.diagnostics = true,
            "--json" => cfg.json = true,
            SEPARATOR => {
                if let Some(extra) = iter.next() {
                    return Err(format!(
                        "unexpected argument after '--': {}",
                        extra.to_string_lossy()
                    ));
                }
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if cfg.diagnostics {
        if cfg.scan_path.is_some() {
            return Err("--diagnostics cannot be combined with --scan".to_string());
        }
        return Ok(CliAction::Diagnostics { json: cfg.json });
    }

    if cfg.json {
        return match cfg.scan_path {
            Some(path) => Ok(CliAction::RunHeadlessScan {
                path,
                admin: cfg.admin,
                json: true,
            }),
            None => Err("--json requires --scan <PATH> or --diagnostics".to_string()),
        };
    }

    Ok(CliAction::RunGui(cfg))
}


