//! Command-line interface parsing and configuration for Troy Disk Auditor.

use std::path::PathBuf;

use troy_model::{MotionPreset, SizeUnit, ThemeMode};

/// Resolved configuration passed to the GUI or runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub scan_path: Option<PathBuf>,
    pub theme: ThemeMode,
    pub theme_explicit: bool,
    pub size_unit: SizeUnit,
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
            motion: None,
            admin: false,
            diagnostics: false,
            json: false,
        }
    }
}

/// Top-level action produced by [`parse_args`].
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

/// Returns the version banner printed by `--version` / `-V`.
#[must_use]
pub fn version_text() -> String {
    format!("Troy Disk Auditor {}", env!("CARGO_PKG_VERSION"))
}

/// Returns the help text printed by `--help` / `-h`.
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
  --json                         Emit JSON output (with --diagnostics or --scan)\n\
  -V, --version                  Print version information and exit\n\
  -h, --help                     Print this help message and exit"
}

fn next_value(flag: &str, iter: &mut impl Iterator<Item = String>) -> Result<String, String> {
    let val = iter
        .next()
        .ok_or_else(|| format!("missing value for {flag}"))?;
    if val.is_empty() {
        return Err(format!("empty value for {flag}"));
    }
    Ok(val)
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

/// Parses command-line arguments (excluding `argv[0]`) into a [`CliAction`].
///
/// # Errors
///
/// Returns a descriptive error message when an unknown flag or invalid/missing
/// argument value is encountered.
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<CliAction, String> {
    let mut cfg = AppConfig::default();
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--version" | "-V" => return Ok(CliAction::Version),
            "--help" | "-h" => return Ok(CliAction::Help),
            "--scan" => {
                let path = next_value("--scan", &mut iter)?;
                cfg.scan_path = Some(PathBuf::from(path));
            }
            "--theme" => {
                let raw = next_value("--theme", &mut iter)?;
                cfg.theme = parse_theme(&raw)?;
                cfg.theme_explicit = true;
            }
            "--units" => {
                let raw = next_value("--units", &mut iter)?;
                cfg.size_unit = parse_units(&raw)?;
            }
            "--motion" => {
                let raw = next_value("--motion", &mut iter)?;
                cfg.motion = Some(parse_motion(&raw)?);
            }
            "--admin" => cfg.admin = true,
            "--diagnostics" => cfg.diagnostics = true,
            "--json" => cfg.json = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if cfg.diagnostics {
        return Ok(CliAction::Diagnostics { json: cfg.json });
    }

    if cfg.json {
        if let Some(path) = cfg.scan_path {
            return Ok(CliAction::RunHeadlessScan {
                path,
                admin: cfg.admin,
                json: true,
            });
        }
    }

    Ok(CliAction::RunGui(cfg))
}


