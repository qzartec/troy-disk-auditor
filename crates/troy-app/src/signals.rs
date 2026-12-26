use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use troy_scanner::CancellationToken;

pub const POLL_INTERVAL: Duration = Duration::from_millis(25);
pub const FORCE_EXIT_SIGNAL_COUNT: u32 = 3;
pub const INTERRUPTED_EXIT_CODE: u8 = 130;

static SIGNAL_COUNT: AtomicU32 = AtomicU32::new(0);

#[must_use]
pub fn signal_count() -> u32 {
    SIGNAL_COUNT.load(Ordering::SeqCst)
}

#[must_use]
pub fn signal_received() -> bool {
    signal_count() > 0
}

fn record_signal() -> u32 {
    SIGNAL_COUNT.fetch_add(1, Ordering::SeqCst).saturating_add(1)
}

pub struct SignalWatcher {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl SignalWatcher {
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SignalWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn watch_counter(
    counter: &'static AtomicU32,
    cancel: CancellationToken,
    interval: Duration,
) -> io::Result<SignalWatcher> {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let handle = thread::Builder::new()
        .name("troy-signal-watcher".to_string())
        .spawn(move || loop {
            if counter.load(Ordering::SeqCst) > 0 {
                cancel.cancel();
                return;
            }
            if thread_stop.load(Ordering::Acquire) {
                return;
            }
            thread::sleep(interval);
        })?;
    Ok(SignalWatcher {
        stop,
        handle: Some(handle),
    })
}

pub fn install(cancel: CancellationToken) -> io::Result<SignalWatcher> {
    install_os_handlers()?;
    watch_counter(&SIGNAL_COUNT, cancel, POLL_INTERVAL)
}

#[cfg(unix)]
extern "C" fn on_signal(_signal: libc::c_int) {
    if record_signal() >= FORCE_EXIT_SIGNAL_COUNT {
        unsafe { libc::_exit(i32::from(INTERRUPTED_EXIT_CODE)) }
    }
}

#[cfg(unix)]
fn install_os_handlers() -> io::Result<()> {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        if libc::sigemptyset(&mut action.sa_mask) != 0 {
            return Err(io::Error::last_os_error());
        }
        for signal in [libc::SIGINT, libc::SIGTERM] {
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> i32 {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT};
    use windows_sys::Win32::System::Threading::ExitProcess;

    match ctrl_type {
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT => {
            if record_signal() >= FORCE_EXIT_SIGNAL_COUNT {
                unsafe { ExitProcess(u32::from(INTERRUPTED_EXIT_CODE)) }
            }
            1
        }
        _ => 0,
    }
}

#[cfg(windows)]
fn install_os_handlers() -> io::Result<()> {
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

    let installed = unsafe { SetConsoleCtrlHandler(Some(console_ctrl_handler), 1) };
    if installed == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn install_os_handlers() -> io::Result<()> {
    Ok(())
}


