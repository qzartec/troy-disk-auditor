//! 4-byte little-endian length-prefixed `postcard` frame codec for helper IPC.
//!
//! Wire format matches `troy-platform::ipc` exactly.

use std::io::{ErrorKind, Read, Write};

use serde::de::DeserializeOwned;
use serde::Serialize;

/// Maximum permitted serialized frame payload size (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Serializes `value` with `postcard` and writes a 4-byte LE length-prefixed frame.
pub fn write_frame<T: Serialize, W: Write>(writer: &mut W, value: &T) -> Result<(), String> {
    let payload = postcard::to_allocvec(value)
        .map_err(|err| format!("failed to serialize IPC frame: {err}"))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(format!(
            "IPC frame size {} exceeds maximum {} bytes",
            payload.len(),
            MAX_FRAME_BYTES
        ));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| "IPC frame length overflows u32".to_string())?;
    writer
        .write_all(&len.to_le_bytes())
        .map_err(|err| format!("failed to write IPC frame length: {err}"))?;
    writer
        .write_all(&payload)
        .map_err(|err| format!("failed to write IPC frame payload: {err}"))?;
    writer
        .flush()
        .map_err(|err| format!("failed to flush IPC frame: {err}"))?;
    Ok(())
}

/// Reads a single 4-byte LE length-prefixed `postcard` frame from `reader`.
///
/// Returns `Ok(None)` on a clean EOF before the frame header starts.
/// Returns `Err(_)` on a truncated header/payload, oversized frame, or invalid payload.
pub fn read_frame<T: DeserializeOwned, R: Read>(reader: &mut R) -> Result<Option<T>, String> {
    let mut len_buf = [0u8; 4];
    let mut read = 0usize;
    while read < len_buf.len() {
        match reader.read(&mut len_buf[read..]) {
            Ok(0) => {
                if read == 0 {
                    return Ok(None);
                }
                return Err("unexpected EOF while reading IPC frame length".to_string());
            }
            Ok(n) => read += n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(format!("failed to read IPC frame length: {err}")),
        }
    }

    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(format!(
            "IPC frame size {len} exceeds maximum {MAX_FRAME_BYTES} bytes"
        ));
    }

    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .map_err(|err| format!("failed to read IPC frame payload ({len} bytes): {err}"))?;

    postcard::from_bytes(&payload)
        .map(Some)
        .map_err(|err| format!("failed to deserialize IPC frame: {err}"))
}


