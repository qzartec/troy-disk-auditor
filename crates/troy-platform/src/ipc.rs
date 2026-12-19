//! Length-prefixed `postcard` IPC framing and privileged helper abstraction.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crossbeam_channel::Sender;
use serde::de::DeserializeOwned;
use serde::Serialize;
use troy_model::{HelperRequest, ScanStreamEvent};
use troy_scanner::CancellationToken;

/// Maximum allowed IPC frame payload size (16 MiB).
pub const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Default Linux PolicyKit helper install path.
pub const LINUX_HELPER_PATH: &str = "/usr/libexec/troy-disk-helper";

/// Windows Named Pipe SDDL allowing SYSTEM, Administrators, and the creating owner.
pub const WINDOWS_PIPE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;OW)";

/// Serializes `msg` with `postcard` and writes a 4-byte little-endian length prefix
/// followed by the payload bytes.
///
/// # Errors
///
/// Returns an error if serialization fails, the payload exceeds
/// [`MAX_IPC_FRAME_BYTES`], or the underlying writer fails.
pub fn write_frame<T: Serialize, W: Write>(writer: &mut W, msg: &T) -> Result<(), String> {
    let payload = postcard::to_allocvec(msg).map_err(|e| format!("IPC serialize error: {e}"))?;
    if payload.len() > MAX_IPC_FRAME_BYTES {
        return Err(format!(
            "IPC frame too large: {} bytes (max {MAX_IPC_FRAME_BYTES})",
            payload.len()
        ));
    }
    let len_bytes = (payload.len() as u32).to_le_bytes();
    writer
        .write_all(&len_bytes)
        .map_err(|e| format!("IPC write header error: {e}"))?;
    writer
        .write_all(&payload)
        .map_err(|e| format!("IPC write payload error: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("IPC flush error: {e}"))?;
    Ok(())
}

/// Reads a single length-prefixed `postcard` frame from `reader`.
///
/// Returns `Ok(None)` on a clean EOF before the first header byte.
///
/// # Errors
///
/// Returns an error on truncated headers/payloads, frames larger than
/// [`MAX_IPC_FRAME_BYTES`], I/O failures, or `postcard` deserialization errors.
pub fn read_frame<T: DeserializeOwned, R: Read>(reader: &mut R) -> Result<Option<T>, String> {
    let mut header = [0u8; 4];
    match reader.read(&mut header[..1]) {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(format!("IPC read header error: {e}")),
    }
    reader
        .read_exact(&mut header[1..])
        .map_err(|e| format!("truncated IPC frame header: {e}"))?;

    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_IPC_FRAME_BYTES {
        return Err(format!(
            "IPC frame exceeds limit: {len} bytes (max {MAX_IPC_FRAME_BYTES})"
        ));
    }

    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .map_err(|e| format!("truncated IPC frame payload: {e}"))?;

    let msg = postcard::from_bytes(&payload).map_err(|e| format!("IPC deserialize error: {e}"))?;
    Ok(Some(msg))
}

/// Pure description of an OS elevation command used to launch `troy-disk-helper`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationCommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub ipc_endpoint: String,
    pub security_descriptor: Option<String>,
}

impl ElevationCommandSpec {
    /// Generates a deterministic Windows Named Pipe path for `session_id`.
    #[must_use]
    pub fn windows_pipe_name(session_id: u64) -> String {
        format!(r"\\.\pipe\troy-disk-helper-{session_id}")
    }

    /// Builds a Windows UAC `runas` elevation command specification with a
    /// restricted Named Pipe DACL.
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

    /// Builds a Linux PolicyKit (`pkexec`) command specification.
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
}

/// Abstraction over the read-only privileged helper process.
pub trait PrivilegeHelper: Send + Sync {
    /// Sends `req` to the helper and streams events into `tx` until completion,
    /// error, or cancellation via `cancel`.
    ///
    /// # Errors
    ///
    /// Returns an error if the helper cannot be launched or the IPC channel fails.
    fn scan_privileged(
        &self,
        req: HelperRequest,
        tx: Sender<ScanStreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), String>;
}

/// Deterministic in-memory [`PrivilegeHelper`] for unit and UI tests.
#[derive(Debug, Clone)]
pub struct MockPrivilegeHelper {
    events: Vec<ScanStreamEvent>,
    error: Option<String>,
}

impl MockPrivilegeHelper {
    /// Creates a mock helper emitting `events` in order.
    #[must_use]
    pub fn with_events(events: Vec<ScanStreamEvent>) -> Self {
        Self {
            events,
            error: None,
        }
    }

    /// Creates a mock helper that returns `error` immediately.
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

/// [`PrivilegeHelper`] backed by a local `troy-disk-helper --stdio-ipc` subprocess.
#[derive(Debug, Clone)]
pub struct SubprocessPrivilegeHelper {
    helper_exe: PathBuf,
}

impl SubprocessPrivilegeHelper {
    /// Creates a subprocess helper pointing to `helper_exe`.
    #[must_use]
    pub fn new(helper_exe: impl Into<PathBuf>) -> Self {
        Self {
            helper_exe: helper_exe.into(),
        }
    }

    /// Returns the configured helper executable path.
    #[must_use]
    pub fn helper_exe(&self) -> &Path {
        &self.helper_exe
    }
}

fn drive_ipc_session<R: Read, W: Write>(
    req: &HelperRequest,
    reader: &mut R,
    writer: &mut W,
    tx: &Sender<ScanStreamEvent>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let req_id = match req {
        HelperRequest::ScanPath { request_id, .. }
        | HelperRequest::Cancel { request_id }
        | HelperRequest::GetVolumeStats { request_id, .. } => *request_id,
    };

    write_frame(writer, req)?;

    let mut sent_cancel = false;
    while let Some(ev) = read_frame::<ScanStreamEvent, _>(reader)? {
        let is_terminal = matches!(
            ev,
            ScanStreamEvent::Completed { .. }
                | ScanStreamEvent::Error { .. }
                | ScanStreamEvent::Cancelled { .. }
        );
        let _ = tx.send(ev);
        if is_terminal {
            break;
        }
        if cancel.is_cancelled() && !sent_cancel {
            sent_cancel = true;
            let _ = write_frame(writer, &HelperRequest::Cancel { request_id: req_id });
        }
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
        let mut child = Command::new(&self.helper_exe)
            .arg("--stdio-ipc")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                format!(
                    "failed to spawn helper {}: {e}",
                    self.helper_exe.display()
                )
            })?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "helper stdin unavailable".to_string())?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "helper stdout unavailable".to_string())?;

        let res = drive_ipc_session(&req, &mut stdout, &mut stdin, &tx, &cancel);

        drop(stdin);
        let _ = child.wait();
        res
    }
}


