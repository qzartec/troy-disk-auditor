use std::io::{ErrorKind, Read, Write};

use serde::de::DeserializeOwned;
use serde::Serialize;
use troy_model::{decode_frame_header, encode_frame_header, IPC_FRAME_HEADER_LEN, IPC_MAX_FRAME_BYTES};

pub const MAX_FRAME_BYTES: usize = IPC_MAX_FRAME_BYTES;

pub const MAX_REQUEST_FRAME_BYTES: usize = 128 * 1024;

const READ_CHUNK_BYTES: usize = 16 * 1024;

fn write_all_retry<W: Write>(writer: &mut W, mut buf: &[u8]) -> std::io::Result<()> {
    while !buf.is_empty() {
        match writer.write(buf) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::WriteZero,
                    "failed to write whole buffer",
                ));
            }
            Ok(n) => buf = &buf[n..],
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn flush_retry<W: Write>(writer: &mut W) -> std::io::Result<()> {
    loop {
        match writer.flush() {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

pub fn write_frame<T: Serialize, W: Write>(writer: &mut W, value: &T) -> Result<(), String> {
    let payload = postcard::to_allocvec(value)
        .map_err(|err| format!("failed to serialize IPC frame: {err}"))?;
    let header = encode_frame_header(payload.len())
        .map_err(|err| format!("IPC frame size {} exceeds maximum {} bytes: {err}", payload.len(), MAX_FRAME_BYTES))?;
    write_all_retry(writer, &header)
        .map_err(|err| format!("failed to write IPC frame length: {err}"))?;
    write_all_retry(writer, &payload)
        .map_err(|err| format!("failed to write IPC frame payload: {err}"))?;
    flush_retry(writer).map_err(|err| format!("failed to flush IPC frame: {err}"))?;
    Ok(())
}

pub fn read_frame_limited<T: DeserializeOwned, R: Read>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<T>, String> {
    let mut len_buf = [0u8; IPC_FRAME_HEADER_LEN];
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

    let len = decode_frame_header(len_buf)
        .map_err(|err| format!("IPC frame header invalid (exceeds maximum {MAX_FRAME_BYTES} bytes): {err}"))?;
    if len > max_bytes {
        return Err(format!(
            "IPC frame size {len} exceeds maximum {max_bytes} bytes"
        ));
    }

    let mut payload = Vec::with_capacity(len.min(READ_CHUNK_BYTES));
    let mut limited = reader.take(len as u64);
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    while payload.len() < len {
        let want = (len - payload.len()).min(chunk.len());
        match limited.read(&mut chunk[..want]) {
            Ok(0) => {
                return Err(format!(
                    "failed to read IPC frame payload ({len} bytes): unexpected EOF after {} bytes",
                    payload.len()
                ));
            }
            Ok(n) => payload.extend_from_slice(&chunk[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(format!(
                    "failed to read IPC frame payload ({len} bytes): {err}"
                ));
            }
        }
    }

    postcard::from_bytes(&payload)
        .map(Some)
        .map_err(|err| format!("failed to deserialize IPC frame: {err}"))
}

pub fn read_frame<T: DeserializeOwned, R: Read>(reader: &mut R) -> Result<Option<T>, String> {
    read_frame_limited(reader, MAX_FRAME_BYTES)
}

pub fn read_request_frame<T: DeserializeOwned, R: Read>(
    reader: &mut R,
) -> Result<Option<T>, String> {
    read_frame_limited(reader, MAX_REQUEST_FRAME_BYTES)
}


