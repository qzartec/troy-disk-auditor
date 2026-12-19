//! Read-only IPC request dispatcher and streaming loop for `troy-disk-helper`.

use std::io::{Read, Write};

use troy_model::{HelperRequest, ScanErrorKind, ScanProgress, ScanStreamEvent};
use troy_scanner::{
    scan, CancellationToken, FsBackend, OsDeviceProbe, ScanError, ScanOptions,
};

use crate::protocol::{read_frame, write_frame};

fn map_scan_error(err: &ScanError) -> ScanErrorKind {
    match err {
        ScanError::AccessDenied { .. } => ScanErrorKind::AccessDenied,
        ScanError::NotFound { .. } => ScanErrorKind::NotFound,
        ScanError::Cancelled => ScanErrorKind::Cancelled,
        ScanError::InvalidPath { .. } | ScanError::InvalidNode(_) => ScanErrorKind::InvalidPath,
        ScanError::Io { .. } => ScanErrorKind::Io,
    }
}

/// Handles a single allow-listed [`HelperRequest`] and writes resulting
/// [`ScanStreamEvent`] frames to `writer`.
pub fn handle_request<W: Write, B: FsBackend>(
    req: HelperRequest,
    writer: &mut W,
    backend: &B,
    cancel: &CancellationToken,
) -> Result<(), String> {
    match req {
        HelperRequest::ScanPath {
            request_id,
            path,
            follow_volume_boundary,
        } => {
            let opts = ScanOptions {
                request_id,
                is_admin: true,
                stay_on_one_fs: !follow_volume_boundary,
                stream_batch_nodes: true,
                ..ScanOptions::default()
            };
            let probe = OsDeviceProbe;
            let (tx, rx) = crossbeam_channel::unbounded::<ScanStreamEvent>();

            let (scan_res, write_res) = std::thread::scope(|scope| {
                let handle = scope.spawn(move || {
                    let res = scan(&path, backend, &probe, &opts, cancel, Some(&tx));
                    drop(tx);
                    res
                });

                let mut stream_err = None;
                for event in rx {
                    if let Err(err) = write_frame(writer, &event) {
                        cancel.cancel();
                        stream_err = Some(err);
                        break;
                    }
                }

                let joined = handle
                    .join()
                    .unwrap_or_else(|_| Err(ScanError::Io {
                        path: std::path::PathBuf::new(),
                        message: "scanner worker thread panicked".to_string(),
                    }));
                (joined, stream_err)
            });

            if let Some(err) = write_res {
                return Err(err);
            }

            if let Err(err) = scan_res {
                if err != ScanError::Cancelled {
                    write_frame(
                        writer,
                        &ScanStreamEvent::Error {
                            request_id,
                            kind: map_scan_error(&err),
                            message: err.to_string(),
                        },
                    )?;
                }
            }

            Ok(())
        }
        HelperRequest::Cancel { request_id } => {
            cancel.cancel();
            write_frame(writer, &ScanStreamEvent::Cancelled { request_id })
        }
        HelperRequest::GetVolumeStats { request_id, path } => match backend.volume_stats(&path) {
            Ok(stats) => write_frame(
                writer,
                &ScanStreamEvent::Progress {
                    request_id,
                    progress: ScanProgress {
                        allocated_bytes: stats.used_bytes,
                        logical_bytes: stats.total_bytes,
                        current_path: path.to_string_lossy().into_owned(),
                        ..ScanProgress::default()
                    },
                },
            ),
            Err(err) => write_frame(
                writer,
                &ScanStreamEvent::Error {
                    request_id,
                    kind: map_scan_error(&err),
                    message: err.to_string(),
                },
            ),
        },
    }
}

/// Reads framed [`HelperRequest`] messages until clean EOF and dispatches each request.
///
/// On a framing or deserialization error, emits a best-effort `ScanStreamEvent::Error`
/// with `ScanErrorKind::Protocol` and returns `Err(_)`.
pub fn run_ipc_loop<R: Read, W: Write, B: FsBackend>(
    reader: &mut R,
    writer: &mut W,
    backend: &B,
) -> Result<usize, String> {
    let cancel = CancellationToken::new();
    let mut handled = 0usize;

    loop {
        match read_frame::<HelperRequest, _>(reader) {
            Ok(None) => return Ok(handled),
            Ok(Some(req)) => {
                handle_request(req, writer, backend, &cancel)?;
                handled += 1;
            }
            Err(err) => {
                let _ = write_frame(
                    writer,
                    &ScanStreamEvent::Error {
                        request_id: 0,
                        kind: ScanErrorKind::Protocol,
                        message: err.clone(),
                    },
                );
                return Err(err);
            }
        }
    }
}


