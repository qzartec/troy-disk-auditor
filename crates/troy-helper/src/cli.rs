use std::ffi::OsString;
use std::path::PathBuf;

pub const VERSION_TEXT: &str = concat!("troy-disk-helper ", env!("CARGO_PKG_VERSION"));

pub const HELP_TEXT: &str = "\
troy-disk-helper - read-only privileged scanner helper for Troy Disk Auditor

USAGE:
    troy-disk-helper --stdio-ipc [--parent-pid <pid>]
    troy-disk-helper --stdio [--parent-pid <pid>]
    troy-disk-helper --pipe <name> [--sddl <sddl>] [--parent-pid <pid>]
    troy-disk-helper --socket <path> [--parent-pid <pid>]
    troy-disk-helper --version | -V
    troy-disk-helper --help | -h
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperCommand {
    StdioIpc {
        parent_pid: Option<u32>,
    },
    NamedPipeIpc {
        pipe_name: String,
        sddl: Option<String>,
        parent_pid: Option<u32>,
    },
    UnixSocketIpc {
        socket_path: PathBuf,
        parent_pid: Option<u32>,
    },
    Version,
    Help,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TransportChoice {
    Stdio,
    Pipe(String),
    Socket(PathBuf),
}

fn require_next_value<I>(iter: &mut I, flag: &str) -> Result<OsString, String>
where
    I: Iterator<Item = OsString>,
{
    iter.next()
        .ok_or_else(|| format!("missing value for {flag}; pass --help for usage"))
}

fn require_utf8_non_empty(val: OsString, flag: &str) -> Result<String, String> {
    let text = val
        .into_string()
        .map_err(|raw| format!("invalid UTF-8 value for {flag}: '{}'", raw.to_string_lossy()))?;
    if text.is_empty() {
        return Err(format!("empty value for {flag}; pass --help for usage"));
    }
    Ok(text)
}

pub fn parse_args_os<I, S>(args: I) -> Result<HelperCommand, String>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut iter = args.into_iter().map(Into::into);
    let Some(first) = iter.next() else {
        return Err(
            "missing required flag; pass --stdio-ipc, --stdio, --pipe, --socket, --version, or --help"
                .to_string(),
        );
    };

    if let Some(first_str) = first.to_str() {
        match first_str {
            "--version" | "-V" => {
                if let Some(extra) = iter.next() {
                    return Err(format!(
                        "unexpected extra argument '{}'; pass --help for usage",
                        extra.to_string_lossy()
                    ));
                }
                return Ok(HelperCommand::Version);
            }
            "--help" | "-h" => {
                if let Some(extra) = iter.next() {
                    return Err(format!(
                        "unexpected extra argument '{}'; pass --help for usage",
                        extra.to_string_lossy()
                    ));
                }
                return Ok(HelperCommand::Help);
            }
            _ => {}
        }
    }

    let mut transport: Option<TransportChoice> = None;
    let mut sddl: Option<String> = None;
    let mut parent_pid: Option<u32> = None;

    let mut current = Some(first);
    while let Some(arg) = current {
        let Some(flag) = arg.to_str() else {
            return Err(format!(
                "unknown flag '{}'; pass --help for usage",
                arg.to_string_lossy()
            ));
        };

        match flag {
            "--stdio-ipc" | "--stdio" => {
                if transport.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{flag}'; multiple transports specified"
                    ));
                }
                transport = Some(TransportChoice::Stdio);
            }
            "--pipe" => {
                if transport.is_some() {
                    return Err(
                        "unexpected extra argument '--pipe'; multiple transports specified"
                            .to_string(),
                    );
                }
                let raw = require_next_value(&mut iter, "--pipe")?;
                let pipe_name = require_utf8_non_empty(raw, "--pipe")?;
                transport = Some(TransportChoice::Pipe(pipe_name));
            }
            "--sddl" => {
                if sddl.is_some() {
                    return Err("duplicate --sddl flag".to_string());
                }
                let raw = require_next_value(&mut iter, "--sddl")?;
                sddl = Some(require_utf8_non_empty(raw, "--sddl")?);
            }
            "--socket" => {
                if transport.is_some() {
                    return Err(
                        "unexpected extra argument '--socket'; multiple transports specified"
                            .to_string(),
                    );
                }
                let raw = require_next_value(&mut iter, "--socket")?;
                if raw.is_empty() {
                    return Err("empty value for --socket; pass --help for usage".to_string());
                }
                transport = Some(TransportChoice::Socket(PathBuf::from(raw)));
            }
            "--parent-pid" => {
                if parent_pid.is_some() {
                    return Err("duplicate --parent-pid flag".to_string());
                }
                let raw = require_next_value(&mut iter, "--parent-pid")?;
                let pid_str = require_utf8_non_empty(raw, "--parent-pid")?;
                let pid = pid_str
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --parent-pid value '{pid_str}'"))?;
                if pid == 0 {
                    return Err("invalid --parent-pid value '0'".to_string());
                }
                parent_pid = Some(pid);
            }
            "--version" | "-V" | "--help" | "-h" => {
                return Err(format!(
                    "unexpected extra argument '{flag}'; pass --help for usage"
                ));
            }
            other => {
                return Err(format!("unknown flag '{other}'; pass --help for usage"));
            }
        }
        current = iter.next();
    }

    match transport {
        Some(TransportChoice::Stdio) => {
            if sddl.is_some() {
                return Err("--sddl can only be used with --pipe".to_string());
            }
            Ok(HelperCommand::StdioIpc { parent_pid })
        }
        Some(TransportChoice::Pipe(pipe_name)) => Ok(HelperCommand::NamedPipeIpc {
            pipe_name,
            sddl,
            parent_pid,
        }),
        Some(TransportChoice::Socket(socket_path)) => {
            if sddl.is_some() {
                return Err("--sddl can only be used with --pipe".to_string());
            }
            Ok(HelperCommand::UnixSocketIpc {
                socket_path,
                parent_pid,
            })
        }
        None => Err(
            "missing transport flag; pass --stdio-ipc, --stdio, --pipe, or --socket".to_string(),
        ),
    }
}

pub fn parse_args<I>(args: I) -> Result<HelperCommand, String>
where
    I: IntoIterator<Item = String>,
{
    parse_args_os(args)
}


