pub const VERSION_TEXT: &str = concat!("troy-disk-helper ", env!("CARGO_PKG_VERSION"));

pub const HELP_TEXT: &str = "\
troy-disk-helper - read-only privileged scanner helper for Troy Disk Auditor

USAGE:
    troy-disk-helper --stdio-ipc
    troy-disk-helper --version | -V
    troy-disk-helper --help | -h
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperCommand {
    StdioIpc,
    Version,
    Help,
}

pub fn parse_args<I>(args: I) -> Result<HelperCommand, String>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let Some(first) = iter.next() else {
        return Err("missing required flag; pass --stdio-ipc, --version, or --help".to_string());
    };

    let cmd = match first.as_str() {
        "--stdio-ipc" => HelperCommand::StdioIpc,
        "--version" | "-V" => HelperCommand::Version,
        "--help" | "-h" => HelperCommand::Help,
        other => {
            return Err(format!("unknown flag '{other}'; pass --help for usage"));
        }
    };

    if let Some(extra) = iter.next() {
        return Err(format!(
            "unexpected extra argument '{extra}'; pass --help for usage"
        ));
    }

    Ok(cmd)
}


