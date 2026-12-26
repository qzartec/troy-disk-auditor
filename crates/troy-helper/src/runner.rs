use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crossbeam_channel::Sender;
use troy_model::{
    HelperRequest, HelperRequestV2, HiddenSpaceBreakdown, ScanErrorKind, ScanStreamEvent,
    ScanStreamEventV2, VolumeStatsPayload, IPC_PROTOCOL_VERSION,
};
use troy_scanner::{
    scan, CancellationToken, FsBackend, OsDeviceProbe, ScanError, ScanOptions,
};

use crate::protocol::{read_request_frame, write_frame};

fn map_scan_error(err: &ScanError) -> ScanErrorKind {
    match err {
        ScanError::AccessDenied { .. } => ScanErrorKind::AccessDenied,
        ScanError::NotFound { .. } => ScanErrorKind::NotFound,
        ScanError::Cancelled => ScanErrorKind::Cancelled,
        ScanError::InvalidPath { .. } | ScanError::InvalidNode(_) => ScanErrorKind::InvalidPath,
        ScanError::DeviceDisconnected { .. } => ScanErrorKind::DeviceDisconnected,
        ScanError::CapacityExceeded => ScanErrorKind::CapacityCapReached,
        ScanError::Io { .. } => ScanErrorKind::Io,
    }
}

fn volume_stats_completed_event(
    request_id: u64,
    stats: troy_scanner::VolumeStats,
) -> ScanStreamEvent {
    ScanStreamEvent::Completed {
        request_id,
        total_files: 0,
        total_dirs: 0,
        total_allocated_bytes: stats.used_bytes,
        volume_used_bytes: stats.used_bytes,
        volume_total_bytes: stats.total_bytes,
        hidden_space: HiddenSpaceBreakdown {
            purgeable_bytes: stats.purgeable_bytes,
            other_volumes_bytes: stats.other_volumes_bytes,
            ..HiddenSpaceBreakdown::default()
        },
    }
}

struct ActiveRequestGuard<'a> {
    active: &'a Mutex<HashMap<u64, CancellationToken>>,
    request_id: u64,
}

impl Drop for ActiveRequestGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.active.lock() {
            guard.remove(&self.request_id);
        }
    }
}

fn cancel_all_active(active: &Mutex<HashMap<u64, CancellationToken>>) {
    if let Ok(guard) = active.lock() {
        for token in guard.values() {
            token.cancel();
        }
    }
}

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

                let joined = handle.join().unwrap_or_else(|_| {
                    Err(ScanError::Io {
                        path: std::path::PathBuf::new(),
                        message: "scanner worker thread panicked".to_string(),
                    })
                });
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
            Ok(stats) => write_frame(writer, &volume_stats_completed_event(request_id, stats)),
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

pub fn handle_request_v2<W: Write, B: FsBackend>(
    req: HelperRequestV2,
    writer: &mut W,
    backend: &B,
    cancel: &CancellationToken,
    is_admin: bool,
) -> Result<bool, String> {
    match req {
        HelperRequestV2::Handshake { request_id, .. } => {
            write_frame(
                writer,
                &ScanStreamEventV2::HandshakeAck {
                    request_id,
                    protocol_version: IPC_PROTOCOL_VERSION,
                    is_admin,
                },
            )?;
            Ok(true)
        }
        HelperRequestV2::Ping { request_id } => {
            write_frame(writer, &ScanStreamEventV2::Pong { request_id })?;
            Ok(true)
        }
        HelperRequestV2::Shutdown { .. } => Ok(false),
        HelperRequestV2::Cancel { request_id } => {
            cancel.cancel();
            write_frame(writer, &ScanStreamEventV2::Cancelled { request_id })?;
            Ok(true)
        }
        HelperRequestV2::GetVolumeStats { request_id, path } => match backend.volume_stats(&path) {
            Ok(stats) => {
                write_frame(
                    writer,
                    &ScanStreamEventV2::VolumeStats {
                        request_id,
                        stats: VolumeStatsPayload {
                            total_bytes: stats.total_bytes,
                            used_bytes: stats.used_bytes,
                            available_bytes: stats.free_bytes,
                            purgeable_bytes: stats.purgeable_bytes,
                        },
                    },
                )?;
                Ok(true)
            }
            Err(err) => {
                write_frame(
                    writer,
                    &ScanStreamEventV2::Error {
                        request_id,
                        kind: map_scan_error(&err),
                        message: err.to_string(),
                        rich_error: None,
                    },
                )?;
                Ok(true)
            }
        },
        HelperRequestV2::ScanPath {
            request_id,
            path,
            follow_volume_boundary,
        } => {
            let opts = ScanOptions {
                request_id,
                is_admin,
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
                    let ev2: ScanStreamEventV2 = event.into();
                    if let Err(err) = write_frame(writer, &ev2) {
                        cancel.cancel();
                        stream_err = Some(err);
                        break;
                    }
                }

                let joined = handle.join().unwrap_or_else(|_| {
                    Err(ScanError::Io {
                        path: std::path::PathBuf::new(),
                        message: "scanner worker thread panicked".to_string(),
                    })
                });
                (joined, stream_err)
            });

            if let Some(err) = write_res {
                return Err(err);
            }

            if let Err(err) = scan_res {
                if err != ScanError::Cancelled {
                    write_frame(
                        writer,
                        &ScanStreamEventV2::Error {
                            request_id,
                            kind: map_scan_error(&err),
                            message: err.to_string(),
                            rich_error: None,
                        },
                    )?;
                }
            }

            Ok(true)
        }
    }
}

fn run_scan_worker<B: FsBackend>(
    request_id: u64,
    path: std::path::PathBuf,
    follow_volume_boundary: bool,
    backend: &B,
    token: &CancellationToken,
    ev_tx: &Sender<ScanStreamEvent>,
    active: &Mutex<HashMap<u64, CancellationToken>>,
) {
    let _guard = ActiveRequestGuard { active, request_id };
    let opts = ScanOptions {
        request_id,
        is_admin: true,
        stay_on_one_fs: !follow_volume_boundary,
        stream_batch_nodes: true,
        ..ScanOptions::default()
    };
    let probe = OsDeviceProbe;
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        scan(&path, backend, &probe, &opts, token, Some(ev_tx))
    }));
    match res {
        Ok(Ok(_)) => {}
        Ok(Err(ScanError::Cancelled)) => {}
        Ok(Err(err)) => {
            let _ = ev_tx.send(ScanStreamEvent::Error {
                request_id,
                kind: map_scan_error(&err),
                message: err.to_string(),
            });
        }
        Err(_) => {
            let _ = ev_tx.send(ScanStreamEvent::Error {
                request_id,
                kind: ScanErrorKind::Io,
                message: "scanner worker thread panicked".to_string(),
            });
        }
    }
}

pub fn run_ipc_loop<R: Read + Send, W: Write + Send, B: FsBackend>(
    reader: &mut R,
    writer: &mut W,
    backend: &B,
) -> Result<usize, String> {
    let active_tokens: Mutex<HashMap<u64, CancellationToken>> = Mutex::new(HashMap::new());
    let writer_failed = AtomicBool::new(false);
    let (ev_tx, ev_rx) = crossbeam_channel::unbounded::<ScanStreamEvent>();

    let (handled, reader_err, writer_res) = std::thread::scope(|scope| {
        let active_ref = &active_tokens;
        let failed_ref = &writer_failed;

        let writer_handle = scope.spawn(move || -> Result<(), String> {
            for event in ev_rx {
                if let Err(err) = write_frame(writer, &event) {
                    failed_ref.store(true, Ordering::Release);
                    cancel_all_active(active_ref);
                    return Err(err);
                }
            }
            Ok(())
        });

        let mut workers = Vec::new();
        let mut handled = 0usize;
        let mut reader_err = None;

        loop {
            match read_request_frame::<HelperRequest, _>(reader) {
                Ok(None) => break,
                Ok(Some(HelperRequest::ScanPath {
                    request_id,
                    path,
                    follow_volume_boundary,
                })) => {
                    let token = CancellationToken::new();
                    if failed_ref.load(Ordering::Acquire) {
                        token.cancel();
                    }
                    if let Ok(mut guard) = active_ref.lock() {
                        guard.insert(request_id, token.clone());
                    }
                    let tx_clone = ev_tx.clone();
                    workers.push(scope.spawn(move || {
                        run_scan_worker(
                            request_id,
                            path,
                            follow_volume_boundary,
                            backend,
                            &token,
                            &tx_clone,
                            active_ref,
                        );
                    }));
                    handled += 1;
                }
                Ok(Some(HelperRequest::Cancel { request_id })) => {
                    let cancelled_active = active_ref
                        .lock()
                        .ok()
                        .and_then(|guard| guard.get(&request_id).cloned())
                        .map(|token| {
                            token.cancel();
                        })
                        .is_some();
                    if !cancelled_active {
                        let _ = ev_tx.send(ScanStreamEvent::Cancelled { request_id });
                    }
                    handled += 1;
                }
                Ok(Some(HelperRequest::GetVolumeStats { request_id, path })) => {
                    let tx_clone = ev_tx.clone();
                    workers.push(scope.spawn(move || match backend.volume_stats(&path) {
                        Ok(stats) => {
                            let _ = tx_clone.send(volume_stats_completed_event(request_id, stats));
                        }
                        Err(err) => {
                            let _ = tx_clone.send(ScanStreamEvent::Error {
                                request_id,
                                kind: map_scan_error(&err),
                                message: err.to_string(),
                            });
                        }
                    }));
                    handled += 1;
                }
                Err(err) => {
                    let _ = ev_tx.send(ScanStreamEvent::Error {
                        request_id: 0,
                        kind: ScanErrorKind::Protocol,
                        message: err.clone(),
                    });
                    reader_err = Some(err);
                    break;
                }
            }
        }

        for worker in workers {
            let _ = worker.join();
        }
        drop(ev_tx);

        let writer_res = writer_handle
            .join()
            .unwrap_or_else(|_| Err("IPC writer thread panicked".to_string()));
        (handled, reader_err, writer_res)
    });

    if let Some(err) = reader_err {
        return Err(err);
    }
    writer_res?;
    Ok(handled)
}

#[cfg(windows)]
struct OwnedProcessHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for OwnedProcessHandle {}

#[cfg(windows)]
impl Drop for OwnedProcessHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
pub fn spawn_parent_watchdog<F>(parent_pid: u32, on_parent_exit: F) -> Result<(), String>
where
    F: FnOnce() + Send + 'static,
{
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
    };

    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, parent_pid) };
    if raw.is_null() {
        on_parent_exit();
        return Ok(());
    }
    let handle = OwnedProcessHandle(raw);
    std::thread::Builder::new()
        .name("troy-helper-parent-watchdog".to_string())
        .spawn(move || {
            let _ = unsafe { WaitForSingleObject(handle.0, INFINITE) };
            drop(handle);
            on_parent_exit();
        })
        .map(|_| ())
        .map_err(|err| format!("failed to spawn parent watchdog thread: {err}"))
}

#[cfg(target_os = "linux")]
pub fn spawn_parent_watchdog<F>(parent_pid: u32, on_parent_exit: F) -> Result<(), String>
where
    F: FnOnce() + Send + 'static,
{
    rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::TERM))
        .map_err(|err| format!("prctl(PR_SET_PDEATHSIG) failed: {err}"))?;
    let current_ppid = rustix::process::getppid()
        .map(|p| p.as_raw_nonzero().get() as u32)
        .unwrap_or(0);
    if current_ppid != parent_pid {
        on_parent_exit();
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "linux")))]
pub fn spawn_parent_watchdog<F>(parent_pid: u32, on_parent_exit: F) -> Result<(), String>
where
    F: FnOnce() + Send + 'static,
{
    let pid = rustix::process::Pid::from_raw(parent_pid as i32);
    std::thread::Builder::new()
        .name("troy-helper-parent-watchdog".to_string())
        .spawn(move || {
            let Some(pid) = pid else {
                on_parent_exit();
                return;
            };
            while rustix::process::test_kill_process(pid).is_ok() {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            on_parent_exit();
        })
        .map(|_| ())
        .map_err(|err| format!("failed to spawn parent watchdog thread: {err}"))
}


